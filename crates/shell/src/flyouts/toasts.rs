//! New notifications as cards in the upper right corner, for a session without Explorer:
//! Windows collects them there but shows none (docs/no-explorer.md). A click opens the app,
//! the pointer holds a card, and each goes by itself; it stays in the notification center.
//! A plan that is near comes as such a card too.
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use glaze_bars::flyouts::arrivals::Arrivals;
use glaze_bars::flyouts::Pasting;
use glaze_bars::flyouts::notifications::Notification;
use glaze_bars::system;
use glaze_bars::wake::Waker;
use glaze_config::agenda;
use glaze_desktop::Monitor;
use glaze_ui::icons::Icon;
use glaze_ui::{
    Align, Button, ButtonKind, DisplayList, Event, Frame, HitId, Image, Interaction, Kind, Op, Rect, Role, Surface, SurfaceId,
    Text, TextRole, Ui,
};

use super::kit::header_button;
use super::look::Look;

const STAYS: Duration = Duration::from_secs(6);
/// A plan that starts now.
const STARTS: Duration = Duration::from_secs(30);
/// The id of a plan's card. Windows counts its own from 1.
const PLAN: u32 = u32::MAX;
const LIMIT: u32 = u32::MAX - 1;
/// Counts along while several clips are pasted in order.
const PASTE: u32 = u32::MAX - 2;
const DEVICE: u32 = u32::MAX - 3;
const BATTERY: u32 = u32::MAX - 4;

/// What a click on one of Glaze's own notifications opens, and its icon.
pub(crate) fn own(id: u32) -> Option<(super::Kind, Icon)> {
    match id {
        PLAN => Some((super::Kind::Calendar, Icon::Calendar)),
        LIMIT => Some((super::Kind::Limits, Icon::Sparkles)),
        PASTE => Some((super::Kind::Launcher, Icon::Clipboard)),
        DEVICE => Some((super::Kind::Bluetooth, Icon::BatteryWarning)),
        BATTERY => Some((super::Kind::Energy, Icon::BatteryWarning)),
        _ => None,
    }
}

/// One of Glaze's own.
fn note(id: u32, app: &str, title: String, body: String) -> Notification {
    Notification { id, app: app.into(), aumid: None, package_family_name: None, icon: None, title, body, at: 0 }
}

/// An AI subscription that is nearly used up.
pub(crate) fn short(name: &str, what: String) -> Notification {
    note(LIMIT, "AI limits", format!("{name} is running low"), what)
}
/// A device or the PC with little battery left.
pub(crate) fn low(low: super::batteries::Low) -> Notification {
    let left = format!("{} % left", low.percent);
    match low.name {
        Some(name) => note(DEVICE, "Bluetooth", format!("{name} is running low"), left),
        None => note(BATTERY, "Battery", "The battery is running low".into(), left),
    }
}
/// After the pointer left it.
const LINGERS: Duration = Duration::from_secs(2);
const FADES: Duration = Duration::from_millis(180);
const FRAME: Duration = Duration::from_millis(15);
/// At once; an older one goes for a new one.
const MOST: usize = 3;
/// Design px.
const WIDTH: f32 = 348.0;
const EDGE: f32 = 12.0;
const GAP: f32 = 8.0;
const CARD: HitId = 1;
const CLOSE: HitId = 2;
const GO: HitId = 3;

#[derive(Default)]
pub(super) struct Toasts {
    arrivals: Option<Arrivals>,
    /// The newest first.
    cards: Vec<Card>,
}

struct Card {
    note: Notification,
    /// The plan it is about, when it takes place on a page.
    plan: Option<agenda::Event>,
    icon: Option<Arc<Image>>,
    surface: Surface,
    input: Interaction,
    /// The pointer is on it: it waits.
    over: bool,
    came: Instant,
    until: Instant,
}

impl Toasts {
    /// Watches for new ones while `on`.
    pub fn follow(&mut self, on: bool, waker: &Waker, icons: &Path) {
        if on && self.arrivals.is_none() {
            self.arrivals = Arrivals::watch(waker.clone(), icons.to_owned())
                .inspect_err(|e| log::warn!("new notifications can't be watched: {e}"))
                .ok();
        } else if !on {
            *self = Self::default();
        }
    }

