//! What agents can do with the windows of any app: see where they are, move one, and keep and
//! bring back whole layouts.

use anyhow::{Context, Result, bail, ensure};
use glaze_bars::arrange::{Place, next_display};
use glaze_bars::layouts::{self, Kept};
use glaze_bars::system;
use glaze_config::programs::Program;
use serde::Deserialize;
use serde_json::{Value, json};

pub fn list() -> Value {
    json!({"windows": layouts::windows().iter().map(told).collect::<Vec<_>>()})
}

fn told(window: &Kept) -> Value {
    let percent = |part: f32| (part * 100.0).round();
    let [left, top, width, height] = window.area.map(percent);
    json!({"id": window.window, "app": window.name, "title": window.title, "state": window.state,
        "display": glaze_agent::display_name(&window.display), "left": left, "top": top, "width": width, "height": height})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Move {
    window: Value,
    to: To,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(untagged)]
enum To {
    Place(Place),
    Other(Other),
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Other {
    NextDisplay,
    Minimized,
    /// It stays, and a small live picture of it lies on top of everything.
    LiveOnTop,
}

pub fn put(input: &Move) -> Result<Value> {
    let open = layouts::windows();
    let before = find(&open, &input.window)?;
    let window = before.window;
    if input.to == To::Other(Other::LiveOnTop) {
        // Started here and not on a thread of its own: `glaze-ctl` ends as soon as it has answered.
        let capture = Program::Capture.path().context("Glaze Capture isn’t installed.")?;
        std::process::Command::new(capture).args(["--live", &window.to_string()]).spawn()?;
        return Ok(told(before));
    }
    layouts::remember(window);
    match input.to {
        To::Place(place) => place.put(system::hwnd(window)),
        To::Other(Other::NextDisplay) => next_display(system::hwnd(window)),
        To::Other(Other::Minimized) => system::minimize(system::hwnd(window)),
        To::Other(Other::LiveOnTop) => {}
    }
    // The window moves when it gets to it. One that was there already never does.
    let mut now = None;
    for _ in 0..10 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        now = layouts::windows().into_iter().find(|w| w.window == window);
        if now.as_ref().is_none_or(|now| (now.area, now.state) != (before.area, before.state)) {
            break;
        }
    }
    now.map_or_else(|| bail!("The window has closed."), |w| Ok(told(&w)))
}

/// The one window that `wanted` names: its id, or words of its title or of its app's name.
fn find<'a>(open: &'a [Kept], wanted: &Value) -> Result<&'a Kept> {
    let words = wanted.as_str().unwrap_or_default().trim().to_lowercase();
    if let Some(id) = wanted.as_i64().or_else(|| words.parse().ok()) {
        return open.iter().find(|w| w.window as i64 == id).map_or_else(|| bail!("No window has the id {id}."), Ok);
    }
    ensure!(!words.is_empty(), "Name a window by its id, title or app.");
    let named = |w: &&Kept| w.title.iter().chain([&w.name]).any(|text| text.to_lowercase().contains(&words));
    let found: Vec<_> = open.iter().filter(named).collect();
    match found[..] {
        [one] => Ok(one),
        [] => bail!("No open window has “{words}” in its title or its app's name."),
        _ => bail!("{} windows fit “{words}”. Use an id: {}", found.len(), json!(found.iter().map(|w| told(w)).collect::<Vec<_>>())),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layouts {
    #[serde(rename = "do")]
    act: Act,
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Act {
    List,
    Save,
    Use,
    Back,
    Delete,
}

pub fn layouts(input: &Layouts) -> Result<Value> {
    match input.act {
        Act::List => {}
        Act::Save => drop(layouts::save(&input.name)?),
        Act::Delete => layouts::remove(&input.name)?,
        // The person goes on typing where they were.
        Act::Use => return Ok(json!(layouts::restore(&input.name, false)?)),
        Act::Back => return Ok(json!(layouts::put_back(false)?)),
    }
    let all = layouts::all();
    let all = all.iter().map(|l| json!({"name": l.name, "apps": l.windows.iter().map(|w| &w.name).collect::<Vec<_>>()}));
    Ok(json!({"layouts": all.collect::<Vec<_>>()}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_found_by_its_id_or_words_that_fit_only_it() {
        let window = |id, name: &str, title: &str| Kept { window: id, name: name.into(), title: Some(title.into()), ..Default::default() };
        let open = [window(11, "Notes", "Plans"), window(12, "Notes", "Shopping"), window(13, "Files", "Plans for 2027")];
        let id = |wanted: Value| find(&open, &wanted).map(|w| w.window);
        assert_eq!(id(json!(12)).unwrap(), 12);
        assert_eq!(id(json!("13")).unwrap(), 13);
        assert_eq!(id(json!("shop")).unwrap(), 12);
        assert_eq!(id(json!("files")).unwrap(), 13);
        assert!(id(json!("plans")).unwrap_err().to_string().contains("\"id\":11"));
        assert!(id(json!("")).is_err() && id(json!(14)).is_err());
    }

    #[test]
    fn every_place_an_agent_is_offered_is_known() {
        let schema = (glaze_agent::tool("window_move").unwrap().input)();
        let places = schema["properties"]["to"]["enum"].as_array().unwrap();
        assert_eq!(places.len(), 19);
        for place in places {
            serde_json::from_value::<To>(place.clone()).unwrap();
        }
    }
}
