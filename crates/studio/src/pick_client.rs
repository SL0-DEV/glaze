//! Studio's transient desktop client. Both hosts call `connect` while building and
//! `on_key` for the semantic IPC wake; no native keyboard input is synthesized.
use glaze_shell::studio_pick::wire::{self, Kind, Message, Selection};
use std::cell::RefCell;
use windows::Win32::Foundation::HWND;

use super::{Command, Page};
use crate::actions::{Action, Bar, Slot};
use crate::app::App;
use crate::docs::{DocId, Op};
use serde_json::Value;

struct Client {
    endpoint: wire::Endpoint,
    shell: Option<HWND>,
    begun: bool,
    panel: HWND,
    windowed: bool,
    highlighted: Option<String>,
    observed: [(DocId, Value); 3],
    observed_version: u64,
    undo_chain: UndoChain,
    session: u64,
    sequence: u64,
    preview: Option<PreviewDrag>,
    choice_preview: Option<ChoicePreview>,
    snapshot_preview: Option<SnapshotPreview>,
    undo_serial: u64,
    undo_step: Option<UndoGuard>,
    page_selection: Option<Selection>,
    desktop_selected: bool,
    warmed_page: Option<(crate::panel::Page, usize)>,
    panel_home: Option<(i32, i32)>,
    flashed_display: Option<String>,
}

struct PreviewDrag {
    documents: Vec<wire::PreviewDocument>,
    label: String,
    checkpoint: usize,
}

struct ChoicePreview {
    action: Action,
    version: u64,
    display: usize,
}

struct SnapshotPreview {
    revisions: [u64; 4],
    theme_dir: Option<std::path::PathBuf>,
    version: u64,
}

#[derive(Clone, Copy)]
struct UndoGuard {
    step: u64,
    count: usize,
    version: u64,
}

impl UndoGuard {
    fn matches(self, app: &App, step: u64) -> bool {
        self.step == step
            && self.count == app.docs.undo_count()
            && self.version == app.docs.version
            && app.drag.is_none()
    }
}

impl Client {
    fn begin(&mut self) -> bool {
        if !self.begun && let Some(shell) = self.shell {
            self.begun = wire::send(shell, self.endpoint.hwnd(), &Message::Begin {
                panel: self.panel.0 as isize,
            });
            if !self.begun && self.windowed {
                // A timed-out Begin can still arrive. Retire that uncertain session too.
                wire::send(shell, self.endpoint.hwnd(), &Message::End);
            }
        }
        self.begun
    }

    /// The standalone window borrows the desktop only for a transient preview.
    fn end_window_preview(&mut self) {
        if self.windowed && self.begun {
            if let Some(shell) = self.shell {
                wire::send(shell, self.endpoint.hwnd(), &Message::End);
            }
            self.begun = false;
        }
    }

    fn warm_preview(&mut self, app: &App) {
        let page = app.panel.as_ref().map(|state| (state.page, app.nav.display));
        if self.warmed_page == page { return; }
        let slider_page = page.is_some_and(|(page, _)| matches!(page,
            crate::panel::Page::Look | crate::panel::Page::Bars | crate::panel::Page::Top
            | crate::panel::Page::Dock | crate::panel::Page::Widget | crate::panel::Page::Wallpaper
            | crate::panel::Page::Windows | crate::panel::Page::DesktopMenu | crate::panel::Page::BarPanel
            | crate::panel::Page::Module | crate::panel::Page::Performance));
        if !slider_page || self.shell.is_some_and(|shell|
            wire::send(shell, self.endpoint.hwnd(), &Message::WarmPreview))
        {
            self.warmed_page = page;
        }
    }

    fn finish_choice(&mut self, app: &App) {
        let choice = self.choice_preview.take().is_some();
        let history = self.snapshot_preview.take().is_some();
        if !choice && !history { return; }
        let Some(shell) = self.shell else { return };
        self.sequence += 1;
        let message = if matches!(app.docs.saved, crate::docs::Saved::Failed(_)) {
            Message::PreviewCancel { session: self.session, sequence: self.sequence }
        } else {
            Message::PreviewCommit {
                session: self.session, sequence: self.sequence,
                revisions: snapshot(app).iter().map(|(id, raw)| wire::Revision {
                    document: document(*id), revision: wire::revision(raw),
                }).collect(),
            }
        };
        wire::send(shell, self.endpoint.hwnd(), &message);
        self.end_window_preview();
    }

    fn stream_preview(&mut self, app: &App) {
        let Some(shell) = self.shell else { return };
        if let Some(crate::app::Drag::Slider { edit, .. }) = &app.drag {
            self.choice_preview = None;
            self.snapshot_preview = None;
            let documents = preview_documents(&self.observed, app);
            if self
                .preview
                .as_ref()
                .is_some_and(|p| p.documents == documents)
            {
                return;
            }
            self.sequence += 1;
            let message = if documents.is_empty() {
                Message::PreviewCancel {
                    session: self.session,
                    sequence: self.sequence,
                }
            } else {
                Message::Preview {
                    session: self.session,
                    sequence: self.sequence,
                    documents: documents.clone(),
                }
            };
            wire::send(shell, self.endpoint.hwnd(), &message);
            let checkpoint = self
                .preview
                .as_ref()
                .map_or(app.docs.undo_count(), |p| p.checkpoint);
            self.preview = Some(PreviewDrag {
                documents,
                label: edit.label.to_string(),
                checkpoint,
            });
        } else if let Some(drag) = self.preview.take() {
            // A release can share a pump turn with the last move, before another panel frame.
            let documents = preview_documents(&self.observed, app);
            if !documents.is_empty() && documents != drag.documents {
                self.sequence += 1;
                wire::send(
                    shell,
                    self.endpoint.hwnd(),
                    &Message::Preview {
                        session: self.session,
                        sequence: self.sequence,
                        documents,
                    },
                );
            }
            self.sequence += 1;
            let saved = !matches!(app.docs.saved, crate::docs::Saved::Failed(_));
            let message = if saved {
                Message::PreviewCommit {
                    session: self.session,
                    sequence: self.sequence,
                    revisions: self
                        .observed
                        .iter()
                        .map(|(id, _)| wire::Revision {
                            document: document(*id),
                            revision: wire::revision(&app.docs.doc(*id).raw),
                        })
                        .collect(),
                }
            } else {
                Message::PreviewCancel {
                    session: self.session,
                    sequence: self.sequence,
                }
            };
            wire::send(shell, self.endpoint.hwnd(), &message);
            if saved && app.docs.undo_count() > drag.checkpoint {
                self.announce(app, format!("{} · Undo", drag.label));
            }
        }
    }

    fn announce(&mut self, app: &App, text: String) {
        let Some(shell) = self.shell else {
            return;
        };
        let Some(display) = panel_display(self.panel).or_else(|| app.display().map(|d| d.device.clone())) else { return };
        self.undo_serial += 1;
        let step = self.undo_serial;
        self.undo_step = Some(UndoGuard {
            step,
            count: app.docs.undo_count(),
            version: app.docs.version,
        });
        wire::send(
            shell,
            self.endpoint.hwnd(),
            &Message::UndoNotice {
                display,
                text,
                step,
            },
        );
    }
}

/// The panel's HWND is the authority; the inspected desktop may be another monitor.
fn panel_display(panel: HWND) -> Option<String> {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: read-only monitor query for our panel; the initialized struct has the Win32 size.
    unsafe {
        GetMonitorInfoW(MonitorFromWindow(panel, MONITOR_DEFAULTTONEAREST), &mut info.monitorInfo).as_bool()
            .then(|| String::from_utf16_lossy(&info.szDevice[..info.szDevice.iter().position(|c| *c == 0).unwrap_or(info.szDevice.len())]))
    }
}

fn document(id: DocId) -> wire::Document {
    match id {
        DocId::Config => wire::Document::Config,
        DocId::Bars => wire::Document::Bars,
        DocId::Widgets => wire::Document::Widgets,
        _ => unreachable!("only desktop documents have previews"),
    }
}

fn preview_documents(before: &[(DocId, Value); 3], app: &App) -> Vec<wire::PreviewDocument> {
    preview_difference(before, &snapshot(app))
}