    pub fn arrived(&mut self, ui: &mut Ui, look: &Look, notes: Vec<Notification>, monitor: &Monitor) {
        for note in notes {
            let icon = note.icon.as_deref().and_then(|path| Image::load(ui, Path::new(path)).ok()).map(Arc::new);
            self.add(note, icon, None, STAYS);
        }
        self.cards.truncate(MOST);
        self.place(ui, look, monitor);
    }

    /// A plan of the shared list is `minutes` away.
    pub fn plan(&mut self, ui: &mut Ui, look: &Look, event: &agenda::Event, minutes: i64, monitor: &Monitor) {
        let clock = crate::widgets::time::display_event_time(&event.time);
        let body = if minutes == 0 { format!("Now · {clock}") } else { format!("In {minutes} min · {clock}") };
        let plan = Some(event.clone()).filter(|event| crate::agenda::way(&event.link).is_some());
        self.add(note(PLAN, "Calendar", event.title.clone(), body), None, plan, if minutes == 0 { STARTS } else { STAYS });
        self.cards.truncate(MOST);
        self.place(ui, look, monitor);
    }

    /// Counts along while clips are pasted in order, and goes when that ends. Closing it ends it.
    pub fn pasting(&mut self, ui: &mut Ui, look: &Look, pasting: Option<Pasting>, monitor: &Monitor) {
        let Some(Pasting { at, of, next }) = pasting else {
            self.cards.retain(|card| card.note.id != PASTE);
            return self.place(ui, look, monitor);
        };
        let note = note(PASTE, "Clipboard", format!("Ctrl+V pastes {at} of {of}"), super::launcher::first_words(&next));
        // The same card from one to the next: it neither fades nor moves.
        if let Some(card) = self.cards.iter_mut().find(|card| card.note.id == PASTE) {
            card.note = note;
            return self.place(ui, look, monitor);
        }
        // `paste.rs` ends it.
        self.show(ui, look, note, Duration::from_secs(60 * 60), monitor);
    }

    pub fn say(&mut self, ui: &mut Ui, look: &Look, note: Notification, monitor: &Monitor) {
        self.show(ui, look, note, STAYS, monitor);
    }

    fn show(&mut self, ui: &mut Ui, look: &Look, note: Notification, stays: Duration, monitor: &Monitor) {
        self.add(note, None, None, stays);
        self.cards.truncate(MOST);
        self.place(ui, look, monitor);
    }

    fn add(&mut self, note: Notification, icon: Option<Arc<Image>>, plan: Option<agenda::Event>, stays: Duration) {
        let surface = match Surface::new(Kind::Popup { activate: false }, "Notification", Role::Group) {
            Ok(surface) => surface,
            Err(error) => return log::warn!("notification: {error:#}"),
        };
        surface.set_no_activate(true);
        let came = Instant::now();
        // What an app says under the same id takes the old one's place.
        self.cards.retain(|card| card.note.id != note.id);
        let until = came + stays;
        self.cards.insert(0, Card { note, plan, icon, surface, input: Interaction::default(), over: false, came, until });
    }

    /// Puts the cards one below the other, and shows new ones.
    fn place(&mut self, ui: &mut Ui, look: &Look, monitor: &Monitor) {
        let s = monitor.dpi as f32 / 96.0 * look.scale;
        let px = |v: f32| (v * s).round() as i32;
        let right = monitor.work.x + monitor.work.width - px(EDGE);
        let mut top = monitor.work.y + px(EDGE);
        self.cards.retain_mut(|card| {
            let (list, size) = view(&mut ui.text, look, s, &card.input, &card.note, card.icon.as_ref(), card.go());
            let origin = (right - size.0 as i32, top);
            top += size.1 as i32 + px(GAP);
            let new = !card.surface.is_visible();
            let shown = super::present_on_glass(ui, look, &mut card.surface, origin, size, s, list).and_then(|()| {
                if new {
                    card.surface.set_alpha(if look.opening.enabled { 0 } else { 255 })?;
                    card.surface.show();
                }
                Ok(())
            });
            shown.inspect_err(|e| log::warn!("notification: {e:#}")).is_ok()
        });
    }

