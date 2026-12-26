//! Carries out the tools of `glaze_agent::TOOLS`, for the command line and for MCP alike: its own
//! here, the rest by asking the app they belong to. It alone writes settings and keeps the list
//! of what can be undone, whatever app a change came from.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use glaze_agent::{Answer, Call, Program, Running, Then, Tool};
use glaze_config::shelf::Shelf;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use crate::agent::docs::{
    DocId, InspectOptions, current_grid_spec, inspect_displays, inspect_doc,
    inspect_widgets_catalog,
};
use crate::agent::places::{self, Screen};
use crate::agent::patch::{
    AgentError, MAX_SUMMARY_LEN, PatchOp, PatchRequest, apply_patch, apply_undo,
    undo_among_others,
};
use crate::agent::schema::{CLI_VERSION, schema_payload};
use crate::agent::store::{
    AgentPaths, HistoryIndex, HistoryRecord, ProfileLock, StateSnapshot, read_history_record,
    utc_now_rfc3339, write_history_record,
};
use crate::agent::windows;

/// Files' own way to recycle for another app, and to take a recycling back. Not offered to
/// agents: the first can be told not to ask.
const RECYCLE: &str = "_recycle";
const RESTORE: &str = "_restore";

pub struct Desk {
    pub paths: AgentPaths,
    pub lock_timeout: Duration,
}

/// A call under way in an app. Dropping it gives it up.
pub struct Work {
    running: Running,
    /// What the agent hears once `running`, which is recycling something for it, is through.
    after: Option<Answer>,
    who: String,
    trusted: bool,
}

impl Work {
    /// The last thing the app said on the way.
    pub fn so_far(&self) -> Option<&Value> {
        self.running.so_far()
    }
}

/// What came of a call.
pub enum Outcome {
    Done(Answer),
    Working(Box<Work>),
}

impl Desk {
    /// Starts a tool. Those of `glaze-ctl` itself are done when this returns.
    pub fn start(&self, tool: &Tool, input: Value, who: &str) -> Result<Outcome> {
        if tool.program == Program::Ctl {
            return match tool.name {
                "undo_change" => self.undo(&read(tool, input)?, who),
                _ => self.answer(tool, input, who).map(|value| Outcome::Done(value.into())),
            };
        }
        self.ask_app(tool.program, tool.name, input, who, None)
    }

    fn ask_app(
        &self,
        program: Program,
        name: &str,
        input: Value,
        who: &str,
        after: Option<Answer>,
    ) -> Result<Outcome> {
        // The apps read the person's own folders, wherever this program was told to look.
        ensure!(
            !self.paths.isolated,
            "This works on the PC's own Glaze settings only, without --config-dir."
        );
        let trusted = !self.config()?.agents.ask;
        let call = Call {
            tool: name.to_owned(),
            input,
            who: who.to_owned(),
            trusted,
        };
        Ok(Outcome::Working(Box::new(Work {
            running: Running::start(program.exe(), &call)?,
            after,
            who: who.to_owned(),
            trusted,
        })))
    }

    /// The answer of a call, or `None` when it needs longer than `patience`.
    pub fn wait(&self, work: &mut Work, patience: Duration) -> Option<Result<Answer>> {
        let until = std::time::Instant::now() + patience;
        loop {
            let left = until.saturating_duration_since(std::time::Instant::now());
            let answer = match work.running.wait(left)? {
                Ok(answer) => answer,
                Err(error) => return Some(Err(error)),
            };
            let merged = match work.after.take() {
                Some(first) => join(first, answer),
                None => answer,
            };
            match self.settle(merged, &work.who, work.trusted) {
                Ok(Outcome::Done(answer)) => return Some(Ok(answer)),
                Ok(Outcome::Working(next)) => *work = *next,
                Err(error) => return Some(Err(error)),
            }
        }
    }

