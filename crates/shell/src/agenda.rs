//! The shared list of plans and things to do (`glaze_config::agenda`) as the shell keeps it: read
//! once, again when its file changed, and with the times at which one of the plans is near.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use glaze_config::agenda::{Agenda, Event};
use glaze_ui::calendar::Date;

use crate::widgets::time::{epoch_ms, local_epoch};

/// How long before its time a plan shows up by itself, and how long it stays after.
const AHEAD: i64 = 10 * 60_000;
const AFTER: i64 = 60_000;

#[derive(Default)]
struct Kept {
    agenda: Option<Agenda>,
    revision: u64,
}

thread_local! {
    static KEPT: RefCell<Kept> = RefCell::default();
}

/// Goes up with every change.
pub fn revision() -> u64 {
    KEPT.with_borrow(|kept| kept.revision)
}

/// The list as it was last read. One that can't be read counts as empty, and is not written over.
pub fn with<T>(read: impl FnOnce(&Agenda) -> T) -> T {
    KEPT.with_borrow_mut(|kept| {
        read(kept.agenda.get_or_insert_with(|| {
            // Tests start with an empty one and keep it in memory.
            if cfg!(test) {
                return Agenda::default();
            }
            Agenda::load().inspect_err(|e| log::warn!("agenda: {e:#}")).unwrap_or_default()
        }))
    })
}

/// Its file changed.
pub fn reload() {
    KEPT.with_borrow_mut(|kept| {
        kept.agenda = None;
        kept.revision += 1;
    });
}

/// Changes it for everyone.
pub fn change<T>(change: impl FnOnce(&mut Agenda) -> anyhow::Result<T>) -> Result<T, String> {
    let keep = || {
        if cfg!(test) {
            let mut agenda = with(Agenda::clone);
            let done = change(&mut agenda)?;
            return Ok((agenda, done));
        }
        Agenda::change(change)
    };
    let (agenda, done) = keep().map_err(|e: anyhow::Error| format!("{e:#}"))?;
    KEPT.with_borrow_mut(|kept| {
        kept.agenda = Some(agenda);
        kept.revision += 1;
    });
    Ok(done)
}

/// When `event` starts, in milliseconds since 1970. All day long is no start.
fn start(event: &Event) -> Option<i64> {
    let (hour, minute) = event.time.split_once(':')?;
    local_epoch(Date::parse(&event.date)?, hour.parse().ok()?, minute.parse().ok()?)
}

/// The next plan that is near at `now`, and the minutes until it starts.
pub fn near(now: i64) -> Option<(Event, i64)> {
    with(|agenda| near_in(agenda, now))
}

fn near_in(agenda: &Agenda, now: i64) -> Option<(Event, i64)> {
    let close = agenda.events.iter().filter_map(|e| Some((e, start(e)?)));
    let (event, at) = close.filter(|(_, at)| (at - AHEAD..at + AFTER).contains(&now)).min_by_key(|(_, at)| *at)?;
    Some((event.clone(), ((at - now).max(0) + 59_999) / 60_000))
}

/// When [`near`] says something else next.
pub fn next_change(now: i64) -> Option<i64> {
    with(|agenda| next_change_in(agenda, now))
}

fn next_change_in(agenda: &Agenda, now: i64) -> Option<i64> {
    let times = |at: i64| {
        // Every minute while it is near.
        let minute = (at - now).rem_euclid(60_000);
        let next = now + if minute == 0 { 60_000 } else { minute };
        [Some(at - AHEAD), (at - AHEAD..at).contains(&now).then_some(next), Some(at + AFTER)]
    };
    agenda.events.iter().filter_map(start).flat_map(times).flatten().filter(|at| *at > now).min()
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
}
