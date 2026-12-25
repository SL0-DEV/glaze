//! Power: the battery, the power mode, and keeping the PC awake. The power mode comes from the
//! `quick` lane, read again every five seconds while open and right after a change.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use glaze_bars::flyouts::controls;
use glaze_bars::flyouts::quick::PowerMode;
use glaze_bars::system::{self, Battery};
use glaze_ui::icons::Icon;
use glaze_ui::layout::{Align, Stack};
use glaze_ui::{Accessory, HitId, Lead, ListRow, TextRole};

use super::kit::{Kit, PAGE, header, list_card, note, row_separator};
use super::{Cx, Effect, LIST, Panel, Reply};

const SETTINGS: HitId = 1;
const AWAKE: HitId = 2;

const POLL: Duration = Duration::from_secs(5);

const MODES: [(PowerMode, &str, Icon); 3] = [
    (PowerMode::Efficiency, "Quiet, and easy on the battery", Icon::Saver),
    (PowerMode::Balanced, "Fast when it has to be", Icon::Gauge),
    (PowerMode::Performance, "As fast as this PC goes", Icon::Rocket),
];

pub fn name(mode: PowerMode) -> &'static str {
    match mode {
        PowerMode::Efficiency => "Best efficiency",
        PowerMode::Balanced => "Balanced",
        PowerMode::Performance => "Best performance",
    }
}

/// The battery's glyph.
pub fn battery_icon(battery: Battery) -> Icon {
    if battery.charging { Icon::Charging } else { Icon::Battery((battery.percent / 10).min(10)) }
}

/// "82% · About 3 h 20 min left".
pub fn charge(battery: Battery, left: Option<Duration>) -> String {
    format!("{}% · {}", battery.percent, outlook(battery, left))
}

/// "Charging", "About 3 h 20 min left".
fn outlook(battery: Battery, left: Option<Duration>) -> String {
    match left.map(|left| left.as_secs() / 60) {
        _ if battery.charging && battery.percent == 100 => "Full".into(),
        _ if battery.charging => "Charging".into(),
        Some(minutes @ ..60) => format!("About {minutes} min left"),
        Some(minutes) => format!("About {} h {} min left", minutes / 60, minutes % 60),
        None => "On battery".into(),
    }
}

pub struct Energy {
    /// `None` until read; `Some(None)`: this PC has no power modes.
    mode: Option<Option<PowerMode>>,
    battery: Option<Battery>,
    left: Option<Duration>,
    awake: bool,
    error: Option<String>,
    /// Reads and changes on their way, oldest first (see `quick`).
    jobs: VecDeque<bool>,
    poll_due: Instant,
}

impl Energy {
    pub fn new(cx: &mut Cx) -> Self {
        cx.lanes.quick(|_| Reply::QuickControl(controls::read(), None));
        Self {
            mode: controls::seen().map(|seen| seen.power),
            battery: system::battery(),
            left: system::battery_left(),
            awake: crate::awake::on(),
            error: None,
            jobs: VecDeque::from([false]),
            poll_due: Instant::now() + POLL,
        }
    }

    #[cfg(test)]
    pub fn with(mode: PowerMode, battery: Option<Battery>, left: Option<Duration>) -> Self {
        Self {
            mode: Some(Some(mode)),
            battery,
            left,
            awake: false,
            error: None,
            jobs: VecDeque::new(),
            poll_due: Instant::now() + POLL,
        }
    }
}

impl Panel for Energy {
    fn width(&self) -> f32 {
        PAGE
    }

