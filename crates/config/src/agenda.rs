//! What is planned and what is to do: one list (`%APPDATA%\glaze\agenda.json`) that the launcher,
//! the home panel, the calendars and agents share. What was written into a widget stays in that
//! widget's own storage.

use std::path::PathBuf;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::calls;

const MOST: usize = 1000;
const LONGEST: usize = 200;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Agenda {
    pub events: Vec<Event>,
    pub todos: Vec<Todo>,
    last_id: u64,
}

/// The names and formats are those of the calendar widget's own events.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Event {
    pub id: u64,
    pub title: String,
    /// `2026-12-25`
    pub date: String,
    /// `13:00`; empty for the whole day.
    pub time: String,
    pub color: u8,
    /// Where it takes place, if that is a page: a call, or anything else on `https`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub link: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Todo {
    pub id: u64,
    pub text: String,
    /// The day it was done.
    pub done: Option<String>,
}

pub fn path() -> Result<PathBuf> {
    Ok(crate::dir()?.join("agenda.json"))
}

impl Agenda {
    pub fn load() -> Result<Self> {
        crate::shared::read(&path()?)
    }

    /// Changes the list on the disk, one program at a time, and returns it as it is then.
    pub fn change<T>(change: impl FnOnce(&mut Self) -> Result<T>) -> Result<(Self, T)> {
        crate::shared::change(&path()?, change)
    }

    fn next_id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }

    /// `date` and `time` as [`Event`] keeps them.
    pub fn add_event(&mut self, title: &str, date: &str, time: &str) -> Result<u64> {
        self.put(Event { title: title.into(), date: date.into(), time: time.into(), ..Event::default() })
    }

    /// Puts `event` in place of the one with its id; without one there it is new. Its id. A link
    /// written into the title becomes the event's own.
    pub fn put(&mut self, mut event: Event) -> Result<u64> {
        if let (title, Some(link)) = calls::apart(&event.title) {
            (event.link, event.title) = (link.into(), title);
        }
        ensure!(event.link.is_empty() || calls::host(&event.link).is_some() && event.link.len() <= 2048, "A link starts with https://.");
        event.title = worded(&event.title)?;
        ensure!(is_date(&event.date), "A date looks like 2026-12-25.");
        ensure!(event.time.is_empty() || is_time(&event.time), "A time looks like 13:00.");
        let id = event.id;
        let id = match self.events.iter_mut().find(|e| e.id == id) {
            Some(old) => {
                *old = event;
                id
            }
            None => {
                ensure!(self.events.len() < MOST, "The calendar is full.");
                event.id = self.next_id();
                self.events.push(event);
                self.last_id
            }
        };
        self.events.sort_by(|a, b| (&a.date, &a.time).cmp(&(&b.date, &b.time)));
        Ok(id)
    }

    /// The to-dos as another list has them now, each with whether it is done. One keeps its id by
    /// its text.
    pub fn set_todos(&mut self, list: impl IntoIterator<Item = (String, bool)>, today: &str) {
        let mut old = std::mem::take(&mut self.todos);
        for (text, done) in list.into_iter().take(MOST) {
            let kept = old.iter().position(|t| t.text == text).map(|at| old.remove(at));
            let mut todo = kept.unwrap_or_else(|| Todo { id: self.next_id(), text, done: None });
            todo.done = done.then(|| todo.done.unwrap_or_else(|| today.into()));
            self.todos.push(todo);
        }
    }

    pub fn add_todo(&mut self, text: &str) -> Result<u64> {
        let text = worded(text)?;
        ensure!(self.todos.len() < MOST, "The list is full.");
        let id = self.next_id();
        self.todos.push(Todo { id, text, done: None });
        Ok(id)
    }

    /// Done today, or to do again. What was done on another day leaves the list then.
    pub fn tick(&mut self, id: u64, today: &str) -> Result<()> {
        let todo = self.todos.iter_mut().find(|t| t.id == id).context("It is not on the list any more.")?;
        todo.done = if todo.done.is_none() { Some(today.into()) } else { None };
        self.todos.retain(|t| t.id == id || t.done.as_deref().is_none_or(|day| day == today));
        Ok(())
    }

    /// An event or something to do.
    pub fn remove(&mut self, id: u64) -> Result<()> {
        let before = self.events.len() + self.todos.len();
        self.events.retain(|e| e.id != id);
        self.todos.retain(|t| t.id != id);
        ensure!(self.events.len() + self.todos.len() < before, "It is not on the list any more.");
        Ok(())
    }
}

fn worded(text: &str) -> Result<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    ensure!(!text.is_empty(), "Say what it is.");
    Ok(text.chars().take(LONGEST).collect())
}

/// Digits with `mark` between them, as in `form`.
fn shaped(text: &str, form: &str) -> bool {
    text.len() == form.len() && text.bytes().zip(form.bytes()).all(|(c, f)| if f == b'0' { c.is_ascii_digit() } else { c == f })
}

fn is_date(text: &str) -> bool {
    shaped(text, "0000-00-00") && (1..=12).contains(&number(&text[5..7])) && (1..=31).contains(&number(&text[8..]))
}

