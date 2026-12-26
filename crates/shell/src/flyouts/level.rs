//! What the keyboard's volume and media keys and Win+Space show: a small panel over the dock with
//! the volume, one program's volume, what is playing now, or the keyboard layouts. It takes no focus, goes by itself, and exists only meanwhile.
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use glaze_bars::actions::MediaAction;
use glaze_bars::audio::{Audio, Program, Volume};
use glaze_bars::flyouts::language::{self, Step};
use glaze_bars::flyouts::winkey::Sound;
use glaze_bars::media::{Media, MediaInfo};
use glaze_bars::wake::{Msg, Waker};
use glaze_ui::icons::Icon;
use glaze_ui::transition::{Easing, Timing, Transition};
use glaze_ui::{
    Align, Button, DisplayList, Event, Frame, HitId, Image, Interaction, Kind, Op, Rect, Role, Spring, Surface,
    SurfaceId, Text, TextRole, Ui,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use super::keyboards::{self, Keys};
use super::kit::volume_icon;
use super::look::Look;
use super::slider::{Drag, level};

const STAYS: Duration = Duration::from_millis(1600);
const FADES: Duration = Duration::from_millis(160);
const FRAME: Duration = Duration::from_millis(15);
/// Windows' own step.
const STEPS: f32 = 50.0;
/// One program's volume goes in larger steps.
const PROGRAM_STEPS: f32 = 20.0;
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

/// A program whose volume is asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Who {
    /// Its lowercase path.
    pub exe: Option<String>,
    pub aumid: Option<String>,
    pub name: String,
}

impl Who {
    /// The program of the window in front.
    pub fn in_front() -> Option<Self> {
        use glaze_bars::apps;
        let hwnd = glaze_bars::system::hwnd(apps::front_window(None)?);
        let (exe, aumid) = apps::identity_of(hwnd);
        // Windows' own frame around a Store app says nothing about it.
        let framed = exe.as_deref().is_none_or(|exe| exe.ends_with("\\applicationframehost.exe"));
        let name = exe.as_deref().filter(|_| !framed).map(|exe| {
            glaze_bars::icons::version_description(exe).unwrap_or_else(|| apps::file_stem(exe))
        });
        Some(Self { exe, aumid, name: name.unwrap_or_else(|| apps::window_title(hwnd)) })
    }
}

pub(super) struct Level {
    waker: Waker,
    audio: Option<Audio>,
    /// The program whose volume shows, and what it plays.
    program: Option<(Who, Option<Program>)>,
    media: Option<Media>,
    shown: Option<Shown>,
}

struct Shown {
    surface: Surface,
    what: What,
    place: Place,
    input: Interaction,
    drag: Option<Drag>,
    /// The accent on its way from one key to another.
    slide: Option<Transition>,
    /// The pointer is on it: it waits.
    over: bool,
    until: Instant,
}

#[derive(Clone, PartialEq)]
enum What {
    Volume(Volume),
    /// One program's icon, name and volume, or that it plays nothing.
    Program(Option<Arc<Image>>, String, Option<Volume>),
    Playing(MediaInfo),
    Layouts(Keys),
}

