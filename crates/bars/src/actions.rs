//! Typed inputs and subscriptions for the native shell's Windows services.
use crate::config::Extra;
use crate::{BarsConfig, Module, ModuleRef};
use std::collections::BTreeSet;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BarKind {
    Top,
    Dock,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    Notifications,
    Quick,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Native {
    StartMenu,
    ActionCenter(Panel),
    Settings(&'static str),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaAction {
    Toggle,
    Next,
    Previous,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
    Double,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerAction {
    Lock,
    Sleep,
    Signout,
    Restart,
    Shutdown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Topic {
    Apps,
    Foreground,
    Clock,
    Media,
    Volume,
    Network,
    Battery,
    Tray,
    Workspaces,
    Stats,
    /// The keyboard layout of the app in front.
    Language,
    /// How many notifications there are.
    Notifications,
    /// Custom modules' outputs.
    Custom,
    /// Whether the Recycle Bin is full (the dock's trash item, the `trash` module).
    Trash,
    /// Network download/upload throughput, sampled only while `network-speed` is shown.
    NetworkSpeed,
    Gpu,
    /// Free space on the drives.
    Disk,
    Weather,
    /// Brightness, Bluetooth and do not disturb.
    Quick,
    Microphone,
    /// Whether Caps Lock is on.
    Keys,
    /// Apps using the camera or the microphone.
    Privacy,
    Timer,
    /// The sound's spectrum, many times a second while something plays.
    Spectrum,
    /// Whether the PC is kept awake.
    Awake,
    Limits,
    /// What is on the shelf.
    Shelf,
}

impl Topic {
    pub fn event(self) -> &'static str {
        match self {
            Self::Apps => "apps",
            Self::Foreground => "foreground",
            Self::Clock => "clock",
            Self::Media => "media",
            Self::Volume => "volume",
            Self::Network => "network",
            Self::Battery => "battery",
            Self::Tray => "tray",
            Self::Workspaces => "workspaces",
            Self::Stats => "stats",
            Self::Language => "language",
            Self::Notifications => "notifications",
            Self::Custom => "custom",
            Self::Trash => "trash",
            Self::NetworkSpeed => "network-speed",
            Self::Gpu => "gpu",
            Self::Disk => "disk",
            Self::Weather => "weather",
            Self::Quick => "quick",
            Self::Microphone => "microphone",
            Self::Keys => "keys",
            Self::Privacy => "privacy",
            Self::Timer => "timer",
            Self::Spectrum => "spectrum",
            Self::Awake => "awake",
            Self::Limits => "limits",
            Self::Shelf => "shelf",
        }
    }

    /// Driven by a timer (not by the system's own notifications), so it stops on bars that are
    /// idle while a fullscreen app is in front on another monitor.
    pub fn periodic(self) -> bool {
        // Notifications are re-counted on a timer: change events need package identity.
        matches!(
            self,
            Self::Stats
                | Self::Custom
                | Self::Notifications
                | Self::NetworkSpeed
                | Self::Gpu
                | Self::Disk
                | Self::Weather
                | Self::Quick
                | Self::Keys
                | Self::Spectrum
                | Self::Limits
        )
    }
}

/// The topics a module shows.
fn module_topics(module: &ModuleRef) -> impl Iterator<Item = Topic> + use<> {
    let more: &[Topic] = match module {
        ModuleRef::Builtin(Module::Live) => &[Topic::Volume, Topic::Timer],
        _ => &[],
    };
    module_topic(module).into_iter().chain(more.iter().copied())
}

fn module_topic(module: &ModuleRef) -> Option<Topic> {
    let ModuleRef::Builtin(module) = module else {
        return matches!(module, ModuleRef::Custom(_)).then_some(Topic::Custom);
    };
    match module {
        Module::Workspaces => Some(Topic::Workspaces),
        Module::App | Module::Window => Some(Topic::Foreground),
        Module::Windows => Some(Topic::Apps),
        Module::Clock | Module::Uptime => Some(Topic::Clock),
        Module::Media | Module::Live => Some(Topic::Media),
        Module::Tray => Some(Topic::Tray),
        Module::Network => Some(Topic::Network),
        Module::NetworkSpeed => Some(Topic::NetworkSpeed),
        Module::Volume => Some(Topic::Volume),
        Module::Battery => Some(Topic::Battery),
        Module::Stats | Module::Cpu | Module::Memory => Some(Topic::Stats),
        Module::Gpu => Some(Topic::Gpu),
        Module::Disk => Some(Topic::Disk),
        Module::Weather => Some(Topic::Weather),
        Module::Timer => Some(Topic::Timer),
        Module::Microphone => Some(Topic::Microphone),
        Module::Brightness | Module::Bluetooth | Module::Dnd => Some(Topic::Quick),
        Module::Visualizer => Some(Topic::Spectrum),
        Module::Awake => Some(Topic::Awake),
        Module::Privacy => Some(Topic::Privacy),
        Module::Limits => Some(Topic::Limits),
        Module::Shelf => Some(Topic::Shelf),
        Module::Keys => Some(Topic::Keys),
        Module::Trash => Some(Topic::Trash),
        Module::Language => Some(Topic::Language),
        Module::Notifications => Some(Topic::Notifications),
        Module::Start
        | Module::Search
        | Module::Quick
        | Module::Power
        | Module::Theme
        | Module::Desktop
        | Module::Fold => None,
    }
}

/// The modules a bar of `config` draws: the top bar's zones, or the dock's sides.
pub fn bar_modules(kind: BarKind, config: &BarsConfig) -> impl Iterator<Item = &ModuleRef> + '_ {
    let (top, dock) = match kind {
        BarKind::Top => (Some(config.top.modules()), None),
        BarKind::Dock => (None, Some(config.dock.modules())),
    };
    top.into_iter().flatten().chain(dock.into_iter().flatten())
}

/// Whether one of `config`'s bars has `module` on it.
pub fn shows(config: &BarsConfig, module: Module) -> bool {
    let has = |kind| bar_modules(kind, config).any(|m| *m == ModuleRef::Builtin(module));
    has(BarKind::Top) || has(BarKind::Dock)
}

/// What a bar shows: the dock its apps (and a taskbar's modules, the trash), the top bar its
/// modules' topics.
pub fn bar_topics(kind: BarKind, config: &BarsConfig) -> BTreeSet<Topic> {
    let mut topics: BTreeSet<Topic> = bar_modules(kind, config).flat_map(module_topics).collect();
    if kind == BarKind::Dock {
        topics.insert(Topic::Apps);
        if config.dock.extras.contains(&Extra::Trash) {
            topics.insert(Topic::Trash);
        }
    }
    topics
}
