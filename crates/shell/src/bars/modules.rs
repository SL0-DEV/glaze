//! What the bar's modules say and measure: the values their text can use, their icon, the
//! tooltip and the small graphs beside the icon. `view.rs` lays them out.

use std::time::Instant;

use glaze_bars::config::{Graph, Module, ModuleOptions};
use glaze_bars::modules::{Level, about, fill};
use glaze_bars::network;
use glaze_config::limits::Account;
use glaze_ui::icons::{Icon, IconPath};
use glaze_ui::{Op, Point, Rect, Rgba, Theme, kit};

use super::live::{self, Live};
use super::readings::{self, PAST, Timer};
use super::services::{Model, percent};

/// From Lucide (ISC), drawn like the kit's own.
macro_rules! outlines {
    ($($name:ident $d:literal)*) => {
        $(pub const $name: Icon = Icon::Path(&IconPath { name: stringify!($name), d: $d });)*
    };
}

outlines! {
    MEMORY "M6 19v-3M10 19v-3M14 19v-3M18 19v-3M8 11V9M16 11V9M12 11V9M2 15h20M2 7a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v1.1a2 2 0 0 0 0 3.837V17a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2v-5.1a2 2 0 0 0 0-3.837Z"
    GRAPHICS "M2 21V3M2 5h18a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H2.26M7 17v3a1 1 0 0 0 1 1h5a1 1 0 0 0 1-1v-3M14 11a2 2 0 1 0 4 0a2 2 0 1 0 -4 0ZM6 11a2 2 0 1 0 4 0a2 2 0 1 0 -4 0Z"
    DRIVE "M22 12H2M5.45 5.11L2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11zM6 16h.01M10 16h.01"
    MIC_OFF "M2 2l20 20M18.89 13.23A7.12 7.12 0 0 0 19 12v-2M5 10v2a7 7 0 0 0 12 5M15 9.34V5a3 3 0 0 0-5.68-1.33M9 9v3a3 3 0 0 0 5.12 2.12M12 19v3"
    BLUETOOTH_OFF "M17 17l-5 5V12l-5 5M2 2l20 20M14.5 9.5L17 7l-5-5v4.5"
    COFFEE "M10 2v2M14 2v2M16 8a1 1 0 0 1 1 1v8a4 4 0 0 1-4 4H7a4 4 0 0 1-4-4V9a1 1 0 0 1 1-1h14a4 4 0 1 1 0 8h-1M6 2v2"
    SPEED "M21 16l-4 4-4-4M17 20V4M3 8l4-4 4 4M7 4v16"
    SHELF "M22 12h-6l-2 3h-4l-2-3H2M5.45 5.11L2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"
    ROWS "M3 5h.01M3 12h.01M3 19h.01M8 5h13M8 12h13M8 19h13"
    CAPS "M9 13a1 1 0 0 0-1-1H5.061a1 1 0 0 1-.75-1.811l6.836-6.835a1.207 1.207 0 0 1 1.707 0l6.835 6.835a1 1 0 0 1-.75 1.811H16a1 1 0 0 0-1 1v2a1 1 0 0 1-1 1h-4a1 1 0 0 1-1-1zM9 20h6"
}

const GB: f64 = 1024.0 * 1024.0 * 1024.0;

