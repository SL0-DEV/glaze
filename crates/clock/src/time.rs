use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, TimeDelta, Timelike};
use windows::{
    Win32::{
        Foundation::SYSTEMTIME,
        System::{Registry::*, Time::*},
    },
    core::{HSTRING, w},
};

pub type Zone = DYNAMIC_TIME_ZONE_INFORMATION;

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

pub fn here() -> Zone {
    let mut zone = Zone::default();
    // SAFETY: Windows fills this local structure.
    unsafe { GetDynamicTimeZoneInformation(&mut zone) };
    zone
}

fn wide(buf: &[u16]) -> String {
    String::from_utf16_lossy(buf.split(|&c| c == 0).next().unwrap_or_default())
}

pub struct City {
    pub id: String,
    pub name: String,
    pub zone: Zone,
}

pub fn cities() -> Vec<City> {
    let mut cities = Vec::new();
    for i in 0.. {
        let mut zone = Zone::default();
        // SAFETY: zone lives through the call.
        if unsafe { EnumDynamicTimeZoneInformation(i, &mut zone) } != 0 {
            break;
        }
        let id = wide(&zone.TimeZoneKeyName);
        let key = format!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Time Zones\{id}");
        let mut buf = [0u16; 512];
        let mut len = size_of_val(&buf) as u32;
        // SAFETY: len is the writable buffer size in bytes.
        let value = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                &HSTRING::from(key),
                w!("Display"),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut len),
            )
        };
        let display = if value.is_ok() {
            wide(&buf)
        } else {
            id.clone()
        };
        let names = display
            .split_once(") ")
            .map_or(display.as_str(), |(_, s)| s);
        for name in names.split(", ") {
            cities.push(City {
                id: id.clone(),
                name: name.to_owned(),
                zone,
            });
        }
    }
    cities.sort_by(|a, b| a.name.cmp(&b.name));
    cities
}

pub fn local(ms: i64, zone: &Zone) -> Result<NaiveDateTime> {
    let utc = DateTime::from_timestamp_millis(ms).context("Time out of range.")?;
    let input = SYSTEMTIME {
        wYear: utc.year() as _,
        wMonth: utc.month() as _,
        wDay: utc.day() as _,
        wHour: utc.hour() as _,
        wMinute: utc.minute() as _,
        wSecond: utc.second() as _,
        ..Default::default()
    };
    let mut t = SYSTEMTIME::default();
    // SAFETY: input, zone and the result are live for this call.
    unsafe { SystemTimeToTzSpecificLocalTimeEx(Some(zone), &input, &mut t)? };
    NaiveDate::from_ymd_opt(t.wYear.into(), t.wMonth.into(), t.wDay.into())
        .and_then(|date| date.and_hms_opt(t.wHour.into(), t.wMinute.into(), t.wSecond.into()))
        .context("Windows could not read the time here.")
}

pub fn next(now: i64, minute: u16, days: u8, zone: &Zone) -> Result<i64> {
    let start = local(now, zone)?.date();
    for offset in 0..=14 {
        let date = start + TimeDelta::days(offset);
        if days != 0 && days & (1 << date.weekday().num_days_from_monday()) == 0 {
            continue;
        }
        let wall = date
            .and_hms_opt((minute / 60).into(), (minute % 60).into(), 0)
            .context("Invalid alarm time.")?;
        // Round-trip both offsets. Skip the missing hour and ring just once on a repeated hour.
        let first = [zone.StandardBias, zone.DaylightBias]
            .into_iter()
            .map(|extra| wall.and_utc().timestamp_millis() + i64::from(zone.Bias + extra) * 60_000)
            .filter(|&at| local(at, zone).ok() == Some(wall))
            .min();
        if let Some(at) = first.filter(|&at| at > now) {
            return Ok(at);
        }
    }
    bail!("Choose a day and time in the next two weeks.")
}

