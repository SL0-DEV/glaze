//! When the screen goes off and the PC sleeps, and what its buttons do, in the plan in use.
use crate::{
    admin,
    app::App,
    pages,
    setting::{Group, Kind, Setting},
    ui,
};
use anyhow::{Context, Result};
use glaze_app::{glaze_ui::icons::Icon, kit::Segmented};
use glaze_bars::{
    flyouts::{controls, quick::PowerMode},
    system,
};
use windows::{
    Win32::{
        Foundation::{HLOCAL, LocalFree},
        System::{Power::*, SystemServices::*},
    },
    core::GUID,
};

const MINUTES: [u32; 16] = [1, 2, 3, 5, 10, 15, 20, 25, 30, 45, 60, 120, 180, 240, 300, 0];
const MINUTE_NAMES: &[&str] = &[
    "1 minute", "2 minutes", "3 minutes", "5 minutes", "10 minutes", "15 minutes", "20 minutes", "25 minutes",
    "30 minutes", "45 minutes", "1 hour", "2 hours", "3 hours", "4 hours", "5 hours", "Never",
];
const PRESS: &[&str] = &["Does nothing", "Sleeps", "Hibernates", "Shuts down", "Turns the screen off"];
const SAVER: [u32; 6] = [0, 10, 20, 30, 50, 100];

pub const SERVICE_GROUPS: &str = "Run Windows’ services together";
pub const SERVICE_GROUPS_ABOUT: &str =
    "About 100 MB less memory and 30 fewer processes after a restart. Services that share a process also stop together when one fails.";

/// How long until something happens, by its place in the power plan.
macro_rules! after {
    ($id:literal, $label:literal, $words:literal, $supply:expr, $part:ident, $setting:ident) => {
        Setting {
            id: $id,
            label: $label,
            detail: "",
            words: $words,
            kind: Kind::Choice(
                MINUTE_NAMES,
                || plan($supply, &$part, &$setting).map(|seconds| after(seconds)),
                |at| set_plan($supply, &$part, &$setting, MINUTES[at] * 60),
            ),
        }
    };
}

pub const GROUPS: &[Group] = &[
    Group {
        title: "Screen and sleep",
        settings: &[
            after!("screen-off", "Turn off the screen after", "display timeout idle", Supply::Mains, GUID_VIDEO_SUBGROUP, GUID_VIDEO_POWERDOWN_TIMEOUT),
            after!("screen-off-battery", "On battery, turn it off after", "display timeout idle", Supply::Battery, GUID_VIDEO_SUBGROUP, GUID_VIDEO_POWERDOWN_TIMEOUT),
            after!("sleep", "Sleep after", "standby suspend idle", Supply::Mains, GUID_SLEEP_SUBGROUP, GUID_STANDBY_TIMEOUT),
            after!("sleep-battery", "On battery, sleep after", "standby suspend idle", Supply::Battery, GUID_SLEEP_SUBGROUP, GUID_STANDBY_TIMEOUT),
        ],
    },
    Group {
        title: "Buttons",
        settings: &[
            Setting {
                id: "power-button",
                label: "Pressing the power button",
                detail: "",
                words: "shut down sleep hibernate",
                kind: Kind::Choice(PRESS, || press(&GUID_POWERBUTTON_ACTION), |at| set_press(&GUID_POWERBUTTON_ACTION, at)),
            },
            Setting {
                id: "lid",
                label: "Closing the lid",
                detail: "",
                words: "laptop close sleep",
                kind: Kind::Choice(
                    PRESS,
                    || has(|caps| caps.LidPresent).then(|| press(&GUID_LIDCLOSE_ACTION)).flatten(),
                    |at| set_press(&GUID_LIDCLOSE_ACTION, at),
                ),
            },
        ],
    },
    Group {
        title: "Saving energy",
        settings: &[
            Setting {
                id: "energy-saver",
                label: "Save energy when the battery is under",
                detail: "Dims the screen and holds back work in the background.",
                words: "battery saver",
                kind: Kind::Choice(
                    &["Never", "10%", "20%", "30%", "50%", "Always"],
                    || {
                        plan(Supply::Battery, &GUID_ENERGY_SAVER_SUBGROUP, &GUID_ENERGY_SAVER_BATTERY_THRESHOLD)
                            .map(|percent| pages::nearest(&SAVER, percent))
                    },
                    |at| {
                        set_plan(
                            Supply::Battery,
                            &GUID_ENERGY_SAVER_SUBGROUP,
                            &GUID_ENERGY_SAVER_BATTERY_THRESHOLD,
                            SAVER[at],
                        )
                    },
                ),
            },
        ],
    },
    Group {
        title: "Starting up",
        settings: &[
            Setting {
                id: "fast-startup",
                label: "Fast startup",
                detail: "Shutting down keeps part of Windows on disk, so it starts sooner. Off, shutting down is a real one.",
                words: "hybrid boot hiberboot",
                kind: Kind::Switch(
                    || has(|caps| caps.HiberFilePresent).then(|| admin::FAST_STARTUP.read()),
                    |on| admin::FAST_STARTUP.write(on),
                ),
            },
            Setting {
                id: "service-groups",
                label: SERVICE_GROUPS,
                detail: SERVICE_GROUPS_ABOUT,
                words: "svchost services memory processes ram group split",
                kind: Kind::Switch(|| Some(admin::SERVICE_GROUPS.read()), |on| admin::SERVICE_GROUPS.write(on)),
            },
        ],
    },
];

