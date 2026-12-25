//! What the keyboard's volume and media keys and Win+Space show: a small panel over the dock with
//! the volume, what is playing now, or the keyboard layout. It takes no focus, goes by itself, and exists only meanwhile.
use std::time::{Duration, Instant};

use anyhow::Result;
use glaze_bars::actions::MediaAction;
use glaze_bars::audio::{Audio, Volume};
use glaze_bars::flyouts::language::Layout;
use glaze_bars::flyouts::winkey::Sound;
use glaze_bars::media::{Media, MediaInfo};
use glaze_bars::wake::{Msg, Waker};
use glaze_ui::icons::Icon;
use glaze_ui::{
    Align, Button, DisplayList, Event, Frame, HitId, Interaction, Kind, Rect, Role, Surface, SurfaceId, Text,
    TextRole, Ui,
};

use super::kit::volume_icon;
use super::look::Look;
use super::slider::{Drag, level};

const STAYS: Duration = Duration::from_millis(1600);
const FADES: Duration = Duration::from_millis(160);
const FRAME: Duration = Duration::from_millis(15);
/// Windows' own step.
const STEPS: f32 = 50.0;
/// Between the panel and what is below it, design px.
const GAP: f32 = 24.0;
const SLIDER: HitId = 1;
const MUTE: HitId = 2;

/// Where it goes: a monitor's free part and its density.
#[derive(Clone, Copy)]
pub(super) struct Place {
    /// The middle of its lower edge, before the gap.
    pub bottom: (i32, i32),
    pub scale: f32,
}

pub(super) struct Level {
    waker: Waker,
    audio: Option<Audio>,
    media: Option<Media>,
    shown: Option<Shown>,
}

struct Shown {
    surface: Surface,
    what: What,
    place: Place,
    input: Interaction,
    drag: Option<Drag>,
    /// The pointer is on it: it waits.
    over: bool,
    until: Instant,
}

#[derive(Clone, PartialEq)]
enum What {
    Volume(Volume),
    Playing(MediaInfo),
    Layout(Layout),
}

impl Level {
    pub fn new(waker: Waker) -> Self {
        Self { waker, audio: None, media: None, shown: None }
    }

    /// A volume key: the sound changes at once; `place` is where to show it, if at all.
    pub fn sound(&mut self, ui: &mut Ui, look: &Look, key: Sound, place: Option<Place>) {
        if self.audio.is_none() {
            self.audio = Audio::new(self.waker.clone());
        }
        let Some(audio) = &self.audio else { return };
        let Some(now) = audio.read() else { return };
        let to = |steps: f32| Some((((now.level * STEPS).round() + steps) / STEPS).clamp(0.0, 1.0));
        let changed = match key {
            Sound::Louder => audio.change(to(1.0), None, None),
            Sound::Quieter => audio.change(to(-1.0), None, None),
            Sound::Mute => audio.change(None, Some(!now.muted), None),
        };
        match place {
            Some(place) => self.show(ui, look, What::Volume(changed.unwrap_or(now)), place),
            None => self.audio = None,
        }
    }

    /// A media key, where no one else handles them; what it led to is shown once it is known.
    pub fn media(&mut self, action: MediaAction) {
        let media = self.media.get_or_insert_with(|| Media::new(self.waker.clone()));
        media.set_active(true);
        media.control(action);
    }

    /// Another keyboard layout was chosen.
    pub fn layout(&mut self, ui: &mut Ui, look: &Look, layout: Layout, place: Place) {
        self.show(ui, look, What::Layout(layout), place);
    }

    /// News from Core Audio or the players. `place` as in [`sound`](Self::sound).
    pub fn changed(&mut self, ui: &mut Ui, look: &Look, msg: &Msg, place: impl FnOnce() -> Option<Place>) {
        match msg {
            Msg::Volume => {
                if let Some(audio) = &mut self.audio {
                    audio.follow_default();
                }
                let volume = self.audio.as_ref().and_then(Audio::read);
                if let (Some(shown), Some(volume)) = (&mut self.shown, volume)
                    && matches!(shown.what, What::Volume(old) if old != volume)
                    && shown.drag.is_none()
                {
                    shown.what = What::Volume(volume);
                    let _ = shown.paint(ui, look);
                }
            }
            Msg::Media(info) if self.media.is_some() => {
                if let (Some(info), Some(place)) = (info, place()) {
                    self.show(ui, look, What::Playing(info.clone()), place);
                }
            }
            _ => {}
        }
    }