/// What a module knows right now.
#[derive(Default)]
pub struct Facts {
    /// For the `{…}` of its text and tooltip.
    pub values: Vec<(&'static str, String)>,
    /// From 0 to 100.
    pub level: Option<f64>,
    /// Nothing worth showing, for `quiet`.
    pub quiet: bool,
    /// Off, muted or paused: drawn fainter.
    pub faint: bool,
}

impl Facts {
    /// `template` filled in; nothing where it wants a value and there is none yet.
    pub fn say(&self, template: &str) -> String {
        if self.values.is_empty() && template.contains('{') {
            return String::new();
        }
        fill(template, &self.values)
    }
}

/// `None`: there is nothing to show on this PC, or not yet.
pub fn facts(module: Module, model: &Model, options: Option<&ModuleOptions>) -> Option<Facts> {
    let more = &model.more;
    let share = |v: f64| format!("{v:.0}%");
    let state = |on: bool| ("state", if on { "On" } else { "Off" }.to_owned());
    let limit = |level: Option<f64>| {
        about(module).level.zip(level).is_none_or(|(at, level)| tone(&at, level, options) == Tone::Calm)
    };
    let mut facts = match module {
        Module::Cpu => {
            let cpu = model.stats.as_ref()?.cpu;
            Facts { values: vec![("percent", share(cpu))], level: Some(cpu), ..Facts::default() }
        }
        Module::Memory => {
            let memory = model.stats.as_ref()?.memory;
            let gb = |bytes: u64| format!("{:.1} GB", bytes as f64 / GB);
            Facts {
                values: vec![
                    ("percent", share(percent(memory))),
                    ("used", gb(memory.used)),
                    ("free", gb(memory.total.saturating_sub(memory.used))),
                    ("total", format!("{:.0} GB", memory.total as f64 / GB)),
                ],
                level: Some(percent(memory)),
                ..Facts::default()
            }
        }
        Module::Gpu => Facts { values: vec![("percent", share(more.gpu?))], level: more.gpu, ..Facts::default() },
        Module::Stats => {
            let stats = model.stats.as_ref()?;
            Facts {
                values: vec![("cpu", share(stats.cpu)), ("memory", share(percent(stats.memory)))],
                level: Some(stats.cpu.max(percent(stats.memory))),
                ..Facts::default()
            }
        }
        Module::Disk => {
            let letter = options.and_then(|o| o.drive).map_or_else(readings::system_drive, |d| d.to_ascii_uppercase());
            let drive = more.drives.iter().find(|d| d.letter == letter)?;
            let used = drive.total.saturating_sub(drive.free);
            let level = 100.0 * used as f64 / drive.total.max(1) as f64;
            Facts {
                values: vec![
                    ("free", bytes(drive.free)),
                    ("used", bytes(used)),
                    ("total", bytes(drive.total)),
                    ("percent", share(level)),
                    ("drive", format!("{letter}:")),
                ],
                level: Some(level),
                ..Facts::default()
            }
        }
        Module::Uptime => Facts { values: vec![("uptime", readings::uptime())], ..Facts::default() },
        Module::NetworkSpeed => {
            let speed = model.network_speed.as_ref()?;
            Facts {
                values: vec![("down", network::format_rate(speed.down_bps)), ("up", network::format_rate(speed.up_bps))],
                // A few packets always move.
                quiet: speed.down_bps + speed.up_bps < 10_000,
                ..Facts::default()
            }
        }
        Module::Weather => {
            let w = more.weather.as_ref()?;
            let degrees = |v: f64| format!("{v:.0}°").replace("-0°", "0°");
            let maybe = |v: Option<f64>| v.map(degrees).unwrap_or_default();
            Facts {
                values: vec![
                    ("temp", degrees(w.temperature)),
                    ("sky", w.sky.clone()),
                    ("feels", degrees(w.feels)),
                    ("high", maybe(w.high)),
                    ("low", maybe(w.low)),
                    ("rain", w.rain.map(share).unwrap_or_default()),
                    ("humidity", share(w.humidity)),
                    ("wind", w.wind.clone()),
                    ("place", w.place.clone()),
                ],
                ..Facts::default()
            }
        }
        Module::Timer => match &more.timer {
            Some(timer) => {
                let now = Instant::now();
                Facts {
                    values: vec![("left", if timer.over() { "Time's up".into() } else { left(timer, now) })],
                    level: Some(timer.passed(now)),
                    faint: timer.paused(),
                    ..Facts::default()
                }
            }
            None => Facts { quiet: true, ..Facts::default() },
        },
        Module::Volume | Module::Microphone => {
            let volume = if module == Module::Volume { model.volume } else { more.microphone }?;
            let level = f64::from(volume.level) * 100.0;
            Facts {
                values: vec![("percent", share(level)), ("state", if volume.muted { "Muted" } else { "On" }.into())],
                level: Some(if volume.muted { 0.0 } else { level }),
                faint: volume.muted,
                quiet: !volume.muted,
            }
        }
        Module::Brightness => {
            let level = f64::from(more.brightness?);
            Facts { values: vec![("percent", share(level))], level: Some(level), ..Facts::default() }
        }
        Module::Media => {
            let media = model.media.as_ref()?;
            Facts {
                values: vec![
                    ("title", media.title.clone()),
                    ("artist", media.artist.clone()),
                    ("state", if media.playing { "Playing" } else { "Paused" }.into()),
                ],
                quiet: !media.playing,
                ..Facts::default()
            }
        }
        Module::Network => {
            let connected = model.network.as_ref().filter(|n| n.kind != network::Kind::None);
            Facts {
                values: vec![
                    (
                        "name",
                        connected.map_or("Offline".into(), |n| match n.kind {
                            network::Kind::Wifi => n.name.clone().unwrap_or_else(|| "Wi-Fi".into()),
                            _ => "Ethernet".into(),
                        }),
                    ),
                    ("signal", connected.and_then(|n| n.signal).map(|s| format!("{s}%")).unwrap_or_default()),
                ],
                quiet: connected.is_some(),
                ..Facts::default()
            }
        }
        Module::Battery => {
            let battery = model.battery?;
            let level = f64::from(battery.percent);
            Facts {
                values: vec![
                    ("percent", share(level)),
                    ("state", if battery.charging { "Charging" } else { "On battery" }.into()),
                ],
                level: Some(level),
                quiet: battery.charging || limit(Some(level)),
                ..Facts::default()
            }
        }
        Module::Bluetooth => switch(more.bluetooth?, state),
        Module::Dnd => switch(more.dnd?, state),
        Module::Awake => switch(more.awake, state),
        Module::Privacy => {
            let apps: Vec<&str> = more.in_use.iter().map(|u| u.app.as_str()).collect();
            if apps.is_empty() {
                return None;
            }
            Facts { values: vec![("app", apps.join(", "))], ..Facts::default() }
        }
        Module::Keys => {
            if !more.keys.caps {
                return None;
            }
            Facts::default()
        }
        Module::Notifications => {
            let count = crate::integrations::notification_count().or(model.notifications).unwrap_or(0);
            Facts { values: vec![("count", count.to_string())], quiet: count == 0, ..Facts::default() }
        }
        Module::App | Module::Window => Facts {
            values: vec![
                ("name", crate::integrations::app_title(&model.app_name)),
                ("title", if model.window_title.is_empty() { model.app_name.clone() } else { model.window_title.clone() }),
            ],
            ..Facts::default()
        },
        Module::Language => {
            let mut lines = model.language.lines().map(|l| l.trim().to_owned());
            Facts {
                values: vec![("short", lines.next().unwrap_or_default()), ("region", lines.next().unwrap_or_default())],
                ..Facts::default()
            }
        }
        Module::Trash => Facts { quiet: !model.trash_full, ..Facts::default() },
        Module::Shelf => Facts { values: vec![("count", more.shelf.to_string())], quiet: more.shelf == 0, ..Facts::default() },
        Module::Live => Facts { quiet: Live::now(model).is_none(), ..Facts::default() },
        Module::Limits => {
            let used = more.limits.iter().filter_map(Account::tightest).map(|l| l.used);
            Facts { level: Some(used.reduce(f64::max)?), ..Facts::default() }
        }
        Module::Visualizer => Facts { quiet: more.spectrum.iter().all(|v| *v == 0.0), ..Facts::default() },
        _ => Facts::default(),
    };
    if matches!(module, Module::Cpu | Module::Memory | Module::Gpu | Module::Stats | Module::Disk | Module::Limits) {
        facts.quiet = limit(facts.level);
    }
    Some(facts)
}

/// The subscriptions someone works with, as a bar shows them: those with something used, and
/// never more than a few.
pub fn used_accounts(all: &[Account]) -> Vec<&Account> {
    let used: Vec<_> = all.iter().filter(|a| a.tightest().is_some_and(|l| l.used >= 1.0)).take(4).collect();
    if used.is_empty() { all.iter().take(1).collect() } else { used }
}

fn switch(on: bool, state: impl Fn(bool) -> (&'static str, String)) -> Facts {
    Facts { values: vec![state(on)], level: None, quiet: !on, faint: !on }
}

/// `1.2 TB`, `84 GB`.
fn bytes(bytes: u64) -> String {
    let gb = bytes as f64 / GB;
    match gb {
        1024.0.. => format!("{:.1} TB", gb / 1024.0),
        10.0.. => format!("{gb:.0} GB"),
        _ => format!("{gb:.1} GB"),
    }
}

/// `4:05`, or `1:20:00` for the long ones. A started second counts as whole.
pub fn left(timer: &Timer, now: Instant) -> String {
    let seconds = timer.left(now).as_secs_f64().ceil() as u64;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Calm,
    Warn,
    Alert,
}

impl Tone {
    pub fn color(self, theme: &Theme) -> Option<Rgba> {
        match self {
            Self::Calm => None,
            Self::Warn => Some(theme.color.warning),
            Self::Alert => Some(theme.color.destructive),
        }
    }
}

/// Where `level` stands against the user's limits, or the module's own.
pub fn tone(at: &Level, level: f64, options: Option<&ModuleOptions>) -> Tone {
    let (warn, alert) = (options.and_then(|o| o.warn), options.and_then(|o| o.alert));
    if at.calm && warn.is_none() && alert.is_none() {
        return Tone::Calm;
    }
    // With one limit of the user's own, the other only counts beyond it.
    let (warn, alert) = match (warn, alert, at.calm) {
        (warn, alert, true) => (warn, alert),
        (Some(warn), None, _) if at.falling => (Some(warn), Some(at.alert.min(warn))),
        (Some(warn), None, _) => (Some(warn), Some(at.alert.max(warn))),
        (None, alert, _) => (Some(at.warn), alert.or(Some(at.alert))),
        both => (both.0, both.1),
    };
    let past = |limit: Option<f64>| limit.is_some_and(|l| if at.falling { level <= l } else { level >= l });
    if past(alert) {
        Tone::Alert
    } else if past(warn) {
        Tone::Warn
    } else {
        Tone::Calm
    }
}

/// The icon of the modules `view::module_icon` doesn't know.
pub fn icon(module: Module, model: &Model) -> Option<Icon> {
    let more = &model.more;
    Some(match module {
        Module::Cpu => Icon::Cpu,
        Module::Memory => MEMORY,
        Module::Gpu => GRAPHICS,
        Module::Disk => DRIVE,
        Module::Uptime => Icon::Rocket,
        Module::Weather => sky(more.weather.as_ref()?.symbol.as_str()),
        Module::Timer => Icon::Timer,
        Module::Microphone if more.microphone.is_some_and(|m| m.muted) => MIC_OFF,
        Module::Microphone => Icon::Mic,
        Module::Brightness => Icon::Brightness,
        Module::Bluetooth if more.bluetooth == Some(false) => BLUETOOTH_OFF,
        Module::Bluetooth => Icon::Bluetooth,
        Module::Dnd => Icon::BellOff,
        Module::Awake => COFFEE,
        Module::Theme if more.dark => Icon::Moon,
        Module::Theme => Icon::Sun,
        Module::Keys => CAPS,
        Module::Trash => Icon::Delete,
        Module::Shelf => SHELF,
        Module::Desktop => Icon::Desktop,
        Module::Visualizer | Module::Live => Icon::Music,
        _ => return None,
    })
}

/// For a module drawn as text, when the user asks for an icon too.
pub fn own_icon(module: Module) -> Option<Icon> {
    Some(match module {
        Module::Clock => Icon::Clock,
        Module::Window | Module::App => Icon::Window,
        Module::NetworkSpeed => SPEED,
        Module::Language => Icon::Keyboard,
        _ => return None,
    })
}

/// The icons a button of the user's own can have, by the name bars.json gives them.
pub const NAMED: &[(&str, Icon)] = &[
    ("star", Icon::Star),
    ("heart", Icon::Heart),
    ("home", Icon::Home),
    ("folder", Icon::Folder),
    ("file", Icon::File),
    ("notes", Icon::Notes),
    ("tasks", Icon::Tasks),
    ("calendar", Icon::Calendar),
    ("clock", Icon::Clock),
    ("globe", Icon::Globe),
    ("message", Icon::Message),
    ("user", Icon::User),
    ("terminal", Icon::Terminal),
    ("package", Icon::Package),
    ("layers", Icon::Layers),
    ("rocket", Icon::Rocket),
    ("sparkles", Icon::Sparkles),
    ("music", Icon::Music),
    ("play", Icon::Play),
    ("headphones", Icon::Headphones),
    ("microphone", Icon::Mic),
    ("camera", Icon::Camera),
    ("photo", Icon::Photo),
    ("video", Icon::Video),
    ("search", Icon::Search),
    ("settings", Icon::Settings),
    ("controls", Icon::Controls),
    ("keyboard", Icon::Keyboard),
    ("clipboard", Icon::Clipboard),
    ("desktop", Icon::Desktop),
    ("window", Icon::Window),
    ("apps", Icon::Apps),
    ("lock", Icon::Lock),
    ("power", Icon::Power),
    ("refresh", Icon::Refresh),
    ("download", Icon::Download),
    ("eye", Icon::Eye),
    ("sun", Icon::Sun),
    ("moon", Icon::Moon),
    ("coffee", COFFEE),
];

pub fn named(name: &str) -> Option<Icon> {
    NAMED.iter().find(|(id, _)| *id == name).map(|(_, icon)| *icon)
}

fn sky(symbol: &str) -> Icon {
    match symbol {
        "clear-day" => Icon::Sun,
        "clear-night" => Icon::Moon,
        "partly-cloudy-day" => Icon::CloudSun,
        "partly-cloudy-night" => Icon::CloudMoon,
        "fog" => Icon::Fog,
        "drizzle" => Icon::Drizzle,
        "rain" => Icon::Rain,
        "snow" => Icon::Snow,
        "thunderstorm" => Icon::Thunder,
        _ => Icon::Cloud,
    }
}

/// What pointing at one of the modules here says.
pub fn tooltip(module: Module, model: &Model, facts: &Facts) -> Option<String> {
    let more = &model.more;
    let value = |name: &str| facts.values.iter().find(|(n, _)| *n == name).map_or("", |(_, v)| v.as_str());
    Some(match module {
        Module::Cpu => format!("Processor {}", value("percent")),
        Module::Memory => format!("Memory {} of {} ({})", value("used"), value("total"), value("percent")),
        Module::Gpu => format!("Graphics {}", value("percent")),
        Module::Disk => format!("{} free of {} on {}", value("free"), value("total"), value("drive")),
        Module::Uptime => format!("On for {}", value("uptime")),
        Module::Weather => {
            let mut parts = vec![format!("{}: {}, feels like {}", value("place"), value("sky"), value("feels"))];
            if !value("high").is_empty() {
                parts.push(format!("{} to {}", value("low"), value("high")));
            }
            if !value("rain").is_empty() {
                parts.push(format!("{} chance of rain", value("rain")));
            }
            parts.join(" · ")
        }
        Module::Timer => match &more.timer {
            None => "Start a timer".into(),
            Some(timer) if timer.over() && !timer.name.is_empty() => format!("{} is done · click to clear it", timer.name),
            Some(timer) if timer.over() => "Time's up · click to clear it".into(),
            Some(timer) if timer.paused() => "Paused · click to go on, right click for more".into(),
            Some(_) => "Click to pause, right click for more".into(),
        },
        Module::Microphone => format!("Microphone {} · click to {}", value("percent"), if facts.faint { "unmute" } else { "mute" }),
        Module::Brightness => format!("Brightness {} · scroll to adjust", value("percent")),
        Module::Bluetooth => format!("Bluetooth is {}", value("state").to_lowercase()),
        Module::Dnd => format!("Do not disturb is {}", value("state").to_lowercase()),
        Module::Awake if more.awake => "The PC stays awake · click to let it sleep".into(),
        Module::Awake => "Keep the PC awake".into(),
        Module::Theme => if more.dark { "Switch to light" } else { "Switch to dark" }.into(),
        Module::Privacy => more
            .in_use
            .iter()
            .map(|u| {
                let what = match (u.camera, u.microphone) {
                    (true, true) => "the camera and microphone",
                    (true, false) => "the camera",
                    _ => "the microphone",
                };
                format!("{} is using {what}", u.app)
            })
            .collect::<Vec<_>>()
            .join(" · "),
        Module::Keys => "Caps Lock is on".into(),
        Module::Trash => if model.trash_full { "Recycle Bin (full)" } else { "Recycle Bin (empty)" }.into(),
        Module::Desktop => "Show desktop".into(),
        Module::Shelf => match more.shelf {
            0 => "The shelf: drop files here to keep them at hand".into(),
            1 => "One thing is on the shelf".into(),
            n => format!("{n} things are on the shelf"),
        },
        Module::Live => {
            let live = Live::now(model)?;
            let click = match live {
                Live::Level { .. } => "click for each app",
                Live::Song { playing: true, .. } => "click for your day, its picture to pause",
                Live::Song { .. } => "click for your day, its picture to play",
                Live::Timer { over: true, .. } => "click to stop",
                Live::Timer { .. } => "click for your day, its ring to pause",
                Live::Event { .. } => "click for your day",
                Live::Message { code: Some(_), .. } => "click to copy the code",
                Live::Message { .. } => "click to open, right click to dismiss",
            };
            format!("{} · {click}", live.says())
        }
        Module::Visualizer => match &model.media {
            Some(media) if media.playing => media.title.clone(),
            _ => "Whatever is playing".into(),
        },
        _ => return None,
    })
}

// --- Graphs --------------------------------------------------------------------------------------

/// A graph beside a module's icon.
#[derive(Clone)]
pub struct Drawing {
    pub kind: Graph,
    /// From 0 to 1, oldest first.
    pub points: Vec<f32>,
    pub level: f32,
    /// Columns grow from the middle, as sound does.
    pub centered: bool,
    /// Device px.
    pub width: f32,
    /// Its own color; else the item's.
    pub ink: Option<Rgba>,
}

impl Drawing {
    /// `module`'s, with the past where it keeps one. A ring is `ring` px across.
    pub fn new(module: Module, graph: Graph, model: &Model, level: f64, ring: f32, scale: f32) -> Self {
        let past = &model.more.past;
        let line = match module {
            Module::Cpu | Module::Stats => Some(&past.cpu),
            Module::Memory => Some(&past.memory),
            Module::Gpu => Some(&past.gpu),
            _ => None,
        };
        let kind = match (graph, line) {
            (Graph::Line | Graph::Bars, None) => Graph::Level,
            (graph, _) => graph,
        };
        let width = match kind {
            Graph::Line => 34.0 * scale,
            Graph::Bars => 12.0 * 3.0 * scale - scale,
            Graph::Ring => ring,
            Graph::Level => 5.0 * scale,
        };
        Self {
            kind,
            points: line.into_iter().flatten().map(|v| (v / 100.0).clamp(0.0, 1.0)).collect(),
            level: (level as f32 / 100.0).clamp(0.0, 1.0),
            centered: false,
            width: width.round(),
            ink: None,
        }
    }

    pub fn spectrum(bands: &[f32], scale: f32) -> Self {
        let points = if bands.is_empty() { vec![0.0; readings::BANDS] } else { bands.to_vec() };
        Self {
            kind: Graph::Bars,
            width: (points.len() as f32 * 4.0 * scale - 2.0 * scale).round(),
            points,
            level: 0.0,
            centered: true,
            ink: None,
        }
    }

    /// The past belongs after the value it led to; what shows only the value stands before it.
    pub fn trails(&self) -> bool {
        matches!(self.kind, Graph::Line | Graph::Bars) && !self.centered
    }

    /// Draws it in the middle of `slot`, as tall as `height`, over what is empty in `ink`.
    pub fn draw(&self, f: &mut kit::Frame, slot: Rect, height: f32, ink: Rgba) {
        let top = (slot.top + (slot.height() - height) / 2.0).round();
        let r = Rect::new(slot.left.round(), top, self.width, height.round());
        let faint = ink.with_alpha(ink.a * 0.2);
        let ink = self.ink.unwrap_or(ink);
        match self.kind {
            Graph::Ring => live::ring(f, Rect::new(r.left, slot.top, r.width(), slot.height()), self.level, ink, faint),
            Graph::Level => {
                let radius = r.width() / 2.0;
                f.fill(r, radius, faint);
                let filled = (r.height() * self.level).round();
                if filled > 0.0 {
                    // Never less than a dot, so a low level doesn't look like none.
                    let filled = filled.max(r.width()).min(r.height());
                    f.fill(Rect::new(r.left, r.bottom - filled, r.width(), filled), radius, ink);
                }
            }
            Graph::Bars => {
                let count = if self.centered { self.points.len() } else { 12 };
                let step = (r.width() + if self.centered { f.px(2.0) } else { f.px(1.0) }) / count as f32;
                let width = (step - if self.centered { f.px(2.0) } else { f.px(1.0) }).max(1.0);
                let shown = columns(&self.points, count);
                for (i, value) in shown.into_iter().enumerate() {
                    let tall = (r.height() * value).max(width.min(r.height()));
                    let x = r.left + i as f32 * step;
                    let y = if self.centered { r.top + (r.height() - tall) / 2.0 } else { r.bottom - tall };
                    let quiet = value * r.height() < width;
                    f.fill(
                        Rect::new(x, y, width, tall),
                        if self.centered { width / 2.0 } else { (width / 3.0).min(f.px(1.0)) },
                        if quiet { faint } else { ink },
                    );
                }
            }
            Graph::Line => {
                let step = r.width() / (PAST - 1) as f32;
                let from = PAST - self.points.len().min(PAST);
                let at = |i: usize, v: f32| Point::new(r.left + (from + i) as f32 * step, r.bottom - v * r.height());
                // The floor, so an idle line still reads as a graph.
                f.fill(Rect::new(r.left, r.bottom, r.width(), f.px(1.0).max(1.0)), 0.0, faint);
                let width = f.px(1.4).max(1.0);
                for (i, pair) in self.points.windows(2).enumerate() {
                    f.push(Op::Line { from: at(i, pair[0]), to: at(i + 1, pair[1]), width, color: ink });
                }
            }
        }
    }
}

/// The last `count * 2` readings two by two, or the bands as they are.
fn columns(points: &[f32], count: usize) -> Vec<f32> {
    if points.len() == count {
        return points.to_vec();
    }
    let mut shown: Vec<f32> = points.rchunks(2).take(count).map(|two| two.iter().copied().fold(0.0, f32::max)).collect();
    shown.resize(count, 0.0);
    shown.reverse();
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(json: &str) -> ModuleOptions {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn limits_turn_the_color_and_the_users_own_win() {
        let cpu = about(Module::Cpu).level.unwrap();
        assert_eq!([50.0, 85.0, 95.0].map(|v| tone(&cpu, v, None)), [Tone::Calm, Tone::Warn, Tone::Alert]);
        let own = options(r#"{ "warn": 40 }"#);
        assert_eq!([39.0, 40.0, 95.0].map(|v| tone(&cpu, v, Some(&own))), [Tone::Calm, Tone::Warn, Tone::Alert]);
        let battery = about(Module::Battery).level.unwrap();
        assert_eq!([50.0, 20.0, 9.0].map(|v| tone(&battery, v, None)), [Tone::Calm, Tone::Warn, Tone::Alert]);
        let volume = about(Module::Volume).level.unwrap();
        assert_eq!(tone(&volume, 100.0, None), Tone::Calm, "loud is no warning");
        assert_eq!(tone(&volume, 90.0, Some(&options(r#"{ "warn": 80 }"#))), Tone::Warn);
    }

    #[test]
    fn sizes_and_times_read_well() {
        assert_eq!([bytes(3 << 30), bytes(84 << 30), bytes(1229 << 30)], ["3.0 GB", "84 GB", "1.2 TB"]);
        let now = Instant::now();
        let timer = |s| left(&Timer::start("", std::time::Duration::from_secs(s), now), now);
        assert_eq!([timer(245), timer(4800)], ["4:05", "1:20:00"]);
    }

    #[test]
    fn columns_pair_up_the_past_newest_last() {
        assert_eq!(columns(&[0.1, 0.2, 0.9], 4), [0.0, 0.0, 0.1, 0.9]);
        assert_eq!(columns(&[0.1, 0.2], 2), [0.1, 0.2]);
    }
}
