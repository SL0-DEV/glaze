//! Serializable layout preferences and configurable Win-key shortcuts; no platform dependencies.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Center {
    #[default]
    Never,
    Always,
    OnOverflow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "action", content = "direction")]
pub enum Command {
    Focus(Direction),
    Move(Direction),
    FocusMonitor(Direction),
    MoveMonitor(Direction),
    Workspace(Direction),
    MoveWorkspace(Direction),
    CycleWidth,
    CycleHeight,
    FullWidth,
    Maximize,
    Center,
    Floating,
    FocusLayer,
    Tabbed,
    Consume,
    Expel,
    Overview,
}

/// The Windows key is implicit. Other modifiers must match exactly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub key: u16,
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub shift: bool,
    #[serde(default)]
    pub alt: bool,
    pub command: Command,
}

/// How the windows are arranged.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Style {
    /// By the person alone.
    #[default]
    Off,
    /// All of them share the screen.
    Share,
    /// Each keeps its width, in a row that goes on beside the screen.
    Scroll,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub style: Style,
    /// The parts of the screen that a key takes a window through.
    pub preset_widths: Vec<f64>,
    /// In a row, the part that a new window gets.
    pub default_width: f64,
    /// Room between windows, in px at 100 %. It is the one of `arrange.gap`.
    #[serde(skip)]
    pub gaps: f64,
    pub center_focused_column: Center,
    /// Programs that are left where they are, by the name of their file.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub float: Vec<String>,
    /// All the keys, if they aren't the usual ones.
    #[serde(skip_serializing_if = "is_usual")]
    pub keybindings: Vec<Binding>,
}

/// Win and an arrow go to the window on that side, with Shift the window goes there.
fn usual() -> Vec<Binding> {
    use Command::*;
    let mut keys = Vec::new();
    let mut add = |key: u16, shift: bool, command: Command| {
        keys.push(Binding { key, ctrl: false, shift, alt: false, command });
    };
    let arrows = [(0x25, Direction::Left), (0x27, Direction::Right), (0x26, Direction::Up), (0x28, Direction::Down)];
    for (key, direction) in arrows {
        add(key, false, Focus(direction));
        add(key, true, Move(direction));
    }
    // Page Up and Page Down.
    for (key, direction) in [(0x21, Direction::Up), (0x22, Direction::Down)] {
        add(key, false, Workspace(direction));
        add(key, true, MoveWorkspace(direction));
    }
    // Win+Z are Windows' own layouts, Win+T, Win+W and Win+F things of its taskbar.
    let letters =
        [(b'Z', CycleWidth, Some(CycleHeight)), (b'F', FullWidth, Some(Maximize)), (b'Y', Floating, Some(FocusLayer)), (b'T', Tabbed, None), (b'W', Overview, None)];
    for (key, command, shifted) in letters {
        add(key.into(), false, command);
        if let Some(command) = shifted {
            add(key.into(), true, command);
        }
    }
    keys
}

fn is_usual(keys: &Vec<Binding>) -> bool {
    *keys == usual()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            style: Style::Off,
            preset_widths: vec![1.0 / 3.0, 0.5, 2.0 / 3.0],
            default_width: 0.5,
            gaps: 0.0,
            center_focused_column: Center::Never,
            float: Vec::new(),
            keybindings: usual(),
        }
    }
}

impl Settings {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    /// The command of a key pressed with the Windows key and these modifiers.
    pub fn command(keys: &[Binding], key: u16, ctrl: bool, shift: bool, alt: bool) -> Option<Command> {
        keys.iter().find(|b| (b.key, b.ctrl, b.shift, b.alt) == (key, ctrl, shift, alt)).map(|b| b.command)
    }

    /// Reject invalid geometry and shortcuts the OS reserves or our launcher owns.
    pub fn validate(&self) -> Result<(), &'static str> {
        let widths = self.preset_widths.iter().chain([&self.default_width]);
        if self.preset_widths.is_empty()
            || self.preset_widths.len() > 16
            || widths.into_iter().any(|v| !v.is_finite() || !(0.05..=1.0).contains(v))
        {
            return Err("tiling: widths are parts of the screen, from 0.05 to 1");
        }
        if self.float.len() > 256 || self.float.iter().any(|exe| exe.is_empty() || exe.contains(['\\', '/'])) {
            return Err("tiling.float: names of programs' files, such as spotify.exe");
        }
        for (i, b) in self.keybindings.iter().enumerate() {
            // Win+L and Win+G, the Windows keys themselves, the panels' letters, and what Game Bar
            // has with Alt.
            let taken = matches!(b.key, 0 | 0x4C | 0x47 | 0x5B | 0x5C)
                || b.key > 255
                || (!b.ctrl && !b.shift && !b.alt && matches!(b.key, 0x41 | 0x4E | 0x45))
                || (b.alt && matches!(b.key, 0x2C | 0x42 | 0x44 | 0x47 | 0x4D | 0x50 | 0x52 | 0x54 | 0x57));
            if taken {
                return Err("tiling: a shortcut is one of Windows', Game Bar's or Glaze's own");
            }
            if Self::command(&self.keybindings[..i], b.key, b.ctrl, b.shift, b.alt).is_some() {
                return Err("tiling: a shortcut is there twice");
            }
        }
        Ok(())
    }
}
