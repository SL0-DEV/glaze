//! Why every screen is paused at once ("held"), and how the reasons combine.
//!
//! Pure data, no Win32: the OS reports [`Fact`]s, the user's [`Config`]
//! decides which facts matter, and [`Holds::reasons`] combines both. Any one
//! reason holds the wallpaper at zero CPU/GPU.

use std::fmt;

use glaze_config::Config;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// Paused from the tray or studio.
    User,
    Battery,
    DisplayOff,
    Locked,
    /// A fullscreen app or game is in front; it gets the whole GPU.
    Fullscreen,
    /// Core's game signal is on (`engine.during_games: pause`, docs/system.md "Games"). Unlike the
    /// others it also releases the drawing after a while, covered or not.
    Game,
}

impl Reason {
    const ALL: [Self; 6] = [
        Self::User,
        Self::Battery,
        Self::DisplayOff,
        Self::Locked,
        Self::Fullscreen,
        Self::Game,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::User => "paused by user",
            Self::Battery => "on battery",
            Self::DisplayOff => "display off",
            Self::Locked => "session locked",
            Self::Fullscreen => "fullscreen app in front",
            Self::Game => "game running",
        }
    }
}

/// A set of [`Reason`]s.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HoldReasons(u8);

impl HoldReasons {
    const ALL_BITS: u8 = (1 << 6) - 1;

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn bits(self) -> u8 {
        self.0
    }

    pub const fn from_bits(bits: u8) -> Self {
        Self(bits & Self::ALL_BITS)
    }

    pub const fn contains(self, reason: Reason) -> bool {
        self.0 & (1 << reason as u8) != 0
    }

    pub const fn with(mut self, reason: Reason, on: bool) -> Self {
        if on {
            self.0 |= 1 << reason as u8;
        } else {
            self.0 &= !(1 << reason as u8);
        }
        self
    }

    /// Returns the single active reason when exactly one hold reason is set.
    pub const fn single(self) -> Option<Reason> {
        if self.0.count_ones() != 1 {
            return None;
        }
        match self.0.trailing_zeros() {
            0 => Some(Reason::User),
            1 => Some(Reason::Battery),
            2 => Some(Reason::DisplayOff),
            3 => Some(Reason::Locked),
            4 => Some(Reason::Fullscreen),
            5 => Some(Reason::Game),
            _ => None,
        }
    }
}

/// Named pagefile-backed shared-memory section carrying [`WallpaperStatus`] from
/// `glaze-wallpaper` to `glaze-studio`. Kernel-backed RAM only: no disk or network I/O,
/// and destroyed automatically once the engine exits and no reader holds a handle.
pub const WALLPAPER_STATUS_NAME: &str = "Local\\glaze.wallpaper.status.v1";

/// Versioned header word (`version << 32 | magic "WPST"`) validated before reading the payload.
pub const WALLPAPER_STATUS_HEADER: u64 = (1u64 << 32) | 0x5453_5057;

/// Non-hold runtime states that pause or stop wallpaper rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StatusFlags(u8);

impl StatusFlags {
    /// Every managed screen is covered by another window (or minimized in dev mode).
    pub const COVERED: Self = Self(1 << 0);
    /// Waiting for a lost or removed GPU device to recover.
    pub const GPU_LOST: Self = Self(1 << 1);
    /// Waiting for the Windows desktop host (Explorer) to return.
    pub const DESKTOP_LOST: Self = Self(1 << 2);
    /// Engine is shutting down or stopped drawing.
    pub const STOPPED: Self = Self(1 << 3);
    /// Drawing resources are released while hidden over the static snapshot.
    pub const RELEASED: Self = Self(1 << 4);
    /// No active displays are available during a monitor topology switch.
    pub const DISPLAY_UNAVAILABLE: Self = Self(1 << 5);

    const ALL_BITS: u8 = (1 << 6) - 1;

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn bits(self) -> u8 {
        self.0
    }

