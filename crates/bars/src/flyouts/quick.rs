//! Quick settings (docs/bars.md, "Flyouts" → "Quick settings"), on the `quick` lane:
//!
//! - **Radios**: Wi-Fi and Bluetooth on/off through `Windows.Devices.Radios` (documented; the
//!   user may be asked for consent, and policy may forbid it).
//! - **Brightness**: every screen's ([`Lights`]). Asking a monitor over its cable takes tens of
//!   milliseconds, which is why this is a lane.
//! - **Power mode**: the Settings slider's overlay schemes (`PowerGetEffectiveOverlayScheme`,
//!   `PowerSetActiveOverlayScheme` from powrprof.dll; not in the SDK headers).
//! - **Battery saver** (read; Settings turns it on), **do not disturb** and **focus** (read:
//!   writing them has no documented API).

use serde::{Deserialize, Serialize};
use windows::Devices::Radios::{Radio, RadioKind as WinRadioKind, RadioState};
use windows::UI::Notifications::{ToastNotificationManager, ToastNotificationMode};
use windows::UI::Shell::FocusSessionManager;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::core::GUID;

use super::lights::{self, Light, Lights};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RadioKind {
    Wifi,
    Bluetooth,
    Cellular,
}

impl RadioKind {
    fn of(kind: WinRadioKind) -> Option<Self> {
        match kind {
            WinRadioKind::WiFi => Some(Self::Wifi),
            WinRadioKind::Bluetooth => Some(Self::Bluetooth),
            WinRadioKind::MobileBroadband => Some(Self::Cellular),
            _ => None,
        }
    }
}

/// The power mode slider's three positions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PowerMode {
    Efficiency,
    Balanced,
    Performance,
}

const EFFICIENCY: GUID = GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a);
const BALANCED: GUID = GUID::from_u128(0);
const PERFORMANCE: GUID = GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238);
/// Windows 10's "better performance", which Windows 11 shows as balanced.
const BETTER_PERFORMANCE: GUID = GUID::from_u128(0x3af9b8d9_7c97_431d_ad78_34a8bfea439f);

impl PowerMode {
    pub fn from_overlay(guid: GUID) -> Option<Self> {
        match guid {
            EFFICIENCY => Some(Self::Efficiency),
            BALANCED | BETTER_PERFORMANCE => Some(Self::Balanced),
            PERFORMANCE => Some(Self::Performance),
            _ => None,
        }
    }

