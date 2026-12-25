//! Wall-clock deadlines follow the least significant visible digit, including across suspension.
use glaze_bars::clock;
use glaze_config::time::{FirstDay, Hijri, Hours, TimeConfig};
use glaze_ui::calendar::{Date, MONTHS, MonthGrid};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::{SystemTimeToFileTime, TzSpecificLocalTimeToSystemTime};

#[derive(Debug, Clone, Copy)]
pub struct Stamp {
    pub date: Date,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub ms: i64,
}
impl Stamp {
    pub fn at(ms: i64) -> Self {
        let ticks = ((ms + 11_644_473_600_000) * 10_000) as u64;
        let file = FILETIME {
            dwLowDateTime: ticks as u32,
            dwHighDateTime: (ticks >> 32) as u32,
        };
        let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
        // SAFETY: time conversion only, with valid output structures.
        unsafe {
            let _ = windows::Win32::System::Time::FileTimeToSystemTime(&file, &mut utc);
            let _ = windows::Win32::System::Time::SystemTimeToTzSpecificLocalTime(
                None, &utc, &mut local,
            );
        }
        Self {
            date: Date {
                year: local.wYear.into(),
                month: local.wMonth.into(),
                day: local.wDay.into(),
            },
            hour: local.wHour.into(),
            minute: local.wMinute.into(),
            second: local.wSecond.into(),
            ms,
        }
    }
    pub fn now() -> Self {
        // SAFETY: read-only OS clock query.
        let t = unsafe { GetLocalTime() };
        Self {
            date: Date {
                year: t.wYear.into(),
                month: t.wMonth.into(),
                day: t.wDay.into(),
            },
            hour: t.wHour.into(),
            minute: t.wMinute.into(),
            second: t.wSecond.into(),
            ms: epoch_ms(),
        }
    }
    pub fn zone(self, zone: &str) -> Option<Self> {
        // A background caller may only have an implicit apartment owned by another
        // thread. Keep our own reference until the calendar has been released.
        let _apartment = glaze_desktop::desktop_wallpaper::Apartment::enter().ok()?;
        let cal = new_calendar()?;
        cal.ChangeTimeZone(&windows::core::HSTRING::from(zone))
            .ok()?;
        cal.SetDateTime(windows::Foundation::DateTime {
            UniversalTime: (self.ms + 11_644_473_600_000) * 10_000,
        })
        .ok()?;
        // Always request Gregorian wall fields. Display conversions happen once, below.
        cal.ChangeCalendarSystem(windows::core::h!("GregorianCalendar"))
            .ok()?;
        cal.ChangeClock(windows::core::h!("24HourClock")).ok()?;
        Some(Self {
            date: Date::new(
                cal.Year().ok()?,
                cal.Month().ok()? as u32,
                cal.Day().ok()? as u32,
            )?,
            hour: cal.Hour().ok()? as u32,
            minute: cal.Minute().ok()? as u32,
            second: self.second,
            ..self
        })
    }
    pub fn clock(self, prefs: &TimeConfig, seconds: bool) -> String {
        clock::time_text(
            prefs,
            self.hour,
            self.minute,
            seconds.then_some(self.second),
        )
    }
    pub fn midnight_after(self) -> i64 {
        local_epoch(self.date.add_days(1), 0, 0).unwrap_or(self.ms + 86_400_000)
    }
}

/// Activates `Windows.Globalization.Calendar` from a fresh activation factory instead of
/// `Calendar::new()`, avoiding `windows-core`'s static `FactoryCache` (whose forgotten raw
/// pointer dangles if COM tears down between threads or `CoFreeUnusedLibrariesEx` unloads
/// `Windows.Globalization.dll`).
fn new_calendar() -> Option<windows::Globalization::Calendar> {
    use windows::Win32::System::WinRT::IActivationFactory;
    use windows_core::Interface;
    let factory: IActivationFactory =
        windows_core::factory::<windows::Globalization::Calendar, IActivationFactory>().ok()?;
    // SAFETY: `IActivationFactory::ActivateInstance` returns an `IInspectable` implementing `Calendar`.
    let inspectable = unsafe { factory.ActivateInstance().ok()? };
    inspectable.cast().ok()
}