    pub const fn from_bits(bits: u8) -> Self {
        Self(bits & Self::ALL_BITS)
    }

    pub const fn contains(self, flag: Self) -> bool {
        self.0 & flag.0 != 0
    }

    pub const fn with(mut self, flag: Self, on: bool) -> Self {
        if on {
            self.0 |= flag.0;
        } else {
            self.0 &= !flag.0;
        }
        self
    }
}

/// Authoritative playback status published by `glaze-wallpaper` on state transitions.
///
/// Packs cleanly into a single 64-bit atomic word (`encode`/`decode`) so cross-process reads
/// are lock-free and tear-free. Including `pid` rejects any stale value across restarts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WallpaperStatus {
    /// Process ID of the publishing `glaze-wallpaper.exe`.
    pub pid: u32,
    /// Active hold reasons (user, battery, display off, locked, fullscreen, game).
    pub reasons: HoldReasons,
    /// Non-hold runtime states (covered, GPU/desktop/display recovery, stopped, released).
    pub flags: StatusFlags,
    /// Total screens managed by the engine (saturated to `u8::MAX`).
    pub screens_total: u8,
    /// Currently visible (uncovered) screens (saturated to `u8::MAX`).
    pub screens_visible: u8,
}

impl WallpaperStatus {
    /// Encodes all fields into a single tear-free 64-bit word.
    pub const fn encode(self) -> u64 {
        (self.pid as u64)
            | ((self.reasons.bits() as u64) << 32)
            | ((self.flags.bits() as u64) << 40)
            | ((self.screens_total as u64) << 48)
            | ((self.screens_visible as u64) << 56)
    }

    /// Decodes a 64-bit word back into a status; returns `None` when uninitialized (`pid == 0`).
    pub const fn decode(raw: u64) -> Option<Self> {
        let pid = raw as u32;
        if pid == 0 {
            return None;
        }
        Some(Self {
            pid,
            reasons: HoldReasons::from_bits((raw >> 32) as u8),
            flags: StatusFlags::from_bits((raw >> 40) as u8),
            screens_total: (raw >> 48) as u8,
            screens_visible: (raw >> 56) as u8,
        })
    }

    pub const fn with_reason(mut self, reason: Reason, on: bool) -> Self {
        self.reasons = self.reasons.with(reason, on);
        self
    }

    pub const fn is_stopped(self) -> bool {
        self.flags.contains(StatusFlags::STOPPED)
    }

    pub const fn is_recovering_gpu(self) -> bool {
        self.flags.contains(StatusFlags::GPU_LOST)
    }

    pub const fn is_waiting_desktop(self) -> bool {
        self.flags.contains(StatusFlags::DESKTOP_LOST)
    }

    pub const fn is_display_unavailable(self) -> bool {
        self.flags.contains(StatusFlags::DISPLAY_UNAVAILABLE)
    }

    pub const fn is_covered(self) -> bool {
        self.flags.contains(StatusFlags::COVERED)
    }

    pub const fn is_paused(self) -> bool {
        !self.reasons.is_empty() || self.is_covered()
    }

    pub const fn is_playing(self) -> bool {
        !self.is_stopped()
            && !self.is_recovering_gpu()
            && !self.is_waiting_desktop()
            && !self.is_display_unavailable()
            && !self.is_paused()
    }

    /// Short description of why playback is currently paused, if it is.
    pub fn pause_reason_text(self) -> Option<String> {
        if !self.reasons.is_empty() {
            Some(self.reasons.to_string())
        } else if self.is_covered() {
            Some("hidden behind windows".into())
        } else {
            None
        }
    }
}

impl fmt::Display for HoldReasons {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut labels = Reason::ALL
            .into_iter()
            .filter(|r| self.contains(*r))
            .map(Reason::label);
        match labels.next() {
            None => f.write_str("nothing"),
            Some(first) => {
                f.write_str(first)?;
                labels.try_for_each(|label| write!(f, ", {label}"))
            }
        }
    }
}