    fn show(&mut self, ui: &mut Ui, look: &Look, what: What, place: Place) {
        let until = Instant::now() + STAYS;
        let shown = match &mut self.shown {
            Some(shown) => {
                (shown.what, shown.place, shown.until) = (what, place, until);
                let _ = shown.surface.set_alpha(255);
                Ok(shown)
            }
            None => Surface::new(Kind::Popup { activate: false }, "Volume", Role::Group).map(|surface| {
                surface.set_no_activate(true);
                let input = Interaction::default();
                self.shown.insert(Shown { surface, what, place, input, drag: None, over: false, until })
            }),
        };
        let done = shown.and_then(|shown| {
            shown.paint(ui, look)?;
            shown.surface.show();
            Ok(())
        });
        if let Err(error) = done {
            log::warn!("volume panel: {error:#}");
            self.leave();
        }
    }

    fn leave(&mut self) {
        (self.shown, self.audio, self.media) = (None, None, None);
    }

    pub fn due(&self) -> Option<Instant> {
        let shown = self.shown.as_ref().filter(|s| !s.over)?;
        Some(shown.until.max(Instant::now() + FRAME))
    }

    pub fn tick(&mut self, now: Instant) {
        let Some(shown) = self.shown.as_mut().filter(|s| !s.over && now >= s.until) else { return };
        let left = 1.0 - (now - shown.until).as_secs_f32() / FADES.as_secs_f32();
        if left <= 0.0 || shown.surface.set_alpha((left * 255.0) as u8).is_err() {
            self.leave();
        }
    }

    pub fn owns(&self, id: SurfaceId) -> bool {
        self.shown.as_ref().is_some_and(|s| s.surface.id() == id)
    }

    pub fn event(&mut self, ui: &mut Ui, look: &Look, event: &Event) {
        let Some(shown) = &mut self.shown else { return };
        shown.until = Instant::now() + STAYS;
        match event {
            Event::Move(_) if !shown.over => {
                shown.over = true;
                let _ = shown.surface.set_alpha(255);
            }
            Event::Leave => shown.over = shown.drag.is_some(),
            _ => {}
        }
        let What::Volume(volume) = &mut shown.what else { return };
        let Some(audio) = &self.audio else { return };
        let hit = |p: &glaze_ui::Pointer| shown.surface.shown().hit_at(p.at).map(|h| (h.id, h.rect));
        match event {
            Event::Press(p, Button::Left) | Event::DoubleClick(p, Button::Left) => match hit(p) {
                Some((SLIDER, rect)) => shown.drag = Some(Drag::start(SLIDER, rect, 28.0, shown.place.scale, p.at.x)),
                Some((MUTE, _)) => *volume = audio.change(None, Some(!volume.muted), None).unwrap_or(*volume),
                _ => return,
            },
            Event::Move(p) => match &mut shown.drag {
                Some(drag) => drag.update(p.at.x),
                None => return,
            },
            Event::Wheel(_, delta) => {
                let by = f32::from(*delta) / 120.0 / STEPS;
                *volume = audio.change(None, None, Some(by)).unwrap_or(*volume);
            }
            Event::Release(..) | Event::CaptureLost => {
                shown.drag = None;
                return;
            }
            _ => return,
        }
        if let Some(drag) = &shown.drag {
            audio.set_level(drag.value, volume.muted);
            *volume = Volume { level: drag.value, muted: false };
        }
        let _ = shown.paint(ui, look);
    }
}

