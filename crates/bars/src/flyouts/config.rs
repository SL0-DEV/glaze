//! The flyouts' sections of `bars.json` (docs/bars.md, "Flyouts"): the launcher, the tray host,
//! the calendar's extra clocks and audio output switching. Part of the library (core and Studio
//! read `bars.json` too); `config.rs` holds them as top-level fields.

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::config::Pinned;

/// `launcher`: the Start menu replacement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct LauncherConfig {
    /// A lone press of the Windows key opens the launcher instead of the native Start menu. Only
    /// while the native taskbar is hidden (`taskbar.mode: hide`) and no fullscreen app is in front;
    /// Windows key combinations always pass through.
    pub win_key: bool,
    pub layout: LauncherLayout,
    /// The pinned grid. Missing: the dock's pins.
    pub pinned: Option<Vec<Pinned>>,
    /// Search recent files (`%APPDATA%\Microsoft\Windows\Recent`) too.
    pub files: bool,
    /// Who answers the last result, which searches the web for what is typed.
    pub web: WebSearch,
    /// Web addresses by name. One with `{}` in it searches there: `yt cats`. Missing: YouTube,
    /// GitHub, Wikipedia and a few more.
    pub links: Option<Vec<Link>>,
    /// Pieces of text to paste, found by name.
    pub snippets: Vec<Snippet>,
    /// Choosing a clip, snippet or emoji pastes it into the window in front. Off: it is copied.
    pub paste: bool,
    /// Answers `100 usd to eur`; the rates are fetched from open.er-api.com at most twice a day.
    pub currency: bool,
    pub size: LauncherSize,
}

/// One quick link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    /// Typed before what to search for.
    pub keyword: String,
    pub name: String,
    pub address: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snippet {
    pub name: String,
    /// `{date}`, `{time}` and `{clipboard}` are filled in when it is pasted, and the cursor goes
    /// to `{cursor}`.
    pub text: String,
    /// Typed anywhere, it turns into the text ([`crate::flyouts::unfold`]). Empty: it doesn't.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub short: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LauncherSize {
    #[default]
    Regular,
    Large,
    Larger,
}

impl LauncherSize {
    /// How much larger than drawn.
    pub fn scale(self) -> f32 {
        match self {
            Self::Regular => 1.0,
            Self::Large => 1.15,
            Self::Larger => 1.3,
        }
    }
}

impl Default for LauncherConfig {
    fn default() -> Self {
        Self {
            win_key: true,
            layout: LauncherLayout::Win11,
            pinned: None,
            files: true,
            web: WebSearch::default(),
            links: None,
            snippets: Vec::new(),
            paste: true,
            currency: true,
            size: LauncherSize::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WebSearch {
    Off,
    #[default]
    Duckduckgo,
    Google,
    Bing,
    Brave,
    Ecosia,
    Startpage,
}

impl WebSearch {
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Duckduckgo => "DuckDuckGo",
            Self::Google => "Google",
            Self::Bing => "Bing",
            Self::Brave => "Brave",
            Self::Ecosia => "Ecosia",
            Self::Startpage => "Startpage",
        }
    }
}

/// Launcher layout choices retained for the native flyout port.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LauncherLayout {
    /// Search, pinned and recommended (recent files), like Windows 11.
    #[default]
    Win11,
    /// A big icon grid of every app.
    Grid,
    /// A search bar and its results only.
    Compact,
    /// Search and pinned, a row of widgets, and the clipboard history.
    Dashboard,
}

impl LauncherLayout {
    /// The two retained native layouts. Old configuration names keep an explicit migration.
    pub fn native(self) -> Self {
        match self {
            Self::Grid => Self::Win11,
            Self::Dashboard => Self::Compact,
            other => other,
        }
    }
}

/// `tray`: where the notification-area icons come from and which ones stay on the bar.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TrayConfig {
    /// Be the tray host (our own `Shell_TrayWnd`) even while the native taskbar is kept. It
    /// always is with `taskbar.mode: hide`, while a tray module is on screen.
    pub host: bool,
    /// Stable identifiers of tray icons kept directly on the bar (`g<32-hex-guid>`, `<exe>:<uid>`,
    /// `{GUID}`, or `<exe>`). Empty by default: every tray icon stays in the overflow.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pinned: Vec<String>,
}