impl Level {
    pub fn new(waker: Waker) -> Self {
        Self { waker, audio: None, program: None, media: None, shown: None }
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

    /// The volume of one program, as [`sound`](Self::sound).
    pub fn program(&mut self, ui: &mut Ui, look: &Look, who: Who, key: Sound, place: Option<Place>) {
        if self.program.as_ref().is_none_or(|(old, _)| *old != who) {
            let playing = Program::of(who.exe.as_deref(), who.aumid.as_deref());
            self.program = Some((who, playing));
        }
        let Some((who, playing)) = &self.program else { return };
        let volume = playing.as_ref().and_then(|program| {
            let now = program.read()?;
            let to = |steps: f32| Some((((now.level * PROGRAM_STEPS).round() + steps) / PROGRAM_STEPS).clamp(0.0, 1.0));
            match key {
                Sound::Louder => program.change(to(1.0), None, None),
                Sound::Quieter => program.change(to(-1.0), None, None),
                Sound::Mute => program.change(None, Some(!now.muted), None),
            }
        });
        let Some(place) = place else {
            self.program = None;
            return;
        };
        let icon = match self.shown.as_ref().map(|shown| &shown.what) {
            Some(What::Program(icon, name, _)) if *name == who.name => icon.clone(),
            _ => {
                let side = (32.0 * place.scale).round() as u32;
                let app = who.aumid.as_ref().map(|id| format!("shell:AppsFolder\\{id}"));
                app.and_then(|app| super::launcher::icon(&app, side))
                    .or_else(|| super::launcher::icon(who.exe.as_deref()?, side))
            }
        };
        let what = What::Program(icon, who.name.clone(), volume);
        self.show(ui, look, what, place);
    }

    /// A media key, where no one else handles them; what it led to is shown once it is known.
    pub fn media(&mut self, action: MediaAction) {
        let media = self.media.get_or_insert_with(|| Media::new(self.waker.clone()));
        media.set_active(true);
        media.control(action);
    }

    /// The keyboard layout chosen last, while it shows.
    pub fn layout_now(&self) -> Option<String> {
        match &self.shown.as_ref()?.what {
            What::Layouts(keys) => Some(keys.chosen().to_owned()),
            _ => None,
        }
    }

    /// Another keyboard layout was chosen.
    pub fn layout(&mut self, ui: &mut Ui, look: &Look, step: &Step, place: Place) {
        let mut keys = Keys::new(&step.all, step.from, step.to);
        if let Some(What::Layouts(old)) = self.shown.as_ref().map(|shown| &shown.what)
            && old.same_row(&keys)
        {
            keys.spot = old.spot;
        }
        self.show(ui, look, What::Layouts(keys), place);
        if let Some(shown) = &mut self.shown {
            shown.slide(look);
        }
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
                self.shown.insert(Shown { surface, what, place, input, drag: None, slide: None, over: false, until })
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
        (self.shown, self.audio, self.program, self.media) = (None, None, None, None);
    }

    pub fn due(&self) -> Option<Instant> {
        let shown = self.shown.as_ref()?;
        let frame = Instant::now() + FRAME;
        if shown.slide.is_some() {
            return Some(frame);
        }
        (!shown.over).then(|| shown.until.max(frame))
    }

    pub fn tick(&mut self, ui: &mut Ui, look: &Look, now: Instant) {
        if let Some(shown) = &mut self.shown
            && let Some(slide) = shown.slide
            && let What::Layouts(keys) = &mut shown.what
        {
            keys.spot = slide.value(now);
            shown.slide = Some(slide).filter(|slide| !slide.done(now));
            let _ = shown.paint(ui, look);
        }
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
        if let What::Layouts(keys) = &mut shown.what {
            let on = |p: &glaze_ui::Pointer| shown.surface.shown().hit_at(p.at).map(|hit| hit.id);
            match event {
                Event::Press(p, Button::Left) | Event::DoubleClick(p, Button::Left) => {
                    let Some(at) = on(p).and_then(|hit| keys.of(hit)) else { return };
                    keys.at = at;
                    // SAFETY: no preconditions. The panel takes no focus: this is still the app.
                    let front = unsafe { GetForegroundWindow() }.0 as isize;
                    if let Err(error) = language::switch(front, keys.chosen()) {
                        log::info!("the keyboard did not change: {error}");
                    }
                    shown.slide(look);
                }
                Event::Move(_) | Event::Leave => {
                    let hover = if let Event::Move(p) = event { on(p) } else { None };
                    if std::mem::replace(&mut shown.input.hover, hover) == hover {
                        return;
                    }
                }
                _ => return,
            }
            let _ = shown.paint(ui, look);
            return;
        }
        // What the slider, its glyph and the wheel change.
        let playing = self.program.as_ref().and_then(|(_, program)| program.as_ref());
        type Change<'a> = &'a dyn Fn(Option<f32>, Option<bool>, Option<f32>) -> Option<Volume>;
        let (volume, change): (_, Change) =
            match (&mut shown.what, &self.audio, playing) {
                (What::Volume(volume), Some(audio), _) => (volume, &|set, mute, by| audio.change(set, mute, by)),
                (What::Program(_, _, Some(volume)), _, Some(program)) => (volume, &|set, mute, by| program.change(set, mute, by)),
                _ => return,
            };
        let hit = |p: &glaze_ui::Pointer| shown.surface.shown().hit_at(p.at).map(|h| (h.id, h.rect));
        match event {
            Event::Press(p, Button::Left) | Event::DoubleClick(p, Button::Left) => match hit(p) {
                Some((SLIDER, rect)) => shown.drag = Some(Drag::start(SLIDER, rect, 28.0, shown.place.scale, p.at.x)),
                Some((MUTE, _)) => *volume = change(None, Some(!volume.muted), None).unwrap_or(*volume),
                _ => return,
            },
            Event::Move(p) => match &mut shown.drag {
                Some(drag) => drag.update(p.at.x),
                None => return,
            },
            Event::Wheel(_, delta) => {
                let by = f32::from(*delta) / 120.0 / STEPS;
                *volume = change(None, None, Some(by)).unwrap_or(*volume);
            }
            Event::Release(..) | Event::CaptureLost => {
                shown.drag = None;
                return;
            }
            _ => return,
        }
        if let Some(drag) = &shown.drag {
            change(Some(drag.value), Some(false), None);
            *volume = Volume { level: drag.value, muted: false };
        }
        let _ = shown.paint(ui, look);
    }
}

impl Shown {
    /// Sends the accent to the chosen key.
    fn slide(&mut self, look: &Look) {
        let What::Layouts(keys) = &self.what else { return };
        let timing = Timing::new(look.opening.enabled, 1.0, Easing::Spring(Spring::apple(0.32, 0.12)));
        self.slide = Some(timing.start(keys.spot, keys.at as f32, Instant::now()));
    }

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
        What::Program(_, _, Some(_)) => (f.px(328.0), f.px(52.0)),
        What::Program(_, _, None) => (f.px(296.0), f.px(60.0)),
        What::Playing(_) => (f.px(296.0), f.px(60.0)),
        What::Layouts(keys) => keyboards::size(&mut f, keys),
    };
    let inside = Rect::new(pad, 0.0, width - pad * 2.0, height);
    match what {
        What::Volume(volume) => volume_row(&mut f, inside, "Volume", *volume),
        What::Program(icon, name, Some(volume)) => {
            let side = f.px(28.0);
            let (sign, rest) = inside.take_left(side, f.px(10.0));
            program_icon(&mut f, sign.place(side, side, Align::Center, Align::Center), icon.as_ref());
            volume_row(&mut f, rest, name, *volume);
        }
        What::Program(icon, name, None) => {
            let side = f.px(36.0);
            let at = Rect::new(inside.left, ((inside.height() - side) / 2.0).round(), side, side);
            program_icon(&mut f, at, icon.as_ref());
            words(&mut f, inside, at, name, "Plays nothing right now");
        }
        What::Playing(info) => {
            let icon = if info.playing { Icon::Play } else { Icon::Pause };
            let by = if info.artist.is_empty() { &info.app } else { &info.artist };
            let sign = sign(&mut f, inside);
            f.icon(sign, icon, 16.0, c.label);
            words(&mut f, inside, sign, &info.title, by);
        }
        What::Layouts(keys) => keyboards::view(&mut f, keys, input.hover),
    }
    (f.list, (width as u32, height as u32))
}