/// A day by its weekday, day and month, as the region writes them; its year only when it isn't this one.
pub fn day_label(date: Date) -> String {
    day_label_from(date, Stamp::now().date)
}

/// [`day_label`] as said on `today`.
pub fn day_label_from(date: Date, today: Date) -> String {
    if date.year != today.year {
        return date_label(date, true);
    }
    let mut pattern = [0u16; 80];
    // SAFETY: the region's own pattern into a bounded buffer; a null locale means the user's.
    unsafe {
        use windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_SMONTHDAY};
        GetLocaleInfoEx(windows::core::PCWSTR::null(), LOCALE_SMONTHDAY, Some(&mut pattern));
    }
    let part = |format: &[u16]| {
        let stamp = SYSTEMTIME { wYear: date.year as u16, wMonth: date.month as u16, wDay: date.day as u16, ..Default::default() };
        let mut buffer = [0u16; 128];
        // SAFETY: NLS copies into the bounded buffer; null locale means user default.
        let n = unsafe {
            windows::Win32::Globalization::GetDateFormatEx(
                windows::core::PCWSTR::null(),
                windows::Win32::Globalization::ENUM_DATE_FORMATS_FLAGS(0),
                Some(&stamp),
                windows::core::PCWSTR(format.as_ptr()),
                Some(&mut buffer),
                windows::core::PCWSTR::null(),
            )
        };
        String::from_utf16_lossy(&buffer[..(n as usize).saturating_sub(1)])
    };
    let (weekday, day) = (part(&"dddd\0".encode_utf16().collect::<Vec<_>>()), part(&pattern));
    if pattern[0] == 0 || weekday.is_empty() || day.is_empty() { date_label(date, true) } else { format!("{weekday}, {day}") }
}

/// Windows' user locale, including localized weekday/month names and day-period words.
pub fn date_label(date: Date, long: bool) -> String {
    let mut buffer = [0u16; 256];
    let stamp = SYSTEMTIME {
        wYear: date.year as u16,
        wMonth: date.month as u16,
        wDay: date.day as u16,
        ..Default::default()
    };
    // SAFETY: NLS copies into the bounded buffer; null locale means user default.
    let count = unsafe {
        windows::Win32::Globalization::GetDateFormatEx(
            windows::core::PCWSTR::null(),
            if long {
                windows::Win32::Globalization::DATE_LONGDATE
            } else {
                windows::Win32::Globalization::DATE_SHORTDATE
            },
            Some(&stamp),
            windows::core::PCWSTR::null(),
            Some(&mut buffer),
            windows::core::PCWSTR::null(),
        )
    };
    if count > 1 {
        let label = String::from_utf16_lossy(&buffer[..count as usize - 1]);
        if long {
            // Some user long-date patterns omit the weekday; the clock still promises it.
            let mut weekday = [0u16; 80];
            // SAFETY: same date, user locale and bounded output as above.
            let n = unsafe {
                windows::Win32::Globalization::GetDateFormatEx(
                    windows::core::PCWSTR::null(),
                    windows::Win32::Globalization::ENUM_DATE_FORMATS_FLAGS(0),
                    Some(&stamp),
                    &windows::core::HSTRING::from("dddd"),
                    Some(&mut weekday),
                    windows::core::PCWSTR::null(),
                )
            };
            if n > 1 {
                let weekday = String::from_utf16_lossy(&weekday[..n as usize - 1]);
                if !label.contains(&weekday) {
                    return format!("{weekday}, {label}");
                }
            }
        }
        label
    } else {
        date.key()
    }
}