/// `calendar`: the calendar flyout.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct CalendarConfig {
    /// Extra clocks under the month, at most 4.
    pub zones: Vec<Zone>,
    /// The first day of the week. Missing: the locale's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_day: Option<Weekday>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Zone {
    /// An IANA time zone, e.g. `America/New_York`.
    pub zone: String,
    /// Missing: the city part of the zone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Weekday {
    Monday,
    Sunday,
    Saturday,
}

/// `audio`: the mixer flyout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct AudioConfig {
    /// No longer asked for: the sound panel always switches the output. Read so that older files
    /// still load.
    #[serde(skip_serializing)]
    pub switch_output: bool,
}

/// Checks the flyout sections of a parsed config.
pub fn validate(
    launcher: &LauncherConfig,
    tray: &TrayConfig,
    calendar: &CalendarConfig,
) -> Result<()> {
    if let Some(pins) = &launcher.pinned
        && pins.iter().any(|p| p.path.trim().is_empty())
    {
        bail!("launcher.pinned: every item needs a path");
    }
    if tray.pinned.iter().any(|p| p.trim().is_empty()) {
        bail!("tray.pinned: every item needs an identifier");
    }
    if calendar.zones.len() > 4 {
        bail!("calendar.zones: at most 4");
    }
    if calendar.zones.iter().any(|z| z.zone.trim().is_empty()) {
        bail!("calendar.zones: every zone needs a name");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::BarsConfig;

    #[test]
    fn the_flyout_sections_parse_with_defaults() {
        let config = BarsConfig::parse("{}").unwrap();
        assert!(config.launcher.win_key);
        assert_eq!(config.launcher.layout, LauncherLayout::Win11);
        assert_eq!(config.launcher.pinned, None);
        assert!(!config.tray.host);
        assert!(config.tray.pinned.is_empty());
        let default_json = serde_json::to_value(&config).unwrap();
        assert!(
            default_json["tray"].get("pinned").is_none(),
            "empty tray.pinned is omitted for backwards compatibility"
        );

        let config = BarsConfig::parse(
            r#"{ "launcher": { "winKey": false, "layout": "dashboard", "pinned": [ { "path": "a.exe" } ] },
                 "tray": { "host": true, "pinned": ["g6da68f0600f14e6e81587f1ffd4f9db9", "steam.exe:1"] },
                 "calendar": { "zones": [ { "zone": "Asia/Tokyo", "label": "Studio" } ], "firstDay": "sunday" },
                 "audio": { "switchOutput": true } }"#,
        )
        .unwrap();
        assert!(!config.launcher.win_key);
        assert_eq!(config.launcher.layout, LauncherLayout::Dashboard);
        assert!(config.tray.host);
        assert_eq!(
            config.tray.pinned,
            ["g6da68f0600f14e6e81587f1ffd4f9db9", "steam.exe:1"]
        );
        assert_eq!(config.calendar.first_day, Some(Weekday::Sunday));
        assert_eq!(config.calendar.zones[0].label.as_deref(), Some("Studio"));
        // The page gets camelCase keys.
        let json = serde_json::to_value(&config).unwrap();
        assert_eq!(json["launcher"]["winKey"], false);
        assert!(json["audio"].get("switchOutput").is_none());
    }

    #[test]
    fn bad_flyout_sections_are_refused() {
        for bad in [
            r#"{ "launcher": { "layout": "start10" } }"#,
            r#"{ "launcher": { "pinned": [ { "path": "" } ] } }"#,
            r#"{ "launcher": { "winkey": true } }"#,
            r#"{ "tray": { "host": "yes" } }"#,
            r#"{ "tray": { "pinned": [""] } }"#,
            r#"{ "calendar": { "zones": [ { "zone": "" } ] } }"#,
            r#"{ "calendar": { "zones": [ {"zone":"a"}, {"zone":"b"}, {"zone":"c"}, {"zone":"d"}, {"zone":"e"} ] } }"#,
            r#"{ "audio": { "policyConfig": true } }"#,
        ] {
            assert!(BarsConfig::parse(bad).is_err(), "accepted {bad}");
        }
    }
}