    /// Does what an app left for us, in its order.
    fn settle(&self, mut answer: Answer, who: &str, trusted: bool) -> Result<Outcome> {
        let mut steps = std::mem::take(&mut answer.then).into_iter();
        while let Some(step) = steps.next() {
            match step {
                Then::Settings { summary, ops } => {
                    let ops = ops
                        .into_iter()
                        .map(serde_json::from_value)
                        .collect::<Result<_, _>>()?;
                    if let Some(id) = self.write(&summary, ops, who)?.0 {
                        note(&mut answer.value, "undo", json!(id));
                    }
                }
                Then::Recycled { summary, receipts } => {
                    let id = self.remember(&summary, receipts, who)?;
                    note(&mut answer.value, "undo", json!(id));
                }
                Then::Undone { id } => {
                    let _lock = self.lock()?;
                    let mut index = HistoryIndex::load(&self.paths)?;
                    index.mark_undone(&id);
                    index.save(&self.paths)?;
                }
                Then::Recycle {
                    summary,
                    paths,
                    ask,
                    over,
                } => {
                    answer.then = steps.collect();
                    let quiet = ask.is_none() || trusted;
                    let input = json!({"summary": summary, "paths": paths, "why": ask, "quiet": quiet, "over": over});
                    return self.ask_app(Program::Files, RECYCLE, input, who, Some(answer));
                }
            }
        }
        Ok(Outcome::Done(answer))
    }

    /// Writes settings as one step: its id in the list of changes, and what it changed.
    fn write(&self, summary: &str, ops: Vec<PatchOp>, who: &str) -> Result<(Option<String>, Vec<Value>)> {
        let request = PatchRequest {
            summary: None,
            expected_state: None,
            ops,
            by: name(who),
        };
        let summary = clip(summary);
        // Studio may be saving at the same moment; what it wrote is then the new start.
        for last in [false, true] {
            let (state, _) = StateSnapshot::capture(&self.paths)?;
            let token = Some(state.state_token.as_str());
            match apply_patch(
                &self.paths,
                &request,
                token,
                Some(&summary),
                self.lock_timeout,
                false,
            ) {
                Err(e) if e.code == "stale_state" && !last => continue,
                Err(e) => return Err(plain(e)),
                Ok(report) => {
                    let changed = report
                        .documents
                        .iter()
                        .flat_map(|d| {
                            d.changes.iter().map(|c| {
                                let (before, after) = apart(&c.before, &c.after);
                                json!({"doc": d.doc, "path": c.path, "before": before, "after": after})
                            })
                        })
                        .collect();
                    return Ok((report.history_id, changed));
                }
            }
        }
        unreachable!("the second try returns")
    }

    /// Keeps what brings recycled files back.
    fn remember(&self, summary: &str, receipts: Vec<Value>, who: &str) -> Result<String> {
        let _lock = self.lock()?;
        let (state, _) = StateSnapshot::capture(&self.paths)?;
        let mut index = HistoryIndex::load(&self.paths)?;
        let now = utc_now_rfc3339();
        let record = HistoryRecord {
            id: index.allocate_id(&now, &state.state_token),
            timestamp_utc: now,
            summary: clip(summary),
            state_before: state.state_token.clone(),
            state_after: state.state_token,
            docs: Vec::new(),
            by: name(who),
            receipts,
        };
        write_history_record(&self.paths, &record)?;
        index.commit(&self.paths, &record)?;
        Ok(record.id)
    }

    fn lock(&self) -> Result<ProfileLock> {
        ProfileLock::acquire(&self.paths, self.lock_timeout)
            .map_err(|_| anyhow!("Another agent is changing Glaze right now. Try again."))
    }

    fn undo(&self, input: &Undo, who: &str) -> Result<Outcome> {
        let index = HistoryIndex::load(&self.paths)?;
        let entry = index
            .find_target(input.id.as_deref())
            .context("There is no such change to undo. See `changes`.")?;
        ensure!(!entry.undone, "{:?} was already undone.", entry.id);
        let record = read_history_record(&self.paths, &entry.id)?;
        if !record.receipts.is_empty() {
            let mut answer = Answer::from(undone(&record.summary, &record.id));
            answer.then = vec![Then::Undone { id: record.id }];
            let input = json!({"receipts": record.receipts});
            return self.ask_app(Program::Files, RESTORE, input, who, Some(answer));
        }
        let (state, _) = StateSnapshot::capture(&self.paths)?;
        let whole = apply_undo(
            &self.paths,
            Some(&record.id),
            Some(&state.state_token),
            self.lock_timeout,
            false,
        );
        match whole {
            Err(e) if e.code == "diverged_from_history" => undo_among_others(&self.paths, &record, self.lock_timeout),
            whole => whole.map(drop),
        }
        .map_err(plain)?;
        Ok(Outcome::Done(undone(&record.summary, &record.id).into()))
    }

