//! Quick typing: `lunch 13:00`, `dentist friday at 3pm`, `remind me to call Ada in 20 minutes`,
//! `todo buy milk`, `note the door code`, `timer 10 tea`. One line becomes something kept.

use std::time::Duration;

use glaze_bars::clock;
use glaze_config::calls;
use glaze_ui::calendar::Date;

use super::super::Cx;
use super::{item, when};
use crate::agenda;
use crate::widgets::time::{Stamp, day_label_from, parse_day, parse_length};

#[derive(Debug, Clone, PartialEq)]
pub enum Plan {
    /// `time` as hour and minute; without one it is for the whole day.
    Event { title: String, date: Date, time: Option<(u32, u32)> },
    Todo(String),
    Note(String),
    /// Without a name it is empty.
    Timer { name: String, length: Duration },
}

/// The longest sentence read, in words.
const WORDS: usize = 40;

/// What `query` asks to keep, and whether that is surely what is meant: a day alone can also
/// be part of a name ("Black Friday").
pub fn read(query: &str, now: Stamp) -> Option<(Plan, bool)> {
    let query = query.trim();
    if let Some(plan) = timer(query) {
        return Some((plan, true));
    }
    let after = |starts: &[&str]| starts.iter().find_map(|start| after(query, start));
    if let Some(text) = after(&["todo ", "to do ", "to-do "]) {
        return Some((Plan::Todo(capital(text)), true));
    }
    if let Some(text) = after(&["note ", "note: "]) {
        return Some((Plan::Note(capital(text)), true));
    }
    let asked = after(&["remind me ", "remember to "]);
    let mut words: Vec<&str> = asked.unwrap_or(query).split_whitespace().collect();
    if words.len() > WORDS {
        return None;
    }
    let (date, time) = moment(&mut words, now, asked.is_some());
    let fill: &[&str] = if asked.is_some() { &["to", "about", "that", "of"] } else { &["add", "schedule", "event"] };
    if words.len() > 1 && fill.iter().any(|w| w.eq_ignore_ascii_case(words[0])) {
        words.remove(0);
    }
    let title = capital(&words.join(" "));
    if !title.contains(char::is_alphabetic) {
        return None;
    }
    let date = match (date, time) {
        (None, None) if asked.is_some() => return Some((Plan::Todo(title), true)),
        (None, None) => return None,
        (Some(date), _) if date < now.date => return None,
        (Some(date), _) => date,
        // The next time the clock says so.
        (None, Some(time)) => now.date.add_days(i64::from(time <= (now.hour, now.minute))),
    };
    Some((Plan::Event { title, date, time }, time.is_some() || asked.is_some()))
}

impl Plan {
    pub fn todo(text: &str) -> Self {
        Self::Todo(capital(text))
    }

    /// The row's name and what is said after it.
    pub fn says(&self, today: Date) -> (String, String) {
        match self {
            Self::Event { title, date, time } => {
                let (title, link) = calls::apart(title);
                let when = at(*date, *time, today);
                let leads = link.and_then(|link| calls::service(link).or_else(|| calls::host(link)));
                (format!("Add “{title}”"), leads.map_or(when.clone(), |leads| format!("{when} · {leads}")))
            }
            Self::Todo(text) => (format!("Add “{text}”"), "To do".into()),
            Self::Note(text) => (format!("Note “{text}”"), QUICK.into()),
            Self::Timer { name, length } if name.is_empty() => (format!("Start a timer for {}", long(*length)), String::new()),
            Self::Timer { name, length } => (format!("Start “{name}” for {}", long(*length)), String::new()),
        }
    }
}

/// Keeps it, and what to say about that: a timer that runs in the bar says it itself.
pub fn keep(plan: &Plan, cx: &mut Cx) -> Result<Option<String>, String> {
    let said = match plan {
        Plan::Event { title, date, time } => {
            let clock = time.map_or_else(String::new, |(hour, minute)| format!("{hour:02}:{minute:02}"));
            agenda::change(|a| a.add_event(title, &date.key(), &clock))?;
            format!("{}: {}", calls::apart(title).0, at(*date, *time, Stamp::now().date))
        }
        Plan::Todo(text) => {
            agenda::change(|a| a.add_todo(text))?;
            format!("To do: {text}")
        }
        Plan::Note(text) => {
            if !item::launch("ctl", &["notes_write", QUICK, "--text", text, "--how", "add", "--as", "The launcher"]) {
                return Err("Glaze Notes isn’t installed".into());
            }
            format!("Kept in “{QUICK}”")
        }
        Plan::Timer { name, length } => {
            // Beside one that runs already, and without a place on the bar, it is Clock's.
            if !cx.bars.start_timer(name, *length) && !item::launch("clock", &[&format!("timer {name} {}s", length.as_secs())]) {
                return Err("Glaze Clock isn’t installed".into());
            }
            return Ok(None);
        }
    };
    Ok(Some(said))
}

/// The note that quick ones go under.
pub const QUICK: &str = "Quick notes";