impl Shown {
    fn paint(&mut self, ui: &mut Ui, look: &Look) -> Result<()> {
        let s = self.place.scale;
        let (list, size) = view(&mut ui.text, look, s, &self.input, &self.what);
        let origin = (
            self.place.bottom.0 - size.0 as i32 / 2,
            self.place.bottom.1 - size.1 as i32 - (GAP * s).round() as i32,
        );
        super::present_on_glass(ui, look, &mut self.surface, origin, size, s, list)
    }
}

fn view(text: &mut Text, look: &Look, s: f32, input: &Interaction, what: &What) -> (DisplayList, (u32, u32)) {
    let theme = look.theme();
    let mut f = Frame::new(text, &theme, s, input);
    let c = theme.color;
    let pad = f.px(12.0);
    let (width, height) = match what {
        What::Volume(_) => (f.px(296.0), f.px(52.0)),
        What::Playing(_) | What::Layout(_) => (f.px(296.0), f.px(60.0)),
    };
    let inside = Rect::new(pad, 0.0, width - pad * 2.0, height);
    match what {
        What::Volume(volume) => {
            let level = level(*volume);
            let (value, track) = inside.take_right(f.px(34.0), f.px(8.0));
            let bar = track.place(track.width(), f.px(28.0), Align::Start, Align::Center);
            f.slider(SLIDER, bar, level, "Volume", Some(volume_icon(level, volume.muted)));
            let glyph = Rect::new(bar.left, bar.top, bar.height(), bar.height());
            f.hit(MUTE, glyph, Role::Button, if volume.muted { "Sound on" } else { "Mute" }, true, None);
            let percent = format!("{}", (level * 100.0).round());
            f.text_in(value, &percent, TextRole::Headline, c.label, Align::End);
        }
        What::Playing(info) => {
            let icon = if info.playing { Icon::Play } else { Icon::Pause };
            let by = if info.artist.is_empty() { &info.app } else { &info.artist };
            let sign = sign(&mut f, inside);
            f.icon(sign, icon, 16.0, c.label);
            words(&mut f, inside, sign, &info.title, by);
        }
        What::Layout(layout) => {
            let sign = sign(&mut f, inside);
            f.text_in(sign, &layout.short, TextRole::Footnote, c.label, Align::Center);
            words(&mut f, inside, sign, &layout.language, &layout.layout);
        }
    }
    (f.list, (width as u32, height as u32))
}

/// The square at the left of `inside`.
fn sign(f: &mut Frame, inside: Rect) -> Rect {
    let size = f.px(36.0);
    let at = Rect::new(inside.left, ((inside.height() - size) / 2.0).round(), size, size);
    f.fill(at, f.control_radius(size), f.theme.color.fill);
    at
}

/// A title and a line below it, beside the sign.
fn words(f: &mut Frame, inside: Rect, sign: Rect, title: &str, below: &str) {
    let (left, c) = (sign.right + f.px(12.0), f.theme.color);
    let line = |top: f32, height: f32| Rect::new(left, top, inside.right - left, height);
    f.text_in(line(f.px(11.0), f.px(19.0)), title, TextRole::Headline, c.label, Align::Start);
    f.text_in(line(f.px(30.0), f.px(18.0)), below, TextRole::Subheadline, c.secondary, Align::Start);
}

/// Its forms for the golden pictures.
#[cfg(test)]
pub(super) fn samples(text: &mut Text, look: &Look) -> Vec<(&'static str, DisplayList, (u32, u32))> {
    let playing = MediaInfo { title: "Clair de Lune".into(), artist: "Claude Debussy".into(), app: "Music".into(), playing: true };
    let english = Layout {
        id: "04090409".into(),
        language: "English (United States)".into(),
        layout: "US".into(),
        short: "ENG".into(),
        region: "US".into(),
    };
    [
        ("volume", What::Volume(Volume { level: 0.64, muted: false })),
        ("muted", What::Volume(Volume { level: 0.64, muted: true })),
        ("playing", What::Playing(playing)),
        ("layout", What::Layout(english)),
    ]
    .into_iter()
    .map(|(name, what)| {
        let (list, size) = view(text, look, 1.0, &Interaction::default(), &what);
        (name, list, size)
    })
    .collect()
}
