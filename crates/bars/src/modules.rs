//! The built-in bar modules as a catalog: what each is called, what its text can say and what it
//! measures. The shell draws from it and Studio offers it, so the two never disagree.

use crate::config::Module;

/// Where a module sits in Studio's list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    System,
    Time,
    Sound,
    Connections,
    Windows,
    Switches,
    Layout,
}

impl Section {
    pub const ALL: [Self; 7] = [
        Self::Windows,
        Self::Time,
        Self::System,
        Self::Sound,
        Self::Connections,
        Self::Switches,
        Self::Layout,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Time => "Time and weather",
            Self::Sound => "Sound and screen",
            Self::Connections => "Connections and power",
            Self::Windows => "Apps and windows",
            Self::Switches => "Switches and signs",
            Self::Layout => "Layout",
        }
    }
}

/// A module's measure from 0 to 100: what a graph draws and what turns its color.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Level {
    /// Where the warning and the alarm color start without the user's own values.
    pub warn: f64,
    pub alert: f64,
    /// Low is bad (a battery), rather than high.
    pub falling: bool,
    /// Never colored unless the user asks (a volume is not a warning).
    pub calm: bool,
}

const fn busy(warn: f64, alert: f64) -> Option<Level> {
    Some(Level { warn, alert, falling: false, calm: false })
}

const CALM: Option<Level> = Some(Level { warn: 100.0, alert: 100.0, falling: false, calm: true });

pub struct About {
    pub module: Module,
    /// Its name in bars.json.
    pub id: &'static str,
    pub name: &'static str,
    /// One line on what it shows and does.
    pub says: &'static str,
    pub section: Section,
    /// The `{…}` its text can use, with what each stands for. Empty: its text can't be changed.
    pub fields: &'static [(&'static str, &'static str)],
    /// Its text without a `format`. Empty: an icon alone, or a text of its own design.
    pub text: &'static str,
    pub level: Option<Level>,
    /// It keeps readings, so its graph can show the past minute.
    pub history: bool,
    /// When `quiet` leaves it out. Empty: it never has nothing to say.
    pub quiet: &'static str,
}

const PLAIN: About = About {
    module: Module::Start,
    id: "",
    name: "",
    says: "",
    section: Section::Windows,
    fields: &[],
    text: "",
    level: None,
    history: false,
    quiet: "",
};

/// The icons a button can have by name; the shell draws them.
pub const ICONS: &[&str] = &[
    "star", "heart", "home", "folder", "file", "notes", "tasks", "calendar", "clock", "globe",
    "message", "user", "terminal", "package", "layers", "rocket", "sparkles", "music", "play",
    "headphones", "microphone", "camera", "photo", "video", "search", "settings", "controls",
    "keyboard", "clipboard", "desktop", "window", "apps", "lock", "power", "refresh", "download",
    "eye", "sun", "moon", "coffee",
];

