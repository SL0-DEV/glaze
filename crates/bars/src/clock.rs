//! Windows' short date/time, including the user's Regional format overrides. Formatting in
//! Windows also preserves localized day periods, calendars and literals the token clock lacks.

use glaze_config::time::{Hijri, HijriMethod, Hours, TimeConfig};
use glaze_ui::calendar::{
    Date,
    hijri::{HijriDate, Method},
};
use crate::config::{Module, ModuleRef};
use std::borrow::Cow;
use std::sync::{LazyLock, RwLock};
use windows::Win32::Globalization::{LOCALE_S1159, LOCALE_S2359, LOCALE_SISO639LANGNAME};

use serde::Serialize;
use windows::Win32::Globalization::{
    ENUM_DATE_FORMATS_FLAGS, GetDateFormatEx, GetLocaleInfoEx, GetTimeFormatEx, LOCALE_SSHORTDATE,
    LOCALE_SSHORTTIME, LOCALE_STIMEFORMAT, TIME_FORMAT_FLAGS,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::core::{HSTRING, PCWSTR};

static TIME: LazyLock<RwLock<TimeConfig>> = LazyLock::new(Default::default);
/// The hours the bar's own clock shows (see [`follow_bar`]).
static BAR: RwLock<Option<bool>> = RwLock::new(None);

pub fn set_preferences(time: TimeConfig) {
    *TIME.write().unwrap() = time;
}

pub fn preferences() -> TimeConfig {
    TIME.read().unwrap().clone()
}

/// Automatic hours are those of the clock in the bar: a design's `HH:mm` beside panels that say
/// "7:14 AM" would be two ways to tell the time on one desktop.
pub fn follow_bar(config: &crate::BarsConfig) {
    *BAR.write().unwrap() = bar_hours(config);
}

fn bar_hours(config: &crate::BarsConfig) -> Option<bool> {
    let shown = |modules: &[&Vec<ModuleRef>], clock: &crate::config::ClockConfig| {
        let there = modules.iter().any(|m| m.contains(&ModuleRef::Builtin(Module::Clock)));
        there.then(|| full_hours(clock.format.as_deref()?)).flatten()
    };
    let (top, dock) = (&config.top, &config.dock);
    let hours = top.enabled.then(|| shown(&[&top.left, &top.center, &top.right], &top.clock)).flatten();
    hours.or_else(|| dock.enabled.then(|| shown(&[&dock.left, &dock.right], &dock.clock)).flatten())
}

pub fn uses_24_hours() -> bool {
    uses_24_hours_with(&preferences())
}

pub fn uses_24_hours_with(time: &TimeConfig) -> bool {
    match time.hours {
        Hours::TwentyFour => true,
        Hours::Twelve => false,
        Hours::Auto => BAR.read().unwrap().unwrap_or_else(windows_uses_24_hours),
    }
}

/// Windows' own setting, for its apps.
pub fn windows_uses_24_hours() -> bool {
    pattern(LOCALE_SSHORTTIME).and_then(|f| full_hours(&f.to_string_lossy())).unwrap_or(true)
}

/// Whether a format shows 24 hours; `None` without an hour in it.
fn full_hours(format: &str) -> Option<bool> {
    let mut quoted = false;
    format.chars().find_map(|c| {
        quoted ^= c == '\'';
        (matches!(c, 'H' | 'h') && !quoted).then_some(c == 'H')
    })
}

pub fn day_period(hour: u32) -> String {
    let (kind, fallback) = if hour < 12 {
        (LOCALE_S1159, "AM")
    } else {
        (LOCALE_S2359, "PM")
    };
    pattern(kind).map_or_else(|| fallback.into(), |p| p.to_string_lossy())
}

pub fn time_text(time: &TimeConfig, hour: u32, minute: u32, second: Option<u32>) -> String {
    let full = uses_24_hours_with(time);
    let mut text = if full {
        format!("{hour:02}:{minute:02}")
    } else {
        format!("{}:{minute:02}", (hour + 11) % 12 + 1)
    };
    if let Some(second) = second {
        text.push_str(&format!(":{second:02}"));
    }
    if !full {
        text.push(' ');
        text.push_str(&day_period(hour));
    }
    text
}

pub fn method(time: &TimeConfig) -> Method {
    match time.hijri_method {
        HijriMethod::UmmAlQura => Method::UmmAlQura,
        HijriMethod::Civil => Method::Civil,
    }
}

pub fn hijri_date(time: &TimeConfig, date: Date) -> HijriDate {
    method(time).from_date(date, time.hijri_offset)
}

pub fn month_name(date: HijriDate) -> &'static str {
    date.month_name(pattern(LOCALE_SISO639LANGNAME).is_some_and(|s| s.to_string_lossy() == "ar"))
}

