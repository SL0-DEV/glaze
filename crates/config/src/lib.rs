//! User settings, stored as JSON at `%APPDATA%\glaze\config.json`.
//!
//! The studio writes this file; the wallpaper engine watches it and applies
//! changes live (theme switch, pause), so there is no IPC to keep in sync.
//! Missing fields take their defaults, so older files keep working.

pub mod agenda;
pub mod calls;
pub mod apps;
mod apps_options;
mod arrange;
pub mod desktop_menu;
pub mod dictation;
mod engine;
mod rotation;
mod system;
pub mod limits;
pub mod look;
pub mod programs;
mod shared;
pub mod shelf;
pub mod themes;
pub mod time;
mod windows;
pub use engine::{DuringGames, EngineConfig, GpuPreference, RenderOptions, RenderSettings};
pub use rotation::{RotateFrom, Rotation};
pub use system::{PowerMode, SystemConfig};
pub use apps::{AppRules, AppsStyle};
pub use arrange::ArrangeConfig;
/// Windows that arrange themselves.
pub use glaze_tiling as tiling;
pub use apps_options::{AgentsConfig, AssistantConfig, AssistantProvider, CaptureConfig, FunConfig, PrivacyConfig, RecordingConfig};
pub use look::Look;
pub use time::TimeConfig;
pub use windows::{Backdrop, Color, Corners, Paint, WindowsStyle};

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

pub use desktop_menu::DesktopMenu;
pub use dictation::DictationConfig;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Reversible per-user Windows preferences, independent of the wallpaper's styling.
    #[serde(skip_serializing_if = "SystemConfig::is_empty")]
    pub system: SystemConfig,
    /// Optional native services. Every experiment is off until explicitly enabled.
    pub experimental: Experimental,
    /// File-name index rules layered over its built-in cache/build exclusions.
    #[serde(skip_serializing_if = "IndexConfig::is_empty")]
    pub index: IndexConfig,
    /// Wallpaper GPU preference and frame cap, with optional overrides keyed by theme folder ID.
    pub engine: EngineConfig,
    /// Theme name (looked up like `glaze_theme::locate`) or folder path.
    pub theme: String,
    /// Another wallpaper on some displays, by monitor device path (`glaze_desktop::display_paths`).
    /// A display's name (`\\.\DISPLAY2`) works too, but Windows can hand that to another display.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub display_themes: BTreeMap<String, String>,
    /// Changing `theme` on a schedule (`glaze_theme::rotation`; core does it).
    #[serde(skip_serializing_if = "Rotation::is_default")]
    pub rotation: Rotation,
    /// Whether Glaze owns the desktop background. Bars and widgets run independently.
    pub wallpaper_enabled: bool,
    /// Paused by the user (tray or studio).
    pub paused: bool,
    /// Pause while running on battery.
    pub pause_on_battery: bool,
    /// Pause every screen while a fullscreen app or game is in front, so
    /// games get the whole GPU.
    pub pause_on_fullscreen: bool,
    /// Glaze's own right-click menu for the bare desktop (on by default). Left out
    /// of the file while it is all defaults, so saving settings never freezes them.
    #[serde(skip_serializing_if = "DesktopMenu::is_default")]
    pub desktop_menu: DesktopMenu,
    /// Windows 11: use the classic full context menu everywhere (undocumented
    /// registry switch, opt-in, reversible; Explorer needs a restart to show it).
    pub classic_context_menu: bool,
    /// Also set a still of the theme as the Windows desktop wallpaper, so Windows shows the
    /// theme's look before Glaze starts (docs/performance.md, "Static snapshot"). Turning it
    /// off puts the user's own wallpaper back.
    pub static_snapshot: bool,
    /// The user's look (D2): style, material and colour over the wallpaper's, and how Windows
    /// draws its own windows. Left out of the file while it is empty.
    #[serde(skip_serializing_if = "Look::is_empty")]
    pub look: Look,
    /// Hours, the Hijri calendar and the first day of the week, on every surface.
    #[serde(skip_serializing_if = "TimeConfig::is_default")]
    pub time: TimeConfig,
    /// What this user agreed to share with the developers.
    #[serde(skip_serializing_if = "PrivacyConfig::is_default")]
    pub privacy: PrivacyConfig,
    /// Screenshots.
    #[serde(skip_serializing_if = "CaptureConfig::is_default")]
    pub capture: CaptureConfig,
    /// Writing down what is said.
    #[serde(skip_serializing_if = "DictationConfig::is_default")]
    pub dictation: DictationConfig,
    #[serde(skip_serializing_if = "FunConfig::is_default")]
    pub fun: FunConfig,
    /// The opt-in helper in Glaze's apps.
    #[serde(skip_serializing_if = "AssistantConfig::is_default")]
    pub assistant: AssistantConfig,
    #[serde(skip_serializing_if = "AgentsConfig::is_default")]
    pub agents: AgentsConfig,
    #[serde(skip_serializing_if = "Replace::is_default")]
    pub replace: Replace,
    /// How windows are moved.
    #[serde(skip_serializing_if = "ArrangeConfig::is_default")]
    pub arrange: ArrangeConfig,
    /// Whether windows share the screen by themselves, and how.
    #[serde(skip_serializing_if = "tiling::Settings::is_default")]
    pub tiling: tiling::Settings,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            system: SystemConfig::default(),
            experimental: Experimental::default(),
            index: IndexConfig::default(),
            engine: EngineConfig::default(),
            theme: "aurora".into(),
            display_themes: BTreeMap::new(),
            rotation: Rotation::default(),
            wallpaper_enabled: true,
            paused: false,
            pause_on_battery: true,
            pause_on_fullscreen: true,
            desktop_menu: DesktopMenu::default(),
            classic_context_menu: false,
            static_snapshot: true,
            look: Look::default(),
            time: TimeConfig::default(),
            privacy: PrivacyConfig::default(),
            capture: CaptureConfig::default(),
            dictation: DictationConfig::default(),
            fun: FunConfig::default(),
            assistant: AssistantConfig::default(),
            agents: AgentsConfig::default(),
            replace: Replace::default(),
            arrange: ArrangeConfig::default(),
            tiling: tiling::Settings::default(),
        }
    }
}

