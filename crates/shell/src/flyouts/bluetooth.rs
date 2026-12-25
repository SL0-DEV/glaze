//! Bluetooth: the radio's switch and the paired devices, with their battery. A click connects
//! headphones and speakers or lets them go; everything else connects by itself.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use glaze_bars::flyouts::bluetooth::{self, Device};
use glaze_bars::flyouts::controls;
use glaze_bars::flyouts::quick::RadioKind;
use glaze_bars::system;
use glaze_ui::icons::Icon;
use glaze_ui::layout::Stack;
use glaze_ui::{Accessory, HitId, Lead, ListRow, Rect, Scroll};

use super::kit::{CARD_INSET, Kit, PAGE, header, link, note, note_height, row_separator};
use super::{Cx, Effect, LIST, Panel, Reply};

const RADIO: HitId = 1;
const SETTINGS: HitId = 2;
const ADD: HitId = 3;

/// How often the open panel looks again, and while a device is connecting.
const POLL: Duration = Duration::from_secs(5);
const SOON: Duration = Duration::from_secs(1);

/// A device asked to connect (`on`) or to go.
struct Asked {
    id: String,
    on: bool,
    until: Instant,
}

pub struct Bluetooth {
    /// `None` until read; `Some(None)`: no radio.
    radio: Option<Option<bool>>,
    devices: Option<Vec<Device>>,
    /// A list is on its way.
    reading: bool,
    asked: Option<Asked>,
    /// What went wrong, or why a click did nothing.
    note: Option<(String, bool)>,
    scroll: Scroll,
    /// Reads and changes of the radio on their way, oldest first (see `quick`).
    jobs: VecDeque<bool>,
    poll_due: Instant,
}

thread_local! {
    /// The devices when the panel last closed (the UI thread's).
    static LAST: std::cell::RefCell<Option<Vec<Device>>> = const { std::cell::RefCell::new(None) };
}

impl Drop for Bluetooth {
    fn drop(&mut self) {
        LAST.set(self.devices.take());
    }
}

impl Bluetooth {
    pub fn new(cx: &mut Cx) -> Self {
        let mut panel = Self {
            radio: controls::seen().map(|seen| seen.radio(RadioKind::Bluetooth)),
            devices: LAST.with_borrow(Clone::clone),
            reading: false,
            asked: None,
            note: None,
            scroll: Scroll::new(&cx.look.theme().motion),
            jobs: VecDeque::from([false]),
            poll_due: Instant::now() + POLL,
        };
        cx.lanes.quick(|_| Reply::QuickControl(controls::read(), None));
        panel.read(cx);
        panel
    }

    #[cfg(test)]
    pub fn with(radio: Option<bool>, devices: Vec<Device>) -> Self {
        Self {
            radio: Some(radio),
            devices: Some(devices),
            reading: false,
            asked: None,
            note: None,
            scroll: Scroll::default(),
            jobs: VecDeque::new(),
            poll_due: Instant::now() + POLL,
        }
    }

    fn read(&mut self, cx: &mut Cx) {
        if !std::mem::replace(&mut self.reading, true) {
            cx.lanes.devices(|| Reply::Bluetooth(bluetooth::paired().map_err(|e| e.message())));
        }
    }

    fn state(&self, device: &Device) -> String {
        match (&self.asked, device.battery) {
            (Some(asked), _) if asked.id == device.id => {
                if asked.on { "Connecting…" } else { "Disconnecting…" }.into()
            }
            (_, Some(battery)) => format!("Connected · {battery}% battery"),
            _ if device.connected => "Connected".into(),
            _ => "Not connected".into(),
        }
    }
}

impl Panel for Bluetooth {
    fn width(&self) -> f32 {
        PAGE
    }

    fn view(&self, kit: &mut Kit) {
        let back = kit.back;
        kit.frame(|f, area| {
            let c = f.theme.color;
            let gap = f.px(8.0);
            let mut column = Stack::column(area, gap);
            let rest =
                header(f, &mut column, "Bluetooth", back, &[(SETTINGS, Icon::Settings, "Bluetooth settings", false)]);
            if let Some(Some(on)) = self.radio {
                let mid = rest.top + rest.height() / 2.0;
                f.switch(RADIO, rest.right - f.px(4.0), mid, on, "Bluetooth", !self.jobs.contains(&true));
            }
            let empty = match (self.radio, &self.devices) {
                (Some(None), _) => Some(("This PC has no Bluetooth", None)),
                (Some(Some(false)), _) => Some(("Bluetooth is off", None)),
                (_, None) => Some(("Looking for your devices…", None)),
                (_, Some(devices)) if devices.is_empty() => {
                    Some(("Nothing is paired yet", Some("Headphones, a controller, a phone…")))
                }
                _ => None,
            };
            if let Some((title, detail)) = empty {
                let height = f.empty(column.rest(), Some(Icon::Bluetooth), title, detail);
                column.next(height);
            } else {
                let devices = self.devices.as_deref().unwrap_or_default();
                let (row_h, inset) = (f.px(f.theme.metrics.row), f.px(CARD_INSET));
                let below = f.px(f.theme.metrics.row_single)
                    + gap
                    + self.note.as_ref().map_or(0.0, |(text, _)| note_height(f, &column, text, gap));
                let content = devices.len() as f32 * row_h + 2.0 * inset;
                let room = (column.rest().height() - below).max(row_h + 2.0 * inset);
                let viewport = column.next(content.min(room));
                f.scroll(viewport, &self.scroll, Instant::now(), |f, at| {
                    let card = Rect::new(at.x, at.y, viewport.width(), content);
                    f.fill(card, f.px(f.theme.radius.card), c.card);
                    let inner = card.inflate(-inset);
                    let mut rows = Stack::column(inner, 0.0);
                    for (i, device) in devices.iter().enumerate() {
                        let rect = rows.next(row_h);
                        if i > 0 {
                            row_separator(f, inner, rect.top);
                        }
                        let asked = self.asked.as_ref().is_some_and(|asked| asked.id == device.id);
                        let row = ListRow {
                            id: LIST + i as HitId,
                            lead: Lead::Badge(device.icon, device.connected),
                            title: &device.name,
                            subtitle: Some(&self.state(device)),
                            accessory: match (device.sound && !asked, device.connected) {
                                (true, true) => Accessory::Text("Disconnect"),
                                (true, false) => Accessory::Text("Connect"),
                                _ => Accessory::None,
                            },
                            selected: false,
                            enabled: true,
                        };
                        f.row(&row, rect);
                    }
                    content
                });
            }
            if let Some((text, wrong)) = &self.note {
                note(f, &mut column, text, if *wrong { c.destructive } else { c.secondary });
            }
            if matches!(self.radio, Some(Some(true))) {
                link(f, &mut column, ADD, "Add a device");
            }
            area.top + column.used()
        });
    }

