use crate::{tasks, time};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Clock {
    pub items: Vec<Item>,
    pub watch: Watch,
    pub cities: Vec<(String, String)>,
    pub missed: Vec<String>,
    last_id: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Watch {
    pub started: Option<i64>,
    pub elapsed: i64,
    pub laps: Vec<i64>,
}
impl Watch {
    pub fn at(&self, now: i64) -> i64 {
        self.elapsed + self.started.map_or(0, |s| (now - s).max(0))
    }
    pub fn toggle(&mut self, now: i64) {
        self.elapsed = self.at(now);
        self.started = if self.started.is_some() {
            None
        } else {
            Some(now)
        };
    }
    pub fn splits(&self) -> Vec<i64> {
        self.laps
            .iter()
            .scan(0, |prev, &at| {
                let split = at - *prev;
                *prev = at;
                Some(split)
            })
            .collect()
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Item {
    pub id: u64,
    pub name: String,
    pub due: Option<i64>,
    pub sound: u8,
    pub snooze: u8,
    pub kind: Kind,
}
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum Kind {
    Alarm {
        minute: u16,
        days: u8,
    },
    Timer {
        length: i64,
        left: i64,
        focus: Option<u8>,
    },
}

impl Item {
    pub fn alarm(minute: u16) -> Self {
        Self {
            id: 0,
            name: "Alarm".into(),
            due: None,
            sound: 1,
            snooze: 5,
            kind: Kind::Alarm { minute, days: 0 },
        }
    }
    pub fn timer(name: String, length: i64) -> Self {
        Self {
            kind: Kind::Timer {
                length,
                left: length,
                focus: None,
            },
            name,
            ..Self::alarm(0)
        }
    }
    pub fn focus(stage: u8) -> Self {
        let (name, minutes) = match stage {
            7 => ("Long break", 15),
            i if i % 2 == 1 => ("Short break", 5),
            _ => ("Focus", 25),
        };
        let length = minutes * 60000;
        Self {
            name: format!("{name}  ·  {} of 4", stage / 2 + 1),
            kind: Kind::Timer {
                length,
                left: length,
                focus: Some(stage),
            },
            ..Self::alarm(0)
        }
    }
    pub fn parse(s: &str) -> Result<Self> {
        let (cmd, rest) = s
            .trim()
            .split_once(' ')
            .context("Try timer 10 min or alarm 7:30.")?;
        match cmd {
            "timer" => {
                let (name, length) = time::timer(rest)?;
                Ok(Self::timer(name, length))
            }
            "alarm" => Ok(Self::alarm(time::alarm(rest)?)),
            _ => bail!("Try timer 10 min or alarm 7:30."),
        }
    }
    /// Ends a timer before its time; it can be started again from the beginning.
    pub fn stop(&mut self) -> Result<()> {
        self.due = None;
        if let Kind::Timer { ref mut left, .. } = self.kind {
            *left = 0;
        }
        Ok(())
    }
    /// More time for a timer that runs or pauses.
    pub fn add(&mut self, minutes: i64) -> Result<()> {
        let more = minutes * 60000;
        if let Kind::Timer { ref mut left, ref mut length, .. } = self.kind {
            match &mut self.due {
                Some(due) => *due += more,
                None => *left += more,
            }
            *length += more;
        }
        Ok(())
    }
    pub fn toggle(&mut self, now: i64) -> Result<()> {
        if let Some(due) = self.due.take() {
            if let Kind::Timer { ref mut left, .. } = self.kind {
                *left = (due - now).max(0);
            }
        } else {
            self.due = Some(match self.kind {
                Kind::Alarm { minute, days } => time::next(now, minute, days, &time::here())?,
                Kind::Timer { length, left, .. } => now + if left > 0 { left } else { length },
            });
        }
        Ok(())
    }
}

impl Clock {
    pub fn item(&mut self, id: u64) -> Result<&mut Item> {
        self.items
            .iter_mut()
            .find(|i| i.id == id)
            .context("This reminder was removed.")
    }
    pub fn save(&mut self, mut item: Item, now: i64) -> Result<()> {
        item.due = None;
        item.toggle(now)?;
        if item.id == 0 {
            self.last_id = (self.last_id + 1).max(now as u64);
            item.id = self.last_id;
            self.items.insert(0, item);
        } else {
            let id = item.id;
            *self.item(id)? = item;
        }
        Ok(())
    }
    pub fn fire(&mut self, id: u64, now: i64) -> Result<Option<Item>> {
        let item = self.item(id)?;
        let Some(due) = item.due.filter(|&at| at <= now + 1000) else {
            return Ok(None);
        };
        let ringing = item.clone();
        let missed = now - due >= 60000;
        item.due = None;
        match item.kind {
            Kind::Alarm { days, .. } if days != 0 => item.toggle(now.max(due))?,
            Kind::Timer {
                focus: Some(stage), ..
            } if !missed => {
                *item = Item {
                    id,
                    ..Item::focus((stage + 1) % 8)
                };
                item.toggle(now)?;
            }
            Kind::Timer { ref mut left, .. } => *left = 0,
            _ => {}
        }
        if missed {
            self.miss(ringing.name);
            Ok(None)
        } else {
            Ok(Some(ringing))
        }
    }
    pub fn miss(&mut self, name: String) {
        self.missed.insert(0, name);
        self.missed.truncate(20);
    }
    pub fn snooze(&mut self, ring: &Item, now: i64) -> Result<()> {
        let item = self.item(ring.id)?;
        ensure!(item.name == ring.name, "This reminder has changed.");
        item.due = Some(now + i64::from(ring.snooze) * 60000);
        Ok(())
    }
    pub fn recover(&mut self, now: i64) -> Result<()> {
        let late: Vec<_> = self
            .items
            .iter()
            .filter(|i| i.due.is_some_and(|at| now - at >= 60000))
            .map(|i| i.id)
            .collect();
        for id in late {
            self.fire(id, now)?;
        }
        Ok(())
    }
}

pub fn path() -> Result<PathBuf> {
    Ok(glaze_config::dir()?.join("clock.json"))
}
pub fn read() -> Result<Clock> {
    match fs::read(path()?) {
        Ok(data) => serde_json::from_slice(&data).context("Clock could not read your reminders."),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Clock::default()),
        Err(e) => Err(e.into()),
    }
}

// Lock across the window, ring cards and agents. Never write a window's stale snapshot.
pub fn change(edit: impl FnOnce(&mut Clock) -> Result<()>) -> Result<Clock> {
    let path = path()?;
    fs::create_dir_all(glaze_config::dir()?)?;
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"))?;
    lock.lock()?;
    let before = read()?;
    let mut after = before.clone();
    edit(&mut after)?;
    commit(&path, &before, &after)?;
    Ok(after)
}

fn commit(path: &std::path::Path, before: &Clock, after: &Clock) -> Result<()> {
    let data = serde_json::to_vec(after)?;
    if data == serde_json::to_vec(before)? {
        return Ok(());
    }
    let temp = path.with_extension("tmp");
    fs::write(&temp, data)?;
    let mut rollback = Vec::new();
    let result = (|| -> Result<()> {
        let due = |c: &Clock, id| c.items.iter().find(|i| i.id == id).and_then(|i| i.due);
        for item in before.items.iter().chain(
            after
                .items
                .iter()
                .filter(|i| !before.items.iter().any(|old| old.id == i.id)),
        ) {
            let (a, b) = (due(before, item.id), due(after, item.id));
            if a != b {
                tasks::set(item.id, b)?;
                rollback.push((item.id, a));
            }
        }
        fs::rename(&temp, path)?;
        Ok(())
    })();
    if let Err(e) = result {
        for (id, old) in rollback {
            let _ = tasks::set(id, old);
        }
        return Err(e);
    }
    Ok(())
}

#[test]
fn missed_once_and_snoozed_from_now() -> Result<()> {
    let mut c = Clock::default();
    c.save(Item::parse("timer tea 4 min")?, 1000)?;
    c.recover(302000)?;
    c.recover(303000)?;
    assert_eq!(c.missed, ["tea"]);
    let id = c.items[0].id;
    c.item(id)?.toggle(304000)?;
    let ringing = c.fire(id, 544000)?.unwrap();
    c.snooze(&ringing, 550000)?;
    assert_eq!(c.item(id)?.due, Some(850000));
    assert!(c.fire(id, 550000)?.is_none());
    Ok(())
}

#[test]
fn a_timer_from_the_bar_takes_more_time_pauses_and_stops() -> Result<()> {
    let mut c = Clock::default();
    c.save(Item::parse("timer tea 4 min")?, 1000)?;
    let id = c.items[0].id;
    c.item(id)?.add(5)?;
    assert_eq!(c.items[0].due, Some(541000));
    c.item(id)?.toggle(61000)?;
    c.item(id)?.add(1)?;
    assert!(matches!(c.items[0].kind, Kind::Timer { left: 540000, length: 600000, .. }));
    c.item(id)?.stop()?;
    c.item(id)?.toggle(70000)?;
    assert_eq!(c.items[0].due, Some(670000), "from the beginning");
    Ok(())
}

#[test]
fn focus_runs_through_the_long_break() -> Result<()> {
    let mut c = Clock::default();
    c.save(Item::focus(0), 1)?;
    for minutes in [25, 5, 25, 5, 25, 5, 25, 15] {
        let at = c.items[0].due.unwrap();
        assert!(matches!(c.items[0].kind,Kind::Timer{length,..} if length==minutes*60000));
        c.fire(1, at)?;
    }
    assert!(c.items[0].kind == Item::focus(0).kind);
    Ok(())
}