/// The slider with its glyph, which mutes, and the percentage.
fn volume_row(f: &mut Frame, inside: Rect, name: &str, volume: Volume) {
    let level = level(volume);
    let (value, track) = inside.take_right(f.px(34.0), f.px(8.0));
    let bar = track.place(track.width(), f.px(28.0), Align::Start, Align::Center);
    f.slider(SLIDER, bar, level, name, Some(volume_icon(level, volume.muted)));
    let glyph = Rect::new(bar.left, bar.top, bar.height(), bar.height());
    f.hit(MUTE, glyph, Role::Button, if volume.muted { "Sound on" } else { "Mute" }, true, None);
    let percent = format!("{}", (level * 100.0).round());
    f.text_in(value, &percent, TextRole::Headline, f.theme.color.label, Align::End);
}

fn program_icon(f: &mut Frame, rect: Rect, icon: Option<&Arc<Image>>) {
    match icon {
        Some(image) => f.push(Op::Image { rect, image: image.clone(), opacity: 1.0, source: None }),
        None => f.icon(rect, Icon::Window, 20.0, f.theme.color.secondary),
    }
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
    let icon = Arc::new(Image { width: 1, height: 1, pixels: vec![90, 180, 30, 255] });
    let layout = |id: &str, layout: &str| language::Layout {
        id: id.into(),
        language: String::new(),
        layout: layout.into(),
        short: String::new(),
        region: String::new(),
    };
    let two = [layout("04090409", "US"), layout("04010401", "Arabic (101)")];
    let many = [
        layout("04090409", "US"),
        layout("08090409", "United Kingdom"),
        layout("04070407", "German"),
        layout("04010401", "Arabic (101)"),
        layout("04190419", "Russian"),
        layout("e0010411", "Microsoft IME"),
    ];
    let chosen = |layouts: &[language::Layout], at| What::Layouts(Keys::new(layouts, at, at));
    [
        ("volume", What::Volume(Volume { level: 0.64, muted: false })),
        ("muted", What::Volume(Volume { level: 0.64, muted: true })),
        ("program", What::Program(Some(icon.clone()), "Spotify".into(), Some(Volume { level: 0.35, muted: false }))),
        ("program-silent", What::Program(Some(icon), "Notepad".into(), None)),
        ("playing", What::Playing(playing)),
        ("layout", chosen(&two, 0)),
        ("layout-second", chosen(&two, 1)),
        ("layout-many", chosen(&many, 2)),
    ]
    .into_iter()
    .map(|(name, what)| {
        let (list, size) = view(text, look, 1.0, &Interaction::default(), &what);
        (name, list, size)
    })
    .collect()
}