/// A system condition the OS notifies us about. Travels from the window
/// procedure to the main loop as a thread message (see [`WM_FACT`](crate::WM_FACT)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fact {
    OnBattery,
    DisplayOff,
    SessionLocked,
}

impl Fact {
    const ALL: [Self; 3] = [Self::OnBattery, Self::DisplayOff, Self::SessionLocked];

    pub fn to_wparam(self) -> usize {
        self as usize
    }

    pub fn from_wparam(wparam: usize) -> Option<Self> {
        Self::ALL.get(wparam).copied()
    }
}

/// The user's settings plus everything observed about the system.
#[derive(Debug, Default)]
pub struct Holds {
    paused: bool,
    pause_on_battery: bool,
    pause_on_fullscreen: bool,
    pause_during_games: bool,
    on_battery: bool,
    display_off: bool,
    locked: bool,
    fullscreen: bool,
    game: bool,
}

impl Holds {
    /// Takes the settings from a (new) config.
    pub fn apply(&mut self, config: &Config) {
        self.paused = config.paused;
        self.pause_on_battery = config.pause_on_battery;
        self.pause_on_fullscreen = config.pause_on_fullscreen;
        self.pause_during_games = config.engine.during_games == glaze_config::DuringGames::Pause;
    }

    pub fn set(&mut self, fact: Fact, value: bool) {
        match fact {
            Fact::OnBattery => self.on_battery = value,
            Fact::DisplayOff => self.display_off = value,
            Fact::SessionLocked => self.locked = value,
        }
    }

    pub fn set_fullscreen(&mut self, value: bool) {
        self.fullscreen = value;
    }

    /// Core's game signal (docs/system.md, "Games").
    pub fn set_game(&mut self, value: bool) {
        self.game = value;
    }

    /// Whether core's game signal is worth following at all.
    pub fn wants_game(&self) -> bool {
        self.pause_during_games
    }

    /// Whether fullscreen detection is worth running at all.
    pub fn wants_fullscreen(&self) -> bool {
        self.pause_on_fullscreen
    }