fn preview_difference(before: &[(DocId, Value); 3], after: &[(DocId, Value); 3]) -> Vec<wire::PreviewDocument> {
    fn diff(
        document: wire::Document,
        path: &str,
        before: &Value,
        after: &Value,
        ops: &mut Vec<wire::PreviewOp>,
    ) {
        if before == after {
            return;
        }
        if before.is_object() || after.is_object() {
            let keys: std::collections::BTreeSet<_> = before
                .as_object()
                .into_iter()
                .flat_map(|o| o.keys())
                .chain(after.as_object().into_iter().flat_map(|o| o.keys()))
                .collect();
            for key in keys {
                diff(
                    document,
                    &format!("{path}/{}", crate::docs::token(key)),
                    &before[key],
                    &after[key],
                    ops,
                );
            }
        } else if let (Some(old), Some(new)) = (before.as_array(), after.as_array()) {
            if old.len() == new.len() {
                for (i, (old, new)) in old.iter().zip(new).enumerate() {
                    diff(document, &format!("{path}/{i}"), old, new, ops);
                }
            }
        } else {
            let op = wire::PreviewOp {
                path: path.into(),
                value: after.clone(),
            };
            if op.valid(document) {
                ops.push(op);
            }
        }
    }
    before
        .iter()
        .filter_map(|(id, raw)| {
            let document = document(*id);
            let mut ops = Vec::new();
            let changed = &after.iter().find(|(changed, _)| changed == id)?.1;
            diff(document, "", raw, changed, &mut ops);
            (!ops.is_empty() && ops.len() <= 32).then(|| wire::PreviewDocument {
                document,
                base_revision: wire::revision(raw),
                ops,
            })
        })
        .collect()
}

#[derive(Default)]
struct UndoChain {
    values: Vec<String>,
}

impl UndoChain {
    fn record(&mut self, before: String, after: String, merge: bool) -> String {
        if !merge || self.values.is_empty() {
            self.values = vec![before];
        }
        if self.values.last() != Some(&after) {
            self.values.push(after);
        }
        // Preserve the start and two most recent choices when someone explores a long list.
        if self.values.len() > 3 {
            self.values.remove(1);
        }
        format!(
            "{}{} · Undo",
            self.values.join(" → "),
            if merge { " is one step" } else { "" }
        )
    }
}

fn snapshot(app: &App) -> [(DocId, Value); 3] {
    [DocId::Config, DocId::Bars, DocId::Widgets].map(|id| (id, app.docs.doc(id).raw.clone()))
}

thread_local! { static CLIENT: RefCell<Option<Client>> = const { RefCell::new(None) }; }

/// Shows a chooser's action on shell-owned desktop surfaces without editing documents.
/// Call after the chooser's hover/focus delay; clicking still runs the normal action.
/// Returns false for unsupported actions (including Windows looks) or an absent shell.
pub fn preview_action(app: &App, action: &Action) -> bool {
    preview_action_with(app, action, wire::find_shell)
}

fn preview_action_with(app: &App, action: &Action, find_shell: impl FnOnce() -> Option<HWND>) -> bool {
    if app.fixture || app.drag.is_some() {
        return false;
    }
    if let Action::Panel(Command::History(index)) = action {
        return super::history::preview_entry(app, Some(*index));
    }
    if let Action::Panel(Command::Preset(index)) = action {
        return super::presets::preview(app, *index);
    }
    connect_with(app, find_shell);
    if CLIENT.with(|client| client.borrow().as_ref().is_some_and(|client| {
        client.choice_preview.as_ref().is_some_and(|choice| {
            choice.action == *action && choice.version == app.docs.version && choice.display == app.nav.display
        })
    })) {
        return true;
    }
    let Some(documents) = choice_documents(app, action) else {
        end_preview();
        return false;
    };
    let sent = CLIENT.with(|client| {
        let mut client = client.borrow_mut();
        let Some(client) = client.as_mut() else { return false };
        if !client.begin() { return false; }
        let Some(shell) = client.shell else { return false };
        client.snapshot_preview = None;
        client.sequence += 1;
        let message = if documents.is_empty() {
            Message::PreviewCancel { session: client.session, sequence: client.sequence }
        } else {
            Message::Preview { session: client.session, sequence: client.sequence, documents: documents.clone() }
        };
        if !wire::send(shell, client.endpoint.hwnd(), &message) {
            return false;
        }
        client.choice_preview = Some(ChoicePreview { action: action.clone(), version: app.docs.version, display: app.nav.display });
        true
    });
    if !sent { end_preview(); }
    sent
}

/// Show a History desktop on every display using frozen theme data, without changing files.
/// End with `end_preview` on Now, Cancel or navigation. The shell paints the wallpaper still.
pub fn preview_snapshot(
    app: &App,
    config: &Value,
    bars: &Value,
    widgets: &Value,
    theme: &Value,
    theme_dir: Option<&std::path::Path>,
) -> bool {
    preview_snapshot_with(app, config, bars, widgets, theme, theme_dir, wire::find_shell)
}

fn preview_snapshot_with(
    app: &App,
    config: &Value,
    bars: &Value,
    widgets: &Value,
    theme: &Value,
    theme_dir: Option<&std::path::Path>,
    find_shell: impl FnOnce() -> Option<HWND>,
) -> bool {
    if app.fixture || app.drag.is_some() { return false; }
    connect_with(app, find_shell);
    let revisions = [config, bars, widgets, theme].map(wire::revision);
    if CLIENT.with(|client| client.borrow().as_ref().is_some_and(|c|
        c.snapshot_preview.as_ref().is_some_and(|p| p.revisions == revisions
            && p.theme_dir.as_deref() == theme_dir && p.version == app.docs.version))) {
        return true;
    }
    let documents = [(DocId::Config, config), (DocId::Bars, bars), (DocId::Widgets, widgets)]
        .map(|(id, raw)| wire::SnapshotDocument {
            document: document(id), base_revision: wire::revision(&app.docs.doc(id).raw), raw: raw.clone(),
        });
    let theme = wire::SnapshotTheme { raw: theme.clone(), dir: theme_dir.map(std::path::Path::to_path_buf) };
    if documents.iter().any(|d| !d.valid()) || theme.loaded().is_err() {
        end_preview();
        return false;
    }
    let sent = CLIENT.with(|client| {
        let mut client = client.borrow_mut();
        let Some(client) = client.as_mut() else { return false };
        if !client.begin() { return false; }
        let Some(shell) = client.shell else { return false };
        client.sequence += 1;
        if !wire::send(shell, client.endpoint.hwnd(), &Message::PreviewSnapshot {
            session: client.session, sequence: client.sequence, documents: documents.into(), theme,
        }) { return false; }
        client.choice_preview = None;
        client.snapshot_preview = Some(SnapshotPreview {
            revisions, theme_dir: theme_dir.map(std::path::Path::to_path_buf), version: app.docs.version,
        });
        true
    });
    if !sent { end_preview(); }
    sent
}

/// History can explain a partial preview when a wallpaper has no usable local still.
pub(crate) fn snapshot_wallpaper_available(theme: &Value, dir: Option<&std::path::Path>) -> bool {
    wire::SnapshotTheme {
        raw: theme.clone(),
        dir: dir.map(std::path::Path::to_path_buf),
    }
    .loaded()
    .ok()
    .flatten()
    .and_then(|theme| glaze_shell::studio_pick::wallpaper::still_path(&theme))
    .is_some()
}

/// Restores the saved desktop after leaving a chooser, Esc, or navigation.
/// Safe to call repeatedly; ending a preview never discards a committed pick.
pub fn end_preview() {
    CLIENT.with(|client| {
        let mut client = client.borrow_mut();
        let Some(client) = client.as_mut() else { return };
        let choice = client.choice_preview.take().is_some();
        let snapshot = client.snapshot_preview.take().is_some();
        if (choice || snapshot) && let Some(shell) = client.shell {
            client.sequence += 1;
            wire::send(shell, client.endpoint.hwnd(), &Message::PreviewCancel {
                session: client.session, sequence: client.sequence,
            });
        }
        client.end_window_preview();
    });
}

