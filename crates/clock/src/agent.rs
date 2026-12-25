use crate::{
    state::{self, Item},
    time,
};
use anyhow::{Context, Result, bail, ensure};
use glaze_agent::{Answer, Call, SoFar};
use glaze_config::agenda::Agenda;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Set {
    command: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase", tag = "do", deny_unknown_fields)]
enum Plan {
    Event { title: String, date: Option<String>, time: Option<String> },
    Todo { title: String },
    Tick { id: u64 },
    Remove { id: u64 },
}

/// The shared list of plans and things to do (`glaze_config::agenda`).
fn plan(call: &Call, now: i64) -> Result<Agenda> {
    let today = time::local(now, &time::here())?.date().format("%Y-%m-%d").to_string();
    let plan: Plan = call.read()?;
    let (agenda, ()) = Agenda::change(|a| match &plan {
        Plan::Event { title, date, time } => a.add_event(title, date.as_deref().unwrap_or(&today), time.as_deref().unwrap_or("")).map(|_| ()),
        Plan::Todo { title } => a.add_todo(title).map(|_| ()),
        Plan::Tick { id } => a.tick(*id, &today),
        Plan::Remove { id } => a.remove(*id),
    })?;
    Ok(agenda)
}

pub fn answer(call: &Call, _: SoFar) -> Result<Answer> {
    let now = time::now();
    let agenda = match call.tool.as_str() {
        "agenda_read" => Some(Agenda::load()?),
        "agenda_change" => Some(plan(call, now).context("agenda_change")?),
        _ => None,
    };
    if let Some(Agenda { events, todos, .. }) = agenda {
        return Ok(serde_json::json!({"events": events, "todos": todos}).into());
    }
    let clock = match call.tool.as_str() {
        "clock_read" => state::read()?,
        "clock_set" => {
            let Set { command } = call.read()?;
            ensure!(command.len() <= 256, "Use a shorter name.");
            state::change(|c| {
                if let Some(id) = command.strip_prefix("stop ") {
                    let item = c.item(id.parse()?)?;
                    if item.due.is_some() {
                        item.toggle(now)?
                    }
                    return Ok(());
                }
                match command.as_str() {
                    "focus" => c.save(Item::focus(0), now),
                    "stopwatch" => {
                        if c.watch.started.is_none() {
                            c.watch.toggle(now)
                        }
                        Ok(())
                    }
                    "pause" => {
                        if c.watch.started.is_some() {
                            c.watch.toggle(now)
                        }
                        Ok(())
                    }
                    _ => c.save(Item::parse(&command)?, now),
                }
            })?
        }
        _ => bail!("Unknown Clock tool."),
    };
    Ok(serde_json::json!({"now_ms":now,"reminders":clock.items,"stopwatch_ms":clock.watch.at(now),
        "running":clock.watch.started.is_some(),"laps_ms":clock.watch.laps,"cities":clock.cities,"missed":clock.missed}).into())
}
