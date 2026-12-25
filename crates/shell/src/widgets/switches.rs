//! What Quick toggles switches, read and changed on a lane of its own, so a click never waits
//! behind another widget's download. The state shown is the one Windows reports, as in Control
//! Center (`flyouts/quick.rs`), whose functions these are.
use glaze_bars::audio;
use glaze_bars::flyouts::controls;
use glaze_bars::flyouts::quick::RadioKind;
use glaze_bars::flyouts::toggles::Toggle;
use windows::Devices::Radios::{Radio, RadioAccessStatus};
use windows_future::IAsyncOperation;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    Radio(RadioKind),
    Toggle(Toggle),
    /// The default output: on while it isn't muted.
    Sound,
}

impl Switch {
    /// The one behind tile `key` of [`TOGGLES`](super::views::TOGGLES). The other tiles open
    /// their flyout.
    pub fn of(key: &str) -> Option<Self> {
        Some(match key {
            "wifi" => Self::Radio(RadioKind::Wifi),
            "bluetooth" => Self::Radio(RadioKind::Bluetooth),
            "focus" => Self::Toggle(Toggle::Dnd),
            "airplane" => Self::Toggle(Toggle::Airplane),
            "nightlight" => Self::Toggle(Toggle::NightLight),
            "sound" => Self::Sound,
            _ => return None,
        })
    }
}

/// What Windows reports.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Switches {
    pub controls: controls::State,
    pub sound: Option<bool>,
}

impl Switches {
    /// `None` where this PC has nothing to switch.
    pub fn on(&self, switch: Switch) -> Option<bool> {
        match switch {
            Switch::Radio(kind) => self.controls.radio(kind),
            Switch::Toggle(Toggle::Dnd) => self.controls.dnd,
            Switch::Toggle(Toggle::Airplane) => self.controls.airplane,
            Switch::Toggle(Toggle::NightLight) => self.controls.night_light,
            Switch::Sound => self.sound,
        }
    }
}

/// A switch to turn on or off.
pub struct Change {
    switch: Switch,
    on: bool,
    access: Option<windows::core::Result<IAsyncOperation<RadioAccessStatus>>>,
}

impl Change {
    /// Made on the UI thread, which is where Windows wants to be asked about radios.
    pub fn new(switch: Switch, on: bool) -> Self {
        let access = matches!(switch, Switch::Radio(_)).then(Radio::RequestAccessAsync);
        Self { switch, on, access }
    }

    fn make(self) -> Result<(), String> {
        let on = self.on;
        match (self.switch, self.access) {
            (Switch::Radio(kind), Some(access)) => {
                let access = access.and_then(|asked| asked.join()).map_err(|e| e.to_string())?;
                controls::set_radio(kind, on, access)
            }
            (Switch::Radio(_), None) => Ok(()),
            (Switch::Toggle(toggle), _) => toggle.set(on),
            (Switch::Sound, _) if audio::playing(Some(on)) == Some(on) => Ok(()),
            (Switch::Sound, _) => Err(format!("Windows kept the sound {}", if on { "off" } else { "on" })),
        }
    }
}

/// Runs on the lane: makes `change`, then reads everything back.
pub fn run(change: Option<Change>) -> (Switches, Option<String>) {
    let error = change.and_then(|change| change.make().err());
    (Switches { controls: controls::read(), sound: audio::playing(None) }, error)
}
