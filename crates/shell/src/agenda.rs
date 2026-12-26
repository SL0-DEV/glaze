//! The shared list of plans and things to do (`glaze_config::agenda`) as the shell keeps it: read
//! once, again when its file changed, and with the times at which one of the plans is near. Plans of
//! a calendar connected elsewhere are near the same way.

use std::cell::RefCell;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

use glaze_bars::system;
use glaze_config::agenda::{Agenda, Event};
use glaze_config::calls;
use glaze_integrations::{Data, Lease, Provider, calendar};
use glaze_ui::calendar::Date;

use crate::integrations;
use crate::kept::Kept;
use crate::widgets::time::{epoch_ms, local_epoch};

/// How long before its time a plan shows up by itself, and how long it stays after: a call can
/// still be joined then.
const AHEAD: i64 = 10 * 60_000;
const AFTER: i64 = 60_000;
const LATE: i64 = 10 * 60_000;
/// How long a call can still be joined from the day's list.
const CALL: i64 = 4 * 60 * 60_000;

thread_local! {
    static KEPT: Kept<Agenda> = const { Kept::new("agenda", Agenda::load) };
    static CONNECTED: RefCell<Connected> = RefCell::default();
}

/// What a calendar connected elsewhere has planned, and the plan that was opened last.
#[derive(Default)]
struct Connected {
    lease: Option<Lease>,
    /// The integrations' state this lease was asked for in.
    generation: Option<u64>,
    snapshot: Option<u64>,
    events: Vec<Event>,
    opened: Option<(u64, String)>,
    revision: u64,
}

impl Connected {
    /// Takes in what changed there. Without a connected calendar nothing runs for it.
    fn follow(&mut self) {
        if cfg!(test) {
            return;
        }
        let generation = integrations::generation();
        if self.generation.replace(generation) != Some(generation) {
            let wanted = integrations::config().calendar.enabled && calendar::connected();
            // While a game or the lock screen holds everything back, the plans read last still count.
            self.lease = wanted.then(|| integrations::acquire(Provider::Calendar).ok()).flatten();
            self.snapshot = None;
            if !wanted && !self.events.is_empty() {
                self.events.clear();
                self.revision += 1;
            }
        }
        let known = self.snapshot;
        let news = self.lease.as_ref().and_then(|lease| lease.with_snapshot(|s| (Some(s.revision) != known).then(|| s.clone())));
        let Some(news) = news else { return };
        self.snapshot = Some(news.revision);
        if let Some(Data::Calendar(data)) = news.data {
            let today = crate::widgets::time::Stamp::now().date.key();
            let events = calendar::view_events(&data).iter().map(planned).filter(|e| e.date >= today && !e.time.is_empty()).collect();
            if self.events != events {
                self.events = events;
                self.revision += 1;
            }
        }
    }
}

/// An event as [`calendar::view_events`] gives it.
fn planned(event: &serde_json::Value) -> Event {
    let text = |key: &str| event[key].as_str().unwrap_or_default().to_owned();
    let mut id = DefaultHasher::new();
    text("id").hash(&mut id);
    // The shared list counts its own from 1.
    let id = id.finish() | 1 << 63;
    let title = text("title").split_whitespace().collect::<Vec<_>>().join(" ");
    Event { id, title, date: text("date"), time: text("time"), link: text("link"), color: 0 }
}

/// Gives the connected calendar back, before the integrations end.
pub fn let_go() {
    CONNECTED.take();
}

/// Goes up with every change.
pub fn revision() -> u64 {
    KEPT.with(Kept::revision) + CONNECTED.with_borrow(|c| c.revision)
}

/// What the button of a plan with this link says.
pub fn way(link: &str) -> Option<&'static str> {
    calls::host(link).map(|_| if calls::service(link).is_some() { "Join" } else { "Open" })
}

/// Opens the page a plan takes place on. It isn't near any more then.
pub fn go(id: Option<u64>, date: &str, link: &str) {
    if calls::host(link).is_none() {
        return;
    }
    system::open(link.to_owned());
    if let Some(id) = id {
        CONNECTED.with_borrow_mut(|c| {
            c.opened = Some((id, date.to_owned()));
            c.revision += 1;
        });
    }
}

pub fn with<T>(read: impl FnOnce(&Agenda) -> T) -> T {
    KEPT.with(|kept| kept.with(read))
}

/// Its file changed.
pub fn reload() {
    KEPT.with(Kept::reload);
}

/// Changes it for everyone.
pub fn change<T>(change: impl FnOnce(&mut Agenda) -> anyhow::Result<T>) -> Result<T, String> {
    KEPT.with(|kept| kept.change(change, |change| Agenda::change(change)))
}

/// When a plan of `date` at `time` (`13:00`) starts, in milliseconds since 1970. All day long is no
/// start.
fn starts(date: Date, time: &str) -> Option<i64> {
    let (hour, minute) = time.split_once(':')?;
    local_epoch(date, hour.parse().ok()?, minute.parse().ok()?)
}

fn start(event: &Event) -> Option<i64> {
    starts(Date::parse(&event.date)?, &event.time)
}

/// Whether the call a plan is about was over long ago: there is nothing to join any more.
pub fn hung_up(date: Date, time: &str, link: &str, now: i64) -> bool {
    calls::service(link).is_some() && starts(date, time).is_some_and(|at| at + CALL < now)
}

/// The next plan that is near at `now`, and the minutes until it starts.
pub fn near(now: i64) -> Option<(Event, i64)> {
    all(|events| near_in(events, now))
}