fn is_time(text: &str) -> bool {
    shaped(text, "00:00") && number(&text[..2]) < 24 && number(&text[3..]) < 60
}

fn number(digits: &str) -> u32 {
    digits.parse().unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::{change, read};
    use std::fs;

    #[test]
    fn the_list_is_kept_in_order_and_on_the_disk() {
        let dir = std::env::temp_dir().join(format!("glaze-agenda-{}", std::process::id()));
        let path = dir.join("agenda.json");
        let (_, late) = change(&path, |a: &mut Agenda| a.add_event("  Dinner\nwith Ada ", "2026-12-26", "19:30")).unwrap();
        change(&path, |a: &mut Agenda| a.add_event("Lunch", "2026-12-26", "13:00")).unwrap();
        let (_, milk) = change(&path, |a: &mut Agenda| a.add_todo("Buy milk")).unwrap();
        let agenda = read::<Agenda>(&path).unwrap();
        assert_eq!(agenda.events.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["Lunch", "Dinner with Ada"]);
        assert_ne!(late, milk);
        // Ids are never given twice, also after the newest went.
        change(&path, |a: &mut Agenda| a.remove(milk)).unwrap();
        let (_, bread) = change(&path, |a: &mut Agenda| a.add_todo("Bread")).unwrap();
        assert!(bread > milk);
        // Nothing is written when a change fails.
        let before = read::<Agenda>(&path).unwrap();
        assert!(change(&path, |a: &mut Agenda| { a.events.clear(); a.add_event("x", "tomorrow", "") }).is_err());
        assert_eq!(read::<Agenda>(&path).unwrap(), before);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_was_done_stays_for_the_day() {
        let mut agenda = Agenda::default();
        let (a, b) = (agenda.add_todo("a").unwrap(), agenda.add_todo("b").unwrap());
        agenda.tick(a, "2026-12-25").unwrap();
        agenda.tick(b, "2026-12-26").unwrap();
        assert_eq!(agenda.todos.iter().map(|t| t.id).collect::<Vec<_>>(), [b]);
        agenda.tick(b, "2026-12-26").unwrap();
        assert_eq!(agenda.todos[0].done, None);
        assert!(agenda.tick(a, "2026-12-26").is_err());
    }

    #[test]
    fn a_list_elsewhere_changes_only_what_it_changed() {
        let mut agenda = Agenda::default();
        let (milk, bread) = (agenda.add_todo("Milk").unwrap(), agenda.add_todo("Bread").unwrap());
        agenda.tick(milk, "2026-12-25").unwrap();
        let list = [("Eggs", false), ("Bread", true), ("Milk", true)].map(|(text, done)| (text.to_owned(), done));
        agenda.set_todos(list, "2026-12-26");
        let is = agenda.todos.iter().map(|t| (t.id, t.done.as_deref())).collect::<Vec<_>>();
        assert_eq!(is, [(3, None), (bread, Some("2026-12-26")), (milk, Some("2026-12-25"))]);
        // An event is written again in its place in time.
        let lunch = agenda.add_event("Lunch", "2026-12-25", "13:00").unwrap();
        let dinner = agenda.add_event("Dinner", "2026-12-25", "19:00").unwrap();
        let later = Event { id: lunch, title: "Late lunch".into(), date: "2026-12-26".into(), ..Event::default() };
        assert_eq!(agenda.put(later).unwrap(), lunch);
        assert_eq!(agenda.events.iter().map(|e| e.id).collect::<Vec<_>>(), [dinner, lunch]);
    }

    #[test]
    fn a_link_in_the_title_becomes_the_events_own() {
        let mut agenda = Agenda::default();
        agenda.add_event("Standup https://meet.google.com/abc-defg-hij", "2026-12-26", "10:00").unwrap();
        agenda.add_event("https://us02web.zoom.us/j/812", "2026-12-26", "11:00").unwrap();
        let is = agenda.events.iter().map(|e| (e.title.as_str(), e.link.as_str())).collect::<Vec<_>>();
        assert_eq!(is, [("Standup", "https://meet.google.com/abc-defg-hij"), ("Zoom", "https://us02web.zoom.us/j/812")]);
        // Written again without it, it stays.
        let again = Event { title: "Daily".into(), ..agenda.events[0].clone() };
        agenda.put(again).unwrap();
        assert_eq!((agenda.events[0].title.as_str(), agenda.events[0].link.is_empty()), ("Daily", false));
        assert!(agenda.put(Event { link: "file:///c:/x".into(), title: "x".into(), date: "2026-12-26".into(), ..Event::default() }).is_err());
    }

    #[test]
    fn only_real_dates_and_times_get_in() {
        let mut agenda = Agenda::default();
        for (date, time) in [("2026-13-01", ""), ("26-12-01", ""), ("2026-12-01", "24:00"), ("2026-12-01", "9:00"), ("2026-12-é", "")] {
            assert!(agenda.add_event("x", date, time).is_err(), "{date} {time}");
        }
        assert!(agenda.add_event("  ", "2026-12-01", "").is_err());
        assert!(agenda.add_event("x", "2026-12-01", "09:00").is_ok());
    }
}
