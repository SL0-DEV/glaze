//! Sound: the volume, the outputs and microphones (a click makes one the default), and a slider
//! per app in a scrolling card with type-to-filter.

use std::time::Instant;

use glaze_bars::audio::Volume;
use glaze_bars::flyouts::mixer::{Device, MixerState, Session};
use glaze_bars::flyouts::{Done, Watched};
use glaze_bars::system;
use glaze_bars::wake::Msg;
use glaze_ui::icons::Icon;
use glaze_ui::layout::{Align, Stack};
use glaze_ui::{Accessory, Frame, HitId, Lead, ListRow, Op, Rect, Scroll, TextRole};

use super::filter::TypeFilter;
use super::slider::{self, Latest, Readback};
use super::kit::{
    self, CARD_INSET, Kit, LEVEL, PAGE, device_icon, header, header_button, list_card, note, note_height,
    percentage, row_separator, volume_icon,
};
use super::{Cx, Effect, LIST, Panel, Reply};

const MASTER: HitId = 1;
const MUTE: HitId = 2;
const SETTINGS: HitId = 3;
const CLEAR_FILTER: HitId = 4;
/// Shows the other microphones, or folds them away.
const FOLD: HitId = 5;
/// Output devices: `OUTPUTS + index`; microphones: `INPUTS + index`.
const OUTPUTS: HitId = 100;
const INPUTS: HitId = 400;
/// Sessions: a slider at `LIST + 2 * index`, its mute button at `+ 1`.
const SESSIONS: HitId = LIST;

thread_local! {
    /// The devices, apps and volume when the panel last closed (the UI thread's).
    static LAST: std::cell::RefCell<(Option<MixerState>, Option<Volume>)> =
        const { std::cell::RefCell::new((None, None)) };
}

impl Drop for Mixer {
    fn drop(&mut self) {
        let last = (self.state.take(), self.volume);
        LAST.with_borrow_mut(|l| *l = last);
    }
}

pub struct Mixer {
    state: Option<MixerState>,
    volume: Option<Volume>,
    /// Every microphone shows, not only the one in use.
    unfolded: bool,
    /// Session icons, decoded.
    icons: Vec<Option<std::sync::Arc<glaze_ui::Image>>>,
    error: Option<String>,
    dragging: bool,
    volume_dirty: bool,
    writes: Latest<f32>,
    readback: Readback,
    /// Type-to-filter for long app lists.
    filter: TypeFilter,
    /// The apps list's scroll position (only it scrolls).
    scroll: Scroll,
}

impl Mixer {
    pub fn new(cx: &mut Cx) -> Self {
        let mut readback = Readback::default();
        readback.request();
        Self {
            state: LAST.with_borrow(|l| l.0.clone()),
            volume: LAST.with_borrow(|l| l.1),
            unfolded: false,
            icons: Vec::new(),
            error: None,
            dragging: false,
            volume_dirty: false,
            writes: Latest::default(),
            readback,
            filter: TypeFilter::default(),
            scroll: Scroll::new(&cx.look.theme().motion),
        }
    }

    #[cfg(test)]
    pub fn with(state: MixerState, volume: Option<Volume>) -> Self {
        Self {
            icons: vec![None; state.sessions.len()],
            unfolded: false,
            state: Some(state),
            volume,
            error: None,
            dragging: false,
            volume_dirty: false,
            writes: Latest::default(),
            readback: Readback::default(),
            filter: TypeFilter::default(),
            scroll: Scroll::default(),
        }
    }

    fn session(&mut self, id: HitId) -> Option<(usize, &mut Session)> {
        let index = id.checked_sub(SESSIONS)? as usize / 2;
        let session = self.state.as_mut()?.sessions.get_mut(index)?;
        Some((index, session))
    }