pub fn greeting(hour: u32) -> &'static str {
    use windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_SISO639LANGNAME};
    let mut language = [0u16; 16];
    // SAFETY: the user's language code only; no global locale is changed.
    let n = unsafe {
        GetLocaleInfoEx(
            windows::core::PCWSTR::null(),
            LOCALE_SISO639LANGNAME,
            Some(&mut language),
        )
    };
    let language = String::from_utf16_lossy(&language[..n.saturating_sub(1) as usize]);
    let period = match hour {
        5..=11 => 0,
        12..=16 => 1,
        17..=20 => 2,
        _ => 3,
    };
    match language.as_str() {
        "ar" => ["صباح الخير", "مساء الخير", "مساء الخير", "ما زلت مستيقظًا"][period],
        "ja" => [
            "おはようございます",
            "こんにちは",
            "こんばんは",
            "まだ起きていますか",
        ][period],
        "zh" => ["早上好", "下午好", "晚上好", "夜深了"][period],
        "fr" => ["Bonjour", "Bon après-midi", "Bonsoir", "Encore debout"][period],
        "de" => ["Guten Morgen", "Guten Tag", "Guten Abend", "Noch wach"][period],
        "es" => [
            "Buenos días",
            "Buenas tardes",
            "Buenas noches",
            "Aún despierto",
        ][period],
        _ => ["Good morning", "Good afternoon", "Good evening", "Still up"][period],
    }
}
/// A clock face can override automatic hours. Forced hours apply to every face.
pub fn clock_preferences(model: &super::model::Model) -> TimeConfig {
    let mut time = clock::preferences();
    if time.hours == Hours::Auto
        && let Some(full) = model
            .placed
            .settings
            .get("format24")
            .and_then(|v| v.as_bool())
    {
        time.hours = if full {
            Hours::TwentyFour
        } else {
            Hours::Twelve
        };
    }
    time
}

/// Storage stays in 24-hour HH:MM independently of the editor and agenda.
pub fn display_event_time(stored: &str) -> String {
    display_event_time_with(&clock::preferences(), stored)
}

pub fn display_event_time_with(prefs: &TimeConfig, stored: &str) -> String {
    if stored.len() == 5
        && stored.as_bytes()[2] == b':'
        && stored
            .bytes()
            .enumerate()
            .all(|(i, b)| i == 2 || b.is_ascii_digit())
        && let Some((h, m)) = stored.split_once(':')
        && let (Ok(h @ 0..24), Ok(m @ 0..60)) = (h.parse::<u32>(), m.parse::<u32>())
    {
        return clock::time_text(prefs, h, m, None);
    }
    stored.to_owned()
}

/// A day as somebody types it: `25`, `25/12`, `25 dec`, `friday`, `tomorrow`. A number alone is a
/// day in the month of `near`.
pub fn parse_day(typed: &str, today: Date, near: Date) -> Option<Date> {
    parse_day_with(typed, today, near, clock::month_first())
}
fn parse_day_with(typed: &str, today: Date, near: Date, month_first: bool) -> Option<Date> {
    let text = typed.trim().trim_end_matches('.').to_lowercase();
    if let Some(date) = Date::parse(&text) {
        return Some(date);
    }
    let numbers: Option<Vec<u32>> = text.split(['/', '.', '-', ' ']).map(|n| n.parse().ok()).collect();
    match numbers.as_deref() {
        Some([day]) => Date::new(near.year, near.month, *day),
        Some([a, b, year @ ..]) if year.len() < 2 => {
            let (month, day) = if month_first && *a <= 12 || *b > 12 { (*a, *b) } else { (*b, *a) };
            let date = Date::new(today.year, month, day);
            match year {
                [year] => Date::new(if *year < 100 { 2000 + *year as i32 } else { *year as i32 }, month, day),
                _ => date.filter(|d| *d >= today).or_else(|| Date::new(today.year + 1, month, day)),
            }
        }
        _ => crate::flyouts::launcher::when::date(&text, today, false),
    }
}