    pub fn overlay(self) -> GUID {
        match self {
            Self::Efficiency => EFFICIENCY,
            Self::Balanced => BALANCED,
            Self::Performance => PERFORMANCE,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RadioInfo {
    pub kind: RadioKind,
    pub name: String,
    pub on: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Dnd {
    /// Every notification shows.
    Off,
    /// Priority only.
    Priority,
    /// Alarms only.
    Alarms,
}

/// The quick settings, as the flyout shows them. Missing parts aren't available here.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Quick {
    pub radios: Vec<RadioInfo>,
    /// The screens whose brightness can be changed.
    pub lights: Vec<Light>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub power: Option<PowerMode>,
    /// Battery saver, on machines with a battery.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saver: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dnd: Option<Dnd>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focus: Option<bool>,
}

/// The lane's state.
pub struct QuickLane {
    pub lights: Lights,
}

impl QuickLane {
    /// Runs on the lane: COM (MTA: WinRT radios and WMI are fine there).
    pub fn new() -> Self {
        // SAFETY: COM for this thread, kept for its life.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self { lights: Lights::new() }
    }

    pub fn read(&mut self) -> Quick {
        Quick {
            radios: radios()
                .into_iter()
                .filter_map(|radio| {
                    Some(RadioInfo {
                        kind: RadioKind::of(radio.Kind().ok()?)?,
                        name: radio.Name().map(|n| n.to_string()).unwrap_or_default(),
                        on: radio.State().ok()? == RadioState::On,
                    })
                })
                .collect(),
            lights: self.lights.read(),
            power: power_mode(),
            saver: battery_saver(),
            dnd: ToastNotificationManager::GetDefault()
                .and_then(|m| m.NotificationMode())
                .ok()
                .map(|mode| match mode {
                    ToastNotificationMode::PriorityOnly => Dnd::Priority,
                    ToastNotificationMode::AlarmsOnly => Dnd::Alarms,
                    _ => Dnd::Off,
                }),
            focus: FocusSessionManager::IsSupported()
                .ok()
                .filter(|&supported| supported)
                .and_then(|_| FocusSessionManager::GetDefault().ok())
                .and_then(|m| m.IsFocusActive().ok()),
        }
    }

    pub fn set_radio(&self, kind: RadioKind, on: bool) -> Result<(), String> {
        match Radio::RequestAccessAsync().and_then(|op| op.join()) {
            Ok(windows::Devices::Radios::RadioAccessStatus::Allowed) => {}
            Ok(status) => return Err(format!("radio access: {status:?}")),
            Err(e) => return Err(e.to_string()),
        }
        let state = if on { RadioState::On } else { RadioState::Off };
        let mut found = false;
        for radio in radios() {
            if radio.Kind().ok().and_then(RadioKind::of) == Some(kind) {
                found = true;
                let status = radio
                    .SetStateAsync(state)
                    .and_then(|op| op.join())
                    .map_err(|e| e.to_string())?;
                if status != windows::Devices::Radios::RadioAccessStatus::Allowed {
                    return Err(format!("radio: {status:?}"));
                }
            }
        }
        if found {
            Ok(())
        } else {
            Err(format!("no {kind:?} radio"))
        }
    }

    /// Moves every screen together ([`lights::linked`]).
    pub fn set_brightness(&mut self, level: u32) -> Result<(), String> {
        let now = self.lights.known();
        self.lights.set(&lights::linked(&now, level))
    }
}

fn radios() -> Vec<Radio> {
    Radio::GetRadiosAsync()
        .and_then(|op| op.join())
        .map(|list| list.into_iter().collect())
        .unwrap_or_default()
}

fn power_mode() -> Option<PowerMode> {
    windows_core::link!("powrprof.dll" "system" fn PowerGetEffectiveOverlayScheme(effectiveoverlaypolicyguid: *mut GUID) -> u32);
    let mut guid = GUID::default();
    // SAFETY: an out-pointer valid for the call.
    let status = unsafe { PowerGetEffectiveOverlayScheme(&mut guid) };
    (status == 0)
        .then(|| PowerMode::from_overlay(guid))
        .flatten()
}

pub fn set_power_mode(mode: PowerMode) -> Result<(), String> {
    windows_core::link!("powrprof.dll" "system" fn PowerSetActiveOverlayScheme(overlayschemeguid: GUID) -> u32);
    // SAFETY: a plain call with a GUID by value.
    match unsafe { PowerSetActiveOverlayScheme(mode.overlay()) } {
        0 => Ok(()),
        status => Err(format!("PowerSetActiveOverlayScheme: error {status}")),
    }
}

fn battery_saver() -> Option<bool> {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: `status` outlives the call.
    unsafe { GetSystemPowerStatus(&mut status) }.ok()?;
    // No battery (128) or unknown (255): nothing to save.
    let battery = status.BatteryFlag & 128 == 0 && status.BatteryFlag != 255;
    battery.then_some(status.SystemStatusFlag == 1)
}


impl Default for QuickLane {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_modes_map_to_the_settings_slider() {
        for mode in [
            PowerMode::Efficiency,
            PowerMode::Balanced,
            PowerMode::Performance,
        ] {
            assert_eq!(PowerMode::from_overlay(mode.overlay()), Some(mode));
        }
        assert_eq!(
            PowerMode::from_overlay(BETTER_PERFORMANCE),
            Some(PowerMode::Balanced)
        );
        assert_eq!(PowerMode::from_overlay(GUID::from_u128(7)), None);
    }
}