/// Builds exactly the shell portion of a pick on owned JSON copies, never through Docs::edit.
fn choice_documents(app: &App, action: &Action) -> Option<Vec<wire::PreviewDocument>> {
    use serde_json::json;
    let op = |doc, path: String, value| Op { doc, path, value };
    let mut ops = match action {
        // The same ops a click saves, so the hover shows exactly what applying gives.
        Action::SetStyle(style) => crate::editing::look::style_ops(*style),
        Action::Preset(id) => {
            let mut ops = vec![op(DocId::Bars, "/preset".into(), Some(json!(id)))];
            for bar in ["top", "dock"] {
                for field in ["design", "enabled"] {
                    ops.push(op(DocId::Bars, format!("/{bar}/{field}"), None));
                }
            }
            ops
        }
        Action::FirstRunPick(index) => {
            let (preset, _) = crate::editing::first_run::panel_starter(*index)?;
            let mut ops = vec![op(DocId::Bars, "/preset".into(), Some(json!(preset)))];
            for bar in ["top", "dock"] {
                for field in ["design", "enabled"] {
                    ops.push(op(DocId::Bars, format!("/{bar}/{field}"), None));
                }
            }
            if matches!(preset, "macos" | "islands") {
                ops.push(op(DocId::Bars, "/dock/enabled".into(), Some(json!(true))));
            }
            if matches!(app.overlay, Some(crate::app::Overlay::FirstRun { taskbar: 1 | 2, .. })) {
                for bar in ["top", "dock"] {
                    ops.push(op(DocId::Bars, format!("/{bar}/enabled"), Some(json!(false))));
                }
            }
            ops
        }
        Action::Set(edit, value) if edit.doc == DocId::Studio && edit.path.as_ref() == "/panel/bar-preset" => {
            let base = glaze_bars::BarsConfig::parse(&json!({"preset":value}).to_string()).ok()?;
            let base = serde_json::to_value(base).ok()?;
            let mut ops = vec![op(DocId::Bars, crate::panel::editors::bar_path(app, "/preset"), Some(value.clone()))];
            for bar in ["top", "dock"] {
                for field in ["design", "enabled"] {
                    let path = format!("/{bar}/{field}");
                    ops.push(op(DocId::Bars, crate::panel::editors::bar_path(app, &path), base.pointer(&path).cloned()));
                }
            }
            ops
        }
        Action::Set(edit, value) if matches!(edit.doc, DocId::Bars | DocId::Widgets | DocId::Config) => {
            let candidate = wire::PreviewOp { path: edit.path.to_string(), value: value.clone() };
            let appearance = edit.doc == DocId::Widgets && edit.path.ends_with("/appearance")
                && (value.is_object() || value.is_null());
            if !appearance && !candidate.valid(document(edit.doc)) { return None; }
            vec![op(edit.doc, edit.path.to_string(), (!value.is_null()).then(|| value.clone()))]
        }
        _ => return None,
    };
    ops.extend(crate::look::projection_after(&app.docs, &ops));
    let before = snapshot(app);
    let mut after = before.clone();
    for operation in &ops {
        let (_, raw) = after.iter_mut().find(|(id, _)| *id == operation.doc)?;
        crate::docs::apply_op(raw, operation);
    }
    // Use the owning parsers before sending; an incomplete/invalid face never reaches the host.
    for ((id, old), (_, new)) in before.iter().zip(&after) {
        if old != new && (app.docs.error(*id).is_some() || id.parse(&new.to_string()).is_err()) {
            return None;
        }
    }
    Some(preview_difference(&before, &after))
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Some(shell) = self.shell {
            wire::send(shell, self.endpoint.hwnd(), &Message::End);
        }
    }
}

/// Fixtures never contact the desktop. A standalone host begins a session only on preview.
pub fn connect(app: &App) {
    connect_with(app, wire::find_shell);
}

fn connect_with(app: &App, find_shell: impl FnOnce() -> Option<HWND>) {
    if app.fixture || app.panel.is_none() {
        return;
    }
    let Some(panel) = app.window else { return };
    CLIENT.with(|client| {
        let mut client = client.borrow_mut();
        // Edit mode turns the window into the docked panel: start a session of that kind.
        let windowed = app.panel.as_ref().unwrap().windowed;
        if client.as_ref().is_some_and(|c| c.panel != panel || c.windowed != windowed) {
            *client = None;
        }
        if client.is_none() {
            let Ok(endpoint) = wire::Endpoint::new(false) else {
                return;
            };
            endpoint.wake_ui(panel);
            *client = Some(Client {
                endpoint,
                shell: None,
                begun: false,
                panel,
                windowed: app.panel.as_ref().unwrap().windowed,
                highlighted: None,
                observed: snapshot(app),
                observed_version: app.docs.version,
                undo_chain: UndoChain::default(),
                session: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos() as u64,
                sequence: 0,
                preview: None,
                choice_preview: None,
                snapshot_preview: None,
                undo_serial: 0,
                undo_step: None,
                page_selection: None,
                desktop_selected: false,
                warmed_page: None,
                panel_home: None,
                flashed_display: None,
            });
        }
        let client = client.as_mut().unwrap();
        let shell = find_shell();
        if client.shell != shell {
            client.shell = shell;
            client.begun = false;
            client.highlighted = None;
            client.preview = None;
            client.choice_preview = None;
            client.snapshot_preview = None;
            client.page_selection = None;
            client.desktop_selected = false;
            client.undo_step = None;
            client.warmed_page = None;
            client.panel_home = None;
            client.flashed_display = None;
        }
        if client.windowed {
            if (client.choice_preview.is_some() || client.snapshot_preview.is_some())
                && client.observed_version != app.docs.version
            {
                client.finish_choice(app);
            }
            if client.observed_version != app.docs.version {
                client.observed = snapshot(app);
                client.observed_version = app.docs.version;
            }
            return;
        }
        // Retry a handshake whose timed-out Begin may still have been delivered.
        client.begin();
        if client.undo_step.is_some_and(|g| !g.matches(app, g.step)) {
            client.undo_step = None;
            if let Some(shell) = client.shell {
                wire::send(shell, client.endpoint.hwnd(), &Message::UndoDismiss);
            }
        }
        client.warm_preview(app);
        send_panel_home(client, app);
        client.stream_preview(app);
        if (client.choice_preview.is_some() || client.snapshot_preview.is_some()) && client.observed_version != app.docs.version && app.drag.is_none() {
            client.finish_choice(app);
        }
        let selection = page_selection(app);
        if client.page_selection != selection {
            if let Some(shell) = client.shell {
                let message = selection
                    .clone()
                    .map_or(Message::ClearSelection, |selection| Message::Selected {
                        selection,
                    });
                if wire::send(shell, client.endpoint.hwnd(), &message) {
                    client.desktop_selected = selection.is_some();
                    client.page_selection = selection;
                }
            }
        }
        if app.drag.is_none() && client.observed_version != app.docs.version {
            client.observed = snapshot(app);
            client.observed_version = app.docs.version;
        }
    });
    // A caption's WM_NCMOUSELEAVE can follow the client's move and clear Input::pointer.
    // Sample our HWND directly so that transition cannot lose the row's desktop highlight.
    if !app.panel.as_ref().unwrap().windowed {
        highlight(hovered_widget(app, panel_pointer(app)));
    }
}

fn page_selection(app: &App) -> Option<Selection> {
    let page = app.panel.as_ref()?.page;
    let display = app.display()?.device.clone();
    let (kind, id) = match page {
        Page::Widget => (Kind::Widget, app.nav.widget.clone()?),
        Page::Top => (Kind::Bar, "top".into()),
        Page::Dock => (Kind::Bar, "dock".into()),
        Page::Module => {
            let slot = app.nav.module.as_ref()?;
            (
                Kind::Module,
                format!(
                    "{}/{}/{}",
                    if slot.bar == Bar::Dock { "dock" } else { "top" },
                    slot.list,
                    slot.index
                ),
            )
        }
        _ => return None,
    };
    Some(Selection { kind, id, display })
}

/// Resolve the actual row rectangle: accessibility and pointer hover need not share a key.
fn hovered_widget(app: &App, point: Option<glaze_ui::Point>) -> Option<String> {
    let point = point?;
    app.frame
        .targets
        .iter()
        .rev()
        .find(|t| t.visible.is_some_and(|r| r.contains(point)))
        .and_then(|target| match &target.action {
            Action::SelectWidget(id) => id.clone(),
            Action::Panel(Command::Open(Page::Widget)) => app.nav.widget.clone(),
            _ => None,
        })
}

pub(crate) fn panel_pointer(app: &App) -> Option<glaze_ui::Point> {
    use windows::Win32::{
        Foundation::POINT,
        Graphics::Gdi::ScreenToClient,
        UI::WindowsAndMessaging::{GetCursorPos, WindowFromPoint},
    };
    let window = app.window?;
    let mut point = POINT::default();
    // SAFETY: read-only pointer queries. Never treat a covered panel or another HWND as hover.
    unsafe {
        if GetCursorPos(&mut point).is_err()
            || WindowFromPoint(point) != window
            || !ScreenToClient(window, &mut point).as_bool()
        {
            return None;
        }
    }
    Some(glaze_ui::Point::new(point.x as f32, point.y as f32))
}

