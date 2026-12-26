//! The live pill: one item for what matters right now. A message as it comes, the volume while it
//! changes, a plan that is near, the song with its cover, a running timer; with none of them it
//! is not there.
use std::sync::Arc;
use std::time::{Duration, Instant};

use glaze_ui::icons::Icon;
use glaze_ui::{Image, Op, Point, Rect, Rgba, Text, TextStyle, kit};

use super::modules::left;
use super::services::Model;
use crate::agenda;

/// How long a changed volume shows.
pub const HEARD: Duration = Duration::from_millis(1600);
/// How long a message shows, and one with a code to copy.
pub const SAID: Duration = Duration::from_secs(6);
pub const CODED: Duration = Duration::from_secs(20);
/// After its code was copied.
pub const COPIED: Duration = Duration::from_millis(1200);
/// The most a cover is decoded to, px.
pub const COVER: (u32, u32) = (96, 96);
/// The least height with room for two lines, design px.
const TALL: f32 = 36.0;
/// The volume's bar, and the widest a song's name gets, design px.
const BAR: f32 = 96.0;
const SONG: f32 = 168.0;
/// The widest a message or a plan gets.
const SAYS: f32 = 260.0;
/// The button of a plan that takes place on a page.
pub const WAY: f32 = 46.0;
const GAP: f32 = 8.0;

#[derive(Clone)]
pub enum Live {
    Level { level: f32, muted: bool },
    Song { title: String, artist: String, cover: Option<Arc<Image>>, playing: bool },
    /// `passed` from 0 to 1. The name may be empty.
    Timer { name: String, left: String, passed: f32, over: bool },
    /// `way`: what the button to its page says, if it takes place on one.
    Event { title: String, when: String, way: Option<&'static str> },
    Message { app: String, title: String, body: String, icon: Option<Arc<Image>>, code: Option<String>, copied: bool },
}

impl Live {
    pub fn now(model: &Model) -> Option<Self> {
        let now = Instant::now();
        let more = &model.more;
        let timer = more.timer.as_ref().map(|timer| {
            let left = if timer.over() { "Time’s up".into() } else { left(timer, now) };
            Self::Timer { name: timer.name.clone(), left, passed: timer.passed(now) as f32 / 100.0, over: timer.over() }
        });
        if matches!(timer, Some(Self::Timer { over: true, .. })) {
            return timer;
        }
        if let Some(message) = &more.message {
            let note = &message.note;
            return Some(Self::Message {
                app: note.app.clone(),
                title: note.title.clone(),
                body: note.body.split_whitespace().collect::<Vec<_>>().join(" "),
                icon: message.icon.clone(),
                code: message.code.clone(),
                copied: message.copied,
            });
        }
        if let Some(volume) = model.volume.as_ref().filter(|_| more.heard.is_some()) {
            return Some(Self::Level { level: volume.level, muted: volume.muted });
        }
        let near = more.near.as_ref().map(|(event, minutes)| {
            let when = if *minutes == 0 { "Now".into() } else { format!("In {minutes} min") };
            (Self::Event { title: event.title.clone(), when, way: agenda::way(&event.link) }, *minutes)
        });
        // It comes before the song when it is first near and when it is about to start.
        if let Some((event, _)) = near.as_ref().filter(|(_, minutes)| *minutes <= 2 || *minutes == 10) {
            return Some(event.clone());
        }
        let waiting = timer.or(near.map(|(event, _)| event));
        let song = model.media.as_ref().filter(|media| media.playing || waiting.is_none());
        song.map(|media| Self::Song {
            title: media.title.clone(),
            artist: media.artist.clone(),
            cover: more.cover.clone(),
            playing: media.playing,
        })
        .or(waiting)
    }

