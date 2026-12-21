//! Desktop snapshots. Older Studio loads and watches an explicit filename allowlist
//! (`docs::paths`, `watch::start`), so it ignores our versioned file beside config.json.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::app::App;
use crate::docs::{DocId, Op, apply_op};

const SETTINGS_IN_BARS: [&str; 2] = ["/performance", "/animation/reduceMotion"];

fn wallpaper<'a>(app: &'a App, id: Option<&str>) -> Option<&'a crate::library::Wallpaper> {
    let id = id?;
    if let Some(item) = app.library.items.iter().find(|item| {
        item.id == id || item.apply_as == id || item.dir.as_path() == std::path::Path::new(id)
    }) {
        return Some(item);
    }
    let folder = glaze_theme::locate(Some(id)).ok()?.canonicalize().ok()?;
    app.library
        .items
        .iter()
        .find(|item| item.dir.canonicalize().ok().as_ref() == Some(&folder))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Desktop {
    config: Vec<(String, Option<Value>)>,
    bars: Value,
    widgets: Value,
    /// Keep the wallpaper's appearance layer even if its theme is edited later.
    #[serde(default)]
    theme: Value,
    /// Frozen user-theme documents, including a look edited while its wallpaper was inactive.
    #[serde(default)]
    themes: Vec<(PathBuf, Value)>,
    #[serde(default)]
    dark: Option<bool>,
}

impl PartialEq for Desktop {
    fn eq(&self, other: &Self) -> bool {
        // Windows' resolved scheme is a drawing input, never a setting to restore.
        self.config == other.config
            && self.bars == other.bars
            && self.widgets == other.widgets
            && self.theme == other.theme
            && self.themes == other.themes
    }
}

impl Desktop {
    pub fn wallpaper(&self) -> Option<&str> {
        self.config
            .iter()
            .find(|(path, _)| path == "/theme")
            .and_then(|(_, v)| v.as_ref())
            .and_then(Value::as_str)
    }
    fn read(app: &App) -> Self {
        let mut bars = app.docs.doc(DocId::Bars).raw.clone();
        for path in SETTINGS_IN_BARS {
            apply_op(
                &mut bars,
                &Op {
                    doc: DocId::Bars,
                    path: path.into(),
                    value: None,
                },
            );
        }
        Self {
            config: ["/theme", "/look", "/desktop_menu"]
                .into_iter()
                .map(|path| {
                    (
                        path.into(),
                        app.docs.doc(DocId::Config).raw.pointer(path).cloned(),
                    )
                })
                .collect(),
            bars,
            widgets: app.docs.doc(DocId::Widgets).raw.clone(),
            theme: app.library.active().map_or(Value::Null, |i| {
                super::saving::theme_value(app, &app.library.items[i])
                    .as_ref()
                    .clone()
            }),
            themes: app
                .library
                .items
                .iter()
                .filter(|wallpaper| wallpaper.editable() && wallpaper.error.is_none())
                .map(|wallpaper| {
                    (
                        wallpaper.dir.clone(),
                        super::saving::theme_value(app, wallpaper).as_ref().clone(),
                    )
                })
                .collect(),
            dark: Some(super::specimens::desktop_dark(app)),
        }
    }

    pub(super) fn ops(&self, app: &mut App) -> anyhow::Result<Vec<Op>> {
        // Keep today's Settings and Connections, and avoid projecting Look over saved bars.
        let mut config = app.docs.doc(DocId::Config).raw.clone();
        for (path, value) in &self.config {
            apply_op(
                &mut config,
                &Op {
                    doc: DocId::Config,
                    path: path.clone(),
                    value: value.clone(),
                },
            );
        }
        let mut bars = self.bars.clone();
        for path in SETTINGS_IN_BARS {
            apply_op(
                &mut bars,
                &Op {
                    doc: DocId::Bars,
                    path: path.into(),
                    value: app.docs.doc(DocId::Bars).raw.pointer(path).cloned(),
                },
            );
        }
        let mut ops = vec![
            Op {
                doc: DocId::Config,
                path: String::new(),
                value: Some(config),
            },
            Op {
                doc: DocId::Bars,
                path: String::new(),
                value: Some(bars),
            },
            Op {
                doc: DocId::Widgets,
                path: String::new(),
                value: Some(self.widgets.clone()),
            },
        ];
        // Resolve only an existing immediate user-theme child. A snapshot cannot turn a
        // bundled/external theme or an arbitrary file path into a writable document.
        for (dir, raw) in &self.themes {
            let doc = app.docs.theme(dir)?;
            ops.push(Op {
                doc,
                path: String::new(),
                value: Some(raw.clone()),
            });
        }
        if let Some(wallpaper) = wallpaper(app, self.wallpaper())
            && wallpaper.editable()
            && !self.theme.is_null()
            && !self.themes.iter().any(|(dir, _)| dir == &wallpaper.dir)
        {
            let dir = wallpaper.dir.clone();
            let doc = app.docs.theme(&dir)?;
            ops.push(Op {
                doc,
                path: String::new(),
                value: Some(self.theme.clone()),
            });
        }
        Ok(ops)
    }

