//! A clock time the recogniser wrote with a dot, written with a colon:
//! "at 2.30" is "at 2:30", while "version 2.30", "2.30 meters", and
//! "trading at 2.30" keep their dot.
//!
//! The reference's `_clock_times` (`itn.py`), run over the kept words
//! once the line is written.

use std::sync::LazyLock;

use regex::Regex;

use super::numbers::{is_amount_word, norm};
fn ends_sentence(word: &str) -> bool {
    word.trim_end_matches(['"', '\'', '(', ')', '[', ']', '}', '”', '’'])
        .ends_with(['.', '?', '!'])
}

static CLOCK_DOT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)^([("'\[]*)(\d{1,2})\.([0-5]\d)(am|pm)?([,.?!;:)"'\]]*)$"#)
        .expect("a fixed pattern compiles")
});

/// Words before a time: "at 2.30", "by 4.45".
const LEADS: &[&str] = &[
    "at", "by", "around", "until", "till", "til", "before", "after", "from", "between",
];
const MERIDIEMS: &[&str] = &["am", "pm", "a.m", "p.m", "a.m.", "p.m."];

/// Whether `prev` is an unpunctuated time preposition (`"at"`, `"by"`, `"around"`, ...)
/// that anchors a following spoken clock span.
pub fn is_time_lead(prev: &str) -> bool {
    !prev.is_empty()
        && !ends_sentence(prev)
        && !prev
            .trim_end_matches(['"', '\'', '(', ')', '[', ']', '}', '”', '’'])
            .ends_with([',', ';', ':'])
        && LEADS.contains(&norm(prev).as_str())
}

/// Whether `next` is a trailing time marker outside a spoken clock span.
pub fn is_time_follower(next: &str) -> bool {
    let word = norm(next);
    MERIDIEMS.contains(&word.as_str())
        || matches!(
            word.as_str(),
            "o'clock" | "hours" | "local" | "utc" | "gmt" | "est" | "pst" | "cet"
        )
}
/// Words before "at" that make it a price, metric, or version: "trading at 2.30", "pinned at 2.30".
const AMOUNT_LEADS: &[&str] = &[
    "priced",
    "trading",
    "trades",
    "traded",
    "valued",
    "sold",
    "selling",
    "costs",
    "cost",
    "rated",
    "capped",
    "pegged",
    "peaked",
    "pinned",
    "locked",
    "measured",
    "clocked",
    "benchmarked",
    "stayed",
];
/// Words or unit abbreviations after a number that make it an amount: "2.30 a share", "2.30 GB".
const AMOUNT_FOLLOWERS: &[&str] = &[
    "percent",
    "percentage",
    "per",
    "times",
    "x",
    "a",
    "an",
    "each",
    "apiece",
    "points",
    "point",
    "gb",
    "mb",
    "kb",
    "tb",
    "ms",
    "ns",
    "us",
    "ghz",
    "mhz",
    "khz",
    "hz",
    "fps",
    "db",
    "px",
    "rem",
    "em",
    "people",
    "words",
    "lines",
    "items",
    "requests",
    "records",
    "users",
    "files",
    "rows",
    "columns",
    "ports",
    "years",
    "dollars",
];

/// `word` written as a clock time, when it reads as one.
fn clock_time(before_lead: &str, lead: &str, word: &str, next: &str) -> Option<String> {
    let found = CLOCK_DOT.captures(word)?;
    let hour: u32 = found[2].parse().ok()?;
    if !(1..=23).contains(&hour) {
        return None;
    }
    let minute = &found[3];
    let meridiem = found.get(4).map_or("", |at| at.as_str());
    let trail = &found[5];
    let follows = if trail.is_empty() {
        norm(next)
    } else {
        String::new()
    };
    if is_amount_word(&follows) || AMOUNT_FOLLOWERS.contains(&follows.as_str()) {
        return None;
    }
    let timed =
        !meridiem.is_empty() || MERIDIEMS.contains(&follows.as_str()) || follows == "o'clock";
    if !timed
        && (!LEADS.contains(&norm(lead).as_str())
            || AMOUNT_LEADS.contains(&norm(before_lead).as_str()))
    {
        return None;
    }
    Some(format!(
        "{}{}:{minute}{meridiem}{trail}",
        &found[1], &found[2]
    ))
}

const NON_TIME_LEADS: &[&str] = &["in", "since", "year", "port", "rfc", "iso", "over", "under"];

fn amount(word: &str) -> bool {
    let word = norm(word);
    is_amount_word(&word) || AMOUNT_FOLLOWERS.contains(&word.as_str())
}

fn time_anchor(next: &str, following: &str) -> bool {
    let next = norm(next);
    matches!(
        next.as_str(),
        "hours" | "local" | "utc" | "gmt" | "est" | "pst" | "cet"
    ) || matches!(next.as_str(), "your" | "my" | "our") && norm(following) == "time"
}

fn time_context(before: &str, lead: &str, next: &str, following: &str) -> bool {
    let lead = norm(lead);
    !NON_TIME_LEADS.contains(&lead.as_str())
        && !NON_TIME_LEADS.contains(&norm(before).as_str())
        && !AMOUNT_LEADS.contains(&norm(before).as_str())
        && !amount(next)
        && (LEADS.contains(&lead.as_str()) || time_anchor(next, following))
}

fn military_time(word: &str, anchored: bool) -> Option<String> {
    let core = word.trim_end_matches([',', '.', '?', '!', ';', ':']);
    if core.len() != 4 || !core.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let hour: u32 = core[..2].parse().ok()?;
    let minute: u32 = core[2..].parse().ok()?;
    (hour <= 23 && minute <= 59 && (anchored || !matches!(hour, 19 | 20)))
        .then(|| format!("{}:{}{}", &core[..2], &core[2..], &word[core.len()..]))
}

/// The written words with every dotted clock time given its colon.
pub fn clock_times(words: &mut [String]) {
    let read: Vec<String> = words.to_vec();
    for (at, word) in words.iter_mut().enumerate() {
        let mut lead = at.checked_sub(1).map_or("", |before| read[before].as_str());
        let mut before_lead = at.checked_sub(2).map_or("", |before| read[before].as_str());
        if !lead.is_empty() && ends_sentence(lead) {
            lead = "";
            before_lead = "";
        }
        let next = read.get(at + 1).map_or("", String::as_str);
        let following = read.get(at + 2).map_or("", String::as_str);
        let military = time_context(before_lead, lead, next, following)
            .then(|| military_time(&read[at], time_anchor(next, following)))
            .flatten();
        if let Some(written) = military.or_else(|| clock_time(before_lead, lead, &read[at], next)) {
            *word = written;
        }
    }
}

/// Formats clocks while preserving untouched whitespace, including v3 atoms.
/// A split range consumes only its explicit comma-separated minute token.
pub fn format_text(text: &str) -> String {
    let raw: Vec<&str> = text.split_whitespace().collect();
    let mut words: Vec<String> = raw.iter().map(|w| (*w).to_owned()).collect();
    clock_times(&mut words);
    let mut i = 0;
    while i + 3 < raw.len() {
        let h1 = raw[i].parse::<u8>().ok();
        let h2 = raw[i + 2]
            .strip_suffix(',')
            .and_then(|s| s.parse::<u8>().ok());
        let minute = raw[i + 3].trim_end_matches([',', '.', '?', '!', ';', ':']);
        let mm = minute.parse::<u8>().ok();
        let lead = i.checked_sub(1).map_or("", |n| raw[n]);
        let before = i.checked_sub(2).map_or("", |n| raw[n]);
        let next = raw.get(i + 4).copied().unwrap_or("");
        let following = raw.get(i + 5).copied().unwrap_or("");
        if matches!(raw[i + 1], "to" | "until" | "through")
            && raw[i].bytes().all(|b| b.is_ascii_digit())
            && h1.is_some_and(|h| h <= 23)
            && h2.is_some_and(|h| h <= 23)
            && minute.len() == 2
            && minute.bytes().all(|b| b.is_ascii_digit())
            && mm.is_some_and(|m| m <= 55 && m % 5 == 0)
            && !ends_sentence(lead)
            && time_context(before, lead, next, following)
        {
            words[i] = format!("{}:00", raw[i]);
            words[i + 2] = format!(
                "{}:{minute}{}",
                raw[i + 2].trim_end_matches(','),
                &raw[i + 3][minute.len()..]
            );
            words[i + 3].clear();
            i += 4;
            continue;
        }
        i += 1;
    }
    let mut out = String::new();
    let mut end = 0;
    for (i, word) in raw.iter().enumerate() {
        let start = word.as_ptr() as usize - text.as_ptr() as usize;
        if !words[i].is_empty() {
            out.push_str(&text[end..start]);
            out.push_str(&words[i]);
        }
        end = start + word.len();
    }
    out.push_str(&text[end..]);
    out
}
