//! The clock, where this PC is, and how dates are written.
use crate::{
    admin,
    app::App,
    reg::{self, Hive},
    setting::{Group, Kind, Setting},
    spi, ui,
};
use anyhow::{Context, Result};
use glaze_app::{glaze_ui::icons::Icon, kit::TextField, when};
use glaze_bars::clock;
use std::time::SystemTime;
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, LPARAM, LUID},
        Globalization::*,
        Security::{
            AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, SE_TIME_ZONE_NAME,
            TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
        },
        System::{
            Threading::{GetCurrentProcess, OpenProcessToken},
            Time::{
                DYNAMIC_TIME_ZONE_INFORMATION, EnumDynamicTimeZoneInformation, GetDynamicTimeZoneInformation,
                SetDynamicTimeZoneInformation,
            },
        },
    },
    core::{BOOL, HSTRING, PCWSTR},
};

const ZONES: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Time Zones";
const W32TIME: &str = r"SYSTEM\CurrentControlSet\Services\W32Time\Parameters";
/// Asks for the region's own format, whatever the person has set.
const OF_REGION: u32 = 0x8000_0000;
/// The ways to write a date, after "as the region does".
const DATES: [&str; 5] = ["dd/MM/yyyy", "MM/dd/yyyy", "yyyy-MM-dd", "dd.MM.yyyy", "d MMM yyyy"];

pub const GROUPS: &[Group] = &[
    Group {
        title: "Clock",
        settings: &[
            Setting {
                id: "auto-clock",
                label: "Set the clock automatically",
                detail: "",
                words: "sync internet time ntp",
                kind: Kind::Switch(
                    || Some(reg::text(Hive::Machine, W32TIME, "Type").as_deref() != Some("NoSync")),
                    |on| admin::ask(&["clock", if on { "on" } else { "off" }]).map(|_| ()),
                ),
            },
            Setting {
                id: "auto-time-zone",
                label: "Choose the time zone automatically",
                detail: "By where this PC is. Needs location to be on.",
                words: "travel location",
                kind: Kind::Switch(|| Some(admin::AUTO_TIME_ZONE.read()), |on| admin::AUTO_TIME_ZONE.write(on)),
            },
        ],
    },
    Group {
        title: "How they are written",
        settings: &[
            Setting {
                id: "hours-24",
                label: "24-hour clock",
                detail: "In Windows and its apps.",
                words: "12 am pm time format",
                kind: Kind::Switch(
                    || Some(clock::windows_uses_24_hours()),
                    |on| {
                        let (short, long) = if on { ("HH:mm", "HH:mm:ss") } else { ("h:mm tt", "h:mm:ss tt") };
                        set_locale(LOCALE_SSHORTTIME, short)?;
                        set_locale(LOCALE_STIMEFORMAT, long)
                    },
                ),
            },
            Setting {
                id: "date-format",
                label: "Dates",
                detail: "",
                words: "date format order day month year",
                kind: Kind::Choice(
                    &["As the region does", "23/12/2026", "12/23/2026", "2026-12-23", "23.12.2026", "23 Dec 2026"],
                    || Some(date_format(&locale(LOCALE_SSHORTDATE)?, &locale(LOCALE_SSHORTDATE | OF_REGION)?)),
                    |at| match at.checked_sub(1) {
                        Some(at) => set_locale(LOCALE_SSHORTDATE, DATES[at]),
                        None => set_locale(
                            LOCALE_SSHORTDATE,
                            &locale(LOCALE_SSHORTDATE | OF_REGION).context("Windows did not say how the region does")?,
                        ),
                    },
                ),
            },
            Setting {
                id: "first-day",
                label: "The week starts on",
                detail: "",
                words: "first day of week calendar",
                kind: Kind::Choice(
                    &["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"],
                    || locale(LOCALE_IFIRSTDAYOFWEEK)?.parse().ok(),
                    |at| set_locale(LOCALE_IFIRSTDAYOFWEEK, &at.to_string()),
                ),
            },
        ],
    },
];

/// The place of a format among the choices: none of [`DATES`], or the region's own, is the first.
fn date_format(now: &str, region: &str) -> usize {
    // "d/M/yyyy" and "dd/MM/yyyy" are the same order.
    let plain = |format: &str| {
        let mut plain: Vec<char> = format.replace("MMM", "N").chars().collect();
        plain.dedup();
        plain
    };
    if now == region {
        return 0;
    }
    DATES.iter().position(|format| plain(format) == plain(now)).map_or(0, |at| at + 1)
}