    fn config(&self) -> Result<glaze_config::Config> {
        match std::fs::read_to_string(self.paths.doc_path(DocId::Config)) {
            Ok(text) => glaze_config::Config::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
            Err(e) => Err(e).context("reading config.json"),
        }
    }

    fn answer(&self, tool: &Tool, input: Value, who: &str) -> Result<Value> {
        match tool.name {
            "glaze" => {
                let Nothing {} = read(tool, input)?;
                let config = self.config()?;
                let processes = glaze_desktop::others::processes();
                let displays: Vec<_> = inspect_displays(&current_grid_spec(&self.paths))
                    .into_iter()
                    .map(|d| {
                        json!({"display": glaze_agent::display_name(&d.device), "main": d.primary,
                            "pixels": [d.rect.width, d.rect.height], "at": [d.rect.x, d.rect.y], "scale": d.scale})
                    })
                    .collect();
                Ok(json!({
                    "version": CLI_VERSION,
                    "running": running(&processes),
                    "other_programs_on_the_desktop": others(&processes),
                    "displays": displays,
                    "wallpaper": {"on": config.wallpaper_enabled, "paused": config.paused,
                        "everywhere": config.theme, "but_on": own_wallpapers(&config.display_themes)},
                    "agents": {"asks_the_person_before": if config.agents.ask {
                        "moving files to the Recycle Bin, ending programs"
                    } else {
                        "nothing: the person switched that off"
                    }},
                }))
            }
            "ai_limits" => {
                let Nothing {} = read(tool, input)?;
                let now = glaze_config::limits::now();
                let accounts = glaze_config::limits::read().into_iter().map(|a| {
                    let limits = a.limits.iter().map(|l| {
                        let minutes = |at: i64| (at - now) / 60;
                        json!({"limit": l.name, "used_percent": l.used.round(), "starts_over_in_minutes": l.resets.map(minutes),
                            "used_up_in_minutes_at_this_pace": l.runs_out(now).map(minutes)})
                    });
                    json!({"name": a.name, "read_minutes_ago": (now - a.checked) / 60, "limits": limits.collect::<Vec<_>>()})
                });
                Ok(json!({"plans": accounts.collect::<Vec<_>>()}))
            }
            "shelf_read" => {
                let Nothing {} = read(tool, input)?;
                Ok(on_shelf(&Shelf::load()?))
            }
            "shelf_change" => {
                let Shelve { add, remove } = read(tool, input)?;
                for path in &add {
                    ensure!(path.is_absolute() && path.exists(), "There is no {}. Give full paths.", path.display());
                }
                let (shelf, ()) = Shelf::change(|shelf| {
                    shelf.remove(&remove);
                    shelf.add(add).map(drop)
                })?;
                Ok(on_shelf(&shelf))
            }
            "sound" => sound(&read(tool, input)?),
            "brightness" => brightness(&read(tool, input)?),
            "open" => open(&read(tool, input)?),
            "windows" => {
                let Nothing {} = read(tool, input)?;
                Ok(windows::list())
            }
            "window_move" => windows::put(&read(tool, input)?),
            "window_layouts" => windows::layouts(&read(tool, input)?),
            "changes" => {
                let Limit { limit } = read(tool, input)?;
                let changes: Vec<_> = HistoryIndex::load(&self.paths)?
                    .entries
                    .into_iter()
                    .rev()
                    .take(limit.unwrap_or(10))
                    .map(|e| json!({"id": e.id, "when": e.timestamp_utc, "what": e.summary, "by": e.by, "undone": e.undone}))
                    .collect();
                Ok(json!({"changes": changes}))
            }
            "config_read" => {
                let ConfigRead { document, schema } = read(tool, input)?;
                let report = inspect_doc(
                    &self.paths,
                    document,
                    &InspectOptions {
                        include_raw: true,
                        include_effective: true,
                        ..Default::default()
                    },
                );
                if let Some(error) = report.error {
                    bail!("{}: {error}", report.file);
                }
                let mut out = json!({"document": document, "file": report.raw, "in_effect": report.effective});
                if schema {
                    out["schema"] = schema_payload(Some(document))["schema"].take();
                }
                Ok(out)
            }
            "config_change" | "widgets_change" => {
                let Change { summary, mut ops } = read(tool, input)?;
                let widgets = tool.name == "widgets_change";
                if widgets {
                    self.place(&mut ops)?;
                }
                let ops = ops
                    .into_iter()
                    .map(serde_json::from_value)
                    .collect::<Result<Vec<PatchOp>, _>>()?;
                for op in &ops {
                    let generic = matches!(op, PatchOp::Set { .. } | PatchOp::Remove { .. });
                    ensure!(
                        generic != widgets,
                        "{} does not take this operation.",
                        tool.name
                    );
                }
                let usual = if widgets {
                    "Changed widgets"
                } else {
                    "Changed settings"
                };
                let (undo, changed) = self.write(summary.as_deref().unwrap_or(usual), ops, who)?;
                Ok(match undo {
                    Some(id) => json!({"changed": changed, "undo": id}),
                    None => json!({"changed": [], "note": "It was so already."}),
                })
            }
            "widgets" => {
                let Kind { kind } = read(tool, input)?;
                self.widgets(kind.as_deref())
            }
            other => bail!("{other} has no answer here."),
        }
    }