    /// One app inside the Apps card: icon, name, live percentage, mute toggle, and slider.
    fn app(&self, f: &mut Frame, i: usize, session: &Session, rect: Rect) {
        let c = f.theme.color;
        let slider = SESSIONS + 2 * i as HitId;
        let pad_x = f.px(8.0);
        let inner = Rect {
            left: rect.left + pad_x,
            right: rect.right - pad_x,
            top: rect.top + f.px(4.0),
            bottom: rect.bottom - f.px(4.0),
        };
        let (head, bar) = inner.take_top(f.px(24.0), f.px(6.0));
        let (mute, head) = head.take_right(f.px(26.0), f.px(4.0));
        let level = if session.muted { 0.0 } else { session.level };
        let label = if session.muted { "Unmute" } else { "Mute" };
        let icon = volume_icon(level, session.muted);
        header_button(f, slider + 1, mute, icon, 24.0, label, session.muted, true);
        let pct = percentage(level, session.muted);
        let pct_style = f.font(TextRole::Footnote);
        let (pct_w, _) = f.text.measure(&pct, &pct_style);
        let (pct_rect, head) = head.take_right((pct_w + f.px(4.0)).ceil(), f.px(6.0));
        f.text_in(pct_rect, &pct, TextRole::Footnote, c.secondary, Align::End);
        let size = f.px(18.0);
        let (lead, name) = head.take_left(size, f.px(8.0));
        match self.icons.get(i).cloned().flatten() {
            Some(image) => f.push(Op::Image {
                rect: lead.place(size, size, Align::Center, Align::Center),
                image,
                opacity: 1.0,
                source: None,
            }),
            None => f.icon(
                lead,
                if session.system { Icon::Controls } else { Icon::Apps },
                15.0,
                c.secondary,
            ),
        }
        let ink = if session.active { c.label } else { c.secondary };
        f.text_in(name, &session.name, TextRole::Callout, ink, Align::Start);
        f.slider(slider, bar, level, &session.name, Some(icon));
    }
}

/// An app's row block inside the Apps card: top/bottom pad + name line + slider, design px.
const APP: f32 = 4.0 + 24.0 + 6.0 + 28.0 + 4.0;
const APP_GAP: f32 = 6.0;

/// A titled card with one row per device, each hit `base +` its number. `fold`: whether it is
/// unfolded, for a list that shows only the device in use until asked.
fn devices(
    f: &mut Frame,
    column: &mut Stack,
    title: &str,
    base: HitId,
    list: &[(usize, &Device)],
    icon: impl Fn(&str) -> Icon,
    fold: Option<bool>,
) {
    let head = column.next(f.px(22.0));
    f.section_header(head, title, fold.map(|open| (FOLD, if open { "Show less" } else { "Change" })));
    let row_h = f.px(f.theme.metrics.row_single);
    list_card(f, column, list.len() as f32 * row_h, |f, inner| {
        let mut rows = Stack::column(inner, 0.0);
        for (at, &(i, device)) in list.iter().enumerate() {
            let rect = rows.next(row_h);
            if at > 0 {
                row_separator(f, inner, rect.top);
            }
            let row = ListRow {
                id: base + i as HitId,
                lead: Lead::Badge(icon(&device.name), device.default),
                title: &device.name,
                subtitle: None,
                accessory: if device.default { Accessory::Check } else { Accessory::None },
                selected: false,
                enabled: true,
            };
            f.row(&row, rect);
        }
    });
}

impl Panel for Mixer {
    fn width(&self) -> f32 {
        PAGE
    }

    fn slider_cap(&self, id: HitId) -> f32 {
        if id == MASTER { LEVEL } else { 28.0 }
    }

