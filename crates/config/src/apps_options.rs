//! Choices for Glaze's own apps: what is shared with the developers, how screenshots are taken, who may help,
//! and the silly one.

use serde::{Deserialize, Serialize};

/// What this user agreed to share. `None` means nobody has asked yet, and it is always read as
/// "no": nothing is collected, stored or sent before an explicit yes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PrivacyConfig {
    /// Which features are used, and how the displays are arranged.
    pub usage: Option<bool>,
    /// Crashes, errors, and rendering or display problems.
    pub errors: Option<bool>,
}

impl PrivacyConfig {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    /// The consent prompt is still owed.
    pub fn unanswered(&self) -> bool {
        self.usage.is_none() && self.errors.is_none()
    }

    pub fn shares_usage(&self) -> bool {
        self.usage == Some(true)
    }

    pub fn shares_errors(&self) -> bool {
        self.errors == Some(true)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CaptureConfig {
    /// Print Screen and Win+Shift+S open Glaze Capture instead of the Snipping Tool.
    pub shortcuts: bool,
    /// Put each capture on the clipboard.
    pub copy: bool,
    /// Also save each capture as a PNG.
    pub save: bool,
    /// Where they go: `Pictures\Screenshots` when unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    pub cursor: bool,
    /// Also put each saved one on the shelf (`crate::shelf`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub shelf: bool,
    /// Draw on each one before it is kept: Capture remembers the last choice here.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub markup: bool,
    /// Words in pictures are read by Glaze's own reader, fetched when it is first wanted
    /// (docs/reading.md), instead of Windows'. In every app, not just here.
    #[serde(skip_serializing_if = "Clone::clone")]
    pub reader: bool,
    #[serde(skip_serializing_if = "RecordingConfig::is_default")]
    pub recording: RecordingConfig,
}

/// What goes into a screen recording. The switches beside a new recording start this way, and
/// keep the last choice here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RecordingConfig {
    /// What the PC plays.
    pub sound: bool,
    /// Nobody's voice is recorded before they switch it on.
    pub mic: bool,
    pub pointer: bool,
    /// Also save the first 15 seconds as a GIF.
    pub gif: bool,
}

impl Default for RecordingConfig {
    fn default() -> Self {
        Self {
            sound: true,
            mic: false,
            pointer: true,
            gif: false,
        }
    }
}

impl RecordingConfig {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            shortcuts: false,
            copy: true,
            save: true,
            folder: None,
            cursor: false,
            shelf: false,
            markup: false,
            reader: true,
            recording: RecordingConfig::default(),
        }
    }
}

impl CaptureConfig {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FunConfig {
    /// Everything jiggles.
    pub booby_mode: bool,
    /// With a boing.
    pub booby_sound: bool,
}

impl Default for FunConfig {
    fn default() -> Self {
        Self {
            booby_mode: false,
            booby_sound: true,
        }
    }
}

impl FunConfig {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

/// Who answers when an app offers help with something. Off until the person chooses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssistantProvider {
    #[default]
    Off,
    /// Claude, with the person's own API key (kept by Windows, never in this file).
    Claude,
    /// A model on this PC, through Ollama.
    Local,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AssistantConfig {
    pub provider: AssistantProvider,
    /// The provider's own model name; its best one when unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

impl AssistantConfig {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

/// The person's own agents (Claude Code, Codex…), which use Glaze through `glaze-ctl`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentsConfig {
    /// Ask before one moves files to the Recycle Bin or ends a program.
    pub ask: bool,
}

impl Default for AgentsConfig {
    fn default() -> Self {
        Self { ask: true }
    }
}

impl AgentsConfig {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}