/// `19:30`, `7:30 pm` or `7pm`, as minutes of the day.
pub fn alarm(input: &str) -> Result<u16> {
    let input = input.trim().to_lowercase();
    let half = |words: [&str; 3]| words.into_iter().find_map(|w| input.strip_suffix(w));
    let (time, noon) = match (half([" am", "am", "a.m."]), half([" pm", "pm", "p.m."])) {
        (Some(time), _) => (time, Some(0)),
        (_, Some(time)) => (time, Some(12)),
        _ => (input.as_str(), None),
    };
    let time = time.trim_end();
    let (h, m) = time
        .split_once([':', '.'])
        .or(noon.map(|_| (time, "00")))
        .context("Enter a time like 7:30.")?;
    let h = h.parse::<u16>().ok();
    let h = match noon {
        Some(noon) => h
            .filter(|h| (1..=12).contains(h))
            .map(|h| h % 12 + noon)
            .context("Use hours from 1 to 12 with am and pm.")?,
        None => h.filter(|h| *h < 24).context("Use hours from 0 to 23.")?,
    };
    let m = m
        .parse::<u16>()
        .ok()
        .filter(|m| *m < 60)
        .context("Use minutes from 0 to 59.")?;
    Ok(h * 60 + m)
}

pub fn timer(input: &str) -> Result<(String, i64)> {
    let input = input.trim();
    let start = input
        .find(|c: char| c.is_ascii_digit())
        .context("Try 10m, 1:30:00 or tea 4 min.")?;
    let name = input[..start].trim();
    let tail = input[start..].to_ascii_lowercase();
    let number = |part: &str| {
        part.parse::<u32>()
            .map(i64::from)
            .context("Enter a whole number.")
    };
    let mut secs = 0;
    if tail.contains(':') {
        let parts: Vec<_> = tail.split(':').collect();
        ensure!((2..=3).contains(&parts.len()), "Try 4:30 or 1:30:00.");
        for (i, part) in parts.iter().enumerate() {
            let n = number(part)?;
            ensure!(i == 0 || n < 60, "Use minutes and seconds under 60.");
            secs = secs * 60 + n;
        }
    } else {
        let mut rest = tail.as_str();
        while !rest.is_empty() {
            let digits = rest.trim_start_matches(|c: char| c.is_ascii_digit());
            let n = number(&rest[..rest.len() - digits.len()])?;
            let units = digits.trim_start();
            rest = units.trim_start_matches(|c: char| c.is_ascii_alphabetic());
            secs += n * match &units[..units.len() - rest.len()] {
                "h" | "hr" | "hour" | "hours" => 3600,
                "" | "m" | "min" | "minutes" | "minute" => 60,
                "s" | "sec" | "seconds" | "second" => 1,
                _ => bail!("Use h, min or s."),
            };
            rest = rest.trim_start();
            ensure!(secs <= 604800, "Use up to seven days.");
        }
    }
    ensure!(
        (1..=604800).contains(&secs),
        "Use one second to seven days."
    );
    Ok((
        if name.is_empty() { "Timer" } else { name }.into(),
        secs * 1000,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_times() {
        assert_eq!(timer("tea 4 min").unwrap(), ("tea".into(), 240000));
        assert_eq!(timer("1:30:00").unwrap(), timer("1h 30m").unwrap());
        assert_eq!(timer("10m").unwrap().1, 600000);
        for s in ["0", "4:61", "1:30:", "10.2", "1d", "99999999999999"] {
            assert!(timer(s).is_err());
        }
        assert!(alarm("24:30").is_err());
        for (typed, minute) in [("7:30", 450), ("7:30 PM", 1170), ("7pm", 1140), ("12 am", 0), ("12.05 p.m.", 725)] {
            assert_eq!(alarm(typed).unwrap(), minute, "{typed}");
        }
        for typed in ["7", "13 pm", "0:10 am", "pm"] {
            assert!(alarm(typed).is_err(), "{typed}");
        }
    }
    #[test]
    fn local_days_and_clock_changes() {
        let zone = cities()
            .into_iter()
            .find(|c| c.id == "Eastern Standard Time")
            .unwrap()
            .zone;
        let utc = |s: &str| DateTime::parse_from_rfc3339(s).unwrap().timestamp_millis();
        let ring = |s: &str, m, days| next(utc(s), m, days, &zone).unwrap();
        assert_eq!(
            ring("2026-01-03T04:59:50Z", 0, 0),
            utc("2026-01-03T05:00:00Z")
        );
        assert_eq!(
            ring("2026-03-07T12:00:00Z", 450, 1),
            utc("2026-03-09T11:30:00Z")
        );
        assert_eq!(
            ring("2026-03-08T06:00:00Z", 150, 0),
            utc("2026-03-09T06:30:00Z")
        );
        assert_eq!(
            ring("2026-11-01T05:30:00Z", 90, 0),
            utc("2026-11-02T06:30:00Z")
        );
    }
}