    fn view(&self, kit: &mut Kit) {
        let back = kit.back;
        kit.frame(|f, area| {
            let c = f.theme.color;
            let mut column = Stack::column(area, f.px(8.0));
            header(f, &mut column, "Sound", back, &[(SETTINGS, Icon::Settings, "Sound settings", false)]);
            self.filter.view(f, &mut column, CLEAR_FILTER);

            if let Some(volume) = self.volume {
                let level = slider::level(volume);
                let bar = column.next(f.px(LEVEL));
                let says = percentage(level, volume.muted);
                let mute = if volume.muted { "Unmute" } else { "Mute" };
                let icon = volume_icon(level, volume.muted);
                kit::level(f, bar, (MASTER, level, "Volume", icon), None, &says, Some((MUTE, mute)));
            }

            match &self.state {
                None => {
                    let h = f.empty(column.rest(), Some(Icon::Speaker), "Loading audio devices…", None);
                    column.next(h);
                }
                Some(state) if state.devices.is_empty() => {
                    let h = f.empty(column.rest(), Some(Icon::Mute), "No output devices", None);
                    column.next(h);
                }
                Some(state) => {
                    let rows: Vec<_> = state.devices.iter().enumerate().collect();
                    devices(f, &mut column, "Output", OUTPUTS, &rows, device_icon, None);
                }
            }
            // One microphone is in use and seldom changed: the others stay folded away.
            if let Some(state) = self.state.as_ref().filter(|s| !s.inputs.is_empty()) {
                let rows: Vec<_> =
                    state.inputs.iter().enumerate().filter(|(_, d)| self.unfolded || d.default).collect();
                let fold = (state.inputs.len() > rows.len() || self.unfolded).then_some(self.unfolded);
                devices(f, &mut column, "Microphone", INPUTS, &rows, |_| Icon::Mic, fold);
            }

            let sessions = self.state.as_ref().map_or(&[][..], |s| &s.sessions[..]);
            let filtered: Vec<(usize, &Session)> = sessions
                .iter()
                .enumerate()
                .filter(|(_, s)| self.filter.matches(&s.name))
                .collect();
            let gap = f.px(8.0);
            let error_h = self.error.as_ref().map_or(0.0, |error| note_height(f, &column, error, gap));
            if !sessions.is_empty() {
                f.section_header(column.next(f.px(22.0)), "Apps", None);
                if filtered.is_empty() {
                    let h = f.empty(
                        column.rest(),
                        Some(Icon::Search),
                        "No matching apps",
                        Some("Press Escape to clear the filter."),
                    );
                    column.next(h);
                } else {
                    let (app, gap, inset) = (f.px(APP), f.px(APP_GAP), f.px(CARD_INSET));
                    let n = filtered.len() as f32;
                    let content = n * app + (n - 1.0) * gap + 2.0 * inset;
                    let room = (column.rest().height() - error_h).max(app + 2.0 * inset);
                    let viewport = column.next(content.min(room));
                    let width = viewport.width();
                    f.scroll(viewport, &self.scroll, Instant::now(), |f, at| {
                        let card = Rect::new(at.x, at.y, width, content);
                        f.fill(card, f.px(f.theme.radius.card), c.card);
                        let inner = card.inflate(-inset);
                        let mut list = Stack::column(inner, gap);
                        for (pos, &(idx, session)) in filtered.iter().enumerate() {
                            let rect = list.next(app);
                            if pos > 0 {
                                row_separator(f, inner, rect.top - gap / 2.0);
                            }
                            self.app(f, idx, session, rect);
                        }
                        content
                    });
                }
            }
            if let Some(error) = &self.error {
                note(f, &mut column, error, c.destructive);
            }
            area.top + column.used()
        });
    }

    fn activate(&mut self, id: HitId, cx: &mut Cx) -> Effect {
        self.error = None;
        if id == CLEAR_FILTER {
            self.filter.clear();
            self.scroll.reset();
            return Effect::Redraw;
        }
        match id {
            MUTE => {
                let muted = self.volume.is_some_and(|v| v.muted);
                self.volume = cx
                    .lanes
                    .audio()
                    .and_then(|a| a.change(None, Some(!muted), None));
                Effect::Redraw
            }
            SETTINGS => {
                system::open("ms-settings:sound".into());
                Effect::Close
            }
            FOLD => {
                self.unfolded = !self.unfolded;
                Effect::Redraw
            }
            id if (OUTPUTS..SESSIONS).contains(&id) => {
                let Some(state) = &mut self.state else { return Effect::None };
                let (list, i) =
                    if id >= INPUTS { (&mut state.inputs, id - INPUTS) } else { (&mut state.devices, id - OUTPUTS) };
                let Some(device) = list.get(i as usize).filter(|d| !d.default).cloned() else {
                    return Effect::None;
                };
                // Shown at once; what Windows made of it is read back.
                for own in list.iter_mut() {
                    own.default = own.id == device.id;
                }
                self.readback.request();
                cx.lanes
                    .mixer(move |lane| match lane.set_output(&device.id) {
                        Ok(()) => Reply::Done,
                        Err(e) => Reply::Failed(e),
                    });
                Effect::Redraw
            }
            id if id >= SESSIONS && (id - SESSIONS) % 2 == 1 => {
                let Some((_, session)) = self.session(id) else {
                    return Effect::None;
                };
                session.muted = !session.muted;
                let (sid, mute) = (session.id.clone(), session.muted);
                self.readback.request();
                cx.lanes
                    .mixer(move |lane| match lane.set_session(&sid, None, Some(mute)) {
                        Ok(()) => Reply::Done,
                        Err(e) => Reply::Failed(e),
                    });
                Effect::Redraw
            }
            _ => Effect::None,
        }
    }