/// Windows' own tools that Glaze's apps take the place of in all of Windows, each by choice
/// ([`programs`]). Folders are `experimental.files_default`, screenshots `capture.shortcuts`, and
/// the Windows key is `launcher.winKey` of the bars.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Replace {
    /// Older readers reject unknown keys in config.json, even under replace.
    /// Studio keeps this switch in its extensible settings document.
    #[serde(skip)]
    pub file_dialogs: bool,
    /// Ctrl+Shift+Esc opens Task Manager.
    pub tasks: bool,
    /// Win+I opens Settings.
    pub settings: bool,
    /// Win+R, Win+S and Win+Q open the launcher, Win+V its clipboard history and Win+. its emoji.
    pub search: bool,
    /// Notes is a choice for text and documents (`glaze_tweaks::app_routing`).
    pub notes: bool,
    pub photos: bool,
    pub media: bool,
    /// The keyboard's calculator key.
    pub calculator: bool,
    /// Offer Clock for ms-clock links.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub clock: bool,
    /// Alt+Tab opens the window switcher.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub switcher: bool,
    /// The volume keys, and Win+Space for the keyboard's language, show Glaze's own panels.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub volume: bool,
}

impl Replace {
    pub fn read_studio(&mut self, studio: &serde_json::Value) {
        self.file_dialogs = studio
            .pointer("/replace/file_dialogs")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
    }