    pub fn reasons(&self) -> HoldReasons {
        HoldReasons::default()
            .with(Reason::User, self.paused)
            .with(Reason::Battery, self.pause_on_battery && self.on_battery)
            .with(Reason::DisplayOff, self.display_off)
            .with(Reason::Locked, self.locked)
            .with(
                Reason::Fullscreen,
                self.pause_on_fullscreen && self.fullscreen,
            )
            .with(Reason::Game, self.pause_during_games && self.game)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn holds(config: Config) -> Holds {
        let mut holds = Holds::default();
        holds.apply(&config);
        holds
    }

    #[test]
    fn nothing_held_by_default() {
        assert!(holds(Config::default()).reasons().is_empty());
    }

    #[test]
    fn reasons_combine() {
        let mut holds = holds(Config::default());
        holds.set(Fact::OnBattery, true);
        holds.set_fullscreen(true);
        let reasons = holds.reasons();
        assert!(reasons.contains(Reason::Battery) && reasons.contains(Reason::Fullscreen));
        assert!(!reasons.contains(Reason::User));
        assert_eq!(reasons.to_string(), "on battery, fullscreen app in front");

        // Dropping one reason keeps the other.
        holds.set(Fact::OnBattery, false);
        assert_eq!(holds.reasons().to_string(), "fullscreen app in front");
    }

    #[test]
    fn settings_gate_battery_and_fullscreen_but_not_the_rest() {
        let mut holds = holds(Config {
            pause_on_battery: false,
            pause_on_fullscreen: false,
            ..Config::default()
        });
        holds.set(Fact::OnBattery, true);
        holds.set_fullscreen(true);
        assert!(holds.reasons().is_empty());

        holds.set(Fact::DisplayOff, true);
        holds.set(Fact::SessionLocked, true);
        assert!(holds.reasons().contains(Reason::DisplayOff));
        assert!(holds.reasons().contains(Reason::Locked));
    }

    #[test]
    fn config_changes_take_effect_on_apply() {
        let mut holds = holds(Config::default());
        holds.set_fullscreen(true);
        assert!(holds.reasons().contains(Reason::Fullscreen));
        holds.apply(&Config {
            paused: true,
            pause_on_fullscreen: false,
            ..Config::default()
        });
        assert_eq!(holds.reasons().to_string(), "paused by user");
    }

    #[test]
    fn a_game_holds_unless_kept() {
        let mut holds = holds(Config::default());
        assert!(holds.wants_game());
        holds.set_game(true);
        assert_eq!(holds.reasons().to_string(), "game running");
        let mut keep = Config::default();
        keep.engine.during_games = glaze_config::DuringGames::Keep;
        holds.apply(&keep);
        assert!(!holds.wants_game() && holds.reasons().is_empty());
    }

    #[test]
    fn facts_round_trip_through_wparam() {
        for fact in Fact::ALL {
            assert_eq!(Fact::from_wparam(fact.to_wparam()), Some(fact));
        }
        assert_eq!(Fact::from_wparam(99), None);
    }

    #[test]
    fn wallpaper_status_round_trips_and_masks_unknown_bits() {
        let status = WallpaperStatus {
            pid: 4242,
            reasons: HoldReasons::default()
                .with(Reason::Battery, true)
                .with(Reason::Game, true),
            flags: StatusFlags::default()
                .with(StatusFlags::COVERED, true)
                .with(StatusFlags::RELEASED, true),
            screens_total: 2,
            screens_visible: 0,
        };
        let encoded = status.encode();
        assert_eq!(WallpaperStatus::decode(encoded), Some(status));
        assert_eq!(WallpaperStatus::decode(0), None);
        // Unknown high bits in reasons/flags are masked off safely.
        let noisy = encoded | (0b1100_0000u64 << 32) | (0b1100_0000u64 << 40);
        assert_eq!(WallpaperStatus::decode(noisy), Some(status));
    }

    #[test]
    fn wallpaper_status_classifies_playing_paused_and_stopped_states() {
        let playing = WallpaperStatus {
            pid: 100,
            screens_total: 2,
            screens_visible: 1,
            ..Default::default()
        };
        assert!(playing.is_playing());
        assert!(!playing.is_paused());
        assert_eq!(playing.pause_reason_text(), None);

        let covered = WallpaperStatus {
            pid: 100,
            flags: StatusFlags::COVERED,
            screens_total: 1,
            screens_visible: 0,
            ..Default::default()
        };
        assert!(!covered.is_playing());
        assert!(covered.is_paused());
        assert_eq!(
            covered.pause_reason_text().as_deref(),
            Some("hidden behind windows")
        );

        let battery_game = WallpaperStatus {
            pid: 100,
            reasons: HoldReasons::default()
                .with(Reason::Battery, true)
                .with(Reason::Game, true),
            flags: StatusFlags::COVERED,
            ..Default::default()
        };
        assert_eq!(battery_game.reasons.single(), None);
        assert_eq!(
            battery_game.pause_reason_text().as_deref(),
            Some("on battery, game running")
        );

        let single_display = WallpaperStatus {
            pid: 100,
            reasons: HoldReasons::default().with(Reason::DisplayOff, true),
            ..Default::default()
        };
        assert_eq!(single_display.reasons.single(), Some(Reason::DisplayOff));
        assert_eq!(
            single_display.pause_reason_text().as_deref(),
            Some("display off")
        );

        for flag in [
            StatusFlags::STOPPED,
            StatusFlags::GPU_LOST,
            StatusFlags::DESKTOP_LOST,
            StatusFlags::DISPLAY_UNAVAILABLE,
        ] {
            let s = WallpaperStatus {
                pid: 100,
                flags: flag,
                ..Default::default()
            };
            assert!(!s.is_playing());
        }
    }
}