pub fn hijri_text(time: &TimeConfig, year: i32, month: u32, day: u32) -> Option<String> {
    if time.hijri == Hijri::Off {
        return None;
    }
    let h = hijri_date(time, Date::new(year, month, day)?);
    Some(format!("{} {} {}", h.day, month_name(h), h.year))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemClock {
    pub time: String,
    pub time_with_seconds: String,
    pub date: String,
}

/// Whether the clock `config` draws changes from one second to the next: either `seconds` is
/// enabled on a format that displays minutes/time, or the format explicitly includes `ss`.
/// A clock that doesn't show seconds ticks once a minute.
pub fn shows_seconds(config: &crate::config::ClockConfig) -> bool {
    if config.format.is_none() {
        return config.seconds;
    }
    let at = windows::Win32::Foundation::SYSTEMTIME {
        wYear: 2026,
        wMonth: 1,
        wDayOfWeek: 4,
        wDay: 1,
        wHour: 10,
        wMinute: 10,
        wSecond: 10,
        wMilliseconds: 0,
    };
    let next = windows::Win32::Foundation::SYSTEMTIME { wSecond: 11, ..at };
    format(config, &at) != format(config, &next)
}

/// Inserts `:ss` right after the first unquoted `mm` token when `seconds` is enabled on a format
/// that omits `ss` (such as the macOS preset's `"HH:mm"`). Quoted literals stay untouched.
fn effective_pattern(pattern: &str, seconds: bool) -> Cow<'_, str> {
    if !seconds {
        return Cow::Borrowed(pattern);
    }
    let mut i = 0;
    let mut quoted = false;
    let mut minute_end = None;
    let bytes = pattern.as_bytes();
    while i < bytes.len() {
        if pattern[i..].starts_with("''") {
            i += 2;
            continue;
        }
        if bytes[i] == b'\'' {
            quoted = !quoted;
            i += 1;
            continue;
        }
        if !quoted {
            if pattern[i..].starts_with("ss") {
                return Cow::Borrowed(pattern);
            }
            if minute_end.is_none() && pattern[i..].starts_with("mm") {
                minute_end = Some(i + 2);
                i += 2;
                continue;
            }
        }
        i += pattern[i..].chars().next().map_or(1, char::len_utf8);
    }
    let Some(at) = minute_end else {
        return Cow::Borrowed(pattern);
    };
    let mut out = String::with_capacity(pattern.len() + 3);
    out.push_str(&pattern[..at]);
    out.push_str(":ss");
    out.push_str(&pattern[at..]);
    Cow::Owned(out)
}

/// Formats `local` with the token clock (or Windows' regional time/date when `format` is `None`),
/// localized with Windows NLS. Quoted text stays literal.
pub fn format(
    config: &crate::config::ClockConfig,
    local: &windows::Win32::Foundation::SYSTEMTIME,
) -> String {
    format_with(&preferences(), config, local)
}