/// `Tomorrow at 13:00`.
pub fn at(date: Date, time: Option<(u32, u32)>, today: Date) -> String {
    let day = match date.ordinal() - today.ordinal() {
        0 => "Today".into(),
        1 => "Tomorrow".into(),
        _ => day_label_from(date, today),
    };
    match time {
        Some((hour, minute)) => format!("{day} at {}", clock::time_text(&clock::preferences(), hour, minute, None)),
        None => day,
    }
}

/// `1 hour 30 minutes`.
fn long(length: Duration) -> String {
    let seconds = length.as_secs();
    let parts = [(seconds / 3600, "hour"), (seconds / 60 % 60, "minute"), (seconds % 60, "second")];
    let said = |(n, unit): (u64, &str)| (n > 0).then(|| format!("{n} {unit}{}", if n == 1 { "" } else { "s" }));
    parts.into_iter().filter_map(said).collect::<Vec<_>>().join(" ")
}

/// What follows `start`, however it is written.
fn after<'a>(text: &'a str, start: &str) -> Option<&'a str> {
    let head = text.get(..start.len())?;
    let rest = text[start.len()..].trim();
    (head.eq_ignore_ascii_case(start) && !rest.is_empty()).then_some(rest)
}

fn capital(text: &str) -> String {
    let text = text.trim();
    if text.starts_with("https://") {
        return text.into();
    }
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

/// `timer 10 tea`, `timer tea 10m`, `10 minute tea timer`, `set a timer for 1h 30m`.
fn timer(query: &str) -> Option<Plan> {
    let query = after(query, "set a ").or_else(|| after(query, "start a ")).unwrap_or(query);
    let last = |word: &str| query.len().checked_sub(word.len()).and_then(|at| query.get(at..)).is_some_and(|end| end.eq_ignore_ascii_case(word));
    let said = match after(query, "timer ") {
        Some(rest) => after(rest, "for ").unwrap_or(rest),
        None if last(" timer") && query.starts_with(|c: char| c.is_ascii_digit()) => &query[..query.len() - " timer".len()],
        None => return None,
    };
    let words: Vec<&str> = said.split_whitespace().collect();
    if words.len() > WORDS {
        return None;
    }
    // The longest run of words at either end that is a length; the others are its name.
    (1..=words.len()).rev().find_map(|count| {
        let split = words.len() - count;
        let whole = |length: &[&str], name: &[&str]| {
            let length = Duration::from_millis(parse_length(&length.join(" "))? as u64);
            let name = capital(name.join(" ").strip_prefix("for ").unwrap_or(&name.join(" ")));
            Some(Plan::Timer { name, length })
        };
        whole(&words[..count], &words[count..]).or_else(|| whole(&words[split..], &words[..split]))
    })
}

/// Takes the day and the time out of a sentence.
fn moment(words: &mut Vec<&str>, now: Stamp, asked: bool) -> (Option<Date>, Option<(u32, u32)>) {
    // "in 20 minutes", "in an hour", "in 3 days"
    let ahead = take(words, 3, &["in"], |text, led| led.then(|| later(text, now)).flatten());
    if let Some((date, time)) = ahead {
        return (Some(date), time);
    }
    let evening = take(words, 2, &[], |text, _| matches!(text, "tonight" | "this evening").then_some(()));
    let time = take(words, 2, &["at", "by", "@"], |text, led| clock_time(text, led, evening.is_some()));
    // The short names are also words ("sat nav"), and a feast alone is a search.
    let sure = asked || time.is_some();
    let date = take(words, 3, &["on", "by", "for"], |text, led| match text {
        "now" | "yesterday" => None,
        "today" | "tomorrow" => when::date(text, now.date, false),
        _ if text.contains('/') => parse_day(text, now.date, now.date),
        _ => when::date(text, now.date, false).filter(|_| led || sure || text.ends_with("day") || text.contains(|c: char| c.is_ascii_digit())),
    });
    (date.or(evening.map(|()| now.date)), time)
}

/// Takes the run of words out that `read` understands, the longest and last first, and the word
/// before it when that is one of `before` (said to `read` as `true`).
fn take<T>(words: &mut Vec<&str>, most: usize, before: &[&str], read: impl Fn(&str, bool) -> Option<T>) -> Option<T> {
    for count in (1..=most.min(words.len())).rev() {
        for start in (0..=words.len() - count).rev() {
            let led = start > 0 && before.iter().any(|b| b.eq_ignore_ascii_case(words[start - 1]));
            if let Some(found) = read(&words[start..start + count].join(" ").to_lowercase(), led) {
                words.drain(start - usize::from(led)..start + count);
                return Some(found);
            }
        }
    }
    None
}

/// `15:30`, `3pm`; after "at" also `8`, `noon` and `8.30`.
fn clock_time(text: &str, led: bool, evening: bool) -> Option<(u32, u32)> {
    let clear = text.contains(':') || text.ends_with("am") || text.ends_with("pm") || text.ends_with("m.");
    if (clear || led) && let Some(time) = when::clock_time(text) {
        return Some(time);
    }
    // "At 8" is in the evening tonight and in the morning otherwise; nobody means 3 at night.
    let hour: u32 = text.parse().ok().filter(|hour| led && (1..=12).contains(hour))?;
    Some((if hour < 7 || (evening && hour < 12) { hour + 12 } else { hour }, 0))
}

/// The day, and the time where the length is one of hours or minutes.
fn later(text: &str, now: Stamp) -> Option<(Date, Option<(u32, u32)>)> {
    let (count, unit) = text.split_once(' ').unwrap_or(("", text));
    let count = if matches!(count, "a" | "an" | "one") { "1" } else { count };
    let days = match unit.trim_end_matches('s') {
        "day" => 1,
        "week" => 7,
        _ if text == "half an hour" => return later("30 minutes", now),
        _ => {
            let at = Stamp::at(now.ms + parse_length(&format!("{count} {unit}"))?);
            return Some((at.date, Some((at.hour, at.minute))));
        }
    };
    let count: i64 = count.parse().ok().filter(|n| (1..=1000).contains(n))?;
    Some((now.date.add_days(count * days), None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::time::local_epoch;

    /// Friday 25 December 2026, 14:30.
    fn now() -> Stamp {
        let date = Date { year: 2026, month: 12, day: 25 };
        Stamp::at(local_epoch(date, 14, 30).unwrap())
    }

    /// `title | date time`, with a `?` where it may be something else.
    fn event(query: &str) -> Option<String> {
        match read(query, now())? {
            (Plan::Event { title, date, time }, sure) => {
                let time = time.map_or_else(String::new, |(h, m)| format!(" {h:02}:{m:02}"));
                Some(format!("{title} | {}{time}{}", date.key(), if sure { "" } else { "?" }))
            }
            _ => None,
        }
    }

    #[test]
    fn days_and_times_are_found_anywhere_in_a_sentence() {
        for (query, kept) in [
            ("lunch 15:00", "Lunch | 2026-12-25 15:00"),
            ("lunch 13:00", "Lunch | 2026-12-26 13:00"),
            ("https://us02web.zoom.us/j/812 16:00", "https://us02web.zoom.us/j/812 | 2026-12-25 16:00"),
            ("lunch tomorrow 13:00", "Lunch | 2026-12-26 13:00"),
            ("tomorrow at 1pm lunch with Ada", "Lunch with Ada | 2026-12-26 13:00"),
            ("dentist monday at 3 pm", "Dentist | 2026-12-28 15:00"),
            ("dentist sat 9:15", "Dentist | 2026-12-26 09:15"),
            ("call Ada 5 jan at 9", "Call Ada | 2027-01-05 09:00"),
            ("dinner tonight at 8", "Dinner | 2026-12-25 20:00"),
            ("Mum's birthday 3 march", "Mum's birthday | 2027-03-03?"),
            ("rent on 2027-01-01", "Rent | 2027-01-01?"),
            ("add gym friday", "Gym | 2027-01-01?"),
            ("remind me to call Ada in 20 minutes", "Call Ada | 2026-12-25 14:50"),
            ("remind me in an hour to stretch", "Stretch | 2026-12-25 15:30"),
            ("pay the rent in 3 days", "Pay the rent | 2026-12-28?"),
            ("Remind me about the oven at 6", "The oven | 2026-12-25 18:00"),
        ] {
            assert_eq!(event(query).as_deref(), Some(kept), "{query}");
        }
    }

    #[test]
    fn a_search_stays_a_search() {
        for query in [
            "friday", "13:00", "at 5pm", "sat nav", "sun valley", "now playing", "midnight club", "python 3.14", "movie at home", "photos",
            "christmas songs", "report 2026-12-01", "march 5", "room 25", "check in", "timer", "10 downing street", "notepad", "todo", "note ",
        ] {
            assert_eq!(read(query, now()), None, "{query}");
        }
    }

    #[test]
    fn things_to_do_notes_and_timers() {
        let is = |query: &str, plan: Plan| assert_eq!(read(query, now()), Some((plan, true)), "{query}");
        is("todo buy milk friday", Plan::Todo("Buy milk friday".into()));
        is("remind me to buy milk", Plan::Todo("Buy milk".into()));
        is("NOTE the door code is 4711", Plan::Note("The door code is 4711".into()));
        let timer = |name: &str, minutes: u64| Plan::Timer { name: name.into(), length: Duration::from_secs(minutes * 60) };
        is("timer 10", timer("", 10));
        is("timer 10 tea", timer("Tea", 10));
        is("timer tea 10m", timer("Tea", 10));
        is("timer 1h 30m slow roast", timer("Slow roast", 90));
        is("set a timer for 5 minutes", timer("", 5));
        is("10 minute tea timer", timer("Tea", 10));
        assert_eq!(read("timer tea", now()), None);
    }

    #[test]
    fn it_says_what_will_be_kept() {
        let today = now().date;
        let says = |query: &str| read(query, now()).unwrap().0.says(today);
        assert!(says("lunch tomorrow 13:00").1.starts_with("Tomorrow at "));
        assert_eq!(says("dinner tonight").1, "Today");
        assert_eq!(says("timer 1:30 egg").0, "Start “Egg” for 1 minute 30 seconds");
        assert_eq!(says("timer 90").0, "Start a timer for 1 hour 30 minutes");
    }
}