fn locale(what: u32) -> Option<String> {
    let mut text = [0; 80];
    // SAFETY: a null name is the person's own; the buffer outlives the call.
    (unsafe { GetLocaleInfoEx(PCWSTR::null(), what, Some(&mut text)) } > 0).then(|| super::wide(&text))
}

fn set_locale(what: u32, value: &str) -> Result<()> {
    // SAFETY: the text outlives the call.
    unsafe { SetLocaleInfoW(LOCALE_USER_DEFAULT, what, &HSTRING::from(value)) }.context("Windows did not save this")?;
    spi::tell("intl");
    Ok(())
}

/// Something of a long list: what Windows calls it, and what people do.
type Named = (String, String);

#[derive(Default)]
pub struct State {
    zone: String,
    region: String,
    pub zones: Vec<Named>,
    regions: Vec<Named>,
    /// The date and time being typed.
    typed: Option<String>,
}

fn zones() -> Vec<Named> {
    let offset = |name: &str| {
        // "(UTC+02:00) Cairo"
        let hours = name.strip_prefix("(UTC").and_then(|rest| rest.split_once(')')).map_or("", |(hours, _)| hours);
        let minutes = |hours: &str| hours.split_once(':').map_or(0, |(h, m)| h.parse().unwrap_or(0) * 60 + m.parse().unwrap_or(0));
        match hours.strip_prefix('-') {
            Some(hours) => -minutes(hours),
            None => minutes(hours.trim_start_matches('+')),
        }
    };
    let mut zones: Vec<_> = reg::children(Hive::Machine, ZONES)
        .into_iter()
        .filter_map(|id| Some((reg::text(Hive::Machine, &format!(r"{ZONES}\{id}"), "Display")?, id)))
        .map(|(name, id)| (id, name))
        .collect();
    zones.sort_by_cached_key(|(_, name)| (offset(name), name.clone()));
    zones
}

fn zone() -> String {
    let mut now = DYNAMIC_TIME_ZONE_INFORMATION::default();
    // SAFETY: the structure outlives the call.
    unsafe { GetDynamicTimeZoneInformation(&mut now) };
    super::wide(&now.TimeZoneKeyName)
}

/// People may change it, once the program asks for that right.
fn set_zone(id: &str) -> Result<()> {
    // SAFETY: every structure outlives its call, and the token is closed.
    unsafe {
        let mut at = 0;
        let zone = loop {
            let mut zone = DYNAMIC_TIME_ZONE_INFORMATION::default();
            anyhow::ensure!(EnumDynamicTimeZoneInformation(at, &mut zone) == 0, "Windows does not have this time zone.");
            if super::wide(&zone.TimeZoneKeyName) == id {
                break zone;
            }
            at += 1;
        };
        let (mut token, mut right) = (HANDLE::default(), LUID::default());
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token)?;
        let done = LookupPrivilegeValueW(None, SE_TIME_ZONE_NAME, &mut right).and_then(|()| {
            let ask = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES { Luid: right, Attributes: SE_PRIVILEGE_ENABLED }],
            };
            AdjustTokenPrivileges(token, false, Some(&ask), 0, None, None)
        });
        let _ = CloseHandle(token);
        done?;
        SetDynamicTimeZoneInformation(&zone).context("Windows did not change the time zone")?;
    }
    spi::tell("");
    Ok(())
}

unsafe extern "system" fn keep_region(name: PCWSTR, found: LPARAM) -> BOOL {
    // SAFETY: Windows passes a string, and the list `regions` gave it.
    unsafe {
        if let Ok(name) = name.to_string() {
            (*(found.0 as *mut Vec<String>)).push(name);
        }
    }
    true.into()
}

fn regions() -> Vec<Named> {
    let mut ids: Vec<String> = Vec::new();
    // SAFETY: the callback runs only during the call, with this list.
    if let Err(error) = unsafe {
        EnumSystemGeoNames(GEOCLASS_NATION.0 as u32, Some(keep_region), LPARAM(&raw mut ids as isize))
    } {
        log::warn!("listing countries: {error}");
    }
    let mut found: Vec<_> = ids
        .into_iter()
        .filter_map(|id| {
            let mut name = [0; 120];
            // SAFETY: the buffer outlives the call.
            let length = unsafe { GetGeoInfoEx(&HSTRING::from(&id), GEO_FRIENDLYNAME, Some(&mut name)) };
            (length > 1).then(|| (id, super::wide(&name)))
        })
        .collect();
    found.sort_by_cached_key(|(_, name)| name.to_lowercase());
    found
}

fn region() -> String {
    let mut name = [0; 16];
    // SAFETY: the buffer outlives the call.
    unsafe { GetUserDefaultGeoName(&mut name) };
    super::wide(&name)
}