/// Called only after a successful pick has entered Studio's undo history.
pub fn record_pick(app: &App, label: &str, ops: &[Op], checkpoint: usize, merge: bool) {
    if app.fixture || (!merge && app.docs.undo_count() <= checkpoint) {
        return;
    }
    CLIENT.with(|client| {
        let mut client = client.borrow_mut();
        let Some(client) = client.as_mut() else {
            return;
        };
        if client.shell.is_none() {
            return;
        }
        client.finish_choice(app);
        if client.windowed {
            client.observed = snapshot(app);
            client.observed_version = app.docs.version;
            return;
        }
        let choice = ops.iter().find_map(|op| {
            let before = client
                .observed
                .iter()
                .find(|(id, _)| *id == op.doc)?
                .1
                .pointer(&op.path);
            (before != op.value.as_ref()).then(|| {
                (
                    choice_name(before, &op.path, label),
                    choice_name(op.value.as_ref(), &op.path, label),
                )
            })
        });
        if let Some((before, after)) = choice {
            let text = client.undo_chain.record(before, after, merge);
            client.announce(app, text);
        } else if ops.iter().any(|op| matches!(op.doc, DocId::Theme(_))) {
            client.announce(app, format!("{label} · Undo"));
        }
        client.observed = snapshot(app);
        client.observed_version = app.docs.version;
    });
}

fn choice_name(value: Option<&Value>, path: &str, fallback: &str) -> String {
    let name = match value {
        Some(Value::String(value)) if value == "oneui" => "One UI".into(),
        Some(Value::String(value)) => value
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(value)
            .replace(['_', '-'], " "),
        Some(Value::Bool(value)) => if *value { "On" } else { "Off" }.into(),
        Some(Value::Number(value)) => value.to_string(),
        None | Some(Value::Null) if path.ends_with("/style") => "Liquid".into(),
        None | Some(Value::Null) => "Default".into(),
        _ => fallback.into(),
    };
    let mut chars = name.chars();
    let first = chars
        .next()
        .map(|c| c.to_uppercase().collect::<String>())
        .unwrap_or_default();
    format!("{first}{}", chars.take(38).collect::<String>())
}

/// Also available to a row that has a different navigation action.
pub fn highlight(id: Option<String>) {
    CLIENT.with(|client| {
        if let Some(client) = client.borrow_mut().as_mut() {
            if client.highlighted == id {
                return;
            }
            if let Some(shell) = client.shell {
                let sent = wire::send(
                    shell,
                    client.endpoint.hwnd(),
                    &Message::Highlight { id: id.clone() },
                );
                if !sent {
                    return;
                }
            }
            client.highlighted = id;
        }
    });
}

/// Identify a display while its segment is hovered. Never saves or activates a window.
pub fn flash_display(app: &App, display: Option<usize>) {
    if app.fixture { return; }
    let display = display.and_then(|i| app.monitors.get(i)).map(|m| m.device.clone());
    CLIENT.with(|client| {
        let mut client = client.borrow_mut();
        let Some(client) = client.as_mut() else { return; };
        if client.flashed_display == display { return; }
        if let Some(shell) = client.shell
            && wire::send(shell, client.endpoint.hwnd(), &Message::FlashDisplay { display: display.clone() })
        {
            client.flashed_display = display;
        }
    });
}

fn send_panel_home(client: &mut Client, app: &App) -> bool {
    let (x, y, _, _) = super::placement(app);
    if client.panel_home == Some((x, y)) { return true; }
    let Some(shell) = client.shell else { return false; };
    if !wire::send(shell, client.endpoint.hwnd(), &Message::PanelHome { x, y }) { return false; }
    client.panel_home = Some((x, y));
    true
}

/// Let the shell keep temporary avoidance separate from the remembered resting side.
pub(crate) fn place_panel(app: &App) -> bool {
    if app.fixture { return false; }
    CLIENT.with(|client| client.borrow_mut().as_mut().is_some_and(|c| send_panel_home(c, app)))
}

/// Display switches end the desktop selection and place the panel without activation.
pub fn clear(app: &App) {
    deselect();
    reposition(app);
}

fn deselect() {
    CLIENT.with(|client| {
        if let Some(client) = client.borrow_mut().as_mut() {
            if let Some(shell) = client.shell {
                wire::send(shell, client.endpoint.hwnd(), &Message::ClearSelection);
            }
            client.highlighted = None;
            client.desktop_selected = false;
        }
    });
}

pub fn on_key(app: &mut App, key: u16) -> bool {
    if key == 0x1b {
        end_preview();
    }
    if key == 0x1B && app.field.is_none() && app.overlay.is_none() && app.drag.is_none() {
        let selected = CLIENT.with(|c| c.borrow().as_ref().is_some_and(|c| c.desktop_selected));
        if selected {
            deselect();
            return true;
        }
    }
    if key != wire::PICK_EVENT {
        return false;
    }
    let messages = CLIENT.with(|client| {
        let client = client.borrow();
        let Some(client) = client.as_ref() else {
            return Vec::new();
        };
        let mut messages = Vec::new();
        while let Some((source, message)) = client.endpoint.next() {
            if Some(source) == client.shell {
                messages.push(message);
            }
        }
        messages
    });
    for message in messages {
        if app.panel.as_ref().is_some_and(|state| state.windowed) {
            // The window's stage owns selection; panel placement and desktop edits stay docked.
            continue;
        }
        match message {
            Message::PanelMove { x, y } => move_panel(app.window, x, y),
            Message::MoveModule {selection,destination,base_revision} => {
                let revision=move_module(app,selection,destination,base_revision);
                CLIENT.with(|c| {
                    if let Some(c)=c.borrow().as_ref() && let Some(shell)=c.shell {
                        wire::send(shell,c.endpoint.hwnd(),&Message::MoveModuleResult{revision});
                    }
                });
            }
            Message::Selected { selection } => {
                CLIENT.with(|c| {
                    if let Some(c) = c.borrow_mut().as_mut() {
                        c.desktop_selected = true;
                    }
                });
                selected(app, selection);
            }
            Message::UndoRequest { step } => {
                let guard = CLIENT.with(|c| {
                    c.borrow_mut().as_mut().and_then(|c| {
                        c.undo_step.filter(|g| g.step == step)?;
                        c.undo_step.take()
                    })
                });
                let Some(guard) = guard else { continue };
                if guard.matches(app, step) {
                    app.run(Action::Undo);
                }
                CLIENT.with(|c| {
                    if let Some(c) = c.borrow_mut().as_mut()
                        && let Some(shell) = c.shell
                    {
                        c.sequence += 1;
                        wire::send(
                            shell,
                            c.endpoint.hwnd(),
                            &Message::PreviewCancel {
                                session: c.session,
                                sequence: c.sequence,
                            },
                        );
                        wire::send(shell, c.endpoint.hwnd(), &Message::UndoDismiss);
                    }
                });
            }
            Message::ResizeWidget {
                selection,
                before_cell,
                before_size,
                cell,
                size,
            } => {
                let revision =
                    resize_widget(app, selection.clone(), before_cell, before_size, cell, size);
                CLIENT.with(|c| {
                    if let Some(c) = c.borrow().as_ref()
                        && let Some(shell) = c.shell
                    {
                        wire::send(
                            shell,
                            c.endpoint.hwnd(),
                            &Message::ResizeResult {
                                selection,
                                cell,
                                size,
                                revision,
                            },
                        );
                    }
                });
            }
            _ => {}
        }
    }
    true
}

/// The shell previews movement; only this release validates and writes one undoable edit.
fn move_module(
    app: &mut App,
    selection: Selection,
    destination: glaze_shell::studio_pick::module_drag::Slot,
    base_revision: u64,
) -> Option<u64> {
    use glaze_shell::studio_pick::module_drag::{Slot, move_ops};
    if selection.kind != Kind::Module
        || wire::revision(&app.docs.doc(DocId::Bars).raw) != base_revision
    {
        return None;
    }
    let from = Slot::parse(&selection.id)?;
    let display = display_index(&app.monitors, &selection.display)?;
    let ops = move_ops(
        &app.docs.doc(DocId::Bars).raw,
        &selection.display,
        app.monitors[display].primary,
        app.monitors.len() > 1,
        &from,
        &destination,
    )?;
    let checkpoint = app.docs.undo_count();
    app.apply(
        "Move module",
        ops.into_iter()
            .map(|op| Op {
                doc: DocId::Bars,
                path: op.path,
                value: Some(op.value),
            })
            .collect(),
    );
    if app.docs.undo_count() == checkpoint
        || matches!(app.docs.saved, crate::docs::Saved::Failed(_))
    {
        return None;
    }
    selected(
        app,
        Selection {
            id: destination.id(),
            ..selection
        },
    );
    CLIENT.with(|c| {
        if let Some(c) = c.borrow_mut().as_mut() {
            c.announce(app, "Move module · Undo".into());
        }
    });
    Some(wire::revision(&app.docs.doc(DocId::Bars).raw))
}