/// A length of time as somebody types it, in milliseconds: `25` minutes, `1:30` minutes and
/// seconds, `1:30:00`, `90s`, `1h 20m`.
pub fn parse_length(typed: &str) -> Option<i64> {
    let text = typed.trim().to_lowercase();
    let seconds = if text.contains(':') {
        let parts: Vec<i64> = text.split(':').map(|n| n.trim().parse().ok().filter(|n| (0..=600).contains(n))).collect::<Option<_>>()?;
        match *parts {
            [minutes, seconds] => minutes * 60 + seconds,
            [hours, minutes, seconds] => hours * 3600 + minutes * 60 + seconds,
            _ => return None,
        }
    } else {
        let mut rest = text.as_str();
        let mut total = 0.0;
        while !rest.is_empty() {
            let end = rest.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(rest.len());
            let number: f64 = rest[..end].parse().ok()?;
            rest = rest[end..].trim_start();
            let end = rest.find(|c: char| !c.is_alphabetic()).unwrap_or(rest.len());
            total += number
                * match &rest[..end] {
                    "" | "m" | "min" | "mins" | "minute" | "minutes" => 60.0,
                    "h" | "hr" | "hrs" | "hour" | "hours" => 3600.0,
                    "s" | "sec" | "secs" | "second" | "seconds" => 1.0,
                    _ => return None,
                };
            rest = rest[end..].trim_start();
        }
        total as i64
    };
    (1..=36_000).contains(&seconds).then_some(seconds * 1000)
}