    pub fn due(&self) -> Option<Instant> {
        let now = Instant::now();
        let next = |card: &Card| match card.fading(now) {
            true => Some(now + FRAME),
            false => (!card.over).then_some(card.until),
        };
        self.cards.iter().filter_map(next).min()
    }

    pub fn tick(&mut self, look: &Look, now: Instant) {
        self.cards.retain_mut(|card| {
            let left = if card.over { 1.0 } else { 1.0 - share(card.until, now) };
            let here = if look.opening.enabled { share(card.came, now).min(left) } else { left.ceil() };
            left > 0.0 && card.surface.set_alpha((here * 255.0) as u8).is_ok()
        });
    }

    pub fn owns(&self, id: SurfaceId) -> bool {
        self.cards.iter().any(|card| card.surface.id() == id)
    }

    pub fn event(&mut self, ui: &mut Ui, look: &Look, id: SurfaceId, event: &Event, monitor: &Monitor) {
        let Some(at) = self.cards.iter().position(|card| card.surface.id() == id) else { return };
        let card = &mut self.cards[at];
        let hit = |p: &glaze_ui::Pointer| card.surface.shown().hit_at(p.at).map(|hit| hit.id);
        let input = match event {
            Event::Move(p) => Interaction { hover: hit(p), ..card.input },
            Event::Press(p, Button::Left) => Interaction { pressed: hit(p), ..card.input },
            Event::Leave | Event::CaptureLost => Interaction::default(),
            Event::Release(p, button) => {
                let done = match (button, hit(p)) {
                    (Button::Left, Some(CARD)) if card.input.pressed == Some(CARD) => {
                        if let Some(aumid) = &card.note.aumid {
                            system::open(format!("shell:AppsFolder\\{aumid}"));
                        }
                        if let Some((kind, _)) = own(card.note.id).filter(|_| card.note.id != PASTE) {
                            let work = monitor.work;
                            let corner = Rect::new((work.x + work.width) as f32 - 1.0, work.y as f32 - 1.0, 1.0, 1.0);
                            super::open(kind, corner, monitor);
                        }
                        true
                    }
                    (Button::Left, Some(CLOSE)) => card.input.pressed == Some(CLOSE),
                    (Button::Left, Some(GO)) if card.input.pressed == Some(GO) => {
                        if let Some(plan) = &card.plan {
                            crate::agenda::go(Some(plan.id), &plan.date, &plan.link);
                        }
                        true
                    }
                    (Button::Middle, Some(_)) => true,
                    _ => false,
                };
                if done {
                    let card = self.cards.remove(at);
                    if card.note.id == PASTE {
                        super::launcher::paste::stop();
                    }
                    if let Some(arrivals) = self.arrivals.as_ref().filter(|_| own(card.note.id).is_none()) {
                        arrivals.dismiss(card.note.id);
                    }
                    return self.place(ui, look, monitor);
                }
                Interaction { pressed: None, ..card.input }
            }
            _ => return,
        };
        let over = input.hover.is_some();
        if card.over && !over {
            card.until = card.until.max(Instant::now() + LINGERS);
        }
        card.over = over;
        if input != card.input {
            card.input = input;
            self.place(ui, look, monitor);
        }
    }
}

impl Card {
    /// What its button says.
    fn go(&self) -> Option<&'static str> {
        crate::agenda::way(&self.plan.as_ref()?.link)
    }

    fn fading(&self, now: Instant) -> bool {
        now < self.came + FADES || (!self.over && now >= self.until)
    }
}

/// How far a fade that began at `from` is.
fn share(from: Instant, now: Instant) -> f32 {
    (now.saturating_duration_since(from).as_secs_f32() / FADES.as_secs_f32()).min(1.0)
}