    fn activate(&mut self, id: HitId, cx: &mut Cx) -> Effect {
        self.note = None;
        match id {
            // Pairing asks for codes and takes a while: Settings has the room for it.
            SETTINGS | ADD => {
                system::open("ms-settings:bluetooth".into());
                Effect::Close
            }
            RADIO => {
                let Some(on) = self.radio.flatten().filter(|_| !self.jobs.contains(&true)) else {
                    return Effect::None;
                };
                self.jobs.push_back(true);
                super::quick::change_radio(cx, RadioKind::Bluetooth, !on);
                Effect::Redraw
            }
            id => {
                let device = id.checked_sub(LIST).and_then(|i| self.devices.as_ref()?.get(i as usize)).cloned();
                let Some(device) = device else { return Effect::None };
                let Some(container) = device.container.filter(|_| device.sound) else {
                    if !device.connected {
                        self.note = Some((format!("{} connects by itself when you switch it on.", device.name), false));
                    }
                    return Effect::Redraw;
                };
                if self.asked.is_some() {
                    return Effect::None;
                }
                let on = !device.connected;
                self.asked = Some(Asked { id: device.id, on, until: Instant::now() + bluetooth::PATIENCE });
                self.poll_due = Instant::now() + SOON;
                cx.lanes.devices(move || match bluetooth::connect(container, on) {
                    Ok(()) => Reply::Done,
                    Err(e) => Reply::Failed(e),
                });
                Effect::Redraw
            }
        }
    }

    fn wheel(&mut self, _: Option<HitId>, delta: i16, cx: &mut Cx) -> Effect {
        if self.scroll.wheel(delta, cx.scale, Instant::now()) { Effect::Redraw } else { Effect::None }
    }

    fn reply(&mut self, reply: &Reply, cx: &mut Cx) -> bool {
        match reply {
            Reply::Bluetooth(devices) => {
                self.reading = false;
                let before = self.devices.clone();
                match devices {
                    Ok(devices) => self.devices = Some(devices.clone()),
                    Err(e) => {
                        log::warn!("Bluetooth devices: {e}");
                        self.devices.get_or_insert_default();
                    }
                }
                let there = |asked: &Asked| {
                    self.devices.iter().flatten().any(|d| d.id == asked.id && d.connected == asked.on)
                };
                let done = self.asked.as_ref().is_some_and(there);
                if done {
                    self.asked = None;
                }
                done || before != self.devices
            }
            Reply::QuickControl(live, error) => {
                let changed = self.jobs.pop_front().unwrap_or(false);
                let radio = Some(live.radio(RadioKind::Bluetooth));
                let before = std::mem::replace(&mut self.radio, radio);
                if let Some(error) = error {
                    self.note = Some((error.clone(), true));
                }
                if before != radio {
                    self.read(cx);
                }
                changed || error.is_some() || before != radio
            }
            Reply::Failed(e) => {
                self.asked = None;
                self.note = Some((e.clone(), true));
                true
            }
            _ => false,
        }
    }

    fn tick(&mut self, now: Instant, cx: &mut Cx) -> (bool, Option<Instant>) {
        let mut changed = false;
        if now >= self.poll_due {
            self.poll_due = now + if self.asked.is_some() { SOON } else { POLL };
            self.read(cx);
            if self.jobs.is_empty() {
                self.jobs.push_back(false);
                cx.lanes.quick(|_| Reply::QuickControl(controls::read(), None));
            }
            if let Some(asked) = self.asked.take_if(|asked| asked.until <= now) {
                let what = if asked.on {
                    "It didn't answer. Check that it is switched on and near this PC."
                } else {
                    "It is still connected."
                };
                self.note = Some((what.into(), true));
                changed = true;
            }
        }
        let (scrolled, next) = self.scroll.tick(now);
        (changed || scrolled, Some(next.map_or(self.poll_due, |next| next.min(self.poll_due))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_says_what_it_is_doing() {
        let device = |connected, battery| Device {
            id: "a".into(),
            name: "Buds".into(),
            icon: Icon::Headphones,
            connected,
            battery,
            sound: true,
            container: None,
        };
        let mut panel = Bluetooth::with(Some(true), vec![]);
        assert_eq!(panel.state(&device(true, Some(80))), "Connected · 80% battery");
        assert_eq!(panel.state(&device(false, None)), "Not connected");
        panel.asked = Some(Asked { id: "a".into(), on: true, until: Instant::now() });
        assert_eq!(panel.state(&device(false, None)), "Connecting…");
    }
}