pub fn parse_event_time(typed: &str) -> Option<String> {
    if let Some((hour, minute)) = crate::flyouts::launcher::when::clock_time(&typed.to_lowercase()) {
        return Some(format!("{hour:02}:{minute:02}"));
    }
    let text = typed.trim().to_lowercase();
    let mut digits = text.as_str();
    let mut pm = None;
    for (suffix, afternoon) in [
        (clock::day_period(0).to_lowercase(), false),
        (clock::day_period(12).to_lowercase(), true),
        ("am".into(), false),
        ("pm".into(), true),
    ] {
        if let Some(rest) = text.strip_suffix(&suffix) {
            digits = rest.trim_end();
            pm = Some(afternoon);
            break;
        }
    }
    let (hour, minute) = digits.split_once([':', '.']).unwrap_or((digits, "00"));
    if !(1..=2).contains(&hour.len())
        || minute.len() != 2
        || !hour
            .bytes()
            .chain(minute.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let mut hour = hour.parse::<u32>().ok()?;
    let minute = minute.parse::<u32>().ok()?;
    if let Some(pm) = pm {
        if !(1..=12).contains(&hour) {
            return None;
        }
        hour = hour % 12 + if pm { 12 } else { 0 };
    }
    (hour < 24 && minute < 60).then(|| format!("{hour:02}:{minute:02}"))
}

// Week strips also appear when the month variant is too short for a full grid.
pub const WEEK_DAY: u32 = super::views::ITEM + 32;
pub const PREVIOUS_WEEK: u32 = WEEK_DAY + 7;
pub const NEXT_WEEK: u32 = WEEK_DAY + 8;

/// All month navigation, hit-testing and event lookup use Gregorian anchors.
pub fn month_start(time: &TimeConfig, date: Date, delta: i32) -> Date {
    if time.hijri == Hijri::Primary {
        clock::method(time).shift_month(date, time.hijri_offset, delta)
    } else {
        date.shift_month(delta)
    }
}

pub fn month_grid(time: &TimeConfig, date: Date, start: u32) -> MonthGrid {
    let first = month_start(time, date, 0);
    let next = month_start(time, date, 1);
    MonthGrid::starting(first, (next.ordinal() - first.ordinal()) as u32, start)
}

pub fn day_numbers(time: &TimeConfig, date: Date) -> (u32, Option<u32>) {
    match time.hijri {
        Hijri::Off => (date.day, None),
        Hijri::Beside => (date.day, Some(clock::hijri_date(time, date).day)),
        Hijri::Primary => (clock::hijri_date(time, date).day, Some(date.day)),
    }
}

pub fn month_titles(time: &TimeConfig, date: Date) -> (&'static str, i32, Option<String>) {
    let first = month_start(time, date, 0);
    let last = month_start(time, date, 1).add_days(-1);
    let span = |a: &str, start: i32, b: &str, end: i32| {
        if a == b {
            format!("{a} {end}")
        } else if start == end {
            format!("{a} – {b} {end}")
        } else {
            format!("{a} {start} – {b} {end}")
        }
    };
    let name = MONTHS[first.month as usize - 1];
    match time.hijri {
        Hijri::Off => (name, first.year, None),
        Hijri::Primary => {
            let h = clock::hijri_date(time, first);
            let subtitle = span(name, first.year, MONTHS[last.month as usize - 1], last.year);
            (clock::month_name(h), h.year, Some(subtitle))
        }
        Hijri::Beside => {
            let a = clock::hijri_date(time, first);
            let b = clock::hijri_date(time, last);
            let subtitle = span(clock::month_name(a), a.year, clock::month_name(b), b.year);
            (name, first.year, Some(subtitle))
        }
    }
}

pub fn week_number(date: Date, start: u32) -> u32 {
    if start == 1 {
        return date.iso_week();
    }
    // Non-ISO weeks start with the one containing January 1.
    let end = date.add_days(6 - i64::from((date.weekday() + 7 - start) % 7));
    let jan = Date {
        year: end.year,
        month: 1,
        day: 1,
    };
    ((end.ordinal() - jan.ordinal()) / 7 + 1) as u32
}

pub fn epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
pub fn local_epoch(date: Date, hour: u32, minute: u32) -> Option<i64> {
    let local = SYSTEMTIME {
        wYear: date.year as u16,
        wMonth: date.month as u16,
        wDay: date.day as u16,
        wHour: hour as u16,
        wMinute: minute as u16,
        ..Default::default()
    };
    let mut utc = SYSTEMTIME::default();
    let mut file = FILETIME::default();
    // SAFETY: all input/out structs are valid across these synchronous conversion calls.
    unsafe {
        TzSpecificLocalTimeToSystemTime(None, &local, &mut utc).ok()?;
        SystemTimeToFileTime(&utc, &mut file).ok()?;
    }
    Some(
        (((u64::from(file.dwHighDateTime) << 32) | u64::from(file.dwLowDateTime)) / 10_000) as i64
            - 11_644_473_600_000,
    )
}
pub fn boundary(now: i64, quantum: i64) -> Duration {
    Duration::from_millis((quantum - now.rem_euclid(quantum)).max(1) as u64)
}
/// How long after a second or minute boundary clocks redraw: a wait can end a little early, and
/// the bars' clocks and the widgets' (and media progress) use the same, so one wake does both.
pub const CLOCK_SLACK: Duration = Duration::from_millis(5);
/// The wait until a clock showing `quantum`-ms steps next changes, plus [`CLOCK_SLACK`].
pub fn clock_tick(now: i64, quantum: i64) -> Duration {
    boundary(now, quantum) + CLOCK_SLACK
}
pub fn remaining_boundary(remaining: i64, quantum: i64) -> Duration {
    Duration::from_millis(((remaining.max(1) - 1).rem_euclid(quantum) + 1) as u64)
}

/// Windows' locale uses Monday=0; our calendar uses Sunday=0.
pub fn week_start() -> u32 {
    week_start_with(&clock::preferences())
}

pub fn week_start_with(prefs: &TimeConfig) -> u32 {
    match prefs.first_day {
        FirstDay::Saturday => 6,
        FirstDay::Sunday => 0,
        FirstDay::Monday => 1,
        FirstDay::Auto => {
            let mut value = [0u16; 4];
            // SAFETY: user-default locale and an owned UTF-16 output buffer.
            let n = unsafe {
                windows::Win32::Globalization::GetLocaleInfoEx(
                    windows::core::PCWSTR::null(),
                    windows::Win32::Globalization::LOCALE_IFIRSTDAYOFWEEK,
                    Some(&mut value),
                )
            };
            if n > 1 {
                (u32::from(value[0].saturating_sub(b'0' as u16)) + 1) % 7
            } else {
                1
            }
        }
    }
}

/// Round waits upward. Flooring the final fraction of a millisecond makes the UI busy-spin.
pub fn wait_ms(duration: Duration) -> u32 {
    duration
        .as_nanos()
        .div_ceil(1_000_000)
        .min(u128::from(u32::MAX - 1)) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn days_and_lengths_are_read_as_people_type_them() {
        let today = Date::new(2026, 12, 24).unwrap();
        let near = Date::new(2027, 2, 1).unwrap();
        let day = |text: &str, month_first| parse_day_with(text, today, near, month_first).map(|d| d.key());
        for (text, month_first, key) in [
            ("2027-01-05", false, "2027-01-05"),
            ("14", false, "2027-02-14"),
            ("25/12", false, "2026-12-25"),
            ("5/1", false, "2027-01-05"),
            ("1/5", true, "2027-01-05"),
            ("25/12", true, "2026-12-25"),
            ("3.4.28", false, "2028-04-03"),
            ("tomorrow", false, "2026-12-25"),
        ] {
            assert_eq!(day(text, month_first).as_deref(), Some(key), "{text}");
        }
        for text in ["", "31/2", "whenever", "1/2/3/4"] {
            assert_eq!(day(text, false), None, "{text}");
        }
        for (text, seconds) in [("25", 1500), ("1:30", 90), ("1:30:00", 5400), ("90s", 90), ("1h 20m", 4800), ("0.5h", 1800)] {
            assert_eq!(parse_length(text), Some(seconds * 1000), "{text}");
        }
        for text in ["", "0", "abc", "20h", "1:2:3:4", "-5"] {
            assert_eq!(parse_length(text), None, "{text}");
        }
        assert_eq!(parse_event_time("5pm").as_deref(), Some("17:00"));
        assert_eq!(parse_event_time("9:30").as_deref(), Some("09:30"));
        assert_eq!(parse_event_time("25:00"), None);
    }
    #[test]
    fn deadlines_match_the_displayed_digit() {
        assert_eq!(wait_ms(Duration::from_nanos(1)), 1);
        assert_eq!(wait_ms(Duration::from_micros(1001)), 2);
        assert_eq!(wait_ms(Duration::ZERO), 0);
        assert_eq!(boundary(12_345, 60_000), Duration::from_millis(47_655));
        assert_eq!(remaining_boundary(60_000, 1000), Duration::from_secs(1));
        assert_eq!(
            remaining_boundary(59_999, 60_000),
            Duration::from_millis(59_999)
        );
    }

    #[test]
    fn editor_accepts_local_and_legacy_times() {
        for (input, expected) in [
            ("9", "09:00"),
            ("9:30", "09:30"),
            ("9.30", "09:30"),
            ("21:30", "21:30"),
            ("9pm", "21:00"),
            ("9:30 PM", "21:30"),
            ("12 AM", "00:00"),
            ("12 PM", "12:00"),
        ] {
            assert_eq!(parse_event_time(input).as_deref(), Some(expected));
            assert_eq!(
                parse_event_time(&display_event_time(expected)).as_deref(),
                Some(expected)
            );
        }
        for bad in ["24:00", "13pm", "9:60", "0am", "9:", "lunch"] {
            assert!(parse_event_time(bad).is_none());
        }
    }

    #[test]
    fn ramadan_grid_keeps_gregorian_event_keys_across_months() {
        let prefs = TimeConfig {
            hijri: Hijri::Primary,
            ..Default::default()
        };
        let date = Date::parse("2026-03-01").unwrap();
        let grid = month_grid(&prefs, date, 6);
        assert_eq!(grid.month.key(), "2026-02-18");
        assert_eq!(grid.cells.iter().flatten().nth(11), Some(&date));
        assert_eq!(day_numbers(&prefs, date), (12, Some(1)));
        assert_eq!(
            month_start(&prefs, month_start(&prefs, date, 1), -1),
            grid.month
        );
        assert_eq!(week_number(Date::parse("2021-01-01").unwrap(), 1), 53);
        assert_eq!(week_number(Date::parse("2021-01-01").unwrap(), 0), 1);
    }
}