/// The plans of the shared list and of a connected calendar that weren't opened yet.
fn all<T>(read: impl Fn(&[&Event]) -> T) -> T {
    with(|agenda| {
        CONNECTED.with_borrow(|c| {
            let opened = |e: &Event| c.opened.as_ref().is_some_and(|(id, date)| *id == e.id && *date == e.date);
            read(&agenda.events.iter().chain(&c.events).filter(|e| !opened(e)).collect::<Vec<_>>())
        })
    })
}

fn after(event: &Event) -> i64 {
    if event.link.is_empty() { AFTER } else { LATE }
}

fn near_in(events: &[&Event], now: i64) -> Option<(Event, i64)> {
    let close = events.iter().filter_map(|e| Some((e, start(e)?)));
    let close = close.filter(|(e, at)| (at - AHEAD..at + after(e)).contains(&now));
    let (event, at) = close.min_by_key(|(_, at)| (at - now).abs())?;
    Some(((*event).clone(), ((at - now).max(0) + 59_999) / 60_000))
}

/// When [`near`] says something else next.
pub fn next_change(now: i64) -> Option<i64> {
    all(|events| next_change_in(events, now))
}

fn next_change_in(events: &[&Event], now: i64) -> Option<i64> {
    let times = |event: &&Event| {
        let at = start(event)?;
        // Every minute while it is near.
        let minute = (at - now).rem_euclid(60_000);
        let next = now + if minute == 0 { 60_000 } else { minute };
        let gone = at + after(event);
        Some([Some(at - AHEAD), (at - AHEAD..gone).contains(&now).then_some(next), Some(gone)])
    };
    events.iter().filter_map(times).flatten().flatten().filter(|at| *at > now).min()
}

/// Whoever shows the next plan keeps one of these: it wakes when there is something new to say.
#[derive(Default)]
pub struct Follow {
    pub near: Option<(Event, i64)>,
    seen: Option<u64>,
    due: Option<Instant>,
}

impl Follow {
    pub fn due(&self) -> Option<Instant> {
        self.due
    }

    /// Whether [`near`](Self::near) changed.
    pub fn tick(&mut self, now: Instant) -> bool {
        CONNECTED.with_borrow_mut(Connected::follow);
        let revision = revision();
        if self.seen == Some(revision) && self.due.is_none_or(|due| now < due) {
            return false;
        }
        self.seen = Some(revision);
        let at = epoch_ms();
        let near = near(at);
        // The clock may be set, so it is looked at once an hour at least.
        self.due = next_change(at).map(|next| now + Duration::from_millis((next - at).clamp(5, 3_600_000) as u64));
        let changed = near != self.near;
        self.near = near;
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_shows_up_ten_minutes_before_it_starts() {
        let mut agenda = Agenda::default();
        agenda.add_event("Standup", "2026-12-25", "09:30").unwrap();
        agenda.add_event("Holiday", "2026-12-25", "").unwrap();
        agenda.add_event("Lunch", "2026-12-25", "13:00").unwrap();
        let agenda = agenda.events.iter().collect::<Vec<_>>();
        let at = local_epoch(Date::parse("2026-12-25").unwrap(), 9, 30).unwrap();
        let minutes = |m: i64| at + m * 60_000;
        assert_eq!(near_in(&agenda, minutes(-11)), None);
        assert_eq!(next_change_in(&agenda, minutes(-11)), Some(minutes(-10)));
        let title = |now| near_in(&agenda, now).map(|(e, left)| (e.title, left));
        assert_eq!(title(minutes(-10)), Some(("Standup".into(), 10)));
        assert_eq!(title(minutes(-3) + 1000), Some(("Standup".into(), 3)));
        assert_eq!(next_change_in(&agenda, minutes(-3) + 1000), Some(minutes(-2)));
        assert_eq!(title(minutes(0)), Some(("Standup".into(), 0)));
        assert_eq!(next_change_in(&agenda, minutes(0)), Some(minutes(1)));
        assert_eq!(title(minutes(1)), None);
        // Then the wait for lunch.
        assert_eq!(next_change_in(&agenda, minutes(1)), Some(minutes(200)));
    }

    #[test]
    fn a_call_can_be_joined_late_until_the_next_plan_is_nearer() {
        let mut agenda = Agenda::default();
        agenda.add_event("Standup https://meet.google.com/abc", "2026-12-25", "09:30").unwrap();
        agenda.add_event("Review", "2026-12-25", "09:42").unwrap();
        let agenda = agenda.events.iter().collect::<Vec<_>>();
        let at = local_epoch(Date::parse("2026-12-25").unwrap(), 9, 30).unwrap();
        let title = |minute: i64| near_in(&agenda, at + minute * 60_000).map(|(e, left)| (e.title, left));
        assert_eq!(title(5), Some(("Standup".into(), 0)));
        assert_eq!(title(7), Some(("Review".into(), 5)));
        assert_eq!(next_change_in(&agenda, at + 5 * 60_000), Some(at + 6 * 60_000));
        assert_eq!((way("https://meet.google.com/abc"), way("https://example.com"), way("")), (Some("Join"), Some("Open"), None));
        // Hours later there is nobody left in it; a page stays a page.
        let day = Date::parse("2026-12-25").unwrap();
        let over = |link: &str, hours: i64| hung_up(day, "09:30", link, at + hours * 3_600_000);
        assert_eq!([over("https://meet.google.com/abc", 3), over("https://meet.google.com/abc", 5), over("https://example.com", 5)], [false, true, false]);
    }
}