    /// A setup file (`{"glaze_setup": 1, "config": …, "bars": …, "widgets": …}`) as a desktop
    /// to preview or apply: its wallpaper and look, its bars and widgets. This PC's taskbar,
    /// pinned apps and power settings stay; widgets land on the main display. `None` when its
    /// wallpaper isn't installed or a part doesn't parse.
    pub(super) fn from_setup(app: &App, file: &Value) -> Option<Self> {
        let config = file.get("config")?;
        let id = config.get("theme")?.as_str()?;
        let wallpaper = wallpaper(app, Some(id)).filter(|w| w.error.is_none())?;
        let mut bars = file.get("bars")?.clone();
        let current = &app.docs.doc(DocId::Bars).raw;
        for path in ["/taskbar", "/dock/pinned", "/launcher", "/icons"].into_iter().chain(SETTINGS_IN_BARS) {
            let value = current.pointer(path).cloned();
            apply_op(&mut bars, &Op { doc: DocId::Bars, path: path.into(), value });
        }
        glaze_bars::BarsConfig::parse(&bars.to_string()).ok()?;
        let mut widgets = file.get("widgets")?.clone();
        let main = app.monitors.iter().find(|m| m.primary).or(app.monitors.first()).map_or(String::new(), |m| m.device.clone());
        for instance in widgets.get_mut("instances").and_then(Value::as_array_mut).into_iter().flatten() {
            instance["monitor"] = Value::String(main.clone());
        }
        if let Some(overlay) = app.docs.doc(DocId::Widgets).raw.get("overlay") {
            widgets["overlay"] = overlay.clone();
        }
        glaze_widgets::layout::Layout::parse(&widgets.to_string()).ok()?;
        Some(Self {
            config: vec![
                ("/theme".into(), Some(Value::String(wallpaper.apply_as.clone()))),
                ("/look".into(), config.get("look").cloned()),
            ],
            bars,
            widgets,
            theme: super::saving::theme_value(app, wallpaper).as_ref().clone(),
            themes: Vec::new(),
            dark: None,
        })
    }

    /// Shows this desktop on every display without changing files; `end_preview` ends it.
    pub(super) fn preview(&self, app: &App) -> bool {
        let mut config = app.docs.doc(DocId::Config).raw.clone();
        for (path, value) in &self.config {
            apply_op(&mut config, &Op { doc: DocId::Config, path: path.clone(), value: value.clone() });
        }
        let mut bars = self.bars.clone();
        for path in SETTINGS_IN_BARS {
            let value = app.docs.doc(DocId::Bars).raw.pointer(path).cloned();
            apply_op(&mut bars, &Op { doc: DocId::Bars, path: path.into(), value });
        }
        let dir = wallpaper(app, self.wallpaper()).map(|w| w.dir.as_path());
        super::pick_client::preview_snapshot(app, &config, &bars, &self.widgets, &self.theme, dir)
    }