fn view(
    text: &mut Text,
    look: &Look,
    s: f32,
    input: &Interaction,
    note: &Notification,
    icon: Option<&Arc<Image>>,
    go: Option<&'static str>,
) -> (DisplayList, (u32, u32)) {
    let theme = look.theme();
    let mut f = Frame::new(text, &theme, s, input);
    let c = theme.color;
    let (pad, width) = (f.px(theme.metrics.pad + 2.0), f.px(WIDTH));
    let slot = f.px(32.0);
    let words = Rect::new(pad + slot + f.px(12.0), pad, width - pad * 2.0 - slot - f.px(12.0), 0.0);
    // Its button stands beside what it says.
    let button = go.map_or(0.0, |go| f.button_size(go, false).0);
    let said = words.width() - if go.is_some() { button + f.px(12.0) } else { 0.0 };
    // One that is only a picture says at least whose it is.
    let title = if note.title.is_empty() { "New notification" } else { &note.title };
    let body = note.body.trim();
    let lines = if body.is_empty() { 0 } else { f.line_count(body, TextRole::Callout, said, 3) };
    let (small, head, line) =
        (f.line(TextRole::Footnote), f.line(TextRole::Headline), f.line(TextRole::Callout));
    let gap = f.px(2.0);
    let height = (pad * 2.0 + small + gap + head + lines as f32 * line).round();
    let whole = Rect::new(0.0, 0.0, width, height);
    f.hit(CARD, whole, Role::Button, &format!("{}: {title}. {body}", note.app), true, None);

    let art = Rect::new(pad, ((height - slot) / 2.0).round().min(pad + f.px(8.0)), slot, slot);
    match icon {
        Some(image) => f.push(Op::Image { rect: art, image: image.clone(), opacity: 1.0, source: None }),
        None => f.icon(art, own(note.id).map_or(Icon::Bell, |(_, icon)| icon), 20.0, c.secondary),
    }
    let mut app = Rect::new(words.left, pad, words.width(), small);
    if input.hover.is_some() {
        let (close, rest) = app.take_right(f.px(20.0), f.px(4.0));
        app = rest;
        header_button(&mut f, CLOSE, close, Icon::Close, 20.0, "Dismiss", false, true);
    }
    f.text_in(app, &note.app, TextRole::Footnote, c.secondary, Align::Start);
    let top = pad + small + gap;
    f.text_in(Rect::new(words.left, top, said, head), title, TextRole::Headline, c.label, Align::Start);
    if lines > 0 {
        f.paragraph(words.left, top + head, said, body, TextRole::Callout, c.secondary, 3);
    }
    if let Some(go) = go {
        let tall = f.px(28.0);
        let middle = top + (height - pad - top) / 2.0;
        f.button(GO, Rect::new(width - pad - button, (middle - tall / 2.0).round(), button, tall), go, None, ButtonKind::Filled, true);
    }
    (f.list, (width as u32, height as u32))
}

/// Its forms for the golden pictures.
#[cfg(test)]
pub(super) fn samples(text: &mut Text, look: &Look) -> Vec<(&'static str, DisplayList, (u32, u32))> {
    let note = |title: &str, body: &str| Notification {
        id: 1,
        app: "Mail".into(),
        aumid: None,
        package_family_name: None,
        icon: None,
        title: title.into(),
        body: body.into(),
        at: 0,
    };
    let hover = Interaction { hover: Some(CARD), ..Default::default() };
    [
        ("toast", note("Lunch on Friday?", "The new place by the river has a table for four at one. Shall I take it?"), &hover, None),
        ("toast-short", note("Backup finished", ""), &Interaction::default(), None),
        ("toast-battery", low(super::batteries::Low { name: Some("WH-1000XM5".into()), percent: 15 }), &Interaction::default(), None),
        ("toast-call", super::toasts::note(PLAN, "Calendar", "Weekly planning with the whole team".into(), "In 5 min · 10:00".into()), &hover, Some("Join")),
    ]
    .into_iter()
    .map(|(name, note, input, go)| {
        let (list, size) = view(text, look, 1.0, input, &note, None, go);
        (name, list, size)
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_fades_waits_and_goes() {
        let came = Instant::now();
        assert_eq!(share(came, came), 0.0);
        assert_eq!(share(came + FADES, came), 0.0, "not begun");
        assert_eq!(share(came, came + FADES * 2), 1.0);
    }
}