#[derive(Clone, Copy, PartialEq)]
enum Supply {
    Mains,
    Battery,
}

/// Seconds, as a place in [`MINUTES`]; zero is never.
fn after(seconds: u32) -> usize {
    if seconds == 0 { MINUTES.len() - 1 } else { pages::nearest(&MINUTES[..MINUTES.len() - 1], seconds.div_ceil(60)) }
}

fn scheme() -> Option<GUID> {
    let mut scheme = std::ptr::null_mut();
    // SAFETY: Windows allocates the GUID; it is copied, then freed as documented.
    unsafe {
        PowerGetActiveScheme(None, &mut scheme).ok().ok()?;
        let id = *scheme;
        LocalFree(Some(HLOCAL(scheme.cast())));
        Some(id)
    }
}

fn plan(supply: Supply, part: &GUID, setting: &GUID) -> Option<u32> {
    if supply == Supply::Battery && system::battery().is_none() {
        return None;
    }
    let (scheme, mut value) = (scheme()?, 0);
    // SAFETY: every GUID and the out value outlive the calls.
    let done = unsafe {
        match supply {
            Supply::Mains => PowerReadACValueIndex(None, Some(&scheme), Some(part), Some(setting), &mut value).0,
            Supply::Battery => PowerReadDCValueIndex(None, Some(&scheme), Some(part), Some(setting), &mut value),
        }
    };
    (done == 0).then_some(value)
}

fn set_plan(supply: Supply, part: &GUID, setting: &GUID, value: u32) -> Result<()> {
    let scheme = scheme().context("Windows did not say which power plan is in use")?;
    // SAFETY: as in `plan`. Making the plan active again applies the change.
    unsafe {
        let done = match supply {
            Supply::Mains => PowerWriteACValueIndex(None, &scheme, Some(part), Some(setting), value).0,
            Supply::Battery => PowerWriteDCValueIndex(None, &scheme, Some(part), Some(setting), value),
        };
        windows::Win32::Foundation::WIN32_ERROR(done).ok().context("Windows did not save this")?;
        PowerSetActiveScheme(None, Some(&scheme)).ok().context("Windows did not apply this")
    }
}

fn press(button: &GUID) -> Option<usize> {
    plan(Supply::Mains, &GUID_SYSTEM_BUTTON_SUBGROUP, button).map(|does| does as usize)
}
/// The same on battery: a button that does something else there surprises people.
fn set_press(button: &GUID, does: usize) -> Result<()> {
    for supply in [Supply::Mains, Supply::Battery] {
        set_plan(supply, &GUID_SYSTEM_BUTTON_SUBGROUP, button, does as u32)?;
    }
    Ok(())
}

fn has(part: impl Fn(&SYSTEM_POWER_CAPABILITIES) -> bool) -> bool {
    let mut caps = SYSTEM_POWER_CAPABILITIES::default();
    // SAFETY: the structure outlives the call.
    (unsafe { GetPwrCapabilities(&mut caps) }) && part(&caps)
}

const MODES: [(PowerMode, &str); 3] = [
    (PowerMode::Efficiency, "Save energy"),
    (PowerMode::Balanced, "Balanced"),
    (PowerMode::Performance, "Full speed"),
];

pub fn load(app: &mut App) {
    app.read("controls", controls::read, |app, now| app.state.controls = Some(now));
}

pub fn view(app: &App) -> Vec<ui::V> {
    let mut top = Vec::new();
    if let Some(battery) = system::battery() {
        let state = if battery.charging { "Charging" } else { "On battery" };
        top.push(
            ui::Row::new("Battery")
                .detail(state)
                .icon(if battery.charging { Icon::Charging } else { Icon::Battery(battery.percent as u8) })
                .fact(app, format!("{}%", battery.percent)),
        );
    }
    if let Some(mode) = app.state.controls.as_ref().and_then(|now| now.power) {
        let at = MODES.iter().position(|(own, _)| *own == mode).unwrap_or(1);
        let pick = Segmented::new("Power mode", MODES.map(|(_, name)| name), at)
            .key(ui::control("Power mode"))
            .on_change(|app: &mut App, at| {
                let mode = MODES[at].0;
                if let Some(now) = &mut app.state.controls {
                    now.power = Some(mode);
                }
                app.change("power mode", move || controls::set_power_mode(mode).map_err(anyhow::Error::msg));
            })
            .build();
        top.push(
            ui::Row::new("Power mode")
                .below(pick)
                .plain(app),
        );
    }
    let mut parts = Vec::from_iter(ui::group("", top));
    parts.extend(ui::groups(app, GROUPS));
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_show_as_the_nearest_choice() {
        assert_eq!(MINUTES[after(600)], 10);
        assert_eq!(MINUTE_NAMES[after(0)], "Never");
        assert_eq!(MINUTES[after(59)], 1);
        assert_eq!(MINUTES[after(8 * 3600)], 300, "longer than any choice");
    }
}