    fn restored_by(&self, current: &Self) -> bool {
        self.config == current.config
            && self.bars == current.bars
            && self.widgets == current.widgets
            && (self.theme.is_null() || self.theme == current.theme)
            && self
                .themes
                .iter()
                .all(|saved| current.themes.contains(saved))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub title: String,
    pub detail: String,
    #[serde(default)]
    pub summary: String,
    pub at: u64,
    pub desktop: Desktop,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    version: u8,
    entries: Vec<Arc<Entry>>,
}

// History is secondary to the settings transaction. Never copy or serialize the entire
// desktop timeline on the input thread. One writer owns the temp file and keeps only
// the newest pending snapshot, including a clear or an undo during a slow save.
#[derive(Debug)]
struct Writer {
    revision: u64,
    pending: Arc<Mutex<Option<(u64, File)>>>,
    wake: Option<mpsc::SyncSender<()>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Writer {
    fn start(path: PathBuf, inbox: mpsc::Sender<crate::app::Msg>, thread: u32) -> std::io::Result<Self> {
        let (wake, receiver) = mpsc::sync_channel(1);
        let pending = Arc::new(Mutex::new(None::<(u64, File)>));
        let slot = Arc::clone(&pending);
        let worker = std::thread::Builder::new().name("studio-history".into()).spawn(move || {
            while receiver.recv().is_ok() {
                let next = slot.lock().unwrap().take();
                let Some((revision, file)) = next else { continue };
                if let Err(error) = file.save(&path) {
                    log::warn!("history save: {error:#}");
                    if inbox.send(crate::app::Msg::HistoryFailed(revision)).is_ok() && thread != 0 {
                        crate::wake(thread);
                    }
                }
            }
        })?;
        Ok(Self { revision: 0, pending, wake: Some(wake), worker: Some(worker) })
    }

    fn submit(&mut self, file: File) -> anyhow::Result<()> {
        self.revision += 1;
        *self.pending.lock().unwrap() = Some((self.revision, file));
        match self.wake.as_ref().unwrap().try_send(()) {
            Ok(()) | Err(mpsc::TrySendError::Full(_)) => Ok(()),
            Err(mpsc::TrySendError::Disconnected(_)) => anyhow::bail!("history writer stopped"),
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        // Closing the channel drains its final wake before Studio releases its instance lock.
        self.wake.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

const MAX_BYTES: usize = 8 << 20;

impl File {
    fn save(mut self, path: &std::path::Path) -> anyhow::Result<()> {
        loop {
            let bytes = serde_json::to_vec(&self)?;
            if bytes.len() <= MAX_BYTES {
                return crate::docs::write_atomic(path, &bytes);
            }
            // Never replace readable history with a file beyond our own read limit.
            anyhow::ensure!(self.entries.len() > 1, "desktop snapshot exceeds history limit");
            let keep = (self.entries.len() * MAX_BYTES / bytes.len()).max(1);
            self.entries.drain(..self.entries.len() - keep);
        }
    }
}

#[derive(Debug, Default)]
pub struct History {
    pub entries: Vec<Arc<Entry>>,
    writer: Option<Writer>,
    pub selected: Option<usize>,
    pub error: Option<String>,
    last: Option<Desktop>,
    loaded: bool,
    last_pick: Option<(String, usize)>,
    pub pictures: std::cell::RefCell<
        std::collections::HashMap<PictureKey, std::sync::Arc<glaze_ui::Image>>,
    >,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PictureKey {
    pub entry: usize,
    pub size: (u32, u32),
}

impl History {
    pub fn save_failed(&mut self, revision: u64) {
        if self.writer.as_ref().is_some_and(|w| w.revision == revision) {
            self.error = Some("Couldn't save".into());
        }
    }

    pub fn end_picks(&mut self) {
        self.last_pick = None;
    }
}

pub(super) fn path(app: &App) -> Option<PathBuf> {
    (!app.fixture)
        .then(|| {
            app.docs
                .doc(DocId::Config)
                .path
                .as_ref()
                .map(|p| p.with_file_name("studio-panel-history.json"))
        })
        .flatten()
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn load(app: &App, history: &mut History) {
    if history.loaded {
        return;
    }
    history.loaded = true;
    let Some(path) = path(app) else { return };
    let bytes = match std::fs::read(path) {
        Ok(bytes) if bytes.len() <= MAX_BYTES => bytes,
        Ok(_) => {
            history.error =
                Some("History is too large to read. It has been left unchanged.".into());
            return;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => {
            log::warn!("history read: {e}");
            history.error =
                Some("Can't open studio-panel-history.json. Check its permissions.".into());
            return;
        }
    };
    match serde_json::from_slice::<File>(&bytes) {
        Ok(file) if matches!(file.version, 1 | 2) => history.entries = file.entries,
        Ok(file) if file.version > 2 => history.error = Some(crate::docs::NEWER.into()),
        Ok(_) => history.error = Some("Can't read studio-panel-history.json, line 1".into()),
        Err(error) if error.to_string().contains("unknown field") => {
            history.error = Some(crate::docs::NEWER.into())
        }
        Err(error) => {
            history.error = Some(format!(
                "Can't read studio-panel-history.json, line {}",
                error.line().max(1)
            ))
        }
    }
    let days = app
        .get(DocId::Studio, "/panel_history_days")
        .and_then(Value::as_u64)
        .unwrap_or(30)
        .clamp(1, 365);
    let cutoff = now().saturating_sub(days * 86400);
    history.entries.retain(|entry| entry.at >= cutoff);
    if history.entries.len() > 100 {
        history.entries.drain(..history.entries.len() - 100);
    }
}

fn persist(app: &App, history: &mut History) {
    if history.error.is_some() {
        return;
    }
    let Some(path) = path(app) else { return };
    let file = File {
        version: 2,
        entries: history.entries.clone(),
    };
    let save = || -> anyhow::Result<()> {
        let Some(inbox) = &app.inbox else { return file.save(&path) };
        if history.writer.is_none() {
            history.writer = Some(Writer::start(path, inbox.clone(), app.thread)?);
        }
        history.writer.as_mut().unwrap().submit(file)
    };
    if let Err(error) = save() {
        log::warn!("history save: {error:#}");
        history.error = Some("Couldn't save".into());
    }
}

fn capture(app: &App, label: Option<&str>, merge: bool) {
    let Some(state) = &app.panel else { return };
    if app.drag.is_some() {
        return;
    }
    let desktop = Desktop::read(app);
    let mut history = state.history.borrow_mut();
    load(app, &mut history);
    if history.last.as_ref() == Some(&desktop) {
        return;
    }
    let mut changed = Vec::new();
    if let Some(last) = &history.last {
        for ((path, value), (_, before)) in desktop.config.iter().zip(&last.config) {
            if value != before {
                changed.push(match path.as_str() {
                    "/theme" => "Wallpaper",
                    "/look" => "Look",
                    _ => "Desktop menu",
                });
            }
        }
        if desktop.bars != last.bars {
            changed.push("Bars");
        }
        if desktop.widgets != last.widgets {
            changed.push("Widgets");
        }
        if desktop.theme != last.theme || desktop.themes != last.themes {
            changed.push("Wallpaper look");
        }
    }
    let title = label.map(str::to_owned).unwrap_or_else(|| {
        if changed.is_empty() {
            "When Studio opened".into()
        } else {
            changed.join(" · ")
        }
    });
    let detail = app.library.active().map_or("Your desktop".to_owned(), |i| {
        app.library.items[i].name.clone()
    });
    let before = if merge && history.entries.len() > 1 {
        history
            .entries
            .get(history.entries.len() - 2)
            .map(|e| &e.desktop)
    } else {
        history.last.as_ref()
    };
    let summary = before.map_or_else(
        || "When Studio opened".into(),
        |before| summary(app, before, &desktop),
    );
    if merge && history.entries.len() > 1 {
        history.entries.pop();
    }
    if history
        .entries
        .last()
        .is_none_or(|entry| entry.desktop != desktop)
    {
        history.entries.push(Arc::new(Entry {
            title,
            detail,
            summary,
            at: now(),
            desktop: desktop.clone(),
        }));
    }
    if history.entries.len() > 100 {
        history.entries.remove(0);
    }
    history.last = Some(desktop);
    history.pictures.get_mut().clear();
    // Opening a panel or rendering fixtures never writes a file.
    if label.is_some() {
        persist(app, &mut history);
    }
}

fn summary(app: &App, before: &Desktop, after: &Desktop) -> String {
    let value = |desktop: &Desktop, path: &str| {
        desktop
            .config
            .iter()
            .find(|(key, _)| key == path)
            .and_then(|(_, v)| v.as_ref())
            .cloned()
            .unwrap_or(Value::Null)
    };
    if before.wallpaper() != after.wallpaper() {
        let name =
            |id: Option<&str>| wallpaper(app, id).map_or("Your desktop", |w| w.name.as_str());
        return format!(
            "Wallpaper: {} → {}",
            name(before.wallpaper()),
            name(after.wallpaper())
        );
    }
    if before.theme != after.theme || before.themes != after.themes {
        return "Wallpaper's own look changed".into();
    }
    let (old_look, new_look) = (value(before, "/look"), value(after, "/look"));
    if old_look != new_look {
        let name = |look: &Value| match look
            .get("style")
            .and_then(Value::as_str)
            .unwrap_or("liquid")
        {
            "oneui" => "One UI",
            "fluent" => "Fluent",
            "solid" => "Solid",
            "mono" => "Mono",
            _ => "Liquid",
        };
        if name(&old_look) != name(&new_look) {
            return format!("Look: {} → {}", name(&old_look), name(&new_look));
        }
        if old_look.get("windows") != new_look.get("windows") {
            return "Windows look changed".into();
        }
        if old_look.get("material") != new_look.get("material") {
            return "Look: material changed".into();
        }
        return "Look: color, text or shape changed".into();
    }
    if before.bars != after.bars {
        if before.bars.get("overrides") != after.bars.get("overrides")
            && let Some(monitor) = app.display()
        {
            let resolve = |raw: &Value| {
                glaze_bars::BarsConfig::parse(&raw.to_string())
                    .ok()?
                    .for_monitor(&monitor.device, monitor.primary)
                    .ok()
            };
            if let (Some(old), Some(new)) = (resolve(&before.bars), resolve(&after.bars)) {
                if old.top.design != new.top.design {
                    return format!("{}: top bar design changed", super::controls::display_name(app, app.nav.display));
                }
                if old.dock.design != new.dock.design {
                    return format!("{}: dock design changed", super::controls::display_name(app, app.nav.display));
                }
            }
            return format!("{}: bars changed", super::controls::display_name(app, app.nav.display));
        }
        let name = |bars: &Value| {
            crate::editing::bars::PRESETS
                .iter()
                .find(|(id, _)| bars.get("preset").and_then(Value::as_str) == Some(id))
                .map_or("Custom", |(_, name)| *name)
        };
        if name(&before.bars) != name(&after.bars) {
            return format!("Bars: {} → {}", name(&before.bars), name(&after.bars));
        }
        for (key, label) in [("top", "Top bar"), ("dock", "Dock")] {
            if before.bars.get(key) != after.bars.get(key) {
                return format!("{label} changed");
            }
        }
        return "Bar modules or panels changed".into();
    }
    if before.widgets != after.widgets {
        let old = before
            .widgets
            .get("instances")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let new = after
            .widgets
            .get("instances")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let widget_name = |instance: &Value| {
            app.registry
                .get(instance["widget"].as_str().unwrap_or(""))
                .map_or("Widget", |w| w.manifest.name.as_str())
        };
        if new.len() > old.len()
            && let Some(item) = new
                .iter()
                .find(|n| !old.iter().any(|o| o["instance"] == n["instance"]))
        {
            return format!("Added {}", widget_name(item));
        }
        if new.len() < old.len()
            && let Some(item) = old
                .iter()
                .find(|o| !new.iter().any(|n| n["instance"] == o["instance"]))
        {
            return format!("Removed {}", widget_name(item));
        }
        if let Some((old, new)) = old.iter().zip(new).find(|(o, n)| o != n) {
            let name = widget_name(new);
            if old["size"] != new["size"] {
                return format!("Resized {name}");
            }
            if old["cell"] != new["cell"] {
                return format!("Moved {name}");
            }
            if let Some(widget) = app.registry.get(new["widget"].as_str().unwrap_or("")) {
                let old_values = widget
                    .manifest
                    .resolve_settings(&old["settings"].as_object().cloned().unwrap_or_default());
                let new_values = widget
                    .manifest
                    .resolve_settings(&new["settings"].as_object().cloned().unwrap_or_default());
                for setting in &widget.manifest.settings {
                    let key = setting.key();
                    if old_values.get(key) == new_values.get(key) {
                        continue;
                    }
                    if let glaze_widgets::manifest::Setting::Select { options, .. } = setting {
                        let label = |value: Option<&Value>| {
                            let value = value.and_then(Value::as_str).unwrap_or("");
                            options
                                .iter()
                                .find_map(|o| match o {
                                    glaze_widgets::manifest::SelectOption::Plain(v)
                                        if v == value =>
                                    {
                                        Some(v.as_str())
                                    }
                                    glaze_widgets::manifest::SelectOption::Detailed(v)
                                        if v.value == value =>
                                    {
                                        Some(v.label.as_deref().unwrap_or(&v.value))
                                    }
                                    _ => None,
                                })
                                .unwrap_or(value)
                                .to_owned()
                        };
                        return format!(
                            "{name}: {} → {}",
                            label(old_values.get(key)),
                            label(new_values.get(key))
                        );
                    }
                    let schema = serde_json::to_value(super::options::presentation(setting))
                        .unwrap_or_default();
                    return format!(
                        "{name}: {} changed",
                        schema["label"].as_str().unwrap_or("options")
                    );
                }
            }
            return format!("{name}: look changed");
        }
        return "Widgets changed".into();
    }
    if value(before, "/desktop_menu") != value(after, "/desktop_menu") {
        return "Desktop menu changed".into();
    }
    "Desktop restored".into()
}

pub fn time_label(at: u64) -> String {
    let stamp = glaze_shell::preview::widgets::Stamp::at((at.min(253402300799) * 1000) as i64);
    format!("{:02}:{:02}", stamp.hour, stamp.minute)
}

pub fn observe(app: &App) {
    // Builds (including hover frames) may initialize once, but never compare or record.
    if app
        .panel
        .as_ref()
        .is_some_and(|state| state.history.borrow().last.is_none())
    {
        capture(app, None, false);
    }
}

pub fn record_drag(app: &App, label: &str) {
    capture(app, Some(label), false);
}

pub fn record_edit(app: &mut App, label: &str, ops: &[Op], checkpoint: usize) {
    if app.panel.is_none() {
        return;
    }
    if ops.iter().any(|op| op.doc == DocId::Plugins) {
        app.panel.as_ref().unwrap().history.borrow_mut().last = Some(Desktop::read(app));
        return;
    }
    if ops.iter().all(|op| op.doc == DocId::Studio) {
        return;
    }
    let pick = ops.iter().find_map(|op| match (op.doc, op.path.as_str()) {
        (DocId::Theme(index), path) => Some(format!("theme:{index}:{label}:{path}")),
        (DocId::Config, "/theme" | "/look/style" | "/look/windows") => Some(op.path.clone()),
        (DocId::Config, path)
            if path.starts_with("/look/material/")
                || matches!(path, "/look/appearance" | "/look/accent")
                || path.starts_with("/look/") && path.ends_with("/style") =>
        {
            Some(path.into())
        }
        (DocId::Bars, "/preset" | "/top/design" | "/dock/design") => Some(op.path.clone()),
        (DocId::Bars, path)
            if path.starts_with("/overrides/")
                && (path.ends_with("/design") || path.ends_with("/preset")) =>
        {
            Some(path.into())
        }
        (DocId::Widgets, path)
            if path.ends_with("/variant")
                || path.ends_with("/face")
                || path.ends_with("/layout")
                || path.ends_with("/style")
                || path.ends_with("/look")
                || path.ends_with("/shape")
                || path.ends_with("/display")
                || path.ends_with("/frame")
                || path.ends_with("/appearance")
                || path.ends_with("/appearance/surface")
                || path.ends_with("/appearance/tint") =>
        {
            Some(path.into())
        }
        _ => None,
    });
    let last = app
        .panel
        .as_ref()
        .unwrap()
        .history
        .borrow()
        .last_pick
        .clone();
    let merge = pick.as_ref().is_some_and(|pick| {
        last.as_ref()
            .is_some_and(|(key, count)| key == pick && *count == checkpoint)
    }) && app.docs.coalesce_last_pick(checkpoint);
    if pick.is_some() {
        super::pick_client::record_pick(app, label, ops, checkpoint, merge);
    }
    app.panel.as_ref().unwrap().history.borrow_mut().last_pick =
        pick.map(|key| (key, app.docs.undo_count()));
    capture(app, Some(label), merge);
}

pub fn clear(app: &App) {
    super::pick_client::end_preview();
    let Some(state) = &app.panel else { return };
    let mut history = state.history.borrow_mut();
    load(app, &mut history);
    if history.error.is_some() {
        return;
    }
    *history = History {
        loaded: true,
        writer: history.writer.take(),
        ..Default::default()
    };
    persist(app, &mut history);
}

/// Inspecting a History row is transient. The shell owns the override and restores its
/// durable documents on Cancel, navigation, close or session loss.
pub fn select(app: &App, index: usize) {
    let mut history = app.panel.as_ref().unwrap().history.borrow_mut();
    history.selected = (index < history.entries.len()).then_some(index);
    drop(history);
    preview_selected(app);
    super::choosers::track_preview(
        app,
        glaze_ui::controls::key(("panel-history", index)),
        crate::actions::Action::Panel(super::Command::History(index)),
    );
}

pub fn cancel(app: &App) {
    if let Some(panel) = &app.panel {
        panel.history.borrow_mut().selected = None;
    }
    super::pick_client::end_preview();
}

pub fn preview_selected(app: &App) {
    let index = app.panel.as_ref().and_then(|panel| panel.history.borrow().selected);
    preview_entry(app, index);
}

/// Hover/focus borrows a snapshot without changing the row chosen for Restore.
pub fn preview_entry(app: &App, index: Option<usize>) -> bool {
    let Some(panel) = &app.panel else { return false };
    if panel.page != super::Page::History {
        return false;
    }
    let history = panel.history.borrow();
    let selected = index.and_then(|index| history.entries.get(index));
    let Some(entry) = selected.filter(|entry| history.last.as_ref() != Some(&entry.desktop)) else {
        super::pick_client::end_preview();
        return false;
    };
    entry.desktop.preview(app)
}

pub fn retry(app: &App) {
    let Some(state) = &app.panel else {
        return;
    };
    let mut history = state.history.borrow_mut();
    if history.error.as_deref() == Some("Couldn't save") {
        history.error = None;
        persist(app, &mut history);
    } else {
        history.loaded = false;
        history.error = None;
        load(app, &mut history);
    }
}

pub fn restore(app: &mut App) {
    if !can_restore(app) {
        return;
    }
    let selected = app.panel.as_ref().and_then(|state| {
        let history = state.history.borrow();
        history
            .selected
            .and_then(|i| history.entries.get(i))
            .cloned()
    });
    let Some(entry) = selected else { return };
    super::pick_client::end_preview();
    let ops = match entry.desktop.ops(app) {
        Ok(ops) => ops,
        Err(error) => {
            app.alert(format!("Couldn't restore this desktop: {error:#}"));
            return;
        }
    };
    app.apply("Restore this desktop", ops);
    if entry.desktop.restored_by(&Desktop::read(app)) {
        app.panel.as_ref().unwrap().history.borrow_mut().selected = None;
        app.toast_undo("Restored this desktop");
    }
}

pub fn can_restore(app: &App) -> bool {
    let Some(panel) = &app.panel else {
        return false;
    };
    let history = panel.history.borrow();
    history
        .selected
        .and_then(|i| history.entries.get(i).map(|entry| (i, entry)))
        .is_some_and(|(i, entry)| {
            i + 1 < history.entries.len() && history.last.as_ref() != Some(&entry.desktop)
        })
}

pub fn partial_preview(app: &App) -> bool {
    let history = app.panel.as_ref().unwrap().history.borrow();
    history
        .selected
        .and_then(|index| history.entries.get(index))
        .filter(|entry| history.last.as_ref() != Some(&entry.desktop))
        .is_some_and(|entry| {
            let dir = wallpaper(app, entry.desktop.wallpaper()).map(|item| item.dir.as_path());
            !super::pick_client::snapshot_wallpaper_available(&entry.desktop.theme, dir)
        })
}

/// A snapshot owns every appearance input; current Look and current wallpaper never enter it.
/// Rasterize at the actual picture size so a long history retains only small visible pictures.
#[cfg(test)]
pub fn picture(
    app: &App,
    desktop: &Desktop,
    size: (u32, u32),
    at: u64,
) -> Option<std::sync::Arc<glaze_ui::Image>> {
    picture_region(app, desktop, size, at, app.nav.display)
}

/// Every row shows the whole saved desktop, with its displays beside each other.
pub fn thumbnail(
    app: &App,
    entry: &Entry,
    size: (u32, u32),
) -> Option<std::sync::Arc<glaze_ui::Image>> {
    desktop_thumbnail(app, &entry.desktop, entry.at, size)
}

/// A whole desktop at `size`, its displays beside each other, as History and presets show it.
pub(super) fn desktop_thumbnail(
    app: &App,
    desktop: &Desktop,
    at: u64,
    size: (u32, u32),
) -> Option<std::sync::Arc<glaze_ui::Image>> {
    let count = app.monitors.len().max(1) as u32;
    let gap = if count > 1 { 2 } else { 0 };
    let slot = size.0.saturating_sub(gap * (count - 1)) / count;
    if slot == 0 || size.1 == 0 {
        return None;
    }
    let mut result = glaze_ui::Image {
        width: size.0,
        height: size.1,
        pixels: [0x24, 0x24, 0x24, 0xff].repeat((size.0 * size.1) as usize),
    };
    for (index, monitor) in app.monitors.iter().enumerate() {
        let aspect = monitor.rect.width.max(1) as f32 / monitor.rect.height.max(1) as f32;
        let width = slot.min((size.1 as f32 * aspect).round() as u32).max(1);
        let height = size.1.min((width as f32 / aspect).round() as u32).max(1);
        let picture = picture_region(app, desktop, (width, height), at, index)?;
        let left = index as u32 * (slot + gap) + (slot - width) / 2;
        let top = (size.1 - height) / 2;
        for row in 0..height {
            let from = (row * width * 4) as usize;
            let to = (((top + row) * size.0 + left) * 4) as usize;
            result.pixels[to..to + width as usize * 4]
                .copy_from_slice(&picture.pixels[from..from + width as usize * 4]);
        }
    }
    Some(std::sync::Arc::new(result))
}

fn picture_region(
    app: &App,
    desktop: &Desktop,
    size: (u32, u32),
    at: u64,
    display_index: usize,
) -> Option<std::sync::Arc<glaze_ui::Image>> {
    use glaze_shell::preview::{bars as bars_view, widgets as widgets_view};
    use glaze_ui::{DisplayList, Op, Rect, Rgba, Ui};
    let display = app.monitors.get(display_index)?;
    let dip_width = display.rect.width as f32 / (display.dpi as f32 / 96.0);
    let view_size = size;
    let rect = Rect::new(0.0, 0.0, view_size.0 as f32, view_size.1 as f32);
    let wallpaper = wallpaper(app, desktop.wallpaper());
    let backdrop = wallpaper
        .and_then(|w| w.preview.as_ref().or(w.video.as_ref()))
        .and_then(|path| app.images.borrow_mut().get(path, view_size));
    if wallpaper.is_some_and(|w| w.preview.is_some() || w.video.is_some()) && backdrop.is_none() {
        return None;
    }
    let mut ui = Ui::isolated().ok()?;
    ui.text.set_capacity(8);
    let mut list = DisplayList::default();
    list.ops.push(Op::Fill {
        rect,
        radius: 0.0,
        color: super::tokens::hex(0x243044),
    });
    if let Some(image) = backdrop.as_ref() {
        let aspect = rect.width() / rect.height();
        let width = (image.height as f32 * aspect).min(image.width as f32);
        let height = width / aspect;
        list.ops.push(Op::Image {
            rect,
            image: image.clone(),
            opacity: 1.0,
            source: Some(Rect::new(
                (image.width as f32 - width) / 2.0,
                (image.height as f32 - height) / 2.0,
                width,
                height,
            )),
        });
    }
    let look = desktop
        .config
        .iter()
        .find(|(path, _)| path == "/look")
        .and_then(|(_, v)| v.as_ref());
    let light = !desktop.dark.unwrap_or_else(|| {
        look.and_then(|look| look.get("appearance"))
            .and_then(Value::as_str)
            != Some("light")
    });
    let scale = view_size.0 as f32 / dip_width;
    let theme = serde_json::from_value::<glaze_theme::Theme>(desktop.theme.clone()).ok();
    if let Ok(mut config) = glaze_bars::BarsConfig::parse(&desktop.bars.to_string())
        .and_then(|config| config.for_monitor(&display.device, display.primary))
    {
        config.resolve(Vec::new);
        if let Some(base) = theme
            .as_ref()
            .and_then(|t| t.bars.as_ref())
            .and_then(|s| s.appearance.as_ref())
        {
            config.appearance = config.appearance.over(base);
        }
        let system = glaze_bars::accent::System {
            accent: std::array::from_fn(|_| "#5b8def".to_owned()),
            scheme: if light {
                glaze_bars::accent::Scheme::Light
            } else {
                glaze_bars::accent::Scheme::Dark
            },
            animations: false,
        };
        let model = bars_view::sample_model(
            windows::Win32::Foundation::SYSTEMTIME {
                wHour: 10,
                wMinute: 42,
                wYear: 2026,
                wMonth: 11,
                wDay: 6,
                ..Default::default()
            },
            "Files",
        );
        let mut images = bars_view::Images::default();
        let mut append = |frame: bars_view::Frame, x: f32, y: f32, tokens: &bars_view::Tokens| {
            for (shape, radius) in &frame.shapes {
                list.ops.push(Op::Fill {
                    rect: shape.offset(x, y),
                    radius: *radius,
                    color: tokens.material.map_or(tokens.theme.color.surface, |m| {
                        m.tint.with_alpha((1.0 - m.clarity).max(0.25))
                    }),
                });
            }
            list.ops.extend(crate::stage::offset(&frame.list.ops, x, y));
        };
        if config.top.enabled {
            let tokens = bars_view::Tokens::resolve(&config.top.look, &config.appearance, &system);
            let frame = bars_view::top(
                view_size.0,
                &config,
                &model,
                &tokens,
                scale,
                &mut ui,
                &mut images,
                None,
            );
            append(frame, 0.0, 16.0 * scale, &tokens);
        }
        if config.dock.enabled {
            let tokens = bars_view::Tokens::resolve(&config.dock.look, &config.appearance, &system);
            let apps: Vec<_> = config
                .dock
                .pinned
                .clone()
                .unwrap_or_default()
                .into_iter()
                .map(|pin| glaze_bars::apps::Item {
                    key: glaze_bars::apps::pin_key(&pin.path),
                    name: pin
                        .name
                        .unwrap_or_else(|| glaze_bars::apps::file_stem(&pin.path)),
                    path: pin.path,
                    icon: None,
                    pinned: true,
                    windows: vec![],
                    aumid: None,
                    exe: None,
                })
                .collect();
            let frame = bars_view::dock(
                &config,
                &model,
                &apps,
                &tokens,
                scale,
                view_size,
                &[],
                &[],
                &mut ui,
                &mut images,
                None,
            );
            let x = (view_size.0 as f32 - frame.size.0 as f32) / 2.0;
            let y = view_size.1 as f32 - frame.size.1 as f32 - 16.0 * scale;
            append(frame, x, y, &tokens);
        }
    }
    if let Ok(layout) =
        serde_json::from_value::<glaze_widgets::layout::Layout>(desktop.widgets.clone())
    {
        let grid = crate::stage::grid_for(&layout, display);
        let mut base = theme
            .as_ref()
            .and_then(|t| t.widgets.as_ref())
            .and_then(|skin| skin.appearance.clone())
            .unwrap_or_default()
            .over(&glaze_widgets::look::defaults());
        if light && layout.appearance.text.is_none() {
            base.text = Some(glaze_theme::TextTone::Dark);
        }
        let now = widgets_view::Stamp::at((at.min(253402300799) * 1000) as i64);
        let mut storage = glaze_widgets::storage::Storage::new(
            std::env::temp_dir().join("glaze-panel-snapshot"),
        );
        let devices: Vec<_> = app
            .monitors
            .iter()
            .map(|monitor| monitor.device.clone())
            .collect();
        let primary = app
            .monitors
            .iter()
            .position(|monitor| monitor.primary)
            .unwrap_or(0);
        for instance in layout.instances.iter().filter(|instance| {
            glaze_widgets::layout::show_on(&instance.monitor, &devices, primary)
                == Some(display.device.as_str())
        }) {
            let Some(widget) = app.registry.get(&instance.widget) else {
                continue;
            };
            let appearance = glaze_widgets::look::resolve(
                &instance.appearance,
                &layout.appearance,
                &base,
                glaze_widgets::look::DEFAULT_TINT,
            );
            let placed =
                glaze_widgets::layout::place(&instance, &widget.manifest, &grid, &appearance);
            let position = grid.rect(placed.cell, placed.size);
            let frame = Rect::new(
                position.x as f32 * scale,
                position.y as f32 * scale,
                position.width as f32 * scale,
                position.height as f32 * scale,
            );
            let Ok(mut model) = widgets_view::Model::new(placed, &mut storage, now) else {
                continue;
            };
            model.photo.current = backdrop.clone();
            if appearance.surface != Some(glaze_theme::Surface::None) {
                list.ops.push(Op::Fill {
                    rect: frame,
                    radius: appearance.radius.unwrap_or(22.0) * scale,
                    color: Rgba::rgb8(
                        appearance
                            .tint
                            .unwrap_or(glaze_widgets::look::DEFAULT_TINT)
                            .0,
                        appearance.opacity.unwrap_or(0.46),
                    ),
                });
            }
            let appearance = glaze_widgets::look::json_of(&appearance);
            let widget_list = widgets_view::view(
                &model,
                &widgets_view::tokens(&appearance),
                widgets_view::Frame {
                    size: (
                        frame.width().ceil().max(1.0) as u32,
                        frame.height().ceil().max(1.0) as u32,
                    ),
                    scale,
                    now,
                    instant: std::time::Instant::now(),
                    editing: false,
                },
                &mut ui.text,
            );
            list.ops.extend(crate::stage::offset(
                &widget_list.ops,
                frame.left,
                frame.top,
            ));
        }
    }
    ui.text.clear_cache();
    let picture = glaze_ui::render(&mut ui, &list, size.0, size.1)
        .ok()
        .map(std::sync::Arc::new);
    drop(ui);
    drop(list);
    super::measure::raster_finished(app);
    picture
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_after_a_burst_flushes_the_latest_history_even_after_clear() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(super::super::State::default());
        observe(&app);
        let path = std::env::temp_dir().join(format!("studio-history-{}.json", std::process::id()));
        let (tx, rx) = mpsc::channel();
        let mut writer = Writer::start(path.clone(), tx, 0).unwrap();
        let entry = app.panel.as_ref().unwrap().history.borrow().entries[0].clone();
        for n in 1..=100 {
            writer.submit(File { version: 2, entries: vec![entry.clone(); n] }).unwrap();
        }
        writer.submit(File { version: 2, entries: Vec::new() }).unwrap();
        drop(writer);
        assert!(rx.try_recv().is_err());
        let saved: File = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(saved.entries.is_empty());
    }

    #[test]
    fn undo_and_redo_end_snapshot_preview_and_keep_now_current() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(super::super::State::default());
        observe(&app);
        app.run(crate::actions::Action::Preset("islands"));
        app.panel.as_mut().unwrap().page = super::super::Page::History;
        select(&app, 0);
        for action in [crate::actions::Action::Undo, crate::actions::Action::Redo] {
            app.run(action);
            let history = app.panel.as_ref().unwrap().history.borrow();
            assert!(history.selected.is_none());
            let current = Desktop::read(&app);
            assert_eq!(history.last.as_ref(), Some(&current));
            assert_eq!(&history.entries.last().unwrap().desktop, &current);
            drop(history);
            select(&app, 0);
        }
    }

    #[test]
    fn snapshots_resolve_wallpaper_folder_paths_as_well_as_library_ids() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(super::super::State::default());
        let desktop = Desktop::read(&app);
        let item = wallpaper(&app, desktop.wallpaper()).unwrap();
        let folder = item.dir.display().to_string();
        assert_eq!(wallpaper(&app, Some(&folder)).unwrap().dir, item.dir);
        let mut by_path = desktop.clone();
        by_path
            .config
            .iter_mut()
            .find(|(path, _)| path == "/theme")
            .unwrap()
            .1 = Some(serde_json::json!(folder));
        assert_eq!(
            picture(&app, &desktop, (216, 122), 1793958138)
                .unwrap()
                .pixels,
            picture(&app, &by_path, (216, 122), 1793958138)
                .unwrap()
                .pixels
        );
    }

    #[test]
    fn selecting_and_cancelling_history_is_read_only_and_leaving_clears_selection() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(super::super::State::default());
        observe(&app);
        app.run(crate::actions::Action::Preset("islands"));
        app.panel.as_mut().unwrap().page = super::super::Page::History;
        let (version, count) = (app.docs.version, app.docs.undo_count());
        select(&app, 0);
        preview_selected(&app);
        assert!(can_restore(&app));
        cancel(&app);
        assert!(!can_restore(&app));
        select(&app, 0);
        super::super::run(
            &mut app,
            super::super::Command::Open(super::super::Page::Root),
        );
        super::super::build(&app, &mut ui.text);
        assert!(
            app.panel
                .as_ref()
                .unwrap()
                .history
                .borrow()
                .selected
                .is_none()
        );
        assert_eq!((app.docs.version, app.docs.undo_count()), (version, count));
    }

    #[test]
    fn a_theme_edit_is_a_history_change_and_older_snapshots_can_still_restore() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(super::super::State::default());
        let before = Desktop::read(&app);
        let mut after = before.clone();
        after.theme["widgets"]["appearance"]["radius"] = serde_json::json!(24);
        assert_ne!(before, after);
        assert!(!before.restored_by(&after));
        let mut legacy = before.clone();
        legacy.themes.clear();
        legacy.theme = Value::Null;
        assert!(
            legacy.restored_by(&before),
            "old rows retain their original desktop-only scope"
        );
    }

    #[test]
    fn history_rows_show_every_display_independently_of_the_inspected_display() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(super::super::State::default());
        for wallpaper in &mut app.library.items {
            wallpaper.preview = None;
            wallpaper.video = None;
        }
        observe(&app);
        let entry = app.panel.as_ref().unwrap().history.borrow().entries[0].clone();
        app.nav.display = 0;
        let first = thumbnail(&app, &entry, (216, 122)).unwrap();
        app.nav.display = 1;
        let second = thumbnail(&app, &entry, (216, 122)).unwrap();
        assert_eq!(first, second);
        for half in [0..107, 109..216] {
            assert!(half.into_iter().any(|x| (0..122).any(|y| {
                let at = ((y * 216 + x) * 4) as usize;
                first.pixels[at..at + 4] != [0x24, 0x24, 0x24, 0xff]
            })));
        }
    }

    #[test]
    fn restore_finishes_when_the_snapshot_has_a_different_windows_scheme() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(super::super::State::default());
        observe(&app);
        Arc::make_mut(&mut app.panel.as_ref().unwrap().history.borrow_mut().entries[0])
            .desktop
            .dark = Some(false);
        app.run(crate::actions::Action::Preset("islands"));
        app.panel.as_ref().unwrap().history.borrow_mut().selected = Some(0);
        assert!(can_restore(&app));
        restore(&mut app);
        assert!(
            app.panel
                .as_ref()
                .unwrap()
                .history
                .borrow()
                .selected
                .is_none()
        );
        assert!(
            app.toast
                .as_ref()
                .is_some_and(|toast| toast.text == "Restored this desktop")
        );
    }
    #[test]
    fn rebuilds_do_not_record_or_compare_changed_documents() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(super::super::State::default());
        observe(&app);
        app.docs
            .edit(
                "External change",
                &[Op {
                    doc: DocId::Config,
                    path: "/look/style".into(),
                    value: Some(serde_json::json!("solid")),
                }],
            )
            .unwrap();
        observe(&app);
        assert_eq!(
            app.panel.as_ref().unwrap().history.borrow().entries.len(),
            1
        );
        record_drag(&app, "Committed change");
        assert_eq!(
            app.panel.as_ref().unwrap().history.borrow().entries.len(),
            2
        );
    }