/// The shell never saves widget geometry. Release returns here for one validated undo step.
fn resize_widget(
    app: &mut App,
    selection: Selection,
    before_cell: [u32; 2],
    before_size: [u32; 2],
    cell: [u32; 2],
    size: [u32; 2],
) -> Option<u64> {
    if selection.kind != Kind::Widget || (cell, size) == (before_cell, before_size) {
        return None;
    }
    let layout = crate::editing::widgets::layout(app);
    let Some((index, instance)) = layout
        .instances
        .iter()
        .enumerate()
        .find(|(_, i)| i.instance == selection.id)
    else {
        return None;
    };
    if instance.cell != before_cell || instance.size != before_size || instance.monitor != selection.display {
        app.alert("This widget changed while moving or resizing. Try again.");
        return None;
    }
    let Some(widget) = app.registry.get(&instance.widget) else {
        return None;
    };
    if size != before_size && (!widget.manifest.resizable
        || widget.manifest.fit_size(size.map(f64::from), [u32::MAX; 2]) != Some(size))
    {
        return None;
    }
    let verb = if size == before_size { "Move" } else { "Resize" };
    let label = format!("{verb} {}", widget.manifest.name);
    let mut ops = Vec::new();
    if app.get(DocId::Widgets, "/version").and_then(Value::as_u64) == Some(1) {
        // Upgrade all grid coordinates together, preserving unknown fields in the raw file.
        ops.push(Op {
            doc: DocId::Widgets,
            path: "/version".into(),
            value: Some(serde_json::json!(2)),
        });
        for (index, instance) in layout.instances.iter().enumerate() {
            for (field, value) in [("cell", instance.cell), ("size", instance.size)] {
                ops.push(Op {
                    doc: DocId::Widgets,
                    path: format!("/instances/{index}/{field}"),
                    value: Some(serde_json::json!(value)),
                });
            }
        }
    }
    ops.extend([
        Op {
            doc: DocId::Widgets,
            path: format!("/instances/{index}/cell"),
            value: Some(serde_json::json!(cell)),
        },
        Op {
            doc: DocId::Widgets,
            path: format!("/instances/{index}/size"),
            value: Some(serde_json::json!(size)),
        },
    ]);
    let checkpoint = app.docs.undo_count();
    app.apply(&label, ops);
    if app.docs.undo_count() <= checkpoint { return None; }
    CLIENT.with(|client| {
        if let Some(client) = client.borrow_mut().as_mut() {
            client.announce(app, format!("{label} · Undo"));
        }
    });
    Some(wire::revision(&app.docs.doc(DocId::Widgets).raw))
}

/// The one navigation seam. Selection changes only navigation, never document values.
fn selected(app: &mut App, selection: Selection) {
    let mut display = display_index(&app.monitors, &selection.display);
    if display.is_none() && !app.fixture {
        app.monitors = glaze_desktop::monitor_infos();
        display = display_index(&app.monitors, &selection.display);
    }
    if let Some(display) = display {
        app.nav.display = display;
    }
    let page = match selection.kind {
        Kind::Widget => {
            app.nav.widget = Some(selection.id);
            Page::Widget
        }
        Kind::Wallpaper => Page::Wallpapers,
        Kind::Bar | Kind::Module => {
            let mut id = selection.id.split('/');
            let bar = if id.next() == Some("dock") {
                Bar::Dock
            } else {
                Bar::Top
            };
            app.nav.bar = Some(bar);
            app.nav.module = if selection.kind == Kind::Module {
                match (id.next(), id.next().and_then(|v| v.parse::<usize>().ok())) {
                    (Some(list @ ("left" | "center" | "right")), Some(index)) => Some(Slot {
                        bar,
                        list: match list {
                            "left" => "left",
                            "center" => "center",
                            _ => "right",
                        },
                        index,
                    }),
                    _ => None,
                }
            } else {
                None
            };
            if selection.kind == Kind::Module && app.nav.module.is_some() {
                Page::Module
            } else if bar == Bar::Dock {
                Page::Dock
            } else {
                Page::Top
            }
        }
    };
    if let Some(panel) = &mut app.panel {
        panel.page = page;
    }
    // Navigation can already name this display after a switcher change or a window drag.
    // Every matched desktop pick establishes the panel's actual placement too.
    if display.is_some() {
        reposition(app);
    }
    app.input.focus = None;
    app.input.hover = None;
    app.dirty = true;
    log::info!("Studio desktop selection opened {page:?}");
}

fn display_index(monitors: &[glaze_desktop::Monitor], device: &str) -> Option<usize> {
    monitors
        .iter()
        .position(|m| m.device.eq_ignore_ascii_case(device))
}

pub(crate) fn panel_side_path(app: &App) -> String {
    app.display().map_or_else(|| "/panel_side".into(), |m|
        format!("/panel_sides/{}", crate::docs::token(&m.device)))
}

/// A display remembers its own side; older Studio settings remain the initial fallback.
pub(crate) fn panel_side(app: &App) -> Option<&str> {
    app.get(DocId::Studio, &panel_side_path(app)).and_then(Value::as_str)
        .or_else(|| app.get(DocId::Studio, "/panel_side").and_then(Value::as_str))
}

fn reposition(app: &App) {
    super::move_to_display(app);
}