    fn slider_current(&self, id: HitId) -> Option<f32> {
        if id == MASTER {
            return self.volume.map(slider::level);
        }
        let index = id.checked_sub(SESSIONS)? as usize / 2;
        let session = self.state.as_ref()?.sessions.get(index)?;
        Some(if session.muted { 0.0 } else { session.level })
    }

    fn slide(&mut self, id: HitId, value: f32, done: bool, cx: &mut Cx) -> Effect {
        self.dragging = !done;
        if id == MASTER {
            slider::master(cx.lanes, &mut self.volume, value, done);
            return Effect::Redraw;
        }
        let Some((_, session)) = self.session(id) else {
            self.dragging = false;
            return Effect::None;
        };
        let changed = session.level != value || session.muted;
        let unmute = session.muted.then_some(false);
        session.level = value;
        session.muted = false;
        let sid = session.id.clone();
        self.readback.request();
        if changed && let Some(latest) = self.writes.push(value) {
            cx.lanes.mixer(move |lane| match lane.set_session(&sid, Some(latest()), unmute) {
                Ok(()) => Reply::Done,
                Err(e) => Reply::Failed(e),
            });
        }
        if done {
            // The queued closure still owns its value. The next gesture may target a different app.
            self.writes = Latest::default();
        }
        Effect::Redraw
    }

    fn refresh(&mut self, cx: &mut Cx) -> bool {
        if self.dragging {
            return false;
        }
        if let Some(ticket) = self.readback.start() {
            cx.lanes.mixer(move |lane| Reply::Mixer(ticket, lane.read()));
        }
        let previous = self.volume;
        if std::mem::take(&mut self.volume_dirty) && let Some(a) = cx.lanes.audio.as_mut() {
            a.follow_default();
            self.volume = a.read();
        }
        previous != self.volume
    }

    fn wheel(&mut self, _: Option<HitId>, delta: i16, cx: &mut Cx) -> Effect {
        if self.scroll.wheel(delta, cx.scale, Instant::now()) {
            Effect::Redraw
        } else {
            Effect::None
        }
    }

    fn key(&mut self, key: u16, _: &mut Cx) -> Option<Effect> {
        use windows::Win32::UI::Input::KeyboardAndMouse::{VK_NEXT, VK_PRIOR};
        if key == VK_NEXT.0 || key == VK_PRIOR.0 {
            self.scroll.page(key == VK_NEXT.0, Instant::now());
            return Some(Effect::Redraw);
        }
        if self.filter.on_key(key) {
            self.scroll.reset();
            return Some(Effect::Redraw);
        }
        None
    }

    fn tick(&mut self, now: Instant, _: &mut Cx) -> (bool, Option<Instant>) {
        self.scroll.tick(now)
    }

    fn reply(&mut self, reply: &Reply, cx: &mut Cx) -> bool {
        match reply {
            Reply::Mixer(ticket, state) => {
                if !self.readback.accept(*ticket) {
                    return false;
                }
                if self.dragging {
                    self.readback.request();
                    return false;
                }
                let icons: Vec<_> = state
                    .sessions
                    .iter()
                    .map(|s| cx.image(s.icon.as_deref()))
                    .collect();
                let changed = self.state.as_ref() != Some(state)
                    || icons
                        .iter()
                        .map(Option::is_some)
                        .ne(self.icons.iter().map(Option::is_some));
                self.icons = icons;
                self.state = Some(state.clone());
                changed
            }
            Reply::Failed(e) => {
                log::warn!("mixer: {e}");
                self.error = Some(e.clone());
                self.readback.request();
                true
            }
            _ => false,
        }
    }

    fn opened(&mut self, cx: &mut Cx) -> bool {
        self.volume = cx.lanes.audio().and_then(|a| a.read());
        self.volume.is_some()
    }

    fn changed(&mut self, msg: &Msg, _: &mut Cx) -> bool {
        match msg {
            Msg::Flyout(Done::Changed(Watched::Mixer)) => {
                self.readback.request();
                false
            }
            Msg::Volume => {
                // The device watcher separately reports changes to the output list.
                self.volume_dirty = true;
                false
            }
            _ => false,
        }
    }
}