/// Every built-in module, in the order Studio lists them within a section.
pub static MODULES: &[About] = &[
    About { module: Module::Start, id: "start", name: "Start", says: "Opens the launcher", ..PLAIN },
    About { module: Module::Search, id: "search", name: "Search", says: "Opens Windows Search", ..PLAIN },
    About { module: Module::Workspaces, id: "workspaces", name: "Desktops", says: "A dot for each virtual desktop", ..PLAIN },
    About {
        module: Module::App,
        id: "app",
        name: "App name",
        says: "The app in front, with its icon",
        fields: &[("name", "The app"), ("title", "The window's title")],
        ..PLAIN
    },
    About {
        module: Module::Window,
        id: "window",
        name: "Window title",
        says: "The title of the window in front",
        fields: &[("title", "The window's title"), ("name", "The app")],
        ..PLAIN
    },
    About { module: Module::Windows, id: "windows", name: "Running apps", says: "An icon for each open app, like a taskbar", ..PLAIN },
    About { module: Module::Tray, id: "tray", name: "Tray", says: "Icons of apps in the background", ..PLAIN },
    About { module: Module::Desktop, id: "desktop", name: "Show desktop", says: "Clears the windows away and brings them back", ..PLAIN },
    About {
        module: Module::Shelf,
        id: "shelf",
        name: "Shelf",
        says: "Keeps files you drop on a bar until you drag them out again",
        fields: &[("count", "How many things are on it")],
        quiet: "something is on it",
        ..PLAIN
    },
    About {
        module: Module::Trash,
        id: "trash",
        name: "Recycle Bin",
        says: "Full or empty; a click opens it",
        quiet: "something is in it",
        ..PLAIN
    },
    About { module: Module::Clock, id: "clock", name: "Clock", says: "Time and date; a click opens the calendar", section: Section::Time, ..PLAIN },
    About {
        module: Module::Weather,
        id: "weather",
        name: "Weather",
        says: "The temperature and sky where you are",
        section: Section::Time,
        fields: &[
            ("temp", "Temperature"),
            ("sky", "Conditions, such as Light rain"),
            ("feels", "What it feels like"),
            ("high", "Today's high"),
            ("low", "Today's low"),
            ("rain", "Chance of rain today"),
            ("humidity", "Humidity"),
            ("wind", "Wind speed"),
            ("place", "The place"),
        ],
        text: "{temp}",
        ..PLAIN
    },
    About {
        module: Module::Timer,
        id: "timer",
        name: "Timer",
        says: "Counts down from the time you pick",
        section: Section::Time,
        fields: &[("left", "Time left")],
        text: "{left}",
        level: CALM,
        quiet: "a timer is running",
        ..PLAIN
    },
    About {
        module: Module::Cpu,
        id: "cpu",
        name: "Processor",
        says: "How busy the processor is",
        section: Section::System,
        fields: &[("percent", "Load")],
        text: "{percent}",
        level: busy(85.0, 95.0),
        history: true,
        quiet: "it is busy",
        ..PLAIN
    },
    About {
        module: Module::Memory,
        id: "memory",
        name: "Memory",
        says: "How much memory is in use",
        section: Section::System,
        fields: &[("percent", "In use"), ("used", "In use, in GB"), ("free", "Free, in GB"), ("total", "Installed, in GB")],
        text: "{percent}",
        level: busy(90.0, 95.0),
        history: true,
        quiet: "it is nearly full",
        ..PLAIN
    },
    About {
        module: Module::Gpu,
        id: "gpu",
        name: "Graphics",
        says: "How busy the graphics card is",
        section: Section::System,
        fields: &[("percent", "Load")],
        text: "{percent}",
        level: busy(95.0, 99.0),
        history: true,
        quiet: "it is busy",
        ..PLAIN
    },
    About {
        module: Module::Limits,
        id: "limits",
        name: "AI limits",
        says: "How much of your Claude, Codex and other plans is used up",
        section: Section::System,
        level: busy(80.0, 95.0),
        quiet: "one is nearly used up",
        ..PLAIN
    },
    About {
        module: Module::Stats,
        id: "stats",
        name: "Processor and memory",
        says: "Both loads side by side",
        section: Section::System,
        fields: &[("cpu", "Processor load"), ("memory", "Memory in use")],
        level: busy(90.0, 95.0),
        history: true,
        quiet: "either is busy",
        ..PLAIN
    },
    About {
        module: Module::Disk,
        id: "disk",
        name: "Drive space",
        says: "Free space on a drive",
        section: Section::System,
        fields: &[("free", "Free space"), ("percent", "How full it is"), ("used", "Used space"), ("total", "Size"), ("drive", "The drive")],
        text: "{free}",
        level: busy(90.0, 96.0),
        quiet: "it is nearly full",
        ..PLAIN
    },
    About {
        module: Module::NetworkSpeed,
        id: "network-speed",
        name: "Network speed",
        says: "Download and upload right now",
        section: Section::System,
        fields: &[("down", "Download"), ("up", "Upload")],
        quiet: "something is moving",
        ..PLAIN
    },
    About {
        module: Module::Uptime,
        id: "uptime",
        name: "Time since start",
        says: "How long the PC has been on",
        section: Section::System,
        fields: &[("uptime", "Such as 3 d 4 h")],
        text: "{uptime}",
        ..PLAIN
    },
    About {
        module: Module::Volume,
        id: "volume",
        name: "Volume",
        says: "Scroll to change it, middle click to mute",
        section: Section::Sound,
        fields: &[("percent", "The level"), ("state", "On or Muted")],
        level: CALM,
        quiet: "it is muted",
        ..PLAIN
    },
    About {
        module: Module::Microphone,
        id: "microphone",
        name: "Microphone",
        says: "On or muted; a click changes it",
        section: Section::Sound,
        fields: &[("percent", "The level"), ("state", "On or Muted")],
        level: CALM,
        quiet: "it is muted",
        ..PLAIN
    },
    About {
        module: Module::Brightness,
        id: "brightness",
        name: "Brightness",
        says: "Scroll to change the screen's brightness",
        section: Section::Sound,
        fields: &[("percent", "The level")],
        text: "{percent}",
        level: CALM,
        ..PLAIN
    },
    About {
        module: Module::Media,
        id: "media",
        name: "Now playing",
        says: "The song; a click pauses, scrolling skips",
        section: Section::Sound,
        fields: &[("title", "The song"), ("artist", "Who plays it"), ("state", "Playing or Paused")],
        quiet: "something is playing",
        ..PLAIN
    },
    About {
        module: Module::Live,
        id: "live",
        name: "Live pill",
        says: "New messages, the volume while it changes, plans, the song and the timer",
        section: Section::Sound,
        ..PLAIN
    },
    About {
        module: Module::Visualizer,
        id: "visualizer",
        name: "Sound bars",
        says: "Moves with whatever is playing",
        section: Section::Sound,
        quiet: "something is playing",
        ..PLAIN
    },
    About {
        module: Module::Network,
        id: "network",
        name: "Network",
        says: "Wi-Fi or cable; a click lists networks",
        section: Section::Connections,
        fields: &[("name", "The network"), ("signal", "Wi-Fi signal")],
        quiet: "there is no connection",
        ..PLAIN
    },
    About {
        module: Module::Bluetooth,
        id: "bluetooth",
        name: "Bluetooth",
        says: "On or off; a click changes it",
        section: Section::Connections,
        fields: &[("state", "On or Off")],
        quiet: "it is on",
        ..PLAIN
    },
    About {
        module: Module::Battery,
        id: "battery",
        name: "Battery",
        says: "Charge and whether it is charging",
        section: Section::Connections,
        fields: &[("percent", "Charge"), ("state", "Charging or On battery")],
        level: Some(Level { warn: 20.0, alert: 10.0, falling: true, calm: false }),
        quiet: "it is low",
        ..PLAIN
    },
    About { module: Module::Quick, id: "quick", name: "Control Center", says: "Wi-Fi, sound, brightness and more in one panel", section: Section::Switches, ..PLAIN },
    About {
        module: Module::Notifications,
        id: "notifications",
        name: "Notifications",
        says: "A bell with how many are waiting",
        section: Section::Switches,
        fields: &[("count", "How many")],
        quiet: "there are any",
        ..PLAIN
    },
    About {
        module: Module::Dnd,
        id: "dnd",
        name: "Do not disturb",
        says: "Silences notifications with a click",
        section: Section::Switches,
        fields: &[("state", "On or Off")],
        quiet: "it is on",
        ..PLAIN
    },
    About {
        module: Module::Awake,
        id: "awake",
        name: "Stay awake",
        says: "Keeps the PC from sleeping with a click",
        section: Section::Switches,
        fields: &[("state", "On or Off")],
        quiet: "it is on",
        ..PLAIN
    },
    About { module: Module::Theme, id: "theme", name: "Light or dark", says: "Switches between the two with a click", section: Section::Switches, ..PLAIN },
    About {
        module: Module::Privacy,
        id: "privacy",
        name: "Camera and microphone in use",
        says: "Shows up while an app watches or listens",
        section: Section::Switches,
        fields: &[("app", "The app")],
        ..PLAIN
    },
    About {
        module: Module::Keys,
        id: "keys",
        name: "Caps Lock",
        says: "Shows up while Caps Lock is on",
        section: Section::Switches,
        ..PLAIN
    },
    About {
        module: Module::Language,
        id: "language",
        name: "Keyboard layout",
        says: "The language you type in",
        section: Section::Switches,
        fields: &[("short", "Such as ENG"), ("region", "Such as US")],
        ..PLAIN
    },
    About { module: Module::Power, id: "power", name: "Power", says: "Sleep, restart and shut down", section: Section::Switches, ..PLAIN },
    About {
        module: Module::Fold,
        id: "fold",
        name: "Fold",
        says: "An arrow that hides the items between it and the middle",
        section: Section::Layout,
        ..PLAIN
    },
];

