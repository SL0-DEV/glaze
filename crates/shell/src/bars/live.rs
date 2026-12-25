//! The live pill: one item for what matters right now. The volume while it changes, the song with
//! its cover, a running timer; with none of them it is not there.
use std::sync::Arc;
use std::time::{Duration, Instant};

use glaze_ui::icons::Icon;
use glaze_ui::{Image, Op, Point, Rect, Rgba, Text, TextStyle, kit};

use super::modules::left;
use super::services::Model;

/// How long a changed volume shows.
pub const HEARD: Duration = Duration::from_millis(1600);
/// The most a cover is decoded to, px.
pub const COVER: (u32, u32) = (96, 96);
/// The least height with room for two lines, design px.
const TALL: f32 = 36.0;
/// The volume's bar, and the widest a song's name gets, design px.
const BAR: f32 = 96.0;
const SONG: f32 = 168.0;
const GAP: f32 = 8.0;

#[derive(Clone)]
pub enum Live {
    Level { level: f32, muted: bool },
    Song { title: String, artist: String, cover: Option<Arc<Image>>, playing: bool },
    /// `passed` from 0 to 1.
    Timer { left: String, passed: f32, over: bool },
}

impl Live {
    pub fn now(model: &Model) -> Option<Self> {
        let now = Instant::now();
        let more = &model.more;
        let timer = more.timer.as_ref().map(|timer| {
            let left = if timer.over() { "Time’s up".into() } else { left(timer, now) };
            Self::Timer { left, passed: timer.passed(now) as f32 / 100.0, over: timer.over() }
        });
        if matches!(timer, Some(Self::Timer { over: true, .. })) {
            return timer;
        }
        if let Some(volume) = model.volume.as_ref().filter(|_| more.heard.is_some()) {
            return Some(Self::Level { level: volume.level, muted: volume.muted });
        }
        let song = model.media.as_ref().filter(|media| media.playing || timer.is_none());
        song.map(|media| Self::Song {
            title: media.title.clone(),
            artist: media.artist.clone(),
            cover: more.cover.clone(),
            playing: media.playing,
        })
        .or(timer)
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
            Self::Timer { left, over: true, .. } => left.clone(),
            Self::Timer { left, .. } => format!("Timer: {left} left"),
        }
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
}

impl Pill {
    /// Device px.
    pub fn width(&self, text: &mut Text, font: &TextStyle, s: f32) -> f32 {
        let m = Measures::new(font, self.height, s);
        let inner = match &self.live {
            Live::Level { .. } => (16.0 + BAR) * s + 2.0 * m.gap + text.measure("100%", &m.title).0,
            Live::Song { title, artist, .. } => {
                let title = text.measure(title, &m.title).0;
                let artist = text.measure(artist, &m.small).0;
                let words = if m.tall || artist == 0.0 { title.max(artist) } else { title + m.gap + artist };
                m.side + m.gap + words.min(SONG * s)
            }
            // The widest digits, so a second gone by doesn't move the bar.
            Live::Timer { left, .. } => m.side * 0.8 + m.gap + text.measure(&still(left), &m.title).0,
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
            x = art.right + m.gap;
            let room = right - x;
            let ink = if *playing { ink } else { c.secondary };
            if m.tall && !artist.is_empty() {
                line(f, x, middle - 7.5 * s, title, &m.title, ink, room);
                line(f, x, middle + 7.5 * s, artist, &m.small, c.secondary, room);
            } else {
                line(f, x, middle, title, &m.title, ink, room);
                let after = f.text.measure(title, &m.title).0 + m.gap;
                if room - after > 24.0 * s {
                    line(f, x + after, middle, artist, &m.small, c.secondary, room - after);
                }
            }
        }
        Live::Timer { left, passed, over } => {
            let side = m.side * 0.8;
            let slot = Rect::new(x, middle - side / 2.0, side, side);
            let tone = if *over { c.warning } else { c.accent };
            if *over {
                f.icon(slot, Icon::Bell, side / s * 0.8, tone);
            } else {
                ring(f, slot, 1.0 - passed, tone, ink.with_alpha(ink.a * 0.2));
            }
            x += side + m.gap;
            line(f, x, middle, left, &m.title, if *over { tone } else { ink }, right - x);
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