fn move_panel(window: Option<HWND>, x: i32, y: i32) {
    use windows::Win32::{
        Foundation::{POINT, RECT}, Graphics::Gdi::ClientToScreen,
        UI::WindowsAndMessaging::{GetWindowRect, SetWindowPos, SWP_NOSIZE, SWP_NOACTIVATE, SWP_NOZORDER},
    };
    let Some(window) = window else { return; };
    if x.abs_diff(0) > 100_000 || y.abs_diff(0) > 100_000 { return; }
    let (mut outer, mut origin) = (RECT::default(), POINT::default());
    // SAFETY: shell requests are authenticated above; move only our own HWND on its UI thread.
    unsafe {
        if GetWindowRect(window, &mut outer).is_ok() && ClientToScreen(window, &mut origin).as_bool() {
            let _ = SetWindowPos(window, None, x - (origin.x - outer.left), y - (origin.y - outer.top),
                0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_previews_use_an_on_demand_session_and_cancel_without_saves_or_activation() {
        use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsWindowVisible};
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::window_app(true, &ui, (1280, 800));
        let surface = glaze_ui::Surface::new_deferred_accessibility(
            glaze_ui::Kind::App { min: (960, 640) },
            "Studio hidden preview fixture",
            glaze_ui::Role::Window,
        ).unwrap();
        // This fake peer has the client class, so runtime discovery cannot find it.
        let peer = wire::Endpoint::new(false).unwrap();
        app.window = Some(surface.hwnd());
        app.fixture = false;
        let before = DocId::ALL.map(|id| app.docs.doc(id).raw.clone());
        // SAFETY: read-only activation/visibility queries; this fixture is never shown.
        let foreground = unsafe { GetForegroundWindow() };
        connect_with(&app, || Some(peer.hwnd()));
        assert!(CLIENT.with(|client| client.borrow().as_ref().is_some_and(|client| client.windowed)));
        assert!(peer.next().is_none(), "ordinary window frames must not begin desktop picking");
        let endpoint = CLIENT.with(|client| client.borrow().as_ref().unwrap().endpoint.hwnd());
        let position = || {
            let mut rect = windows::Win32::Foundation::RECT::default();
            // SAFETY: read-only geometry query on the hidden window owned by this test.
            unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(surface.hwnd(), &mut rect) }.unwrap();
            (rect.left, rect.top, rect.right, rect.bottom)
        };
        let original_position = position();
        assert!(wire::send(endpoint, peer.hwnd(), &Message::PanelMove { x: 1500, y: 300 }));
        on_key(&mut app, wire::PICK_EVENT);
        assert_eq!(position(), original_position, "panel avoidance cannot move the standalone window");
        for (action, event) in [
            (Action::SetStyle(Some(glaze_config::look::Style::Solid)), glaze_ui::Event::Leave),
            (Action::SetStyle(Some(glaze_config::look::Style::Mono)), glaze_ui::Event::Deactivated),
            (Action::Preset("islands"), glaze_ui::Event::Cancelled),
            (Action::Preset("floating"), glaze_ui::Event::Close),
        ] {
            let expected = choice_documents(&app, &action).unwrap();
            assert!(preview_action_with(&app, &action, || Some(peer.hwnd())));
            assert!(matches!(peer.next(), Some((_, Message::Begin { panel })) if panel == surface.hwnd().0 as isize));
            assert!(matches!(peer.next(), Some((_, Message::Preview { documents, .. })) if documents == expected));
            assert!(preview_action_with(&app, &action, || Some(peer.hwnd())));
            assert!(peer.next().is_none(), "stationary hover is cached");
            super::super::choosers::track_preview(&app, glaze_ui::controls::key("fixture-choice"), action);
            app.event(event);
            assert!(matches!(peer.next(), Some((_, Message::PreviewCancel { .. }))));
            assert!(matches!(peer.next(), Some((_, Message::End))));
            connect_with(&app, || Some(peer.hwnd()));
            assert!(peer.next().is_none(), "a later repaint must not restart the session");
        }
        let mut config = before[0].clone();
        config["look"] = serde_json::json!({"style":"solid"});
        assert!(preview_snapshot_with(&app, &config, &before[1], &before[2], &Value::Null, None, || Some(peer.hwnd())));
        assert!(matches!(peer.next(), Some((_, Message::Begin { .. }))));
        assert!(matches!(peer.next(), Some((_, Message::PreviewSnapshot { .. }))));
        end_preview();
        assert!(matches!(peer.next(), Some((_, Message::PreviewCancel { .. }))));
        assert!(matches!(peer.next(), Some((_, Message::End))));
        assert_eq!(before, DocId::ALL.map(|id| app.docs.doc(id).raw.clone()));
        assert!(!app.docs.can_undo());
        assert!(DocId::ALL.iter().all(|id| app.docs.doc(*id).path.is_none()));
        // SAFETY: confirms that the hidden surface and IPC never changed the foreground.
        assert_eq!(unsafe { GetForegroundWindow() }, foreground);
        assert!(!unsafe { IsWindowVisible(surface.hwnd()) }.as_bool());
        CLIENT.with(|client| *client.borrow_mut() = None);
    }

    #[test]
    fn module_release_is_one_undo_step_and_rejects_a_stale_desktop() {
        let ui = Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(crate::panel::State::default());
        let before = app.docs.doc(DocId::Bars).raw.clone();
        let base = wire::revision(&before);
        let display = app.monitors[0].device.clone();
        let selection = Selection {
            kind: Kind::Module,
            id: "top/left/1".into(),
            display,
        };
        let destination =
            glaze_shell::studio_pick::module_drag::Slot::parse("dock/left/0").unwrap();
        assert!(
            move_module(
                &mut app,
                selection.clone(),
                destination.clone(),
                base.wrapping_add(1)
            )
            .is_none()
        );
        assert_eq!(app.docs.undo_count(), 0);
        assert!(move_module(&mut app, selection.clone(), destination.clone(), base).is_some());
        assert_eq!(app.docs.undo_count(), 1);
        assert_eq!(app.nav.module.as_ref().unwrap().bar, Bar::Dock);
        assert!(move_module(&mut app, selection, destination, base).is_none());
        assert_eq!(app.docs.undo_count(), 1);
        app.docs.undo().unwrap();
        assert_eq!(app.docs.doc(DocId::Bars).raw, before);
    }

    #[test]
    fn chooser_previews_include_whole_styles_without_touching_documents_or_undo() {
        let ui = glaze_ui::Ui::new().unwrap();
        let app = crate::goldens::app(true, &ui);
        let before = snapshot(&app);
        let undo = app.docs.undo_count();
        let version = app.docs.version;
        for style in glaze_config::look::Style::ALL {
            let documents = choice_documents(&app, &Action::SetStyle(Some(style))).unwrap();
            assert!(documents.iter().all(|d| d.ops.iter().all(|op| op.valid(d.document))));
            for document in documents {
                let (_, raw) = before.iter().find(|(id, _)| self::document(*id) == document.document).unwrap();
                let effective = wire::patched(raw, &document.ops).unwrap();
                if document.document == wire::Document::Config {
                    // Hover previews exactly what a click saves: the style, with its own
                    // material and corners (the custom knobs removed).
                    assert_eq!(effective["look"]["style"], serde_json::json!(style));
                    assert!(effective["look"].pointer("/shape/corners").is_none());
                    assert!(effective["look"].pointer("/material/blur").is_none());
                }
            }
        }
        assert_eq!(snapshot(&app), before);
        assert_eq!(app.docs.undo_count(), undo);
        assert_eq!(app.docs.version, version);
        assert!(choice_documents(&app, &Action::WindowsLook(0)).is_none());
    }

    #[test]
    fn bar_choices_preview_each_display_without_changing_its_neighbors() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        if let Some(first) = app.monitors.first().cloned() {
            let mut second = first;
            second.device = r"\\.\DISPLAY2".into();
            second.primary = false;
            app.monitors.push(second);
        }
        app.nav.display = app.monitors.len().saturating_sub(1);
        let action = Action::Set(crate::actions::Edit::new(DocId::Studio, "/panel/bar-preset", "Design"), serde_json::json!("windows11"));
        let preview = choice_documents(&app, &action).unwrap();
        let bars = preview.iter().find(|d| d.document == wire::Document::Bars).unwrap();
        assert!(bars.ops.iter().all(|op| op.path.starts_with("/overrides/")));
        let raw = &app.docs.doc(DocId::Bars).raw;
        let changed = wire::patched(raw, &bars.ops).unwrap();
        assert_eq!(changed.get("dock"), raw.get("dock"));
        let parsed = glaze_bars::BarsConfig::parse(&changed.to_string()).unwrap();
        let second = parsed.for_monitor(r"\\.\DISPLAY2", false).unwrap();
        assert!(!second.top.enabled);
        assert_eq!(second.dock.design, glaze_bars::config::DockDesign::Windows11);
    }

    #[test]
    fn starter_preview_uses_the_declared_bar_pair_and_taskbar_step_without_a_save() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        let before = snapshot(&app);
        for index in 0..crate::editing::first_run::panel_starters().len() {
            let (preset, _) = crate::editing::first_run::panel_starter(index).unwrap();
            let docs = choice_documents(&app, &Action::FirstRunPick(index)).unwrap();
            assert!(docs.iter().all(|doc| doc.document == wire::Document::Bars));
            let ops = docs.iter().find(|doc| doc.document == wire::Document::Bars).map_or(&[][..], |doc| doc.ops.as_slice());
            let raw = wire::patched(&app.docs.doc(DocId::Bars).raw, ops).unwrap();
            assert_eq!(raw["preset"], preset);
        }
        app.overlay = Some(crate::app::Overlay::FirstRun { step: 0, starter: None, taskbar: 1 });
        let docs = choice_documents(&app, &Action::FirstRunPick(2)).unwrap();
        let bars = docs.iter().find(|doc| doc.document == wire::Document::Bars).unwrap();
        let raw = wire::patched(&app.docs.doc(DocId::Bars).raw, &bars.ops).unwrap();
        let bars = glaze_bars::BarsConfig::parse(&raw.to_string()).unwrap();
        assert!(!bars.top.enabled && !bars.dock.enabled);
        assert_eq!(snapshot(&app), before);
        assert!(choice_documents(&app, &Action::FirstRunPick(usize::MAX)).is_none());
    }
    use glaze_ui::Ui;

    #[test]
    fn consecutive_picks_update_one_undo_chip_and_new_lists_reset_it() {
        assert_eq!(
            choice_name(Some(&serde_json::json!("oneui")), "/look/style", "Style"),
            "One UI"
        );
        let mut chain = UndoChain::default();
        assert_eq!(
            chain.record("Liquid".into(), "Fluent".into(), false),
            "Liquid → Fluent · Undo"
        );
        assert_eq!(
            chain.record("Fluent".into(), "One UI".into(), true),
            "Liquid → Fluent → One UI is one step · Undo"
        );
        assert_eq!(
            chain.record("Digital".into(), "World".into(), false),
            "Digital → World · Undo"
        );
        for i in 0..20 {
            chain.record("World".into(), i.to_string(), true);
        }
        assert_eq!(chain.values.len(), 3);
        assert_eq!(chain.values[0], "Digital");
    }

    #[test]
    fn resize_release_is_one_document_step_and_refuses_a_stale_gesture() {
        let ui = Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(crate::panel::State::default());
        let before = app.docs.doc(DocId::Widgets).raw.clone();
        let layout = crate::editing::widgets::layout(&app);
        let instance = layout.get("clock-1").unwrap();
        let selection = Selection {
            kind: Kind::Widget,
            id: instance.instance.clone(),
            display: instance.monitor.clone(),
        };
        let (cell, size) = (instance.cell, instance.size);
        let next = [size[0] + 1, size[1] + 1];
        resize_widget(&mut app, selection.clone(), cell, size, cell, next);
        assert_eq!(
            crate::editing::widgets::layout(&app)
                .get("clock-1")
                .unwrap()
                .size,
            next
        );
        assert_eq!(app.docs.undo_count(), 1);
        let revision = app.docs.version;
        resize_widget(
            &mut app,
            selection,
            cell,
            size,
            cell,
            [next[0] + 1, next[1]],
        );
        assert_eq!(
            app.docs.version, revision,
            "a concurrent edit invalidates the original size"
        );
        assert_eq!(app.docs.undo_count(), 1);
        app.docs.undo().unwrap();
        assert_eq!(
            app.docs.doc(DocId::Widgets).raw,
            before,
            "the complete version-one layout is restored too"
        );
        assert!(DocId::ALL.iter().all(|id| app.docs.doc(*id).path.is_none()));
    }

    #[test]
    fn move_release_saves_one_step_and_undo_restores_all_original_geometry() {
        let ui = Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.registry.widgets.get_mut("clock").unwrap().manifest.resizable = false;
        app.panel = Some(crate::panel::State::default());
        let before = app.docs.doc(DocId::Widgets).raw.clone();
        let layout = crate::editing::widgets::layout(&app);
        let instance = layout.get("clock-1").unwrap();
        let selection = Selection { kind: Kind::Widget, id: instance.instance.clone(), display: instance.monitor.clone() };
        let (cell, size) = (instance.cell, instance.size);
        let moved = [cell[0] + 2, cell[1] + 1];
        assert!(resize_widget(&mut app, selection.clone(), cell, size, cell, size).is_none());
        assert!(resize_widget(&mut app, selection.clone(), cell, size, cell, [size[0] + 1, size[1]]).is_none());
        assert!(!app.docs.can_undo());
        assert!(resize_widget(&mut app, selection.clone(), cell, size, moved, size).is_some());
        let layout = crate::editing::widgets::layout(&app);
        assert_eq!((layout.get("clock-1").unwrap().cell, layout.get("clock-1").unwrap().size), (moved, size));
        assert_eq!(app.docs.undo_count(), 1);
        assert!(resize_widget(&mut app, selection, cell, size, [moved[0] + 1, moved[1]], size).is_none());
        assert_eq!(app.docs.undo_count(), 1);
        assert_eq!(app.docs.undo().unwrap().as_deref(), Some("Move Clock"));
        assert_eq!(app.docs.doc(DocId::Widgets).raw, before);
    }

    #[test]
    fn avoidance_frames_move_only_the_owned_panel_without_activation_or_resize() {
        use windows::Win32::{Foundation::POINT, Graphics::Gdi::ClientToScreen,
            UI::WindowsAndMessaging::GetForegroundWindow};
        let surface = glaze_ui::Surface::new(glaze_ui::Kind::App { min: (360, 160) },
            "Studio avoidance placement test", glaze_ui::Role::Window).unwrap();
        surface.place((100, 100, 480, 600));
        let size = surface.client_size();
        let foreground = unsafe { GetForegroundWindow() };
        for (x, y) in [(-2552, 49), (-488, 49), (8, 40)] {
            move_panel(Some(surface.hwnd()), x, y);
            let mut at = POINT::default();
            assert!(unsafe { ClientToScreen(surface.hwnd(), &mut at) }.as_bool());
            assert_eq!((at.x, at.y), (x, y));
            assert_eq!(surface.client_size(), size);
            assert_eq!(unsafe { GetForegroundWindow() }, foreground);
        }
    }

    #[test]
    fn a_pick_places_the_panel_even_when_navigation_already_names_that_display() {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::Graphics::Gdi::ClientToScreen;
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        let ui = Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(crate::panel::State::default());
        app.nav.display = 1;
        let surface = glaze_ui::Surface::new(
            glaze_ui::Kind::App { min: (360, 160) },
            "Studio pick placement test",
            glaze_ui::Role::Window,
        )
        .unwrap();
        // Only an owned, hidden test HWND is moved. No real panel or other window is used.
        surface.place((100, 100, 480, 600));
        app.window = Some(surface.hwnd());
        let display = app.monitors[1].device.clone();
        let revision = app.docs.version;
        let foreground = unsafe { GetForegroundWindow() };
        selected(
            &mut app,
            Selection {
                kind: Kind::Widget,
                id: "clock-1".into(),
                display,
            },
        );
        let mut point = POINT::default();
        assert!(unsafe { ClientToScreen(surface.hwnd(), &mut point) }.as_bool());
        assert!(
            point.x < 0,
            "the same display's pick must bring the panel back: {point:?}"
        );
        assert_eq!(unsafe { GetForegroundWindow() }, foreground);
        assert_eq!(app.docs.version, revision);
    }

    #[test]
    fn picks_restore_each_displays_saved_side_without_activating_or_saving() {
        use windows::Win32::{Foundation::POINT, Graphics::Gdi::ClientToScreen, UI::WindowsAndMessaging::GetForegroundWindow};
        let ui = Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(crate::panel::State::default());
        let first=app.monitors[0].device.clone();
        let second=app.monitors[1].device.clone();
        app.apply("Test display sides",vec![Op {doc:DocId::Studio,path:"/panel_side".into(),value:Some(serde_json::json!("right"))},
            Op {doc:DocId::Studio,path:"/panel_sides".into(),value:Some(serde_json::json!({first.clone():"left",second.clone():"right"}))}]);
        let surface=glaze_ui::Surface::new(glaze_ui::Kind::App{min:(360,160)},"Studio per-display pick test",glaze_ui::Role::Window).unwrap();
        surface.place((100,100,480,600));
        app.window=Some(surface.hwnd());
        let foreground=unsafe {GetForegroundWindow()};
        let version=app.docs.version;
        for (display,left) in [(first,true),(second,false)] {
            selected(&mut app,Selection{kind:Kind::Wallpaper,id:"wallpaper".into(),display});
            let monitor=app.display().unwrap();
            let mut origin=POINT::default();
            assert!(unsafe {ClientToScreen(surface.hwnd(),&mut origin)}.as_bool());
            let middle=monitor.work.x+monitor.work.width/2;
            assert_eq!(origin.x < middle,left,"pick should restore this monitor's own side");
        }
        assert_eq!(unsafe {GetForegroundWindow()},foreground);
        assert_eq!(app.docs.version,version);
    }

    #[test]
    fn display_matching_uses_windows_device_identity_not_enumeration_order() {
        let ui = Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.monitors.reverse();
        let left = app.monitors[0].device.to_ascii_lowercase();
        assert_eq!(display_index(&app.monitors, &left), Some(0));
        app.panel = Some(crate::panel::State::default());
        app.nav.display = 1;
        selected(
            &mut app,
            Selection {
                kind: Kind::Widget,
                id: "calendar-1".into(),
                display: left,
            },
        );
        assert_eq!(app.nav.display, 0);
        assert!(app.display().unwrap().rect.x < 0);
        assert_eq!(display_index(&app.monitors, r"\\.\DISPLAY99"), None);
    }

    #[test]
    fn dock_slider_streams_memory_values_then_the_saved_revision() {
        let ui = Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(crate::panel::State { page: crate::panel::Page::Look, ..Default::default() });
        let receiver = wire::Endpoint::new(true).unwrap();
        let base_revision = wire::revision(&app.docs.doc(DocId::Bars).raw);
        let mut client = Client {
            endpoint: wire::Endpoint::new(false).unwrap(),
            shell: Some(receiver.hwnd()),
            begun: true,
            panel: HWND::default(),
            windowed: false,
            highlighted: None,
            observed: snapshot(&app),
            observed_version: app.docs.version,
            undo_chain: UndoChain::default(),
            session: 123,
            sequence: 0,
            preview: None,
            choice_preview: None,
            snapshot_preview: None,
            undo_serial: 0,
            undo_step: None,
            page_selection: None,
            desktop_selected: false,
            warmed_page: None,
            panel_home: None,
            flashed_display: None,
        };
        let before = snapshot(&app);
        client.warm_preview(&app);
        assert!(matches!(receiver.next(), Some((_, Message::WarmPreview))));
        client.warm_preview(&app);
        assert!(receiver.next().is_none(), "a page warms only when opened");
        assert_eq!(snapshot(&app), before);
        assert!(!app.docs.can_undo());
        let edit = crate::actions::Edit::new(DocId::Bars, "/dock/size", "Icon size");
        app.drag = Some(crate::app::Drag::Slider {
            edit,
            track: glaze_ui::Rect::new(0.0, 0.0, 100.0, 20.0),
            min: 24.0,
            max: 96.0,
            step: 1.0,
        });
        app.docs
            .live(&[Op {
                doc: DocId::Bars,
                path: "/dock/size".into(),
                value: Some(serde_json::json!(64.0)),
            }])
            .unwrap();
        client.stream_preview(&app);
        assert!(
            matches!(receiver.next(), Some((_, Message::Preview { session: 123, sequence: 1, documents }))
                if documents.len() == 1 && documents[0].base_revision == base_revision
                    && documents[0].ops[0].value.as_f64() == Some(64.0))
        );
        assert!(
            !app.docs.can_undo(),
            "there is no saved step during the drag"
        );
        app.docs.commit_live("Icon size").unwrap();
        app.drag = None;
        client.stream_preview(&app);
        assert!(
            matches!(receiver.next(), Some((_, Message::PreviewCommit { session: 123, sequence: 2, revisions }))
                if revisions.iter().any(|r| r.document == wire::Document::Bars && r.revision == wire::revision(&app.docs.doc(DocId::Bars).raw)))
        );
        assert_eq!(app.docs.undo_count(), 1);
        assert!(DocId::ALL.iter().all(|id| app.docs.doc(*id).path.is_none()));
    }

    #[test]
    fn desktop_picks_navigate_without_editing_documents() {
        let ui = Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(crate::panel::State::default());
        let revision = app.docs.version;
        selected(
            &mut app,
            Selection {
                kind: Kind::Widget,
                id: "clock-2".into(),
                display: String::new(),
            },
        );
        assert_eq!(app.panel.as_ref().unwrap().page, Page::Widget);
        assert_eq!(app.nav.widget.as_deref(), Some("clock-2"));
        selected(
            &mut app,
            Selection {
                kind: Kind::Wallpaper,
                id: "wallpaper".into(),
                display: String::new(),
            },
        );
        assert_eq!(app.panel.as_ref().unwrap().page, Page::Wallpapers);
        selected(
            &mut app,
            Selection {
                kind: Kind::Module,
                id: "top/right/2".into(),
                display: String::new(),
            },
        );
        assert_eq!(app.panel.as_ref().unwrap().page, Page::Module);
        assert_eq!(
            app.nav.module,
            Some(Slot {
                bar: Bar::Top,
                list: "right",
                index: 2
            })
        );
        selected(
            &mut app,
            Selection {
                kind: Kind::Bar,
                id: "dock".into(),
                display: String::new(),
            },
        );
        assert_eq!(app.panel.as_ref().unwrap().page, Page::Dock);
        assert!(app.nav.module.is_none());
        assert_eq!(app.docs.version, revision);
    }

    #[test]
    fn material_preview_includes_projection_and_retains_the_durable_base() {
        let ui = Ui::new().unwrap();
        for (field, value) in [
            ("clarity", serde_json::json!(0.4)),
            ("blur", serde_json::json!(24)),
            ("refraction", serde_json::json!(0.8)),
            ("highlight", serde_json::json!(0.7)),
            ("tint", serde_json::json!("#987654")),
        ] {
            let mut app = crate::goldens::app(true, &ui);
            let before = snapshot(&app);
            let mut ops = vec![Op {
                doc: DocId::Config,
                path: format!("/look/material/{field}"),
                value: Some(value.clone()),
            }];
            ops.extend(crate::look::projection_after(&app.docs, &ops));
            app.docs.live(&ops).unwrap();
            let first = preview_documents(&before, &app);
            assert!(
                first.iter().any(|d| d.document == wire::Document::Config
                    && d.ops.iter().any(|o| o.value == value)),
                "{field}"
            );
            assert!(
                first.iter().any(|d| d.document == wire::Document::Bars),
                "{field}"
            );
            for d in &first {
                let raw = &before
                    .iter()
                    .find(|(id, _)| document(*id) == d.document)
                    .unwrap()
                    .1;
                assert_eq!(d.base_revision, wire::revision(raw));
                assert!(d.ops.iter().all(|o| o.valid(d.document)));
            }
            assert_eq!(app.docs.undo_count(), 0);
            app.docs.commit_live("Material").unwrap();
            assert_eq!(app.docs.undo_count(), 1);
            app.docs.undo().unwrap();
            assert_eq!(snapshot(&app), before);
        }
    }

    #[test]
    fn chip_undo_uses_the_announced_step_and_rejects_stale_history() {
        let ui = Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.docs
            .edit(
                "Blur",
                &[Op {
                    doc: DocId::Config,
                    path: "/look/material/blur".into(),
                    value: Some(serde_json::json!(24)),
                }],
            )
            .unwrap();
        let guard = UndoGuard {
            step: 12,
            count: app.docs.undo_count(),
            version: app.docs.version,
        };
        assert!(guard.matches(&app, 12));
        assert!(!guard.matches(&app, 11));
        app.docs.undo().unwrap();
        assert!(!guard.matches(&app, 12));
        app.docs
            .edit(
                "Other step",
                &[Op {
                    doc: DocId::Config,
                    path: "/look/material/blur".into(),
                    value: Some(serde_json::json!(12)),
                }],
            )
            .unwrap();
        assert_eq!(guard.count, app.docs.undo_count());
        assert!(
            !guard.matches(&app, 12),
            "a new branch with the same count is still a different step"
        );
    }

    #[test]
    fn chip_requests_route_without_keyboard_input_and_old_requests_leave_the_new_step_alone() {
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        let ui = Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        let before = snapshot(&app);
        app.docs
            .edit(
                "Blur",
                &[Op {
                    doc: DocId::Config,
                    path: "/look/material/blur".into(),
                    value: Some(serde_json::json!(24)),
                }],
            )
            .unwrap();
        let shell = wire::Endpoint::new(true).unwrap();
        let endpoint = wire::Endpoint::new(false).unwrap();
        let to = endpoint.hwnd();
        let guard = UndoGuard {
            step: 12,
            count: app.docs.undo_count(),
            version: app.docs.version,
        };
        CLIENT.with(|c| {
            *c.borrow_mut() = Some(Client {
                endpoint,
                shell: Some(shell.hwnd()),
                begun: true,
                panel: HWND::default(),
                windowed: false,
                highlighted: None,
                observed: snapshot(&app),
                observed_version: app.docs.version,
                undo_chain: UndoChain::default(),
                session: 123,
                sequence: 0,
                preview: None,
                choice_preview: None,
                snapshot_preview: None,
                undo_serial: 12,
                undo_step: Some(guard),
                page_selection: None,
                desktop_selected: false,
                warmed_page: None,
                panel_home: None,
                flashed_display: None,
            })
        });
        // SAFETY: read-only foreground query; neither hidden endpoint is activated.
        let foreground = unsafe { GetForegroundWindow() };
        wire::send(to, shell.hwnd(), &Message::UndoRequest { step: 11 });
        on_key(&mut app, wire::PICK_EVENT);
        assert_eq!(app.docs.undo_count(), 1);
        assert!(CLIENT.with(|c| c.borrow().as_ref().unwrap().undo_step.is_some()));
        wire::send(to, shell.hwnd(), &Message::UndoRequest { step: 12 });
        on_key(&mut app, wire::PICK_EVENT);
        assert_eq!(snapshot(&app), before);
        assert!(matches!(
            shell.next(),
            Some((
                _,
                Message::PreviewCancel {
                    session: 123,
                    sequence: 1
                }
            ))
        ));
        assert!(matches!(shell.next(), Some((_, Message::UndoDismiss))));
        wire::send(to, shell.hwnd(), &Message::UndoRequest { step: 12 });
        on_key(&mut app, wire::PICK_EVENT);
        assert_eq!(app.docs.undo_count(), 0);
        // SAFETY: the assertion verifies that routing never changed activation.
        assert_eq!(unsafe { GetForegroundWindow() }, foreground);
        CLIENT.with(|c| *c.borrow_mut() = None);
    }

    #[test]
    fn rows_and_widget_pages_resolve_lifts_from_geometry_and_instance_identity() {
        let mut ui = Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(crate::panel::State {
            page: Page::Widgets,
            ..Default::default()
        });
        let built = crate::panel::build(&app, &mut ui.text);
        app.frame.targets = built.targets;
        let row = app
            .frame
            .targets
            .iter()
            .find(|t| matches!(&t.action, Action::SelectWidget(Some(id)) if id == "clock-1"))
            .unwrap();
        let rect = row.visible.unwrap();
        let pointer = glaze_ui::Point::new(rect.left + 4.0, rect.top + 4.0);
        assert!(app.input.hover.is_none());
        assert_eq!(
            hovered_widget(&app, Some(pointer)).as_deref(),
            Some("clock-1")
        );
        assert_eq!(hovered_widget(&app, None), None);
        app.nav.widget = Some("clock-1".into());
        app.panel.as_mut().unwrap().page = Page::Widget;
        assert_eq!(page_selection(&app).unwrap().id, "clock-1");
        app.panel.as_mut().unwrap().page = Page::Root;
        assert_eq!(page_selection(&app), None);
    }
}