    fn place(&self, ops: &mut [Value]) -> Result<()> {
        let layout = glaze_widgets::layout::Layout::load(&self.paths.doc_path(DocId::Widgets))?;
        let screens: Vec<_> = inspect_displays(&current_grid_spec(&self.paths))
            .into_iter()
            .map(|d| Screen { device: d.device, main: d.primary, cells: [d.widget_grid.cols, d.widget_grid.rows] })
            .collect();
        let kinds = inspect_widgets_catalog();
        places::settle(ops, &screens, &layout, |kind| kinds.iter().find(|k| k.id == kind).map(|k| k.default_size))
    }

    fn widgets(&self, kind: Option<&str>) -> Result<Value> {
        if let Some(kind) = kind {
            let all = glaze_widgets::registry::builtins();
            let found = all
                .get(kind)
                .with_context(|| format!("There is no widget {kind:?}. See `widgets`."))?;
            return Ok(serde_json::to_value(&found.manifest)?);
        }
        let layout = glaze_widgets::layout::Layout::load(&self.paths.doc_path(DocId::Widgets))?;
        let (mut layout, _) = crate::agent::privacy::redact_document(
            DocId::Widgets,
            &serde_json::to_value(&layout)?,
            false,
        );
        let displays: Vec<_> = inspect_displays(&current_grid_spec(&self.paths))
            .into_iter()
            .map(
                |d| json!({"monitor": glaze_agent::display_name(&d.device), "main": d.primary, "cells": [d.widget_grid.cols, d.widget_grid.rows]}),
            )
            .collect();
        let kinds: BTreeMap<_, _> = inspect_widgets_catalog()
            .into_iter()
            .map(|k| {
                let about = json!({"name": k.name, "size": k.default_size, "min": k.min_size, "max": k.max_size});
                (k.id, about)
            })
            .collect();
        for widget in layout["instances"].as_array_mut().into_iter().flatten() {
            let name = widget["monitor"].as_str().map(|m| glaze_agent::display_name(m).to_owned());
            widget["monitor"] = json!(name);
        }
        Ok(json!({"displays": displays, "widgets": layout["instances"], "kinds": kinds}))
    }
}