    /// What it says, for the tooltip and screen readers.
    pub fn says(&self) -> String {
        match self {
            Self::Level { muted: true, .. } => "Muted".into(),
            Self::Level { level, .. } => format!("Volume {}", percent(*level)),
            Self::Song { title, artist, playing, .. } => {
                let state = if *playing { "Playing" } else { "Paused" };
                let by = if artist.is_empty() { String::new() } else { format!(" — {artist}") };
                format!("{state}: {title}{by}")
            }
            Self::Timer { name, left, over: true, .. } if name.is_empty() => left.clone(),
            Self::Timer { name, over: true, .. } => format!("{name} is done"),
            Self::Timer { name, left, .. } => format!("{}: {left} left", if name.is_empty() { "Timer" } else { name }),
            Self::Event { title, when, .. } => format!("{title}: {}", when.to_lowercase()),
            Self::Message { app, code: Some(code), .. } => format!("{app}: code {code}"),
            Self::Message { app, title, body, .. } => [app.as_str(), title, body].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(": "),
        }
    }
}

impl Live {
    /// A message's two lines.
    fn said(&self) -> Option<(&str, &str)> {
        let Self::Message { app, title, body, code, copied, .. } = self else { return None };
        Some(match code {
            Some(_) if *copied => ("Copied", app),
            Some(code) => (code, if app.is_empty() { "Copy the code" } else { app }),
            // One that is only a picture says at least whose it is.
            None if title.is_empty() => (app, body),
            None => (title, if body.is_empty() { app } else { body }),
        })
    }
}

fn percent(level: f32) -> String {
    format!("{:.0}%", level * 100.0)
}

/// [`Live`] in a bar `height` device px thick.
#[derive(Clone)]
pub struct Pill {
    pub live: Live,
    pub height: f32,
}

/// Its type and measures.
struct Measures {
    title: TextStyle,
    small: TextStyle,
    /// The cover's and the timer ring's side.
    side: f32,
    gap: f32,
    pad: f32,
    tall: bool,
}

impl Measures {
    fn new(font: &TextStyle, height: f32, s: f32) -> Self {
        let tall = height >= TALL * s;
        let sized = |size: f32, weight: u16| TextStyle { size, weight, optical: size * 0.75, ..font.clone() };
        Self {
            title: sized(font.size * if tall { 0.96 } else { 1.0 }, 600),
            small: sized(font.size * 0.84, 400),
            side: if tall { height - 12.0 * s } else { height - 10.0 * s }.round(),
            gap: (GAP * s).round(),
            pad: (6.0 * s).round(),
            tall,
        }
    }

    /// How wide two texts are: one over the other, or side by side in a low bar.
    fn words(&self, text: &mut Text, first: &str, second: &str) -> f32 {
        let (a, b) = (text.measure(first, &self.title).0, text.measure(second, &self.small).0);
        if self.tall || b == 0.0 { a.max(b) } else { a + self.gap + b }
    }
}

impl Pill {
    /// Device px.
    pub fn width(&self, text: &mut Text, font: &TextStyle, s: f32) -> f32 {
        let m = Measures::new(font, self.height, s);
        let inner = match &self.live {
            Live::Level { .. } => (16.0 + BAR) * s + 2.0 * m.gap + text.measure("100%", &m.title).0,
            Live::Song { title, artist, .. } => {
                m.side + m.gap + m.words(text, title, artist).min(SONG * s)
            }
            // The widest digits, so a second gone by doesn't move the bar.
            Live::Timer { name, left, .. } => m.side * 0.8 + m.gap + m.words(text, &still(left), name).min(SONG * s),
            Live::Event { title, when, way } => {
                m.side * 0.8 + m.gap + m.words(text, title, &still(when)).min(SAYS * s) + way.map_or(0.0, |_| m.gap + WAY * s)
            }
            Live::Message { title, body, .. } => {
                let (first, second) = self.live.said().unwrap_or((title, body));
                m.side + m.gap + m.words(text, first, second).min(SAYS * s)
            }
        };
        (inner + 2.0 * m.pad).ceil()
    }