fn format_with(
    time: &TimeConfig,
    config: &crate::config::ClockConfig,
    local: &windows::Win32::Foundation::SYSTEMTIME,
) -> String {
    let Some(pattern) = &config.format else {
        return system_at(time, local).map_or_else(String::new, |s| {
            format!(
                "{}\n{}",
                if config.seconds {
                    s.time_with_seconds
                } else {
                    s.time
                },
                s.date
            )
        });
    };
    const TOKENS: &[&str] = &[
        "iMMMM", "iYYYY", "iD", "iM", "dddd", "MMMM", "yyyy", "ddd", "MMM", "dd", "MM", "yy", "HH",
        "hh", "mm", "ss", "tt", "d", "M", "H", "h",
    ];
    let effective = effective_pattern(pattern, config.seconds);
    let mut rest = effective.as_ref();
    let mut result = String::new();
    let mut period_at = None;
    let mut has_period = false;
    let mut quoted = false;
    while !rest.is_empty() {
        if rest.starts_with("''") {
            result.push('\'');
            rest = &rest[2..];
            continue;
        }
        if rest.starts_with('\'') {
            quoted = !quoted;
            rest = &rest[1..];
            continue;
        }
        if !quoted && let Some(&token) = TOKENS.iter().find(|&&t| rest.starts_with(t)) {
            rest = &rest[token.len()..];
            if token.starts_with('i') {
                if let Some(date) =
                    Date::new(local.wYear.into(), local.wMonth.into(), local.wDay.into())
                {
                    let h = hijri_date(time, date);
                    result.push_str(&match token {
                        "iMMMM" => month_name(h).to_owned(),
                        "iYYYY" => h.year.to_string(),
                        "iD" => h.day.to_string(),
                        _ => h.month.to_string(),
                    });
                }
                continue;
            }
            if token == "tt" {
                has_period = true;
                if time.hours != Hours::TwentyFour {
                    result.push_str(&day_period(local.wHour.into()));
                } else if result.ends_with(' ') {
                    result.pop();
                } else {
                    rest = rest.strip_prefix(' ').unwrap_or(rest);
                }
                continue;
            }
            let token = match (time.hours, token) {
                (Hours::Twelve, "HH" | "H") => "h",
                (Hours::TwentyFour, "h" | "hh") => "HH",
                _ => token,
            };
            let mut buffer = [0u16; 128];
            let pattern = HSTRING::from(token);
            // SAFETY: local time, pattern and output buffer remain valid throughout the call.
            let len = unsafe {
                if token.starts_with(['d', 'M', 'y']) {
                    GetDateFormatEx(
                        PCWSTR::null(),
                        ENUM_DATE_FORMATS_FLAGS(0),
                        Some(local),
                        &pattern,
                        Some(&mut buffer),
                        PCWSTR::null(),
                    )
                } else {
                    GetTimeFormatEx(
                        PCWSTR::null(),
                        TIME_FORMAT_FLAGS(0),
                        Some(local),
                        &pattern,
                        Some(&mut buffer),
                    )
                }
            };
            if len > 1 {
                result.push_str(&String::from_utf16_lossy(&buffer[..len as usize - 1]));
            }
            if matches!(token, "h" | "hh") || (period_at.is_some() && matches!(token, "mm" | "ss"))
            {
                period_at = Some(result.len());
            }
        } else {
            let c = rest.chars().next().unwrap();
            result.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    if time.hours == Hours::Twelve
        && !has_period
        && let Some(at) = period_at
    {
        result.insert_str(at, &format!(" {}", day_period(local.wHour.into())));
    }
    result
}

fn pattern(kind: u32) -> Option<HSTRING> {
    let mut buffer = [0u16; 256];
    // SAFETY: null selects the user's locale, including overrides; the buffer is writable.
    let len = unsafe { GetLocaleInfoEx(PCWSTR::null(), kind, Some(&mut buffer)) };
    (len > 1).then(|| HSTRING::from_wide(&buffer[..len as usize - 1]))
}

/// Whether a short date begins with its month, as in the United States.
pub fn month_first() -> bool {
    pattern(LOCALE_SSHORTDATE).is_some_and(|p| p.to_string_lossy().find('M') < p.to_string_lossy().find('d'))
}

/// Read at each tick so changes in Windows Settings apply without restarting the bars.
pub fn system() -> Option<SystemClock> {
    // SAFETY: read-only OS clock query.
    let local = unsafe { GetLocalTime() };
    system_at(&preferences(), &local)
}

/// Formats `local` using Windows' regional short time, long time and short date patterns.
fn system_at(
    prefs: &TimeConfig,
    local: &windows::Win32::Foundation::SYSTEMTIME,
) -> Option<SystemClock> {
    let (short_time, long_time, short_date) = (
        pattern(LOCALE_SSHORTTIME)?,
        pattern(LOCALE_STIMEFORMAT)?,
        pattern(LOCALE_SSHORTDATE)?,
    );
    // SAFETY: read-only OS queries, with valid patterns and buffers that outlive each call.
    unsafe {
        let time = |format: &HSTRING, seconds: bool| {
            if prefs.hours != Hours::Auto {
                return Some(time_text(
                    prefs,
                    local.wHour.into(),
                    local.wMinute.into(),
                    seconds.then_some(local.wSecond.into()),
                ));
            }
            let mut buffer = [0u16; 256];
            let len = GetTimeFormatEx(
                PCWSTR::null(),
                TIME_FORMAT_FLAGS(0),
                Some(local),
                format,
                Some(&mut buffer),
            );
            (len > 1).then(|| String::from_utf16_lossy(&buffer[..len as usize - 1]))
        };
        let mut buffer = [0u16; 256];
        let len = GetDateFormatEx(
            PCWSTR::null(),
            ENUM_DATE_FORMATS_FLAGS(0),
            Some(local),
            &short_date,
            Some(&mut buffer),
            PCWSTR::null(),
        );
        Some(SystemClock {
            time: time(&short_time, false)?,
            time_with_seconds: time(&long_time, true)?,
            date: (len > 1).then(|| String::from_utf16_lossy(&buffer[..len as usize - 1]))?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ClockConfig;

    #[test]
    fn only_a_format_with_seconds_ticks_every_second() {
        let clock = |seconds, format: Option<&str>| ClockConfig {
            seconds,
            format: format.map(str::to_owned),
        };
        assert!(shows_seconds(&clock(false, Some("HH:mm:ss"))));
        assert!(
            shows_seconds(&clock(true, Some("HH:mm"))),
            "`seconds: true` augments a preset's minute format with `:ss`"
        );
        assert!(shows_seconds(&clock(true, Some("ddd d MMM  HH:mm"))));
        assert!(shows_seconds(&clock(true, Some("h:mm tt"))));
        assert!(!shows_seconds(&clock(false, Some("HH:mm"))));
        assert!(
            !shows_seconds(&clock(false, Some("'ss' HH:mm"))),
            "quoted text is literal"
        );
        assert!(shows_seconds(&clock(true, Some("'ss' HH:mm"))));
        assert!(
            !shows_seconds(&clock(true, Some("ddd d MMM"))),
            "a date-only format has no minutes to attach seconds to"
        );
        assert!(shows_seconds(&clock(true, None)));
        assert!(!shows_seconds(&clock(false, None)));
    }

    #[test]
    fn seconds_flag_augments_minute_formats_and_keeps_literals_and_ampm() {
        let at = windows::Win32::Foundation::SYSTEMTIME {
            wYear: 2026,
            wMonth: 12,
            wDayOfWeek: 5,
            wDay: 18,
            wHour: 14,
            wMinute: 17,
            wSecond: 8,
            wMilliseconds: 0,
        };
        assert_eq!(
            format(
                &ClockConfig {
                    seconds: true,
                    format: Some("HH:mm".into())
                },
                &at
            ),
            "14:17:08"
        );
        assert_eq!(
            format(
                &ClockConfig {
                    seconds: false,
                    format: Some("HH:mm".into())
                },
                &at
            ),
            "14:17"
        );
        assert_eq!(
            format(
                &ClockConfig {
                    seconds: true,
                    format: Some("'ss' HH:mm".into())
                },
                &at
            ),
            "ss 14:17:08"
        );
        assert_eq!(effective_pattern("h:mm tt", true), "h:mm:ss tt");
        assert_eq!(effective_pattern("HH:mm:ss", true), "HH:mm:ss");
    }

    #[test]
    fn automatic_hours_are_those_of_a_clock_in_the_bar() {
        let hours = |text: &str| bar_hours(&crate::BarsConfig::parse(text).unwrap());
        let top = |format: &str| format!(r#"{{"top": {{"left": [], "center": [], "right": ["clock"], "clock": {{"format": "{format}"}}}}}}"#);
        assert_eq!(hours(&top("HH:mm")), Some(true));
        assert_eq!(hours(&top("'Heure' h:mm tt")), Some(false));
        assert_eq!(hours(&top("ddd d MMM")), None);
        assert_eq!(hours(r#"{"top": {"left": [], "center": [], "right": [], "clock": {"format": "HH:mm"}}}"#), None);
    }

    #[test]
    fn forced_hours_and_hijri_tokens_preserve_literals_and_dates() {
        let time = TimeConfig {
            hours: Hours::Twelve,
            ..Default::default()
        };
        for hour in [0, 12] {
            assert_eq!(
                time_text(&time, hour, 0, None),
                format!("12:00 {}", day_period(hour))
            );
        }
        let at = windows::Win32::Foundation::SYSTEMTIME {
            wYear: 2026,
            wMonth: 2,
            wDay: 18,
            wHour: 14,
            wMinute: 5,
            ..Default::default()
        };
        let mut config = ClockConfig {
            seconds: true,
            format: Some("HH:mm 'iM' iD/iM/iYYYY".into()),
        };
        assert_eq!(
            format_with(&time, &config, &at),
            format!("2:05:00 {} iM 1/9/1447", day_period(14))
        );
        config.format = Some("h:mm tt 'tt'".into());
        let time = TimeConfig {
            hours: Hours::TwentyFour,
            ..time
        };
        assert_eq!(format_with(&time, &config, &at), "14:05:00 tt");
    }
}