fn read<T: DeserializeOwned>(tool: &Tool, input: Value) -> Result<T> {
    Call {
        tool: tool.name.to_owned(),
        input,
        ..Default::default()
    }
    .read()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Nothing {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Limit {
    limit: Option<usize>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct Shelve {
    add: Vec<PathBuf>,
    remove: Vec<u64>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct Sound {
    level: Option<u8>,
    mute: Option<bool>,
    program: Option<String>,
    output: Option<String>,
}

/// Changes what is asked for, and says how loud everything is then.
fn sound(ask: &Sound) -> Result<Value> {
    use glaze_bars::{audio::Audio, flyouts::mixer::MixerLane, wake::Waker};
    let waker = || Waker::new(std::sync::mpsc::channel().0, 0);
    let mut mixer = MixerLane::new(waker(), std::env::temp_dir());
    let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
    if let Some(name) = &ask.output {
        let devices = mixer.devices();
        let to = devices.iter().find(|d| same(&d.name, name)).with_context(|| {
            format!("There is no output {name:?}, only {}.", devices.iter().map(|d| d.name.as_str()).collect::<Vec<_>>().join(", "))
        })?;
        mixer.set_output(&to.id).map_err(|e| anyhow!(e))?;
    }
    let level = ask.level.map(|level| f32::from(level.min(100)) / 100.0);
    let changes = level.is_some() || ask.mute.is_some();
    match &ask.program {
        Some(name) => {
            let theirs: Vec<_> = mixer.read().sessions.into_iter().filter(|s| same(&s.name, name)).collect();
            ensure!(!theirs.is_empty(), "{name} plays nothing right now.");
            for session in theirs.iter().filter(|_| changes) {
                mixer.set_session(&session.id, level, ask.mute).map_err(|e| anyhow!(e))?;
            }
        }
        None if changes => {
            let audio = Audio::new(waker()).context("This PC has no sound output")?;
            audio.change(level, ask.mute, None).context("The volume can't be changed")?;
        }
        None => {}
    }
    let percent = |level: f32| (level * 100.0).round() as u8;
    let now = Audio::new(waker()).and_then(|audio| audio.read());
    let state = mixer.read();
    Ok(json!({
        "level": now.map(|v| percent(v.level)), "muted": now.map(|v| v.muted),
        "outputs": state.devices.iter().map(|d| json!({"name": d.name, "used": d.default})).collect::<Vec<_>>(),
        "programs": state.sessions.iter().map(|s| json!({"name": s.name, "level": percent(s.level), "muted": s.muted, "plays": s.active})).collect::<Vec<_>>(),
    }))
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct Brightness {
    level: Option<u32>,
    screen: Option<String>,
}

/// Changes what is asked for, and says how bright each screen is then.
fn brightness(ask: &Brightness) -> Result<Value> {
    use glaze_bars::flyouts::{lights::linked, quick::QuickLane};
    let mut lane = QuickLane::new();
    let mut lights = lane.lights.read();
    if let Some(level) = ask.level.map(|level| level.min(100)) {
        match &ask.screen {
            Some(name) => {
                let names = lights.iter().map(|l| l.name.as_str()).collect::<Vec<_>>().join(", ");
                let own = lights.iter_mut().find(|l| l.name.to_lowercase() == name.to_lowercase());
                own.with_context(|| format!("There is no screen {name:?} to change, only {names}."))?.level = level;
            }
            None => lights = linked(&lights, level),
        }
        lane.lights.set(&lights).map_err(|e| anyhow!(e))?;
    }
    Ok(json!({"screens": lights.iter().map(|l| json!({"name": l.name, "level": l.level})).collect::<Vec<_>>()}))
}

fn on_shelf(shelf: &Shelf) -> Value {
    let items = shelf.items.iter().map(|item| json!({"id": item.id, "path": item.path, "there": item.path.exists()}));
    json!({"items": items.collect::<Vec<_>>(), "stay_after_dragging_out": shelf.keep})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Undo {
    id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Kind {
    kind: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigRead {
    document: DocId,
    #[serde(default)]
    schema: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    summary: Option<String>,
    ops: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    app: String,
    at: Option<String>,
}

/// Shows an app behind what the person is doing.
fn open(input: &Open) -> Result<Value> {
    let at = input.at.as_deref();
    let (program, mut args) = match input.app.as_str() {
        "studio" => ("glaze-studio", vec!["--no-activate".to_owned()]),
        "files" | "storage" => ("glaze-files", vec!["--no-activate".to_owned()]),
        "photos" => ("glaze-photos", vec!["--inactive".to_owned()]),
        "media" => ("glaze-media", vec!["--inactive".to_owned()]),
        "tasks" => ("glaze-tasks", vec!["--inactive".to_owned()]),
        "settings" => ("glaze-settings", vec!["--inactive".to_owned()]),
        "notes" => ("glaze-notes", vec!["--inactive".to_owned()]),
        "calculator" => ("glaze-calculator", vec!["--inactive".to_owned()]),
        "clock" => ("glaze-clock", vec!["--inactive".to_owned()]),
        "tools" => ("glaze-tools", vec!["--inactive".to_owned()]),
        other => bail!("There is no app {other:?}."),
    };
    match (input.app.as_str(), at) {
        ("studio", Some(setting)) => args.extend(["--setting".to_owned(), setting.to_owned()]),
        ("storage", at) => args.push(format!("storage:{}", at.unwrap_or(r"C:\"))),
        ("tasks", Some(_)) => bail!("Task Manager opens as a whole; leave `at` out."),
        // The page or the sum is the first word: flags of the apps are not an agent's to give.
        ("clock", Some(page)) => {
            ensure!(matches!(page, "alarms" | "timers" | "stopwatch" | "world"), "Choose alarms, timers, stopwatch or world.");
            args.push(page.to_owned());
        }
        ("settings" | "calculator" | "tools", Some(at)) => {
            ensure!(!at.starts_with("--"), "{at} is not a place in {}.", input.app);
            args.insert(0, at.to_owned());
        }
        (_, Some(path)) => {
            ensure!(
                std::path::Path::new(path).exists(),
                "{path} does not exist."
            );
            args.push(path.to_owned());
        }
        (_, None) => {}
    }
    glaze_agent::start_apart(Command::new(glaze_agent::beside(program)?).args(args))?;
    Ok(json!({"opened": input.app}))
}

fn name(who: &str) -> Option<String> {
    (!who.is_empty()).then(|| who.to_owned())
}

/// Of two lists of things, only those that differ: one widget was moved, not all of them.
fn apart(before: &Option<Value>, after: &Option<Value>) -> (Value, Value) {
    let (Some(Value::Array(old)), Some(Value::Array(new))) = (before, after) else {
        return (json!(before), json!(after));
    };
    let only = |these: &[Value], others: &[Value]| {
        these.iter().filter(|v| !v.is_object() || !others.contains(v)).cloned().collect()
    };
    (only(old, new), only(new, old))
}

/// A summary such as "Clock seconds: Off → On" alone reads as if that were done just now.
fn undone(summary: &str, id: &str) -> Value {
    json!({"undone": summary, "id": id, "note": "All of that is as it was before the change."})
}

/// The displays with a wallpaper of their own, by the names agents use. The settings keep the
/// monitor's own path, which stays when Windows numbers the displays anew.
fn own_wallpapers(themes: &BTreeMap<String, String>) -> Value {
    let paths = glaze_desktop::display_paths();
    let name = |key: &str| match paths.iter().find(|(device, path)| path.eq_ignore_ascii_case(key) || device == key) {
        Some((device, _)) => glaze_agent::display_name(device).to_owned(),
        None => "a display that is not connected".to_owned(),
    };
    themes.iter().map(|(key, theme)| (name(key), json!(theme))).collect::<Map<_, _>>().into()
}

/// The parts of Glaze that run now. Its apps are none: they come and go, also to answer here.
fn running(processes: &[(u32, String)]) -> std::collections::BTreeSet<&str> {
    processes.iter()
        .filter_map(|(_, name)| name.strip_prefix("glaze-")?.strip_suffix(".exe"))
        .filter(|name| !matches!(*name, "ctl" | "studio" | "files" | "photos" | "media" | "capture" | "tasks" | "assistant"))
        .collect()
}

/// Programs that draw a wallpaper, bars or widgets next to Glaze's.
fn others(processes: &[(u32, String)]) -> Vec<Value> {
    use glaze_desktop::others::{Part, among};
    among(processes.iter().map(|(_, name)| name.as_str()))
        .into_iter()
        .map(|other| json!({"program": other.name, "draws": match other.part {
            Part::Wallpaper => "a wallpaper",
            Part::Bars => "bars",
            Part::Widgets => "widgets",
        }}))
        .collect()
}

/// Adds a line to an answer. A second one of the same name makes it a list.
fn note(value: &mut Value, key: &str, new: Value) {
    if !value.is_object() {
        *value = json!({"answer": value.take()});
    }
    let map: &mut Map<String, Value> = value.as_object_mut().expect("made one above");
    match map.get_mut(key) {
        None => {
            map.insert(key.to_owned(), new);
        }
        Some(Value::Array(list)) => list.push(new),
        Some(old) => *old = json!([old.take(), new]),
    }
}

/// One answer of an app's own and Files' answer about what it recycled for it.
fn join(mut first: Answer, second: Answer) -> Answer {
    if let Value::Object(map) = second.value {
        for (key, value) in map {
            note(&mut first.value, &key, value);
        }
    }
    first.pictures.extend(second.pictures);
    first.then.splice(0..0, second.then);
    first
}

fn clip(summary: &str) -> String {
    let clean: String = summary
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let clean = clean.trim();
    let mut end = clean.len().min(MAX_SUMMARY_LEN);
    while !clean.is_char_boundary(end) {
        end -= 1;
    }
    if clean.is_empty() {
        "Changed settings".to_owned()
    } else {
        clean[..end].to_owned()
    }
}

fn plain(error: AgentError) -> anyhow::Error {
    match error.details {
        Some(details) => anyhow!("{} {details}", error.message),
        None => anyhow!("{}", error.message),
    }
}