pub fn load(app: &mut App) {
    app.read("zone", || (zone(), region()), |app, (zone, region)| {
        app.state.time.zone = zone;
        app.state.time.region = region;
    });
    if app.state.time.zones.is_empty() {
        app.read("zones", || (zones(), regions()), |app, (zones, regions)| {
            app.state.time.zones = zones;
            app.state.time.regions = regions;
        });
    }
}

/// "2026-12-23 14:05", as the administrator's copy takes it.
fn set_clock(app: &mut App, typed: &str) {
    let words: Vec<String> = typed.split_whitespace().map(str::to_owned).collect();
    if admin::clock_at(&words).is_none() {
        app.notice = Some("Write it like 2026-12-23 14:05.".into());
        return;
    }
    app.state.time.typed = None;
    app.change("clock", move || {
        admin::ask(&["clock", "at", &words[0], &words[1]]).map(|_| ())
    });
}

pub fn view(app: &App) -> Vec<ui::V> {
    let state = &app.state.time;
    let now = when::local(SystemTime::now());
    let clock = ui::Row::new(when::time(&now)).key("Set the clock now").detail(when::date(&now)).icon(Icon::Clock);
    let automatic = app.values.get("auto-clock") != Some(&crate::setting::Value::On(false));
    let clock = match &state.typed {
        _ if automatic => {
            clock.button(app, "Set it now", |app| app.change("clock", || admin::ask(&["clock", "sync"]).map(|_| ())))
        }
        Some(typed) => {
            let new = typed.clone();
            clock.end(
                app,
                ui::buttons([
                    TextField::new("")
                        .placeholder("Date and time")
                        .key(ui::control("Set the clock now"))
                        .value(typed.clone())
                        .max_len(16)
                        .on_input(|app: &mut App, text| app.state.time.typed = Some(text.into()))
                        .on_submit(set_clock)
                        .build()
                        .w(180.0),
                    ui::button("Cancel", |app| app.state.time.typed = None),
                    ui::main_button("Set", move |app| set_clock(app, &new)),
                ]),
            )
        }
        None => clock.button(app, "Change…", move |app| {
            app.state.time.typed = Some(format!(
                "{:04}-{:02}-{:02} {:02}:{:02}",
                now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute
            ));
            app.window.focus(ui::control("Set the clock now"));
        }),
    };
    let name = |list: &[Named], id: &str| list.iter().find(|(own, _)| own == id).map_or(id.to_owned(), |(_, name)| name.clone());
    let mut place = ui::finder(app, "Time zone", &name(&state.zones, &state.zone), "Change…", "City or offset", &state.zones, |app, id| {
        app.state.time.zone = id.into();
        let id = id.to_owned();
        app.change("time zone", move || set_zone(&id));
    });
    place.extend(ui::finder(app, "Country or region", &name(&state.regions, &state.region), "Change…", "Country", &state.regions, |app, id| {
        app.state.time.region = id.into();
        let id = HSTRING::from(id);
        // SAFETY: the text outlives the call.
        app.change("region", move || Ok(unsafe { SetUserGeoName(&id) }?));
    }));
    let mut parts = Vec::from_iter([ui::group("", [clock]), ui::group("Where this PC is", place)].into_iter().flatten());
    parts.extend(ui::groups(app, GROUPS));
    parts.extend(ui::group(
        "",
        [
            ui::Row::new("The clock on the bar, and the Hijri date").icon(Icon::Palette).link(app, Icon::ChevronRight, |_| super::studio()),
            ui::windows(app, "The language of Windows", "Adding one downloads it from Microsoft", "regionlanguage"),
        ],
    ));
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_date_format_is_known_by_its_order() {
        assert_eq!(date_format("dd/MM/yyyy", "M/d/yyyy"), 1);
        assert_eq!(date_format("M/d/yyyy", "dd/MM/yyyy"), 2);
        assert_eq!(date_format("M/d/yyyy", "M/d/yyyy"), 0, "the region's own");
        assert_eq!(date_format("dddd", "M/d/yyyy"), 0);
        assert_eq!(date_format("dd MMM yyyy", "M/d/yyyy"), 5);
    }

    #[test]
    fn windows_knows_its_zones_and_countries() {
        let zones = zones();
        let place = |id: &str| zones.iter().position(|(own, _)| own == id).unwrap_or_else(|| panic!("no {id}"));
        assert!(place("Pacific Standard Time") < place("UTC") && place("UTC") < place("Egypt Standard Time"));
        assert!(zones.iter().any(|(id, _)| *id == zone()), "{}", zone());
        assert!(regions().iter().any(|(id, _)| *id == region()), "{}", region());
    }
}