    /// Whether Windows is offered `app` for its files or keys.
    pub fn offers(&self, app: programs::Program) -> bool {
        use programs::Program;
        match app {
            Program::Notes => self.notes,
            Program::Photos => self.photos,
            Program::Media => self.media,
            Program::Calculator => self.calculator,
            Program::Clock => self.clock,
            _ => false,
        }
    }

    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IndexConfig {
    pub exclude: Vec<String>,
    pub include: Vec<String>,
    /// Minimum age of a volume's last complete reconciliation, in seconds.
    pub startup_rescan_after: u64,
    /// Give login/deployment foreground work time to settle before offline catch-up.
    pub startup_rescan_delay: u64,
}

impl Default for IndexConfig {
    fn default() -> Self {
        Self {
            exclude: Vec::new(),
            include: Vec::new(),
            startup_rescan_after: 6 * 60 * 60,
            startup_rescan_delay: 120,
        }
    }
}

impl IndexConfig {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

/// Unproven features stay opt-in and incur no runtime cost while disabled.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Experimental {
    /// Route folder launches and Win+E to the on-demand native Files app.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub files_default: bool,
    pub file_index: bool,
    /// Restyle the XAML inside File Explorer and Settings (docs/windows-styling.md, "App
    /// styler"): core runs `glaze-styler` only while this is on. Written only when on.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub app_styler: bool,
    /// Sign in without Explorer (docs/no-explorer.md), from the next sign-in on. Written only
    /// when on.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub without_explorer: bool,
}

/// The first run's version, `onboarding_revision` in `studio.json`. Raised only when an
/// existing installation needs to see a new setup flow.
pub const ONBOARDING_REVISION: u64 = 2;

/// `%APPDATA%\glaze`: config plus the user's own `themes\`.
pub fn dir() -> Result<PathBuf> {
    let appdata = std::env::var_os("APPDATA").context("APPDATA is not set")?;
    Ok(PathBuf::from(appdata).join("glaze"))
}

/// The config file path.
pub fn path() -> Result<PathBuf> {
    Ok(dir()?.join("config.json"))
}

/// Where user-created themes live.
pub fn user_themes_dir() -> Result<PathBuf> {
    Ok(dir()?.join("themes"))
}

impl Config {
    /// Loads the config, or the defaults if there is no file yet.
    pub fn load() -> Result<Self> {
        let path = path()?;
        match std::fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text).with_context(|| format!("in {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    pub fn parse(json: &str) -> Result<Self> {
        let config: Self = serde_json::from_str(json)?;
        config.desktop_menu.validate()?;
        config.engine.validate()?;
        config.look.validate()?;
        config.time.validate()?;
        config.arrange.validate()?;
        config.tiling.validate().map_err(anyhow::Error::msg)?;
        Ok(config)
    }

    /// Writes atomically (temp file + rename), so watchers never see a
    /// half-written file.
    pub fn save(&self) -> Result<()> {
        let path = path()?;
        std::fs::create_dir_all(path.parent().context("config path has no parent")?)?;
        let temp = path.with_extension("json.tmp");
        std::fs::write(&temp, serde_json::to_string_pretty(self)? + "\n")?;
        std::fs::rename(&temp, &path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn index_startup_policy_defaults_and_explicit_seconds_round_trip() {
        let config = super::Config::parse("{}").unwrap();
        assert_eq!(config.index.startup_rescan_after, 21_600);
        assert_eq!(config.index.startup_rescan_delay, 120);
        assert!(config.index.is_empty());
        let config = super::Config::parse(r#"{"index":{"startup_rescan_after":0,"startup_rescan_delay":3}}"#).unwrap();
        assert!(!config.index.is_empty());
        assert_eq!(config, super::Config::parse(&serde_json::to_string(&config).unwrap()).unwrap());
        assert!(super::Config::parse(r#"{"index":{"startup_rescan_after":-1}}"#).is_err());
    }
    use super::*;

    #[test]
    fn recordings_have_sound_and_no_voice_until_asked() {
        let mut config = Config::parse(r#"{"capture":{"copy":false}}"#).unwrap();
        let recording = config.capture.recording;
        assert!(recording.sound && recording.pointer && !recording.mic && !recording.gif);
        // An older version refuses keys it doesn't know, so only a change is written.
        assert!(!serde_json::to_string(&config).unwrap().contains("recording"));
        config.capture.recording.mic = true;
        assert_eq!(config, Config::parse(&serde_json::to_string(&config).unwrap()).unwrap());
    }

    #[test]
    fn windows_arrange_themselves_only_when_asked_to() {
        let config = Config::parse("{}").unwrap();
        assert_eq!(config.tiling.style, tiling::Style::Off);
        // An older version refuses keys it doesn't know, so only a change is written.
        assert!(!serde_json::to_string(&config).unwrap().contains("tiling"));
        let on = Config::parse(r#"{"tiling":{"style":"scroll","float":["calc.exe"]}}"#).unwrap();
        assert_eq!((on.tiling.style, on.tiling.float.len()), (tiling::Style::Scroll, 1));
        assert_eq!(on, Config::parse(&serde_json::to_string(&on).unwrap()).unwrap());
        assert!(Config::parse(r#"{"tiling":{"style":"scroll","default_width":7}}"#).is_err());
    }

    #[test]
    fn folder_routing_is_explicitly_opt_in() {
        let off = Config::parse("{}").unwrap();
        assert!(!off.experimental.files_default);
        assert!(!serde_json::to_string(&off).unwrap().contains("files_default"));
        let on = Config::parse(r#"{"experimental":{"files_default":true}}"#).unwrap();
        assert!(on.experimental.files_default);
        assert_eq!(Config::parse(&serde_json::to_string(&on).unwrap()).unwrap(), on);
    }

    #[test]
    fn file_index_is_explicitly_opt_in() {
        assert!(!Config::parse("{}").unwrap().experimental.file_index);
        let config = Config::parse(r#"{"experimental":{"file_index":true}}"#).unwrap();
        assert!(Config::parse(&serde_json::to_string(&config).unwrap()).unwrap().experimental.file_index);
        assert!(Config::parse(r#"{"experimental":{"file_indx":true}}"#).is_err());
    }

    #[test]
    fn the_app_styler_is_opt_in_and_only_written_when_on() {
        let off = Config::parse("{}").unwrap();
        assert!(!off.experimental.app_styler);
        assert!(!serde_json::to_string(&off).unwrap().contains("app_styler"));
        assert!(!serde_json::to_string(&off).unwrap().contains("without_explorer"));
        let on = Config::parse(r#"{"experimental":{"app_styler":true}}"#).unwrap();
        assert!(on.experimental.app_styler);
        assert_eq!(Config::parse(&serde_json::to_string(&on).unwrap()).unwrap(), on);
    }

    /// Older builds reject unknown keys, so a section is written only once it is used.
    #[test]
    fn new_sections_stay_out_of_the_file_until_changed_and_nothing_is_shared_unasked() {
        let written = serde_json::to_string(&Config::default()).unwrap();
        for key in ["\"display_themes\"", "\"rotation\"", "\"time\"", "\"privacy\"", "\"capture\"", "\"fun\"", "\"agents\""] {
            assert!(!written.contains(key), "{key} in {written}");
        }
        let config = Config::default();
        assert!(config.privacy.unanswered());
        assert!(!config.privacy.shares_usage() && !config.privacy.shares_errors());
        let config = Config::parse(
            r#"{"time":{"hours":"12","hijri":"beside","hijri_offset":-1,"first_day":"saturday"},"privacy":{"usage":false,"errors":true}}"#,
        )
        .unwrap();
        assert_eq!(config.time.hours, time::Hours::Twelve);
        assert!(!config.privacy.unanswered() && config.privacy.shares_errors());
        assert_eq!(Config::parse(&serde_json::to_string(&config).unwrap()).unwrap(), config);
        assert!(Config::parse(r#"{"time":{"hijri_offset":3}}"#).is_err());
    }

    #[test]
    fn missing_fields_default_and_typos_fail() {
        let config = Config::parse(r#"{ "theme": "photo" }"#).unwrap();
        assert_eq!(
            config,
            Config {
                theme: "photo".into(),
                ..Config::default()
            }
        );
        assert!(Config::parse(r#"{ "pause_on_batery": true }"#).is_err());
    }

    #[test]
    fn the_desktop_menu_is_on_by_default_the_classic_menu_is_opt_in_and_both_are_checked() {
        let config = Config::default();
        assert!(config.desktop_menu.enabled && !config.classic_context_menu);
        assert!(Config::parse("{}").unwrap().desktop_menu.enabled);
        // Off stays off: an explicit `false` is written (it isn't the default) and read back.
        let off = Config::parse(r#"{ "desktop_menu": { "enabled": false } }"#).unwrap();
        assert!(!off.desktop_menu.enabled);
        let written = serde_json::to_string(&off).unwrap();
        assert!(!Config::parse(&written).unwrap().desktop_menu.enabled);

        let on = Config::parse(
            r#"{ "desktop_menu": { "enabled": true, "items": ["refresh"] }, "classic_context_menu": true }"#,
        )
        .unwrap();
        assert!(on.desktop_menu.enabled && on.classic_context_menu);
        assert_eq!(on.desktop_menu.items.len(), 1);
        // A bad custom item fails the whole config, like any other typo.
        assert!(
            Config::parse(r#"{ "desktop_menu": { "items": [{ "label": "", "command": "x" }] } }"#)
                .is_err()
        );
    }

    #[test]
    fn round_trips() {
        let config = Config {
            paused: true,
            ..Config::default()
        };
        let json = serde_json::to_string(&config).unwrap();
        assert_eq!(Config::parse(&json).unwrap(), config);
    }

    #[test]
    fn renderer_keys_parse_round_trip_and_reject_bad_caps_and_choices() {
        let config=Config::parse(r#"{"engine":{"gpu":"high-performance","fps":60,"wallpapers":{"rain-city":{"gpu":"integrated","fps":30}}}}"#).unwrap();
        let chosen = config.engine.resolve("rain-city", RenderOptions::default());
        assert_eq!(chosen.gpu, GpuPreference::Integrated);
        assert_eq!(chosen.fps, Some(30));
        assert_eq!(
            Config::parse(&serde_json::to_string(&config).unwrap()).unwrap(),
            config
        );
        assert!(Config::parse(r#"{"engine":{"fps":0}}"#).is_err());
        assert!(Config::parse(r#"{"engine":{"gpu":"fastest"}}"#).is_err());
    }
}