    fn view(&self, kit: &mut Kit) {
        let back = kit.back;
        kit.frame(|f, area| {
            let c = f.theme.color;
            let mut column = Stack::column(area, f.px(8.0));
            header(f, &mut column, "Power", back, &[(SETTINGS, Icon::Settings, "Power settings", false)]);
            if let Some(battery) = self.battery {
                let card = column.next(f.px(60.0));
                let inner = f.card(card);
                let (icon, rest) = inner.take_left(f.px(30.0), f.px(10.0));
                let low = battery.percent <= 20 && !battery.charging;
                f.icon(icon, battery_icon(battery), 24.0, if low { c.destructive } else { c.label });
                let (line, bar) = rest.take_top(f.line(TextRole::Headline), f.px(6.0));
                f.text_in(line, &format!("{}%", battery.percent), TextRole::Headline, c.label, Align::Start);
                f.text_in(line, &outlook(battery, self.left), TextRole::Callout, c.secondary, Align::End);
                let bar = bar.place(bar.width(), f.px(4.0), Align::Start, Align::Start);
                f.progress(bar, f32::from(battery.percent) / 100.0, low.then_some(c.destructive));
            }
            let row_h = f.px(f.theme.metrics.row);
            if let Some(Some(mode)) = self.mode {
                list_card(f, &mut column, MODES.len() as f32 * row_h, |f, inner| {
                    let mut rows = Stack::column(inner, 0.0);
                    for (i, (own, about, icon)) in MODES.into_iter().enumerate() {
                        let rect = rows.next(row_h);
                        if i > 0 {
                            row_separator(f, inner, rect.top);
                        }
                        let row = ListRow {
                            id: LIST + i as HitId,
                            lead: Lead::Badge(icon, own == mode),
                            title: name(own),
                            subtitle: Some(about),
                            accessory: if own == mode { Accessory::Check } else { Accessory::None },
                            selected: false,
                            enabled: !self.jobs.contains(&true),
                        };
                        f.row(&row, rect);
                    }
                });
            }
            list_card(f, &mut column, row_h, |f, inner| {
                let row = ListRow {
                    id: AWAKE,
                    lead: Lead::Badge(Icon::Eye, self.awake),
                    title: "Keep awake",
                    subtitle: Some("No sleep and no dark screen until you turn it off"),
                    accessory: Accessory::Switch(self.awake),
                    selected: false,
                    enabled: true,
                };
                f.row(&row, inner);
            });
            if let Some(error) = &self.error {
                note(f, &mut column, error, c.destructive);
            }
            area.top + column.used()
        });
    }

    fn activate(&mut self, id: HitId, cx: &mut Cx) -> Effect {
        self.error = None;
        match id {
            SETTINGS => {
                system::open("ms-settings:powersleep".into());
                Effect::Close
            }
            AWAKE => {
                self.awake = crate::awake::toggle();
                Effect::Redraw
            }
            id => {
                let mode = id.checked_sub(LIST).and_then(|i| MODES.get(i as usize));
                let Some(&(mode, ..)) = mode.filter(|_| !self.jobs.contains(&true)) else {
                    return Effect::None;
                };
                self.jobs.push_back(true);
                cx.lanes.quick(move |_| {
                    let error = controls::set_power_mode(mode).err();
                    Reply::QuickControl(controls::read(), error)
                });
                Effect::Redraw
            }
        }
    }

    fn reply(&mut self, reply: &Reply, _: &mut Cx) -> bool {
        let Reply::QuickControl(live, error) = reply else { return false };
        let changed = self.jobs.pop_front().unwrap_or(false);
        let before = self.mode.replace(live.power);
        if error.is_some() {
            self.error.clone_from(error);
        }
        changed || error.is_some() || before != Some(live.power)
    }

    fn tick(&mut self, now: Instant, cx: &mut Cx) -> (bool, Option<Instant>) {
        if now < self.poll_due {
            return (false, Some(self.poll_due));
        }
        self.poll_due = now + POLL;
        if self.jobs.is_empty() {
            self.jobs.push_back(false);
            cx.lanes.quick(|_| Reply::QuickControl(controls::read(), None));
        }
        let before = (self.battery, self.left, self.awake);
        (self.battery, self.left, self.awake) = (system::battery(), system::battery_left(), crate::awake::on());
        (before != (self.battery, self.left, self.awake), Some(self.poll_due))
    }
}
