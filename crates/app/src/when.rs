//! File times as this person reads them: Windows' language and date order, Glaze's 12 or 24
//! hours and, when it is on, the Hijri date.
use glaze_bars::clock;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::{
    Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        Globalization::{DATE_LONGDATE, ENUM_DATE_FORMATS_FLAGS, GetDateFormatEx},
        System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
    },
    core::{HSTRING, PCWSTR},
};

/// Reads the person's time settings. The window host does this at the start and on changes.
pub(crate) fn follow() {
    if let Ok(config) = glaze_config::Config::load() {
        let auto = config.time.hours == glaze_config::time::Hours::Auto;
        clock::set_preferences(config.time);
        if auto && let Ok(bars) = glaze_bars::config::path().and_then(|p| glaze_bars::BarsConfig::load(&p)) {
            clock::follow_bar(&bars);
        }
    }
}

/// A moment on the world's clock.
pub fn utc(at: SystemTime) -> SYSTEMTIME {
    // 100 ns steps since 1601, as Windows counts.
    let since = at.duration_since(UNIX_EPOCH).unwrap_or_default();
    let ticks = since.as_nanos() as u64 / 100 + 116_444_736_000_000_000;
    let file = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    // SAFETY: a plain conversion between locals.
    let _ = unsafe { FileTimeToSystemTime(&file, &mut utc) };
    utc
}

/// A moment on this PC's clock.
pub fn local(at: SystemTime) -> SYSTEMTIME {
    let utc = utc(at);
    let mut local = SYSTEMTIME::default();
    // SAFETY: a plain conversion between locals.
    match unsafe { SystemTimeToTzSpecificLocalTime(None, &utc, &mut local) } {
        Ok(()) => local,
        Err(_) => utc,
    }
}

/// "December 2026".
pub fn month(at: &SYSTEMTIME) -> String {
    format(at, Default::default(), Some("MMMM yyyy"))
}

/// The long date, with the Hijri one after it when the person shows it.
pub fn date(at: &SYSTEMTIME) -> String {
    let long = format(at, DATE_LONGDATE, None);
    let (year, month, day) = (i32::from(at.wYear), u32::from(at.wMonth), u32::from(at.wDay));
    match clock::hijri_text(&clock::preferences(), year, month, day) {
        Some(hijri) => format!("{long} · {hijri}"),
        None => long,
    }
}

/// The time of day, in 12 or 24 hours.
pub fn time(at: &SYSTEMTIME) -> String {
    clock::time_text(&clock::preferences(), at.wHour.into(), at.wMinute.into(), None)
}

/// Whether times count to 24, without AM and PM.
pub fn whole_day() -> bool {
    clock::uses_24_hours()
}

/// A time of day that belongs to no date, or with seconds.
pub fn of_day(hour: u32, minute: u32, second: Option<u32>) -> String {
    clock::time_text(&clock::preferences(), hour, minute, second)
}

fn format(at: &SYSTEMTIME, kind: ENUM_DATE_FORMATS_FLAGS, pattern: Option<&str>) -> String {
    let pattern = pattern.map(HSTRING::from);
    let pattern = pattern.as_ref().map_or(PCWSTR::null(), |p| PCWSTR(p.as_ptr()));
    let mut text = [0u16; 128];
    // SAFETY: a null locale is the person's own; the buffer and pattern outlive the call.
    let length = unsafe {
        GetDateFormatEx(PCWSTR::null(), kind, Some(at), pattern, Some(&mut text), PCWSTR::null())
    };
    String::from_utf16_lossy(&text[..(length.max(1) - 1) as usize])
}