    #[test]
    fn a_snapshot_picture_is_independent_of_todays_look_and_wallpaper() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(super::super::State::default());
        // No external image files are needed to check appearance ownership.
        for wallpaper in &mut app.library.items {
            wallpaper.preview = None;
            wallpaper.video = None;
        }
        let desktop = Desktop::read(&app);
        let before = picture(&app, &desktop, (216, 122), 1793958138).unwrap();
        app.run(crate::actions::Action::SetStyle(Some(
            glaze_config::look::Style::Solid,
        )));
        for wallpaper in &mut app.library.items {
            wallpaper.active = false;
        }
        let after = picture(&app, &desktop, (216, 122), 1793958138).unwrap();
        assert_eq!(before.pixels, after.pixels);
        let current = Desktop::read(&app);
        assert_ne!(
            before.pixels,
            picture(&app, &current, (216, 122), 1793958138)
                .unwrap()
                .pixels
        );
    }
    #[test]
    fn history_retains_pictures_only_for_visible_rows_and_releases_them_on_leave() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(super::super::State::default());
        app.size = (480, 360);
        for wallpaper in &mut app.library.items {
            wallpaper.preview = None;
            wallpaper.video = None;
        }
        observe(&app);
        app.run(crate::actions::Action::SetStyle(Some(glaze_config::look::Style::Solid)));
        let entry = app.panel.as_ref().unwrap().history.borrow().entries.last().unwrap().clone();
        app.panel.as_ref().unwrap().history.borrow_mut().entries = vec![entry; 30];
        app.panel.as_mut().unwrap().page = super::super::Page::History;
        super::super::build(&app, &mut ui.text);
        let count = app
            .panel
            .as_ref()
            .unwrap()
            .history
            .borrow()
            .pictures
            .borrow()
            .len();
        assert!(count > 0 && count <= 4, "visible picture count: {count}");
        super::super::run(
            &mut app,
            super::super::Command::Open(super::super::Page::Root),
        );
        super::super::build(&app, &mut ui.text);
        assert!(
            app.panel
                .as_ref()
                .unwrap()
                .history
                .borrow()
                .pictures
                .borrow()
                .is_empty()
        );
    }
}