    /// Draws it in `rect`, its item's place in the bar.
    pub fn draw(&self, f: &mut kit::Frame, rect: Rect, font: &TextStyle, ink: Rgba) {
        draw(f, &self.live, rect, &Measures::new(font, self.height, f.s), ink);
    }
}

/// `text` with every digit the same, for a width that stays while the numbers run.
pub fn still(text: &str) -> String {
    text.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect()
}

fn draw(f: &mut kit::Frame, live: &Live, rect: Rect, m: &Measures, ink: Rgba) {
    let c = f.theme.color;
    let s = f.s;
    let middle = rect.top + rect.height() / 2.0;
    let mut x = rect.left + m.pad;
    let right = rect.right - m.pad;
    let line = |f: &mut kit::Frame, x: f32, middle: f32, text: &str, style: &TextStyle, ink: Rgba, room: f32| {
        let fitted = super::view::bar_label(f.text, text, style, room);
        let height = f.text.measure(&fitted, style).1;
        f.label_styled(x, (middle - height / 2.0).round(), &fitted, style, ink, room);
    };
    // Two texts: one over the other, or side by side in a low bar.
    let words = |f: &mut kit::Frame, x: f32, end: f32, first: &str, second: &str, ink: Rgba| {
        let room = end - x;
        if m.tall && !second.is_empty() {
            line(f, x, middle - 7.5 * s, first, &m.title, ink, room);
            line(f, x, middle + 7.5 * s, second, &m.small, c.secondary, room);
        } else {
            line(f, x, middle, first, &m.title, ink, room);
            let after = f.text.measure(first, &m.title).0 + m.gap;
            if !second.is_empty() && room - after > 24.0 * s {
                line(f, x + after, middle, second, &m.small, c.secondary, room - after);
            }
        }
    };
    match live {
        Live::Level { level, muted } => {
            let icon = if *muted { Icon::Mute } else { Icon::Volume((level * 3.0).ceil().clamp(0.0, 3.0) as u8) };
            let side = 16.0 * s;
            f.icon(Rect::new(x, middle - side / 2.0, side, side), icon, 16.0, ink);
            x += side + m.gap;
            let track = Rect::new(x.round(), (middle - 2.5 * s).round(), (BAR * s).round(), (5.0 * s).round());
            let radius = track.height() / 2.0;
            f.fill(track, radius, ink.with_alpha(ink.a * 0.2));
            let filled = (track.width() * level.clamp(0.0, 1.0)).round();
            if filled > 0.0 && !muted {
                f.fill(Rect::new(track.left, track.top, filled.max(track.height()), track.height()), radius, c.accent);
            }
            x = track.right + m.gap;
            let says = if *muted { "0%".into() } else { percent(*level) };
            let room = right - x;
            let width = f.text.measure(&says, &m.title).0;
            line(f, x + (room - width).max(0.0), middle, &says, &m.title, ink, room);
        }
        Live::Song { title, artist, cover, playing } => {
            let side = m.side;
            let art = Rect::new(x.round(), (middle - side / 2.0).round(), side, side);
            let radius = (side * 0.26).round();
            match cover {
                Some(cover) => f.push(Op::RoundedImage {
                    rect: art,
                    image: cover.clone(),
                    opacity: if *playing { 1.0 } else { 0.55 },
                    source: None,
                    radius,
                }),
                None => {
                    f.fill(art, radius, c.accent.with_alpha(c.accent.a * if *playing { 1.0 } else { 0.55 }));
                    f.icon(art, Icon::Music, side / s * 0.56, c.on_accent);
                }
            }
            words(f, art.right + m.gap, right, title, artist, if *playing { ink } else { c.secondary });
        }
        Live::Message { icon, code, .. } => {
            let side = m.side;
            let slot = Rect::new(x.round(), (middle - side / 2.0).round(), side, side);
            match (icon, code) {
                // Small in its place: an app's icon has no room around it.
                (Some(icon), _) => {
                    let inset = (side * 0.1).round();
                    let rect = Rect::new(slot.left + inset, slot.top + inset, side - 2.0 * inset, side - 2.0 * inset);
                    f.push(Op::Image { rect, image: icon.clone(), opacity: 1.0, source: None });
                }
                (None, Some(_)) => f.icon(slot, Icon::Lock, side / s * 0.56, c.accent),
                (None, None) => f.icon(slot, Icon::Message, side / s * 0.56, c.accent),
            }
            if let Some((first, second)) = live.said() {
                words(f, slot.right + m.gap, right, first, second, ink);
            }
        }
        Live::Event { title, when, way } => {
            let side = m.side * 0.8;
            f.icon(Rect::new(x, middle - side / 2.0, side, side), Icon::Calendar, side / s * 0.8, c.accent);
            let mut end = right;
            if let Some(way) = way {
                let tall = (rect.height() - 8.0 * s).min(24.0 * s).round();
                let button = Rect::new((right - WAY * s).round(), (middle - tall / 2.0).round(), (WAY * s).round(), tall);
                f.fill(button, f.control_radius(tall), c.accent);
                let width = f.text.measure(way, &m.title).0;
                line(f, (button.left + (button.width() - width) / 2.0).round(), middle, way, &m.title, c.on_accent, button.width());
                end = button.left - m.gap;
            }
            words(f, x + side + m.gap, end, title, when, ink);
        }
        Live::Timer { name, left, passed, over } => {
            let side = m.side * 0.8;
            let slot = Rect::new(x, middle - side / 2.0, side, side);
            let tone = if *over { c.warning } else { c.accent };
            if *over {
                f.icon(slot, Icon::Bell, side / s * 0.8, tone);
            } else {
                ring(f, slot, 1.0 - passed, tone, ink.with_alpha(ink.a * 0.2));
            }
            x += side + m.gap;
            words(f, x, right, left, name, if *over { tone } else { ink });
        }
    }
}

/// A ring filled to `level` (0 to 1) in `tone`, over a `faint` one.
pub fn ring(f: &mut kit::Frame, slot: Rect, level: f32, tone: Rgba, faint: Rgba) {
    let side = slot.width().min(slot.height());
    let width = (side * 0.12).max(1.5);
    let center = Point::new(slot.left + slot.width() / 2.0, slot.top + slot.height() / 2.0);
    let radius = (side - width) / 2.0;
    let mut arc = |sweep: f32, color| f.push(Op::Arc { center, radius, start: 0.0, sweep, width, color });
    arc(std::f32::consts::TAU, faint);
    if level > 0.005 {
        arc(std::f32::consts::TAU * level.min(0.999), tone);
    }
}