pub fn about(module: Module) -> &'static About {
    MODULES.iter().find(|a| a.module == module).unwrap_or(&PLAIN)
}

pub fn by_id(id: &str) -> Option<&'static About> {
    MODULES.iter().find(|a| a.id == id)
}

/// `template` with every `{name}` that `values` has filled in. An unknown name stays as typed, so
/// a slip shows.
pub fn fill(template: &str, values: &[(&str, String)]) -> String {
    parts(template, values).into_iter().map(|(text, _)| text).collect()
}

/// [`fill`] in pieces: the typed text, and the values (`true`). A `{name:quiet}` counts as text:
/// it stands beside the value that matters.
pub fn parts(template: &str, values: &[(&str, String)]) -> Vec<(String, bool)> {
    let mut parts = Vec::new();
    let mut text = String::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        text.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let value = after.find('}').and_then(|close| {
            let name = &after[..close];
            let (name, loud) = name.strip_suffix(":quiet").map_or((name, true), |name| (name, false));
            let (_, value) = values.iter().find(|(known, _)| *known == name)?;
            Some((close, value, loud))
        });
        match value {
            Some((close, value, loud)) => {
                if !text.is_empty() {
                    parts.push((std::mem::take(&mut text), false));
                }
                parts.push((value.clone(), loud));
                rest = &after[close + 1..];
            }
            None => {
                text.push('{');
                rest = after;
            }
        }
    }
    text.push_str(rest);
    if !text.is_empty() {
        parts.push((text, false));
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn the_catalog_names_every_module_once_as_the_config_does() {
        let ids: BTreeSet<_> = MODULES.iter().map(|a| a.id).collect();
        assert_eq!(ids.len(), MODULES.len());
        for about in MODULES {
            assert_eq!(serde_json::to_value(about.module).unwrap(), about.id);
            assert!(std::ptr::eq(self::about(about.module), about));
            assert!(Section::ALL.contains(&about.section));
            let known: Vec<_> = about.fields.iter().map(|(name, _)| (*name, String::new())).collect();
            assert!(!fill(about.text, &known).contains('{'), "{}: {}", about.id, about.text);
        }
    }

    #[test]
    fn templates_fill_known_names_and_keep_the_rest() {
        let values = [("percent", "42%".to_owned()), ("free", "8 GB".to_owned())];
        assert_eq!(fill("CPU {percent} · {free}", &values), "CPU 42% · 8 GB");
        let quiet = parts("{percent} {free:quiet}", &values);
        assert_eq!(quiet.iter().map(|(text, loud)| (text.as_str(), *loud)).collect::<Vec<_>>(), [("42%", true), (" ", false), ("8 GB", false)]);
        assert_eq!(fill("{nope} {percent}{", &values), "{nope} 42%{");
        assert_eq!(fill("plain", &values), "plain");
        assert_eq!(parts("CPU {percent}", &values), [("CPU ".to_owned(), false), ("42%".to_owned(), true)]);
    }
}
