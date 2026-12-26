//! The calendar widgets and, where asked, the to-do widgets on the shared list (`crate::agenda`):
//! what the launcher, the home panel and agents add shows in them, and the other way round.

use serde_json::{Value, json};

use glaze_config::agenda::Event;

use super::model::{Model, Task, Widget};
use glaze_widgets::storage::Storage;
use super::time::Stamp;
use crate::agenda;

/// Whether `m` shows the shared list instead of one of its own.
pub fn shares(m: &Model) -> bool {
    match m.kind {
        Widget::Calendar => true,
        Widget::Todo => m.str("list", "own") == "shared",
        _ => false,
    }
}

/// Takes the shared list in when it changed, and a to-do widget's own list again when it stopped
/// sharing.
pub fn follow(m: &mut Model, storage: &mut Storage) {
    if !shares(m) {
        if m.agenda.take().is_some() {
            m.tasks = own_tasks(&m.placed.instance, storage).unwrap_or_default();
            m.counted.clear();
            (m.task_edit, m.dirty) = (None, true);
        }
        return;
    }
    // An event that is being written keeps its place.
    if m.event_draft.is_some() || m.agenda == Some(agenda::revision()) {
        return;
    }
    m.agenda = Some(agenda::revision());
    m.dirty = true;
    if m.kind == Widget::Calendar {
        m.events = agenda::with(|a| a.events.iter().map(|e| json!(e)).collect());
        return;
    }
    let today = Stamp::now().date.key();
    let tasks: Vec<_> = agenda::with(|a| {
        let shown = a.todos.iter().filter(|t| t.done.as_ref().is_none_or(|day| *day == today));
        shown.map(|t| Task { text: t.text.clone(), done: t.done.is_some() }).collect()
    });
    let place = |at: usize| tasks.iter().position(|t| Some(&t.text) == m.tasks.get(at).map(|t| &t.text));
    m.task_edit = m.task_edit.and_then(place);
    m.counted = std::mem::take(&mut m.counted).into_iter().filter_map(|(at, day)| Some((place(at)?, day))).collect();
    m.tasks = tasks;
}

/// The list a to-do widget keeps for itself.
pub fn own_tasks(id: &str, storage: &mut Storage) -> anyhow::Result<Vec<Task>> {
    let items = storage.get(id, "items")?;
    let tasks = items.as_array().into_iter().flatten().filter_map(|v| serde_json::from_value::<Task>(v.clone()).ok());
    Ok(tasks.filter(|t| !t.text.trim().is_empty()).take(300).collect())
}

/// Keeps the to-dos of a widget that shares them, once it shows them.
pub fn keep_tasks(m: &Model) -> anyhow::Result<()> {
    if m.agenda.is_none() {
        return Ok(());
    }
    let list = m.tasks.iter().map(|t| (t.text.clone(), t.done));
    let today = Stamp::now().date.key();
    agenda::change(|a| {
        a.set_todos(list, &today);
        Ok(())
    })
    .map_err(anyhow::Error::msg)
}

/// Puts a written event into the shared list, in place of the one at `index`, or takes that one
/// away (`None`).
pub fn put(m: &mut Model, index: Option<usize>, event: Option<&Value>) -> Result<(), String> {
    let old = index.and_then(|i| m.events.get(i));
    let id = old.and_then(|old| old["id"].as_u64()).unwrap_or(0);
    // The widget's editor knows nothing of links: one stays with its event.
    let link = old.and_then(|old| old["link"].as_str()).unwrap_or_default();
    agenda::change(|a| match event {
        Some(event) => a.put(Event { link: link.to_owned(), ..read(event, id) }).map(|_| ()),
        None => a.remove(id),
    })
}

fn read(event: &Value, id: u64) -> Event {
    let text = |key: &str| event[key].as_str().unwrap_or_default().to_owned();
    Event { id, title: text("title"), date: text("date"), time: text("time"), color: event["color"].as_u64().unwrap_or(0) as u8, link: String::new() }
}

/// Up to 0.6.15 every calendar widget kept events of its own. They go to the shared list, once;
/// the widget's copy stays where it is for an older Glaze.
pub fn take_over(id: &str, storage: &mut Storage) -> anyhow::Result<()> {
    let own = storage.get(id, "events")?;
    let own = own.as_array().filter(|own| !own.is_empty());
    let Some(own) = own.filter(|_| !matches!(storage.get(id, "shared"), Ok(Value::Bool(true)))) else { return Ok(()) };
    let taken = agenda::change(|a| {
        for event in own {
            if let Err(e) = a.put(read(event, 0)) {
                log::warn!("a calendar widget's event stays behind: {e:#}");
            }
        }
        Ok(())
    });
    match taken {
        Ok(()) => storage.set(id, "shared", Some(json!(true))),
        // Next time, then.
        Err(e) => {
            log::warn!("the calendar widget's events: {e}");
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_a_widget_kept_for_itself_move_once_and_stay_for_an_older_glaze() {
        let root = std::env::temp_dir().join(format!("glaze-shared-events-{}", std::process::id()));
        let mut storage = Storage::new(root.clone());
        let own = json!([
            { "id": "event-1", "title": "Dentist", "date": "2026-12-28", "time": "09:00", "color": 2 },
            { "id": "event-2", "title": "", "date": "2026-12-28" },
        ]);
        storage.set("calendar-1", "events", Some(own.clone())).unwrap();
        for _ in 0..2 {
            take_over("calendar-1", &mut storage).unwrap();
        }
        let shared = agenda::with(|a| a.events.clone());
        assert_eq!(shared.iter().map(|e| (e.title.as_str(), e.color)).collect::<Vec<_>>(), [("Dentist", 2)]);
        assert_eq!(storage.get("calendar-1", "events").unwrap(), own);
        std::fs::remove_dir_all(root).unwrap();
    }
}
