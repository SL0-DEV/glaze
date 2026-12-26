//! Browser controller. Only visible rows enter the kit display list; services return immutable
//! snapshots tagged with navigation generations so stale work never replaces a new folder.
use crate::{
    backend::{Backend, Reply},
    model::{Column, Entry as FileEntry, History, Preferences, Selection, Sort, View},
    native,
    shell::{self, Location, Operation},
    storage,
    transfer::{self, DropTarget},
    trash,
};
use anyhow::Result;
pub(crate) use glaze_desktop::clipboard_file::Kind as Clip;
use glaze_ui::{icons::Icon, *};
use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use windows::Win32::UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*};

#[path = "images.rs"]
pub(crate) mod images;
#[path = "picker.rs"]
pub(crate) mod picker;
use picker::*;

pub const BACK: u32 = 1;
pub const FORWARD: u32 = 2;
pub const UP: u32 = 3;
pub const ADDRESS: u32 = 4;
pub const SEARCH: u32 = 5;
pub const NEW: u32 = 6;
pub const CUT: u32 = 7;
pub const COPY: u32 = 8;
pub const PASTE: u32 = 9;
pub const RENAME: u32 = 10;
pub const DELETE: u32 = 11;
pub const DETAILS: u32 = 40;
pub const ICONS: u32 = 41;
pub const COLUMNS: u32 = 42;
pub const REFRESH: u32 = 14;
pub const MORE: u32 = 15;
pub const MINIMIZE: u32 = 18;
pub const MAXIMIZE: u32 = 19;
pub const CLOSE: u32 = 20;
pub const EDIT_FIELD: u32 = 21;
pub const NEW_TAB: u32 = 22;
pub const PREVIEW: u32 = 23;
pub const LOOK_CLOSE: u32 = 24;
pub const LOOK_PREVIOUS: u32 = 25;
pub const LOOK_NEXT: u32 = 26;
pub const PREVIEW_CLOSE: u32 = 27;
pub const TAB_LIST: u32 = 28;
pub const CLEAR_SEARCH: u32 = 29;
pub const LOOK_OPEN: u32 = 30;
pub const RESTORE: u32 = 34;
pub const RESTORE_ALL: u32 = 35;
pub const EMPTY_BIN: u32 = 36;
pub const HEADER: u32 = 100;
pub const SIDEBAR: u32 = 200;
pub const CRUMB: u32 = 500;
pub const TAB: u32 = 1000;
pub const TAB_CLOSE: u32 = 2000;
pub const ITEM: u32 = 10_000;

#[derive(Clone, Copy, Debug)]
pub enum Command {
    Filter(usize),
    Windows,
    /// One of the buttons of the program that asked for a file.
    Extra(usize),
    Storage,
    StorageAction(storage::Action),
    Open,
    OpenTab,
    Viewer,
    Compress,
    Extract,
    WriteDown,
    DuplicateTab(usize),
    SelectTab(usize),
    CloseTab(usize),
    DetachTab(usize),
    ReopenTab,
    ResetColumns,
    NewWindow,
    Explorer,
    Properties,
    Cut,
    Copy,
    Paste,
    Rename,
    /// To the Recycle Bin, and from there for good.
    Delete,
    Undo,
    Redo,
    Fullscreen,
    Restore,
    RestoreAll,
    EmptyBin,
    NewFolder,
    NewFile,
    /// Windows' own setting, so Explorer shows the same.
    HiddenItems,
    Pin,
    Refresh,
    Details,
    Icons,
    Columns,
    IconZoom(i8),
    Density(crate::model::Density),
    Shell,
    Terminal,
    CopyPath,
    /// Keeps the chosen items on the shelf (`glaze_config::shelf`).
    Shelve,
    Preview,
    Split,
    CopyOther,
    MoveOther,
    SortBy(Column),
    GroupBy(Option<Column>),
}

fn action(label: &str, command: Command, glyph: char, enabled: bool) -> Entry<Command> {
    Entry::Action {
        label: label.into(),
        command,
        checked: None,
        enabled,
    }
    .with_icon(MenuIcon::Glyph(glyph))
}

#[derive(Clone, PartialEq)]
pub enum Field {
    Name,
    None,
    Address,
    Search,
    /// The name of a file, where it stands in the list.
    Rename(String),
}

pub enum Drag {
    Item {
        start: Point,
        /// The name of a file that was chosen already.
        again: bool,
    },
    Column {
        index: usize,
        start: f32,
        widths: [f32; 4],
    },
    Rubber {
        /// Where it began in the list, wherever that has scrolled to.
        start: Point,
        now: Point,
        initial: BTreeSet<usize>,
    },
}

#[derive(Default)]
pub struct Geometry {
    pub preview: Rect,
    pub preview_pane: Rect,
    pub viewport: Rect,
    pub address: Rect,
    pub search: Rect,
    pub edit: Rect,
    /// Where the name of the one chosen item stands.
    pub name: Option<(usize, Rect)>,
    pub columns: Vec<f32>,
    pub rows: Vec<(usize, Rect)>,
    pub crumbs: Vec<String>,
    pub list: crate::rows::Rows,
}

pub struct App {
    pub picker: Option<Picker>,
    pub storage: storage::Storage,
    pub batch_rename: Option<crate::batch_rename::BatchRename>,
    pub palette: Option<crate::palette::Palette>,
    pub split: Option<crate::pane::Split>,
    pub columns: crate::columns::ColumnTrail,
    /// What is to be selected in this folder once it is listed.
    asked: Vec<crate::listed::Asked>,
    /// Which of those is to be given a name then: one just made, or the next after a Tab.
    name_next: Option<String>,
    /// The focused item was chosen without the person looking at it: the next frame brings it
    /// into view, once it knows where the rows are.
    pub bring_focus: bool,
    pub quick_look: bool,
    pub preview_content: Option<crate::preview::Content>,
    pub preview_path: String,
    preview_meta: (u64, Option<crate::model::Size>),
    pub preview_wrapped: std::cell::RefCell<(usize, Vec<String>)>,
    pub preview_scroll: Scroll,
    preview_service: Option<crate::preview::Service>,
    preview_ticket: u64,
    preview_handler: Option<crate::preview::ShellHandler>,
    /// What [`preview_waits`](Self::preview_waits) said last.
    preview_waited: bool,
    handler_attempted: String,
    pub tabs: Vec<crate::tabs::Tab>,
    // Never retain file lists or thumbnails for closed tabs.
    closed_tabs: Vec<crate::tabs::Tab>,
    pub active_tab: usize,
    saved_session: (Vec<String>, usize),
    cache: crate::tabs::FolderCache,
    pending_paint: Option<(Instant, bool, String)>,
    pub layered: glaze_ui::layered_app::LayeredApp,
    pub surface: Surface,
    pub backdrop: glaze_app::backdrop::Client,
    pub glass_active: bool,
    /// When the window's pixels can go, because nothing in it moves.
    pub rest: glaze_app::glass::Rest,
    first_frame: bool,
    window_geometry: Option<((u32, u32), f32, f32, bool)>,
    pub theme: Theme,
    pub scheme_override: Option<Scheme>,
    pub interaction: Interaction,
    pub location: Option<Location>,
    pub headless: bool,
    pub index_progress: Option<glaze_index::Progress>,
    pub search_notice: Option<crate::search::Notice>,
    pub loading: bool,
    pub elapsed_ms: u128,
    pub status: String,
    pub error: Option<String>,
    pub busy: bool,
    pub transfers: Vec<crate::progress::TransferCard>,
    pub transfer_actions: Vec<crate::progress::CardAction>,
    next_transfer_id: u64,
    operation_dirs: Vec<String>,
    /// What the running operation says when it is done.
    operation_done: &'static str,
    /// What Ctrl+Z puts back, until the next operation.
    /// What takes back what was done here, the last at the end, and what does it again.
    undo: Vec<Operation>,
    redo: Vec<Operation>,
    /// Which way the operation now running goes.
    undoing: bool,
    /// The name of a chosen file was clicked again: it is changed then, unless that becomes a
    /// double click.
    name_at: Option<Instant>,
    /// Since when the window has the keys. The click that gave it them means nothing else.
    active_since: Instant,
    pub entries: Arc<Vec<FileEntry>>,
    pub shown: Arc<Vec<FileEntry>>,
    pub history: History,
    pub selection: Selection,
    pub sort: Sort,
    pub preferences: Preferences,
    pub scroll: Scroll,
    pub sidebar_scroll: Scroll,
    pub sidebar: Vec<(String, String, Icon)>,
    places: Vec<crate::places::Place>,
    pub field: Field,
    pub address: TextField,
    pub search: TextField,
    pub editor: TextField,
    pub query_text: String,
    pub indexed: bool,
    pub geometry: Geometry,
    box_scrolled: Instant,
    pub(crate) drag_scrolled: Instant,
    pub(crate) drag_hover: Option<transfer::Hover>,
    pub drag: Option<Drag>,
    pub tab_drag: crate::tab_drag::TabDrag,
    /// Started for a tab dragged out of this window; out of sight and without a session of its
    /// own until the tab is dropped.
    pub carried_from: Option<windows::Win32::Foundation::HWND>,
    /// Never comes to the front by itself (tests on a used desktop).
    pub no_activate: bool,
    pub pending_drag: Option<Vec<native::Picked>>,
    /// Windows' own menu was asked for and isn't closed yet.
    shell_menu: bool,
    /// The selected items are under the pointer, on their way somewhere.
    pub carrying: bool,
    pub sizes: HashMap<String, crate::model::Size>,
    pub drive_spaces: HashMap<String, Option<crate::model::DriveSpace>>,
    /// What Windows calls each drive; none while it has not answered.
    drive_names: HashMap<String, Option<String>>,
    pub decorations: images::Cache,
    pub backend: Backend,
    pub(crate) watch: Option<(String, crate::backend::FolderWatch)>,
    pub(crate) directory_dirty: bool,
    pub refreshing: bool,
    pub(crate) drop_target: DropTarget,
    pub(crate) menu: Menu<Command>,
    menu_at: (i32, i32),
    pub(crate) epoch: u64,
    query: u64,
    pending_history: bool,
    /// The open folder's own order is not known yet: `shell:Downloads` gets its real path from
    /// the first reply.
    pending_order: bool,
    pub(crate) typeahead: String,
    typed_at: Instant,
    pub closing: bool,
}

pub fn control() -> bool {
    // SAFETY: GetKeyState is a read-only query on this UI thread.
    unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 }
}
pub fn shift() -> bool {
    // SAFETY: GetKeyState is a read-only query on this UI thread.
    unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 }
}

/// Fits half of a small screen, and a quarter of it.
pub(crate) const LEAST: (u32, u32) = (600, 330);

impl App {
    pub fn new(path: String, scheme_override: Option<Scheme>) -> Result<Self> {
        Self::create(scheme_override, LEAST, || Ok((path, None)))
    }

    pub fn create(
        scheme_override: Option<Scheme>,
        min: (u32, u32),
        initial: impl FnOnce() -> Result<(String, Option<Request>)>,
    ) -> Result<Self> {
        let surface = Surface::new(Kind::App { min }, "Glaze Files", Role::Window)?;
        native::install(surface.hwnd())?;
        let layered = glaze_ui::layered_app::LayeredApp::new(&surface)?;
        let backdrop = glaze_app::backdrop::Client::new();
        let theme = glaze_app::look::load(scheme_override);
        let s = surface.scale();
        surface.set_background(glaze_app::parts::ground(theme.dark(), theme.color.surface));
        surface.set_frame(theme.scheme == Scheme::Dark, theme.color.surface);
        let field = || {
            TextField::new(
                surface.hwnd(),
                Rect::new(0.0, 0.0, 200.0, 24.0),
                false,
                theme.font.font(TextRole::Body).size * s,
                theme.color.label,
            )
        };
        let (address, search, editor) = (field()?, field()?, field()?);
        let backend = Backend::new(surface.hwnd())?;
        let drop_target = DropTarget::new(surface.hwnd())?;
        let mut preferences = Preferences::load();
        let (path, request) = initial()?;
        let picker = if let Some(r) = request {
            if preferences.view == View::Columns {
                preferences.view = View::Details
            }
            preferences.preview = false;
            let name = field()?;
            name.set_text(&r.name)?;
            Some(Picker::new(r, name))
        } else {
            None
        };
        let (paths, active_tab) = if path.is_empty() && picker.is_none() {
            preferences.session()
        } else {
            (vec![path], 0)
        };
        let saved_session = (preferences.tabs.clone(), preferences.active_tab);
        let path = paths[active_tab].clone();
        let mut app = Self {
            picker,
            storage: Default::default(),
            batch_rename: None,
            palette: None,
            split: None,
            columns: Default::default(),
            asked: Vec::new(),
            name_next: None,
            bring_focus: false,
            quick_look: false,
            preview_content: None,
            preview_path: String::new(),
            preview_meta: (0, None),
            preview_wrapped: std::cell::RefCell::new((0, Vec::new())),
            preview_scroll: Scroll::new(&theme.motion),
            preview_service: None,
            preview_ticket: 0,
            preview_handler: None,
            preview_waited: false,
            handler_attempted: String::new(),
            closed_tabs: Vec::new(),
            tabs: paths.into_iter().map(crate::tabs::Tab::new).collect(),
            active_tab,
            saved_session,
            cache: crate::tabs::FolderCache::default(),
            pending_paint: None,
            scroll: Scroll::new(&theme.motion),
            sidebar_scroll: Scroll::new(&theme.motion),
            surface,
            layered,
            backdrop,
            glass_active: false,
            rest: glaze_app::glass::Rest::default(),
            first_frame: true,
            window_geometry: None,
            theme,
            scheme_override,
            interaction: Interaction::default(),
            location: None,
            headless: false,
            index_progress: None,
            search_notice: None,
            loading: true,
            elapsed_ms: 0,
            status: String::new(),
            error: None,
            busy: false,
            transfers: Vec::new(),
            transfer_actions: Vec::new(),
            next_transfer_id: 1,
            operation_dirs: Vec::new(),
            operation_done: "",
            undo: Vec::new(),
            redo: Vec::new(),
            undoing: false,
            name_at: None,
            active_since: Instant::now(),
            entries: Arc::default(),
            shown: Arc::default(),
            history: History::default(),
            selection: Selection::default(),
            sort: Sort::default(),
            preferences,
            sidebar: Vec::new(),
            places: Vec::new(),
            field: Field::None,
            address,
            search,
            editor,
            query_text: String::new(),
            indexed: false,
            geometry: Geometry::default(),
            box_scrolled: Instant::now(),
            drag_scrolled: Instant::now(),
            drag_hover: None,
            drag: None,
            tab_drag: Default::default(),
            carried_from: None,
            no_activate: false,
            pending_drag: None,
            shell_menu: false,
            carrying: false,
            sizes: HashMap::new(),
            drive_spaces: HashMap::new(),
            drive_names: HashMap::new(),
            decorations: images::Cache::default(),
            backend,
            watch: None,
            directory_dirty: false,
            refreshing: false,
            drop_target,
            menu: Menu::new("Files actions")?,
            menu_at: (0, 0),
            epoch: 0,
            query: 0,
            pending_history: true,
            pending_order: true,
            typeahead: String::new(),
            typed_at: Instant::now(),
            closing: false,
        };
        app.rebuild_sidebar();
        app.backend.ask_shell(|_| Ok(Some(Reply::Places(crate::places::registered()))));
        if path.is_empty() && let Some(p) = app.picker.as_mut() {
            p.pending = true;
            app.set_window_title("");
            return Ok(app);
        }
        app.navigate(path, true)?;
        app.picker_starting_selection()?;
        Ok(app)
    }

    pub fn rebuild_sidebar(&mut self) {
        use windows::Win32::UI::Shell::*;
        let mut sidebar = vec![(
            "Home".into(),
            shell::known_folder(&FOLDERID_Profile).unwrap_or_else(|| "shell:profile".into()),
            Icon::Home,
        )];
        for (name, id, icon) in [
            ("Desktop", FOLDERID_Desktop, Icon::Desktop),
            ("Downloads", FOLDERID_Downloads, Icon::Download),
            ("Documents", FOLDERID_Documents, Icon::File),
            ("Pictures", FOLDERID_Pictures, Icon::Photo),
            ("Music", FOLDERID_Music, Icon::Music),
            ("Videos", FOLDERID_Videos, Icon::Video),
        ] {
            if let Some(path) = shell::known_folder(&id) {
                sidebar.push((name.into(), path, icon));
            }
        }
        for place in &self.places {
            if !sidebar.iter().any(|(_, path, _)| path.eq_ignore_ascii_case(&place.path)) {
                sidebar.push((place.name.clone(), place.path.clone(), place.icon()));
            }
        }
        for path in &self.preferences.pins {
            if sidebar
                .iter()
                .any(|(_, target, _)| target.eq_ignore_ascii_case(path))
                || shell::is_this_pc(path)
                || shell::drive_root(path)
            {
                continue;
            }
            let name = Path::new(path)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.clone());
            sidebar.push((name, path.clone(), Icon::Pin));
        }
        let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        sidebar.push((
            "Storage".into(),
            storage::address(&format!("{system}\\")),
            storage::SYMBOL,
        ));
        sidebar.push(("Recycle Bin".into(), trash::PATH.into(), Icon::Delete));
        sidebar.push((
            "This PC".into(),
            "shell:MyComputerFolder".into(),
            crate::tabs::COMPUTER,
        ));
        for path in shell::drives() {
            if sidebar.iter().any(|(_, target, _)| target.eq_ignore_ascii_case(&path)) {
                continue;
            }
            // Each on a thread of its own: one that doesn't answer holds up no other.
            if !self.headless && !self.drive_names.contains_key(&path) {
                self.drive_names.insert(path.clone(), None);
                let path = path.clone();
                self.backend.ask_shell(move |_| Ok(shell::name(&path).ok().map(|name| Reply::DriveName { path, name })));
            }
            sidebar.push((self.drive_name(&path), path, crate::tabs::DRIVE));
        }
        if self.picker.is_some() {
            sidebar.retain(|(_, path, _)| !trash::is(path) && !path.starts_with(storage::PREFIX));
            sidebar.insert(0, ("Recent".into(), RECENT.into(), Icon::Clock));
        }
        self.sidebar = sidebar;
    }

    /// A drive as Windows calls it, such as "Windows (C:)".
    pub fn drive_name(&self, path: &str) -> String {
        self.drive_names.get(path).cloned().flatten().unwrap_or_else(|| format!("Drive ({})", path.trim_end_matches('\\')))
    }

    pub fn in_bin(&self) -> bool {
        trash::is(match &self.location {
            Some(location) => &location.path,
            None => &self.tabs[self.active_tab].path,
        })
    }

    /// The Recycle Bin has no folders to walk through, so it is a list there.
    pub fn columns_open(&self) -> bool {
        self.preferences.view == View::Columns
            && !self.storage.active()
            && !self.drive_tiles()
            && !self.in_bin()
    }

    pub fn drive_tiles(&self) -> bool {
        self.query_text.is_empty()
            && !self.indexed
            && self.location.as_ref().map_or_else(
                || shell::is_this_pc(&self.tabs[self.active_tab].path),
                Location::is_this_pc,
            )
    }

    fn set_layered(&mut self, enabled: bool) {
        if self.glass_active != enabled {
            self.layered.set_enabled(enabled);
            self.glass_active = enabled;
            if !enabled {
                self.surface.release();
            }
        }
    }

    /// Lets go of the window's pixels until something in it changes.
    pub fn let_go(&mut self) {
        if self.glass_active {
            self.layered.rest();
        } else {
            self.surface.rest();
        }
        glaze_app::native::trim();
    }

    pub fn show(&mut self, no_activate: bool) {
        self.menu.set_no_activate(no_activate);
        if no_activate {
            self.surface.set_no_activate(true);
            self.surface.show();
        } else {
            self.surface.show_active(false);
        }
    }

    pub fn handle_window_geometry(&mut self) -> bool {
        let hwnd = self.surface.hwnd();
        let size = self.surface.client_size();
        let scale = self.surface.scale();
        if self.backdrop.follow_move(hwnd, size, scale) {
            return false;
        }
        if !self.glass_active {
            // SAFETY: the surface owns this HWND; IsIconic only queries its state.
            let visible = !unsafe { IsIconic(hwnd) }.as_bool() && self.surface.is_visible();
            if !visible {
                return false;
            }
            let radius = glaze_ui::app_window::corner_radius(hwnd);
            if self.window_geometry == Some((size, radius, scale, false))
                && (self.theme.glass.is_none() || !self.backdrop.available())
            {
                return false;
            }
        }
        true
    }

    pub fn record_window_geometry(&mut self, size: (u32, u32), radius: f32, scale: f32) {
        self.window_geometry = Some((size, radius, scale, self.glass_active));
    }

    pub fn prepare_backdrop(&mut self) -> ((u32, u32), bool) {
        use glaze_ui::glass::Shape;
        let hwnd = self.surface.hwnd();
        // Minimize can report an empty/offscreen client area. Release its
        // frost, but keep the last good client canvas until restore.
        // SAFETY: the surface owns this HWND; IsIconic only queries its state.
        let visible = !unsafe { IsIconic(hwnd) }.as_bool() && self.surface.is_visible();
        if !self.first_frame && !visible {
            self.backdrop.close(hwnd);
            return ((0, 0), false);
        }
        self.first_frame = false;
        let Some(mut material) = self.theme.glass.filter(|_| self.backdrop.available()) else {
            self.backdrop.close(hwnd);
            self.set_layered(false);
            return (self.surface.client_size(), false);
        };
        // WS_EX_LAYERED changes the client origin and size. Measure both after the change.
        self.set_layered(true);
        let (width, height) = self.surface.client_size();
        if !visible || width == 0 || height == 0 {
            return ((width, height), false);
        }
        let (x, y) = native::origin(hwnd);
        let shape = Shape {
            x,
            y,
            width: width as i32,
            height: height as i32,
        };
        let radius = glaze_ui::app_window::corner_radius(hwnd);
        let scale = self.surface.scale();
        material.blur *= scale;
        let ready = self.backdrop.sync(hwnd, shape, radius, scale, material);
        ((width, height), ready)
    }

    pub(crate) fn set_window_title(&self, name: &str) {
        let name = self.picker.as_ref().map_or(name, |p| &p.title);
        // SAFETY: our live HWND and a terminated HSTRING remain valid through this synchronous call.
        let _ = unsafe {
            SetWindowTextW(
                self.surface.hwnd(),
                &windows::core::HSTRING::from(format!("{name} — Glaze Files")),
            )
        };
    }

    pub(crate) fn request_close(&mut self) {
        if let Some(p) = &mut self.picker {
            p.finish(Answer::Cancel);
            return;
        }
        if self.busy || !self.transfers.is_empty() {
            self.status =
                "Finish or cancel the current file operation before closing Files.".into();
        } else {
            self.save_session_best_effort();
            self.closing = true;
        }
    }

    /// A failed or pending typed address has not yet been added to history. Back
    /// must return to the last good folder without skipping it.
    pub fn return_to_current(&self) -> Option<&str> {
        self.history.current().filter(|path| {
            self.location.is_none() && !path.eq_ignore_ascii_case(&self.tabs[self.active_tab].path)
        })
    }

    pub fn travel(&mut self, forward: bool) -> Result<()> {
        let path = if !forward && let Some(current) = self.return_to_current() {
            Some(current.to_owned())
        } else {
            self.history.go(forward)
        };
        if let Some(path) = path {
            self.navigate(path, false)?;
        }
        Ok(())
    }

    pub fn navigate(&mut self, path: String, record: bool) -> Result<()> {
        let base = self
            .location
            .as_ref()
            .map(|l| l.path.clone())
            .or_else(|| self.return_to_current().map(str::to_owned));
        self.navigate_with_base(path, base, record)
    }

    fn navigate_with_base(
        &mut self,
        path: String,
        base: Option<String>,
        record: bool,
    ) -> Result<()> {
        self.quick_look = false;
        self.batch_rename = None;
        self.palette = None;
        self.remember_folder();
        let started = Instant::now();
        self.sort = if path == RECENT {
            Sort {
                column: Column::Modified,
                descending: true,
                group: None,
            }
        } else {
            crate::order::of(&path).unwrap_or_default()
        };
        self.pending_order = true;
        let cached = self.cache.get(&path, self.sort);
        self.pending_paint = Some((started, cached.is_some(), path.clone()));
        self.tabs[self.active_tab].path = path.clone();
        self.drop_target
            .enabled
            .store(false, std::sync::atomic::Ordering::Relaxed);
        self.watch = None;
        self.directory_dirty = false;
        self.refreshing = false;
        self.focus(Field::None)?;
        self.menu.close();
        self.search.set_text("")?;
        self.query_text.clear();
        self.search_notice = None;
        self.indexed = false;
        self.query = 0;
        self.typeahead.clear();
        let previous = self.storage.root.clone();
        self.storage.leave();
        let root = path.strip_prefix(storage::PREFIX).map(str::to_owned);
        self.epoch = if root.is_some() {
            u64::MAX
        } else {
            self.backend.folder(path, base, self.sort)
        };
        self.pending_history = record;
        self.loading = true;
        self.error = None;
        self.status.clear();
        self.selection.clear();
        self.scroll.reset();
        self.entries = Arc::default();
        self.replace_shown(Arc::default())?;
        self.sizes.clear();
        self.decorations.cancel_pending();
        self.drop_target
            .destination
            .lock()
            .map(|mut d| *d = None)
            .ok();
        if let Some(root) = root {
            let location = storage::location(&root);
            if record {
                self.history.visit(location.path.clone());
            }
            self.tabs[self.active_tab].location = Some(location.clone());
            self.location = Some(location);
            self.pending_history = false;
            self.loading = false;
            self.set_window_title("Storage");
            self.open_storage(root, previous)?;
            self.save_session_best_effort();
        } else if let Some(folder) = cached {
            self.entries = folder.entries.clone();
            self.replace_shown(folder.entries)?;
            self.sizes = folder.sizes;
            if record {
                self.history.visit(folder.location.path.clone());
            }
            self.pending_history = false;
            self.set_window_title(&folder.location.name);
            self.drop_target
                .destination
                .lock()
                .map(|mut d| *d = folder.location.drop_path())
                .ok();
            self.drop_target
                .enabled
                .store(!self.busy, std::sync::atomic::Ordering::Relaxed);
            self.tabs[self.active_tab].location = Some(folder.location.clone());
            self.location = Some(folder.location);
            self.refreshing = true;
        } else {
            self.location = None;
            self.tabs[self.active_tab].location = None;
        }
        Ok(())
    }

    /// The folder comes back in the order just chosen for it.
    fn remember_order(&mut self) {
        if self.picker.is_some() {
            return;
        }
        self.pending_order = false;
        let path = match &self.location {
            Some(location) => &location.path,
            None => &self.tabs[self.active_tab].path,
        };
        if let Err(error) = crate::order::remember(path, self.sort) {
            log::warn!("Remembering the order of {path}: {error:#}");
        }
    }

    fn remember_folder(&mut self) {
        if self.storage.active() {
            return;
        }
        if !self.loading
            && self.error.is_none()
            && let Some(location) = self.location.clone()
        {
            self.cache.insert(crate::tabs::Folder {
                location,
                entries: self.entries.clone(),
                sort: self.sort,
                sizes: self.sizes.clone(),
            });
        }
    }

    pub(crate) fn snapshot_tab(&mut self) {
        use crate::tabs::Tab;
        self.tabs[self.active_tab] = Tab {
            path: self.tabs[self.active_tab].path.clone(),
            location: self.location.clone(),
            entries: self.entries.clone(),
            shown: self.shown.clone(),
            history: self.history.clone(),
            selection: self.selection.clone(),
            sort: self.sort,
            scroll: self.scroll.clone(),
            query_text: self.query_text.clone(),
            indexed: self.indexed,
            sizes: self.sizes.clone(),
            loaded: !self.storage.active()
                && (!self.loading || self.refreshing)
                && self.error.is_none()
                && self.location.is_some(),
        };
    }

    // Picker navigation must not overwrite the browser's saved tabs or preferences.
    fn save_preferences(&self) -> Result<()> {
        if !self.headless && self.picker.is_none() {
            self.preferences.save()?;
        }
        Ok(())
    }

    pub fn save_session(&mut self) -> Result<()> {
        if self.headless || self.picker.is_some() || self.carried_from.is_some() {
            return Ok(());
        }
        let tabs: Vec<String> = self.tabs.iter().map(|t| t.path.clone()).collect();
        if self.saved_session.0 == tabs && self.saved_session.1 == self.active_tab {
            return Ok(());
        }
        self.preferences.tabs = tabs.clone();
        self.preferences.active_tab = self.active_tab;
        self.save_preferences()?;
        self.saved_session = (tabs, self.active_tab);
        Ok(())
    }

    pub(crate) fn save_session_best_effort(&mut self) {
        if let Err(error) = self.save_session() {
            log::warn!("Saving Files session: {error:#}");
        }
    }

    pub fn switch_tab(&mut self, index: usize) -> Result<()> {
        if index == self.active_tab || index >= self.tabs.len() {
            return Ok(());
        }
        self.snapshot_tab();
        self.remember_folder();
        let tab = self.tabs[index].clone();
        self.active_tab = index;
        self.loading = true; // the previous snapshot was already cached with its own sort.
        self.sort = tab.sort;
        // Restore loaded tab snapshots directly so large (>120k) folders and LRU entries stay intact.
        self.storage.leave();
        if tab.loaded
            && let Some(location) = tab.location.clone()
        {
            let started = Instant::now();
            self.quick_look = false;
            self.pending_paint = Some((started, true, location.path.clone()));
            self.watch = None;
            self.directory_dirty = false;
            self.focus(Field::None)?;
            self.menu.close();
            self.typeahead.clear();
            self.epoch = self.backend.folder(location.path.clone(), None, self.sort);
            self.pending_history = false;
            self.pending_order = false;
            self.loading = true;
            self.refreshing = true;
            self.error = None;
            self.status.clear();
            self.entries = tab.entries;
            self.sizes = tab.sizes;
            self.decorations.cancel_pending();
            self.history = tab.history;
            self.replace_shown(tab.shown)?;
            self.selection = tab.selection;
            self.scroll = tab.scroll;
            // The previous geometry belongs to a different tab's scroll position.
            self.geometry.list = Default::default();
            self.search_notice = None;
            self.query_text = tab.query_text;
            self.search.set_text(&self.query_text)?;
            self.indexed = tab.indexed;
            self.query = 0;
            self.set_window_title(&location.name);
            self.drop_target
                .destination
                .lock()
                .map(|mut d| *d = location.drop_path())
                .ok();
            self.drop_target
                .enabled
                .store(!self.busy, std::sync::atomic::Ordering::Relaxed);
            self.location = Some(location);
        } else {
            self.navigate_with_base(tab.path, None, false)?;
            self.history = tab.history;
            if !tab.query_text.is_empty() {
                self.search.set_text(&tab.query_text)?;
                self.run_search();
            }
            if let Some(location) = &self.location {
                if self.history.current().is_none() {
                    self.history.visit(location.path.clone());
                }
                self.pending_history = false;
            } else {
                self.pending_history = true;
            }
        }
        self.save_session_best_effort();
        Ok(())
    }

    pub fn new_tab(&mut self, path: String) -> Result<()> {
        if self.tabs.len() >= 32 {
            self.status = "The limit is 32 tabs per window".into();
            return Ok(());
        }
        let index = self.tabs.len();
        self.tabs.push(crate::tabs::Tab::new(path));
        self.switch_tab(index)
    }

    fn duplicate_tab(&mut self, index: usize) -> Result<()> {
        if self.tabs.len() >= 32 || index >= self.tabs.len() {
            return Ok(());
        }
        if index == self.active_tab {
            self.snapshot_tab();
        }
        let copy = self.tabs[index].clone();
        self.tabs.insert(index + 1, copy);
        if index < self.active_tab {
            self.active_tab += 1;
        }
        self.switch_tab(index + 1)
    }

    fn reopen_tab(&mut self) -> Result<()> {
        if self.tabs.len() >= 32 {
            self.status = "The limit is 32 tabs per window".into();
        } else if let Some(tab) = self.closed_tabs.pop() {
            self.tabs.push(tab);
            self.switch_tab(self.tabs.len() - 1)?;
        } else {
            self.status = "No recently closed tabs".into();
        }
        Ok(())
    }

    pub fn close_tab(&mut self, index: usize) -> Result<()> {
        self.remove_tab(index, true)
    }

    pub(crate) fn remove_tab(&mut self, index: usize, remember: bool) -> Result<()> {
        if index >= self.tabs.len() {
            return Ok(());
        }
        if self.tabs.len() == 1 {
            self.request_close();
            return Ok(());
        }
        if index == self.active_tab {
            self.switch_tab(if index == 0 { 1 } else { index - 1 })?;
        }
        let closed = self.tabs.remove(index);
        if remember {
            if self.closed_tabs.len() >= 12 {
                self.closed_tabs.remove(0);
            }
            self.closed_tabs.push(crate::tabs::Tab {
                path: closed.path,
                sort: closed.sort,
                history: closed.history,
                query_text: closed.query_text,
                ..Default::default()
            });
        }
        if index < self.active_tab {
            self.active_tab -= 1;
        }
        self.save_session_best_effort();
        Ok(())
    }

    fn detach_tab(&mut self, index: usize) -> Result<()> {
        if index >= self.tabs.len() || self.tabs.len() == 1 {
            return Ok(());
        }
        Self::new_window(&self.tabs[index].path)?;
        self.remove_tab(index, false)
    }

    fn new_window(path: &str) -> Result<()> {
        use std::os::windows::process::CommandExt;
        std::process::Command::new(std::env::current_exe()?)
            .args(["--", path])
            .creation_flags(0x08000000)
            .spawn()?;
        Ok(())
    }

    /// Timestamp after the first nonempty frame is actually presented, not worker completion.
    pub fn painted(&mut self) {
        if self.picker.is_some() {
            return;
        }
        if (!self.shown.is_empty() || !self.loading)
            && let Some((started, cached, path)) = self.pending_paint.take()
        {
            log::info!(
                "first-paint: path={path:?} cached={cached} rows={} elapsed_us={}",
                self.geometry.rows.len(),
                started.elapsed().as_micros()
            );
        }
    }

    pub fn preview_entry(&self) -> Option<&FileEntry> {
        if self.quick_look {
            self.selection.focus.and_then(|i| self.shown.get(i))
        } else {
            self.single_item()
        }
    }

    pub fn update_preview(&mut self) -> Result<()> {
        let want_preview = !self.in_archive()
            && (self.preferences.preview || self.quick_look || self.columns_open());
        let target = want_preview
            .then(|| {
                self.preview_entry()
                    .filter(|e| !e.directory)
                    .map(|e| (e.path.clone(), (e.modified, e.size)))
            })
            .flatten();
        let (path, meta) = target.unwrap_or_else(|| (String::new(), (0, None)));
        if path == self.preview_path && meta == self.preview_meta {
            if !want_preview {
                self.preview_service = None;
                self.preview_ticket = 0;
            }
            return Ok(());
        }
        self.preview_path = path.clone();
        self.preview_meta = meta;
        self.preview_handler = None;
        self.handler_attempted.clear();
        self.preview_content = None;
        {
            let mut wrapped = self.preview_wrapped.borrow_mut();
            wrapped.0 = 0;
            wrapped.1.clear();
        }
        self.preview_scroll.reset();
        if !want_preview {
            self.preview_service = None;
            self.preview_ticket = 0;
        } else if path.is_empty() {
            if let Some(service) = &self.preview_service {
                self.preview_ticket = service.cancel();
            }
        } else {
            if self.preview_service.is_none() {
                self.preview_service = Some(crate::preview::Service::new(self.surface.hwnd())?);
            }
            self.preview_ticket = self.preview_service.as_ref().unwrap().request(path);
        }
        Ok(())
    }

    pub fn place_preview_handler(&mut self) {
        // A preview can hold on to the file.
        if self.geometry.preview.is_empty() || matches!(self.field, Field::Rename(_)) {
            self.preview_handler = None;
            self.handler_attempted.clear();
            return;
        }
        if !matches!(self.preview_content, Some(crate::preview::Content::Other)) {
            return;
        }
        let area = self.geometry.preview;
        let rect = windows::Win32::Foundation::RECT {
            left: area.left as i32,
            top: area.top as i32,
            right: area.right as i32,
            bottom: area.bottom as i32,
        };
        if let Some(handler) = &self.preview_handler {
            handler.place(rect);
        } else if self.handler_attempted != self.preview_path {
            self.handler_attempted = self.preview_path.clone();
            match crate::preview::ShellHandler::open(&self.preview_path, self.surface.hwnd(), rect)
            {
                Ok(handler) => self.preview_handler = Some(handler),
                Err(error) => log::debug!("Shell preview unavailable: {error:#}"),
            }
        }
    }

    /// Another program is still getting its preview ready.
    pub fn preview_waits(&self) -> bool {
        self.preview_handler.as_ref().is_some_and(crate::preview::ShellHandler::loading)
    }

    fn quick_step(&mut self, forward: bool) {
        let current = self.selection.focus.unwrap_or(0);
        let next = if forward {
            (current + 1..self.shown.len()).find(|i| !self.shown[*i].directory)
        } else {
            (0..current).rev().find(|i| !self.shown[*i].directory)
        };
        if let Some(next) = next {
            self.selection.choose(next, false, false);
            self.reveal(next);
        }
    }

    /// Scrolls an item of the list into view.
    /// Selects what was asked for. False when some of it isn't listed.
    fn show_asked(&mut self) -> bool {
        let mut left = std::mem::take(&mut self.asked);
        let mut name = None;
        left.retain(|(path, add)| {
            let Some(index) = self.shown.iter().position(|e| e.path.eq_ignore_ascii_case(path)) else { return true };
            if self.name_next.as_ref().is_some_and(|next| next.eq_ignore_ascii_case(path)) {
                self.name_next = None;
                name = Some(self.shown[index].path.clone());
            }
            if *add {
                self.selection.items.insert(index);
            } else {
                self.selection.choose(index, false, false);
                self.bring_focus = true;
            }
            false
        });
        self.asked = left;
        if let Some(path) = name
            && let Err(error) = self.focus(Field::Rename(path))
        {
            log::warn!("naming: {error:#}");
        }
        self.asked.is_empty()
    }

    fn reveal(&mut self, index: usize) {
        let (top, bottom) = self.geometry.list.reveal(index);
        self.scroll.reveal(top, bottom, Instant::now());
    }

    /// A place on screen, from one in the list.
    pub fn from_list(&self, at: Point) -> Point {
        let view = self.geometry.viewport;
        Point::new(
            view.left + at.x,
            view.top + at.y - self.scroll.offset(Instant::now()),
        )
    }

    fn to_list(&self, at: Point) -> Point {
        let view = self.geometry.viewport;
        Point::new(
            at.x - view.left,
            at.y - view.top + self.scroll.offset(Instant::now()),
        )
    }

    /// Selects what the box covers, including rows that have scrolled out of sight.
    fn box_select(&mut self) {
        let Some(Drag::Rubber {
            start,
            now,
            initial,
        }) = &self.drag
        else {
            return;
        };
        let (start, now) = (*start, self.to_list(*now));
        let area = Rect {
            left: start.x.min(now.x),
            right: start.x.max(now.x),
            top: start.y.min(now.y),
            bottom: start.y.max(now.y),
        };
        let mut items = initial.clone();
        items.extend(
            self.geometry
                .list
                .inside(area, self.geometry.viewport.width()),
        );
        self.selection.items = items;
    }

    /// Scrolls while the box is held past the top or bottom of the list. Faster further out.
    fn box_scroll(&mut self, now: Instant) -> bool {
        let Some(Drag::Rubber { now: at, .. }) = &self.drag else {
            return false;
        };
        let (view, s) = (self.geometry.viewport, self.surface.scale());
        let past = (at.y - view.bottom).max(0.0) + (at.y - view.top).min(0.0);
        if past == 0.0 {
            return false;
        }
        // Pointer moves wake the window more often than frames are due.
        if now.duration_since(self.box_scrolled) < Duration::from_millis(15) {
            return true;
        }
        self.box_scrolled = now;
        let step = past.signum() * (past.abs() * 0.25).clamp(4.0 * s, 60.0 * s);
        let moved = self.scroll.scroll_by(step, false, now);
        self.box_select();
        moved
    }

    pub fn focus(&mut self, field: Field) -> Result<()> {
        if field == Field::None && matches!(self.field, Field::Rename(_)) {
            self.error = None;
        }
        self.address.blur();
        self.search.blur();
        self.editor.blur();
        if let Some(p) = &self.picker {
            p.name.blur();
        }
        self.surface.set_text_field(None);
        native::field(field != Field::None);
        match &field {
            Field::Name => {
                if let Some(p) = &self.picker {
                    self.surface.set_text_field(Some(p.name.clone()));
                    p.name.focus();
                    let text = p.name.text()?;
                    let stem = Path::new(&text)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&text);
                    p.name.select_range(0..stem.encode_utf16().count() as u32);
                }
            }
            Field::Address => {
                let path = &self.tabs[self.active_tab].path;
                self.address.set_text(path.strip_prefix(storage::PREFIX).unwrap_or(path))?;
                self.address.set_rect(self.geometry.address);
                self.surface.set_text_field(Some(self.address.clone()));
                self.address.request_redraw();
                self.address.focus();
                self.address.select_all();
            }
            Field::Search => {
                self.search.set_rect(self.geometry.search);
                self.surface.set_text_field(Some(self.search.clone()));
                self.search.request_redraw();
                self.search.focus();
            }
            Field::Rename(path) => {
                self.error = None;
                let name = Path::new(path)
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.editor.set_text(&name)?;
                if !self.geometry.edit.is_empty() {
                    self.editor.set_rect(self.geometry.edit);
                }
                self.surface.set_text_field(Some(self.editor.clone()));
                self.editor.request_redraw();
                self.editor.focus();
                let directory = self
                    .shown
                    .iter()
                    .find(|entry| &entry.path == path)
                    .is_some_and(|entry| entry.directory);
                let selected = if directory {
                    name.as_str()
                } else {
                    Path::new(&name)
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        .unwrap_or(&name)
                };
                self.editor
                    .select_range(0..selected.encode_utf16().count() as u32);
            }
            Field::None => {}
        }
        self.field = field;
        Ok(())
    }

    pub fn selected_paths(&self) -> Vec<String> {
        self.selection
            .items
            .iter()
            .filter_map(|index| self.shown.get(*index).map(|entry| entry.path.clone()))
            .collect()
    }

    fn picked(&self) -> Vec<native::Picked> {
        self.selection.items.iter().filter_map(|index| self.shown.get(*index).map(Into::into)).collect()
    }

    /// Asks Windows' shell for something whose only answer is what went wrong.
    pub fn ask_shell(&self, ask: impl FnOnce(windows::Win32::Foundation::HWND) -> Result<()> + Send + 'static) {
        self.backend.ask_shell(move |owner| ask(owner).map(|()| None));
    }

    /// Says what went wrong, and writes it down.
    #[track_caller]
    pub fn fail(&mut self, message: String) {
        glaze_desktop::health::shown(&message);
        self.error = Some(message);
    }

    fn in_archive(&self) -> bool {
        !self.indexed && self.location.as_ref().is_some_and(Location::in_archive)
    }

    pub fn can_modify_selection(&self) -> bool {
        if self.in_archive() { return false; }
        let mut items = self
            .selection
            .items
            .iter()
            .filter_map(|index| self.shown.get(*index))
            .peekable();
        items.peek().is_some()
            && items.all(|item| item.from.is_none() && !shell::drive_root(&item.path))
    }

    pub fn can_rename_selection(&self) -> bool {
        if self.in_archive() { return false; }
        if self.selection.items.len() > 1 {
            return self.can_modify_selection();
        }
        self.single_item().is_some_and(|entry| {
            entry.from.is_none()
                && !shell::drive_root(&entry.path)
                && Path::new(&entry.path).file_name().is_some()
        })
    }

    /// Every row replacement reconciles all selection indexes and cancels gestures/menu hits
    /// made against the previous layout. Rename and image work already carry paths, not indexes.
    fn replace_shown(&mut self, entries: Arc<Vec<FileEntry>>) -> Result<()> {
        let entries = if let Some(p) = &mut self.picker {
            if entries.first().is_some_and(|e| e.path == PICTURE) {
                p.picture = sequence();
            }
            if p.mode == Mode::Folder && self.tabs[0].path == RECENT && self.query_text.is_empty() {
                picker::recent_folders(&entries, &self.preferences.recent)
            } else {
                p.visible(entries)
            }
        } else {
            entries
        };
        self.selection.remap(&self.shown, &entries);
        self.shown = entries;
        if matches!(self.drag, Some(Drag::Item { .. } | Drag::Rubber { .. })) {
            self.drag = None;
        }
        self.interaction.pressed = None;
        self.interaction.hover = None;
        if self.interaction.focus.is_some_and(|id| id >= ITEM) {
            self.interaction.focus = self.selection.focus.map(|i| ITEM + i as u32);
        }
        self.menu.close();
        if let Field::Rename(path) = &self.field {
            if self.shown.iter().any(|entry| &entry.path == path) {
                self.bring_focus = true;
            } else {
                self.focus(Field::None)?;
            }
        }
        Ok(())
    }

    fn open_selection(&mut self) -> Result<()> {
        if self.picker.is_some() {
            return self.pick_accept(true);
        }
        let selected = self
            .selection
            .focus
            .and_then(|index| self.shown.get(index))
            .cloned();
        if let Some(entry) = selected {
            if entry.from.is_some() {
                // A program would save into the bin. Looking is safe.
                self.quick_look = !entry.directory;
                if entry.directory {
                    self.status = "Restore this folder to open it".into();
                }
            } else if self.in_archive() && !entry.directory {
                self.status = "Extract the archive to open this file".into();
            } else if entry.directory || crate::archive::supported(&entry.path) {
                self.navigate(entry.path, true)?;
            } else if !self.indexed && self.location.as_ref().is_some_and(|l| !l.filesystem) {
                self.ask_shell(move |_| shell::open_virtual(&entry.path));
            } else {
                self.ask_shell(move |_| shell::open(&entry.path));
            }
        }
        Ok(())
    }

    pub fn refresh(&mut self) -> Result<()> {
        if self.storage.active() {
            return self.measure(storage::Mode::Scan);
        }
        if let Some(location) = &self.location {
            self.epoch = self.backend.folder(location.path.clone(), None, self.sort);
            self.refreshing = true;
            self.loading = true;
            self.directory_dirty = false;
            self.error = None;
            self.decorations.cancel_pending();
        } else if !self.loading {
            self.navigate(self.tabs[self.active_tab].path.clone(), true)?;
        }
        Ok(())
    }

    fn single_item(&self) -> Option<&FileEntry> {
        if self.selection.items.len() != 1 {
            return None;
        }
        self.shown.get(*self.selection.items.first()?)
    }

    /// What Paste would put into this folder. Only a real folder takes a new file.
    pub(crate) fn pasting(&self) -> Option<Clip> {
        let location = self.location.as_ref().filter(|l| l.accepts_files())?;
        glaze_desktop::clipboard_file::kind().filter(|kind| {
            *kind == Clip::Files || (location.filesystem && !trash::is(&location.path))
        })
    }

    fn folder_target(&self) -> Option<&str> {
        self.single_item()
            .filter(|e| e.directory)
            .map(|e| e.path.as_str())
            .or_else(|| self.location.as_ref().map(|l| l.path.as_str()))
    }

    fn viewer(&self) -> Option<(std::path::PathBuf, &str, &'static str)> {
        let entry = self.single_item().filter(|e| !e.directory)?;
        let file = Path::new(&entry.path);
        if !file.is_absolute() {
            return None;
        }
        let (name, label) = if glaze_app::picture::is_picture(file) {
            ("glaze-photos.exe", "Open in Glaze Photos")
        } else if glaze_app::media::is_media(file) {
            ("glaze-media.exe", "Play in Glaze Media")
        } else {
            return None;
        };
        let viewer = std::env::current_exe().ok()?.with_file_name(name);
        viewer.is_file().then_some((viewer, &entry.path, label))
    }

    /// The selected sound or video file and who writes it down, once the person has the speech files
    /// (docs/dictation.md).
    fn spoken(&self) -> Option<(std::path::PathBuf, &str)> {
        let entry = self.single_item().filter(|e| !e.directory && !self.in_archive() && !self.in_bin())?;
        let file = Path::new(&entry.path);
        if !file.is_absolute() || !glaze_app::media::is_media(file) {
            return None;
        }
        glaze_config::Config::load().ok().filter(|config| config.dictation.model().is_here())?;
        let capture = std::env::current_exe().ok()?.with_file_name("glaze-capture.exe");
        capture.is_file().then_some((capture, &entry.path))
    }

    pub fn command(&mut self, command: Command) -> Result<()> {
        if self.in_archive() && matches!(command, Command::Copy | Command::CopyOther | Command::Viewer) {
            self.status = "Extract the archive first".into();
            return Ok(());
        }
        match command {
            Command::Filter(i) => self.pick_filter(i)?,
            Command::Windows => {
                if let Some(p) = &mut self.picker {
                    p.finish(Answer::Windows)
                }
            }
            Command::Extra(i) => {
                if let Some(p) = &mut self.picker {
                    p.finish(Answer::Extra(i))
                }
            }
            Command::StorageAction(a) => self.storage_action(a)?,
            Command::Storage => {
                glaze_telemetry::used(glaze_telemetry::Feature::StorageMap);
                let path = self
                    .folder_target()
                    .filter(|p| Path::new(p).is_absolute())
                    .map(storage::address)
                    .or_else(|| {
                        self.sidebar
                            .iter()
                            .find(|(_, _, i)| *i == storage::SYMBOL)
                            .map(|s| s.1.clone())
                    });
                if let Some(path) = path {
                    self.new_tab(path)?;
                }
            }
            Command::Open => {
                // Ctrl+arrows can move focus away from the selected menu target.
                self.selection.focus = self.selection.items.first().copied();
                self.open_selection()?;
            }
            Command::ReopenTab => self.reopen_tab()?,
            Command::SelectTab(i) => self.switch_tab(i)?,
            Command::CloseTab(i) => self.close_tab(i)?,
            Command::DuplicateTab(i) => self.duplicate_tab(i)?,
            Command::DetachTab(i) => self.detach_tab(i)?,
            Command::ResetColumns => {
                self.preferences.widths.clear();
                self.save_preferences()?;
            }
            Command::Compress | Command::Extract => {
                if self.can_modify_selection() && !self.busy {
                    self.operation(Operation::Archive {
                        paths: self.selected_paths(),
                        extract: matches!(command, Command::Extract),
                    })?;
                }
            }
            Command::Viewer => {
                if let Some((exe, path, _)) = self.viewer() {
                    std::process::Command::new(exe).arg(path).spawn()?;
                }
            }
            Command::WriteDown => {
                if let Some((exe, path)) = self.spoken() {
                    std::process::Command::new(exe).arg("--write-down").arg(path).spawn()?;
                }
            }
            Command::OpenTab => {
                if let Some(entry) = self.single_item().filter(|e| e.directory) {
                    self.new_tab(entry.path.clone())?;
                }
            }
            Command::NewWindow => {
                if let Some(path) = self.folder_target() {
                    Self::new_window(path)?;
                }
            }
            Command::Explorer => {
                let item = self.single_item().filter(|e| e.from.is_none()).map(|e| e.path.clone());
                let select = item.is_some();
                if let Some(path) = item.or_else(|| self.location.as_ref().map(|l| l.path.clone())) {
                    self.ask_shell(move |_| shell::explorer(&path, select));
                }
            }
            Command::Properties => {
                let mut paths = self.selected_paths();
                if paths.is_empty()
                    && let Some(location) = &self.location
                {
                    paths.push(location.path.clone());
                }
                if !paths.is_empty() {
                    self.ask_shell(move |owner| shell::properties(owner, &paths));
                }
            }
            Command::Copy | Command::Cut => {
                let cutting = matches!(command, Command::Cut);
                let able = if self.in_bin() {
                    cutting
                } else {
                    !cutting || self.can_modify_selection()
                };
                if self.selection.items.is_empty() || !able {
                    return Ok(());
                }
                transfer::copy(&self.picked(), cutting)?;
                self.status = if cutting {
                    "Ready to move"
                } else {
                    "Copied to clipboard"
                }
                .into();
            }
            Command::Paste => {
                if self.busy {
                    self.status = "An operation is already running".into();
                    return Ok(());
                }
                let Some(kind) = self.pasting() else { return Ok(()) };
                let folder = self.location.as_ref().map(|l| l.path.clone()).unwrap_or_default();
                self.backend.ask_shell(move |_| {
                    Ok(Some(match kind {
                        Clip::Files => Reply::Paste(transfer::paste(folder)?),
                        Clip::Text | Clip::Picture => {
                            let path = glaze_desktop::clipboard_file::Copied::read()?.save(Path::new(&folder))?;
                            Reply::Made(path.to_string_lossy().into_owned())
                        }
                    }))
                });
            }
            Command::Delete => self.delete_selection(false)?,
            Command::Fullscreen => self.surface.toggle_fullscreen(),
            Command::Undo | Command::Redo => self.take_back(matches!(command, Command::Undo))?,
            Command::Restore => {
                if self.in_bin() && !self.selection.items.is_empty() {
                    let paths = self.selected_paths();
                    self.operation(Operation::Restore(trash::Which::Items(paths)))?;
                }
            }
            Command::RestoreAll => self.operation(Operation::Restore(trash::Which::All))?,
            Command::EmptyBin => self.operation(Operation::EmptyBin)?,
            Command::Rename => {
                if self.busy {
                    self.status = "An operation is already running".into();
                    return Ok(());
                }
                if self.selection.items.len() > 1 && self.can_modify_selection() {
                    self.open_batch_rename()?;
                } else if self.can_rename_selection()
                    && let Some(path) = self.selected_paths().first()
                {
                    self.focus(Field::Rename(path.clone()))?;
                    self.bring_focus = true;
                }
            }
            Command::NewFolder | Command::NewFile => {
                if self.busy {
                    self.status = "An operation is already running".into();
                    return Ok(());
                }
                // Made at once under a name nobody has, which is typed over where it stands.
                if let Some(place) = self.location.as_ref().filter(|l| l.filesystem).map(|l| l.path.clone()) {
                    let folder = matches!(command, Command::NewFolder);
                    let (base, ending) = if folder { ("New folder", "") } else { ("New text file", ".txt") };
                    let place = Path::new(&place);
                    let taken = |name: &str| {
                        let path = place.join(name);
                        self.entries.iter().any(|e| Path::new(&e.path).as_os_str().eq_ignore_ascii_case(&path))
                    };
                    let name = glaze_desktop::desktop_view::unique_name(base, ending, taken);
                    let path = place.join(&name).to_string_lossy().into_owned();
                    self.operation(Operation::New { destination: place.to_string_lossy().into_owned(), name, folder })?;
                    self.asked.push((path.clone(), false));
                    self.name_next = Some(path);
                }
            }
            Command::HiddenItems => {
                shell::show_hidden(!shell::hidden_settings().0);
                self.columns.forget();
                self.refresh()?;
                if self.split.is_some() {
                    self.refresh_other_pane();
                }
            }
            Command::Pin => {
                if let Some(path) = self.folder_target().map(str::to_owned) {
                    if self.preferences.pins.contains(&path) {
                        self.preferences.pins.retain(|p| p != &path);
                    } else {
                        self.preferences.pins.push(path);
                    }
                    self.save_preferences()?;
                    self.rebuild_sidebar();
                }
            }
            Command::Refresh => self.refresh()?,
            Command::Terminal => {
                if let Some(folder) = self.folder_target().filter(|p| Path::new(p).is_absolute()) {
                    let folder = folder.to_owned();
                    self.ask_shell(move |_| shell::terminal(&folder));
                }
            }
            Command::CopyPath => {
                let mut paths: Vec<_> = self
                    .selection
                    .items
                    .iter()
                    .filter_map(|index| self.shown.get(*index).map(FileEntry::known_path))
                    .collect();
                if paths.is_empty()
                    && let Some(location) = &self.location
                {
                    paths.push(location.path.clone());
                }
                if !paths.is_empty() {
                    native::copy_text(self.surface.hwnd(), &paths.join("\r\n"))?;
                    self.status = "Path copied".into();
                }
            }
            Command::Shelve => {
                let chosen = self.selection.items.iter().filter_map(|index| self.shown.get(*index));
                let paths: Vec<_> = chosen.map(|entry| std::path::PathBuf::from(&entry.path)).filter(|path| path.is_absolute()).collect();
                self.status = match paths.len() {
                    0 => "Only files and folders can go on the shelf".into(),
                    _ => glaze_config::shelf::Shelf::change(|shelf| shelf.add(paths))
                        .map_or_else(|e| format!("{e:#}"), |_| "On the shelf".into()),
                };
            }
            Command::Preview => {
                if self.picker.is_some()
                    && (self.surface.client_size().0 as f32) < 890. * self.surface.scale()
                {
                    self.quick_look = self.single_item().is_some_and(|e| !e.directory);
                    return Ok(());
                }
                self.preferences.preview = !self.preferences.preview;
                self.save_preferences()?;
            }
            Command::Split => self.toggle_split()?,
            Command::CopyOther => self.transfer_to_other_pane(false)?,
            Command::MoveOther => self.transfer_to_other_pane(true)?,
            Command::Details | Command::Icons | Command::Columns => {
                if self.drive_tiles() {
                    return Ok(());
                }
                let view = match command {
                    Command::Details => View::Details,
                    Command::Icons => View::Icons,
                    _ => View::Columns,
                };
                if self.preferences.view != view {
                    self.preferences.view = view;
                    self.save_preferences()?;
                    self.sync_columns();
                }
            }
            Command::IconZoom(step) => {
                if self.preferences.view == View::Icons && !self.drive_tiles() {
                    let next = if step == 0 {
                        72
                    } else {
                        crate::model::step_icon_size(self.preferences.icon_size, step as i32)
                    };
                    if next != self.preferences.icon_size {
                        self.preferences.icon_size = next;
                        self.save_preferences()?;
                        self.status = format!("Icon size {next} px");
                    }
                } else if self.preferences.view == View::Details && !self.drive_tiles() {
                    let next = if step < 0 {
                        crate::model::Density::Compact
                    } else {
                        crate::model::Density::Comfortable
                    };
                    if next != self.preferences.density {
                        self.preferences.density = next;
                        self.save_preferences()?;
                    }
                }
            }
            Command::Density(density) => {
                if self.preferences.density != density {
                    self.preferences.density = density;
                    self.save_preferences()?;
                }
            }
            Command::Shell => {
                self.focus(Field::None)?;
                if !std::mem::replace(&mut self.shell_menu, true) {
                    let (items, at) = (self.picked(), self.menu_at);
                    let folder = self.location.as_ref().map(|l| l.path.clone());
                    self.backend.ask_shell(move |owner| {
                        let done = native::context_menu(owner, &items, folder.as_deref(), at);
                        Ok(Some(Reply::ShellMenu(done.map_err(|error| format!("{error:#}")))))
                    });
                }
            }
            Command::SortBy(_) | Command::GroupBy(_) => {
                match command {
                    Command::SortBy(column) => {
                        // First the newest and the largest, but names from A.
                        self.sort.descending = if self.sort.column == column {
                            !self.sort.descending
                        } else {
                            matches!(column, Column::Modified | Column::Size)
                        };
                        self.sort.column = column;
                    }
                    Command::GroupBy(group) => self.sort.group = group,
                    _ => unreachable!(),
                }
                // Asked for the newest, the newest are what should be seen.
                self.scroll.reset();
                if self.query_text.is_empty() {
                    self.remember_order();
                    self.query =
                        self.backend
                            .sort(self.entries.clone(), self.sort, self.sizes.clone());
                } else {
                    self.run_search();
                }
            }
        }
        Ok(())
    }

    fn delete_selection(&mut self, permanent: bool) -> Result<()> {
        let deleted = self.in_bin() && !self.selection.items.is_empty();
        if deleted || self.can_modify_selection() {
            let paths = self.selected_paths();
            self.operation(Operation::Delete { paths, permanent })?;
        }
        Ok(())
    }

    fn operation_directories(operation: &Operation) -> Vec<String> {
        let mut dirs = Vec::new();
        let mut push_parent = |path: &str| {
            if let Some(parent) = Path::new(path).parent().and_then(|p| p.to_str())
                && !parent.is_empty()
            {
                dirs.push(parent.to_owned());
            }
        };
        match operation {
            Operation::Copy {
                paths,
                destination,
                moving,
            } => {
                if *moving {
                    for path in paths {
                        push_parent(path);
                    }
                }
                dirs.push(destination.clone());
            }
            Operation::Restore(trash::Which::All | trash::Which::Items(_))
            | Operation::EmptyBin => {}
            Operation::Delete { paths, .. }
            | Operation::Archive { paths, .. }
            | Operation::Restore(trash::Which::Undo { paths, .. }) => {
                for path in paths {
                    push_parent(path);
                }
            }
            Operation::Redo(items) => {
                for item in items {
                    push_parent(&item.path);
                }
            }
            Operation::Rename { path, .. } => push_parent(path),
            Operation::BatchRename(items) => {
                for (path, _) in items {
                    push_parent(path);
                }
            }
            Operation::Return(items) => {
                for (now, was) in items {
                    push_parent(now);
                    push_parent(was);
                }
            }
            Operation::MoveGroups(groups) => {
                for (_, paths) in groups {
                    for path in paths {
                        push_parent(path);
                    }
                }
                for (dest, _) in groups {
                    dirs.push(dest.clone());
                }
            }
            Operation::New { destination, .. } => dirs.push(destination.clone()),
        }
        dirs
    }

    pub(crate) fn run_operation(&mut self, operation: Operation) -> Result<()> {
        self.operation(operation)
    }

    fn operation(&mut self, operation: Operation) -> Result<()> {
        // Dropping on the Recycle Bin is another way to delete.
        let operation = match operation {
            Operation::Copy {
                paths, destination, ..
            } if trash::is(&destination) => Operation::Delete {
                paths,
                permanent: false,
            },
            other => other,
        };
        if !self.busy {
            self.redo.clear();
            self.undoing = false;
        }
        // Copy and move operations stack independently with live progress cards.
        if let Operation::Copy {
            ref paths,
            ref destination,
            moving,
        } = operation
        {
            let dirs = Self::operation_directories(&operation);
            let id = self.next_transfer_id;
            self.next_transfer_id += 1;
            let verb = if moving { "Moving" } else { "Copying" };
            let deleted = paths.first().filter(|path| trash::holds(path));
            let from = paths
                .first()
                .and_then(|p| Path::new(p).parent().and_then(|d| d.to_str()))
                .map(|folder| crate::progress::folder_label(deleted.map_or(folder, |_| trash::PATH)))
                .unwrap_or_default();
            let to = crate::progress::folder_label(destination);
            let first_item = paths
                .first()
                .and_then(|p| match deleted {
                    Some(path) => {
                        let entry = self.shown.iter().find(|e| &e.path == path)?;
                        Some(entry.name.as_str())
                    }
                    None => Path::new(p).file_name().and_then(|n| n.to_str()),
                })
                .unwrap_or_default()
                .to_owned();
            let total_items = paths.len() as u64;
            let state = Arc::new(std::sync::atomic::AtomicU8::new(
                crate::progress::STATE_RUNNING,
            ));
            self.backend.transfer_operation(
                id,
                verb,
                from.clone(),
                to.clone(),
                state.clone(),
                operation,
            )?;
            self.transfers.push(crate::progress::TransferCard {
                id,
                verb,
                item: first_item,
                from,
                to,
                done_bytes: 0,
                total_bytes: 0,
                done_items: 0,
                total_items,
                speed_bps: 0.0,
                state,
                dirs,
                started: std::time::Instant::now(),
            });
            return Ok(());
        }
        if self.busy {
            self.status = "An operation is already running".into();
            return Ok(());
        }
        let dirs = Self::operation_directories(&operation);
        self.operation_done = operation.done();
        self.backend.operation(operation)?;
        self.operation_dirs = dirs;
        self.busy = true;
        self.drop_target
            .enabled
            .store(false, std::sync::atomic::Ordering::Relaxed);
        self.drop_target
            .destination
            .lock()
            .map(|mut d| *d = None)
            .ok();
        self.status = "Working…".into();
        Ok(())
    }

    fn complete_operation(&mut self, result: std::result::Result<(), String>) -> Result<()> {
        self.busy = false;
        glaze_telemetry::used(glaze_telemetry::Feature::FileOperation);
        for dir in self.operation_dirs.drain(..) {
            self.cache.invalidate(&dir);
        }
        if let Some(location) = &self.location {
            self.cache.invalidate(&location.path);
        }
        self.drop_target.enabled.store(
            !self.loading || self.refreshing,
            std::sync::atomic::Ordering::Relaxed,
        );
        self.drop_target
            .destination
            .lock()
            .map(|mut d| *d = self.location.as_ref().and_then(Location::drop_path))
            .ok();
        // A navigation in flight still owns the previous location until its first reply.
        // Defer refresh until that navigation finishes, rather than cancelling its epoch.
        if self.loading {
            self.directory_dirty = true;
        } else {
            self.refresh()?;
        }
        if self.split.is_some() {
            self.refresh_other_pane();
        }
        match result {
            Ok(()) => self.status = self.operation_done.into(),
            Err(error) => {
                self.asked.clear();
                self.name_next = None;
                glaze_desktop::health::shown(&error);
                self.status = error;
            }
        }
        Ok(())
    }

    /// Takes back the last thing done here, or does again what was taken back.
    fn take_back(&mut self, undo: bool) -> Result<()> {
        if self.busy {
            self.status = "An operation is already running".into();
            return Ok(());
        }
        let Some(operation) = (if undo { &mut self.undo } else { &mut self.redo }).pop() else {
            self.status = if undo { "Nothing to undo" } else { "Nothing to redo" }.into();
            return Ok(());
        };
        self.asked.clear();
        // What comes back here is selected.
        let back = match &operation {
            Operation::Return(items) => items.iter().map(|(_, was)| was).collect(),
            Operation::Restore(trash::Which::Undo { paths, .. }) => paths.iter().collect(),
            _ => Vec::new(),
        };
        if let Some(here) = &self.location {
            let back = back.into_iter().filter(|was| shell::same_parent(was, &here.path));
            self.asked.extend(back.enumerate().map(|(i, was)| (was.clone(), i > 0)));
        }
        let redo = std::mem::take(&mut self.redo);
        self.operation(operation)?;
        self.redo = redo;
        self.undoing = undo;
        self.operation_done = if undo { "Taken back. Ctrl+Y does it again" } else { "Done again. Ctrl+Z takes it back" };
        Ok(())
    }

    /// Remembers what takes back what was just done.
    fn done(&mut self, back: Option<Operation>, undoing: bool) {
        let steps = if undoing { &mut self.redo } else { &mut self.undo };
        steps.extend(back);
        if steps.len() > 50 {
            steps.remove(0);
        }
    }

    /// The name was left for something else: it is kept if it can be one.
    fn leave_name(&mut self) -> Result<()> {
        if !matches!(self.field, Field::Rename(_)) {
            return Ok(());
        }
        let fits = self.editor.text().is_ok_and(|name| shell::validate_name(&name).is_ok());
        if !fits || self.busy {
            return self.focus(Field::None);
        }
        self.submit()?;
        // What is pressed next is what gets selected.
        self.asked.clear();
        Ok(())
    }

    /// Tab: keeps this name and goes on to the one after it, or the one before.
    fn name_next(&mut self, back: bool) -> Result<()> {
        let Field::Rename(path) = &self.field else { return Ok(()) };
        let at = self.shown.iter().position(|entry| &entry.path == path);
        let next = at.and_then(|at| if back { at.checked_sub(1) } else { Some(at + 1) });
        let next = next.and_then(|at| self.shown.get(at)).map(|entry| entry.path.clone());
        self.submit()?;
        if self.field != Field::None {
            return Ok(());
        }
        if let Some(path) = next {
            self.asked.clear();
            self.asked.push((path.clone(), false));
            self.name_next = Some(path);
            if !self.busy {
                self.show_asked();
            }
        }
        Ok(())
    }

    pub fn submit(&mut self) -> Result<()> {
        match self.field.clone() {
            Field::Name => self.pick_accept(true)?,
            Field::Address => {
                let text = self.address.text()?;
                let path = Path::new(text.trim());
                if self.picker.is_some() && path.is_absolute() {
                    self.focus(Field::None)?;
                    self.backend
                        .ask_shell(move |_| Ok(Some(Reply::Picker(destination(text)))));
                    return Ok(());
                }
                // In Storage a drive or folder is one to measure.
                let drive = text.trim().len() == 2 && text.trim().ends_with(':');
                if self.storage.active() && (path.is_absolute() || drive) {
                    let root = if drive { "\\" } else { "" };
                    self.navigate(storage::address(&format!("{}{root}", text.trim())), true)?;
                } else {
                    self.navigate(text, true)?;
                }
            }
            Field::Search => {
                self.run_search();
            }
            Field::Rename(path) => {
                if self.busy {
                    self.status = "An operation is already running".into();
                    return Ok(());
                }
                let name = self.editor.text()?;
                if name.trim().is_empty() {
                    return self.focus(Field::None);
                }
                if let Err(error) = shell::validate_name(&name) {
                    self.error = Some(error.to_string());
                    return Ok(());
                }
                let unchanged = Path::new(&path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|current| current == name);
                self.focus(Field::None)?;
                if !unchanged {
                    let renamed = Path::new(&path).with_file_name(&name).to_string_lossy().into_owned();
                    self.operation(Operation::Rename { path, name })?;
                    self.asked.push((renamed, false));
                }
            }
            Field::None => self.open_selection()?,
        }
        Ok(())
    }

    pub(crate) fn run_search_now(&mut self) {
        self.run_search();
    }

    /// The Recycle Bin and read-only archives search just the listed rows.
    fn search_again(&self) -> u64 {
        let text = if (self.in_bin() || self.in_archive()) && !self.query_text.starts_with("here:") {
            format!("here: {}", self.query_text)
        } else {
            self.query_text.clone()
        };
        let folder = self.location.as_ref().filter(|l| l.filesystem).map(|l| l.path.clone());
        self.backend.search(text, folder, self.entries.clone(), self.sort, self.sizes.clone())
    }

    fn run_search(&mut self) {
        let text = self.search.text().unwrap_or_default();
        self.search_notice = (!text.is_empty()).then_some(crate::search::Notice::Searching);
        self.query_text = text.clone();
        self.query = if text.is_empty() {
            self.backend
                .sort(self.entries.clone(), self.sort, self.sizes.clone())
        } else {
            glaze_telemetry::used(glaze_telemetry::Feature::FileSearch);
            self.search_again()
        };
        self.selection.clear();
        self.scroll.reset();
    }

    /// What the menu offers for the items, or for the open folder.
    fn item_actions(&self) -> Vec<Entry<Command>> {
        let mut items = Vec::new();
        let selection = self.selection.items.len();
        let folder = self.single_item().is_some_and(|e| e.directory);
        let writable = self.location.as_ref().is_some_and(|l| l.filesystem) && !self.busy;
        if folder
            || selection == 0
                && self
                    .location
                    .as_ref()
                    .is_some_and(|l| l.filesystem || l.is_this_pc())
        {
            items.push(action(
                "Show what takes space",
                Command::Storage,
                Icon::Folder.glyph(),
                true,
            ));
        }
        if selection == 1 {
            items.push(action("Open", Command::Open, '\u{E8E5}', true));
            if !folder
                && self
                    .single_item()
                    .is_some_and(|e| !self.in_archive() && crate::archive::supported(&e.path))
            {
                items.push(action(
                    "Extract to new folder",
                    Command::Extract,
                    '\u{E8B7}',
                    !self.busy,
                ));
            }
            if let Some((_, _, label)) = self.viewer() {
                items.push(action(label, Command::Viewer, '\u{EB9F}', true));
            }
            if self.spoken().is_some() {
                items.push(action("Write down what is said", Command::WriteDown, Icon::Mic.glyph(), true));
            }
            if folder {
                items.push(action(
                    "Open in new tab",
                    Command::OpenTab,
                    '\u{E710}',
                    self.tabs.len() < 32,
                ));
                items.push(action(
                    "Open in new window",
                    Command::NewWindow,
                    '\u{E8A7}',
                    true,
                ));
            }
            items.push(Entry::Separator);
        }
        if selection > 0 {
            let modifiable = self.can_modify_selection() && !self.busy;
            if modifiable {
                items.push(action(
                    "Compress to ZIP",
                    Command::Compress,
                    '\u{F012}',
                    true,
                ));
            }
            items.extend([
                action("Cut", Command::Cut, '\u{E8C6}', modifiable),
                action("Copy", Command::Copy, Icon::Copy.glyph(), !self.busy),
                action(
                    if selection > 1 {
                        "Batch rename…"
                    } else {
                        "Rename"
                    },
                    Command::Rename,
                    Icon::Edit.glyph(),
                    self.can_rename_selection() && !self.busy,
                ),
                action(
                    "Move to Recycle Bin",
                    Command::Delete,
                    Icon::Delete.glyph(),
                    modifiable,
                ),
            ]);
            if self.other_pane_destination().is_some() {
                items.extend([
                    action(
                        "Copy to other pane (Shift+F5)",
                        Command::CopyOther,
                        Icon::Copy.glyph(),
                        !self.busy,
                    ),
                    action(
                        "Move to other pane (Shift+F6)",
                        Command::MoveOther,
                        '\u{E7C2}',
                        modifiable,
                    ),
                ]);
            }
        } else {
            items.extend([
                action("New folder", Command::NewFolder, '\u{E8F4}', writable),
                action("New text file", Command::NewFile, '\u{E8A5}', writable),
                action(
                    match self.pasting() {
                        Some(Clip::Text) => "Paste as a text file",
                        Some(Clip::Picture) => "Paste as a picture file",
                        _ => "Paste",
                    },
                    Command::Paste,
                    '\u{E77F}',
                    !self.busy && self.pasting().is_some(),
                ),
            ]);
        }
        items.push(action("Copy path", Command::CopyPath, '\u{E71B}', true));
        if selection > 0 {
            items.push(action("Keep on the shelf", Command::Shelve, '\u{E7B8}', true));
        }
        if (selection == 0 || folder)
            && let Some(path) = self.folder_target()
        {
            let pinned = self.preferences.pins.iter().any(|p| p == path);
            items.push(action(
                if pinned {
                    "Unpin this folder"
                } else {
                    "Pin this folder"
                },
                Command::Pin,
                Icon::Pin.glyph(),
                true,
            ));
        }
        if self
            .folder_target()
            .is_some_and(|path| Path::new(path).is_absolute())
        {
            items.push(action(
                "Open in Terminal",
                Command::Terminal,
                '\u{E756}',
                true,
            ));
        }
        items
    }

    /// The same in the Recycle Bin.
    fn bin_actions(&self) -> Vec<Entry<Command>> {
        let ready = !self.busy && !self.shown.is_empty();
        if self.selection.items.is_empty() {
            return vec![
                action("Restore all items", Command::RestoreAll, '\u{E7A7}', ready),
                action("Empty Recycle Bin…", Command::EmptyBin, Icon::Delete.glyph(), ready),
            ];
        }
        let mut items = vec![action("Restore", Command::Restore, '\u{E7A7}', ready)];
        if self.single_item().is_some_and(|e| !e.directory) {
            items.push(action("Quick look", Command::Open, '\u{E890}', true));
        }
        items.extend([
            action("Cut", Command::Cut, '\u{E8C6}', ready),
            action("Copy original path", Command::CopyPath, '\u{E71B}', true),
            action("Delete permanently…", Command::Delete, Icon::Delete.glyph(), ready),
        ]);
        items
    }

    pub fn context(&mut self, ui: &mut Ui, at: (i32, i32)) -> Result<()> {
        self.focus(Field::None)?;
        self.menu_at = at;
        let items = self.menu_items();
        self.menu
            .open(ui, items, at, screen_at(at.0, at.1), &self.theme.tokens())
    }

    fn menu_items(&self) -> Vec<Entry<Command>> {
        if let Some(p) = &self.picker {
            let extras = p.extras.iter().enumerate().map(|(i, label)| Entry::action(label, Command::Extra(i)));
            return extras.chain([Entry::action("Use the Windows window", Command::Windows)]).collect();
        }
        let bin = self.in_bin();
        let mut items = if bin {
            self.bin_actions()
        } else {
            self.item_actions()
        };
        let selection = self.selection.items.len();
        items.push(Entry::Separator);
        let drive_tiles = self.drive_tiles();
        let modified = if bin { "Date deleted" } else { "Date modified" };
        if !drive_tiles {
            let mut views = vec![
                Entry::radio(
                    "Details",
                    Command::Details,
                    self.preferences.view == View::Details,
                ),
                Entry::radio(
                    "Icons",
                    Command::Icons,
                    self.preferences.view == View::Icons,
                ),
            ];
            if !bin {
                views.push(Entry::radio(
                    "Columns",
                    Command::Columns,
                    self.preferences.view == View::Columns,
                ));
            }
            views.extend([
                Entry::Separator,
                Entry::radio(
                    "Compact rows",
                    Command::Density(crate::model::Density::Compact),
                    self.preferences.density == crate::model::Density::Compact,
                ),
                Entry::radio(
                    "Comfortable rows",
                    Command::Density(crate::model::Density::Comfortable),
                    self.preferences.density == crate::model::Density::Comfortable,
                ),
                Entry::Separator,
                Entry::action("Larger icons (Ctrl++)", Command::IconZoom(1)),
                Entry::action("Smaller icons (Ctrl+-)", Command::IconZoom(-1)),
                Entry::Separator,
                Entry::check(
                    "Preview pane (Alt+P)",
                    Command::Preview,
                    self.preferences.preview,
                ),
                Entry::check(
                    "Hidden items (Ctrl+H)",
                    Command::HiddenItems,
                    shell::hidden_settings().0,
                ),
            ]);
            items.push(
                Entry::Submenu {
                    label: "View".into(),
                    items: views,
                }
                .with_icon(MenuIcon::Glyph('\u{E8A9}')),
            );
        } else {
            items.push(Entry::check(
                "Preview pane (Alt+P)",
                Command::Preview,
                self.preferences.preview,
            ));
        }
        if !drive_tiles
            && self.preferences.view == View::Details
            && !self.preferences.widths.is_empty()
        {
            items.push(action(
                "Reset column widths",
                Command::ResetColumns,
                '\u{E777}',
                true,
            ));
        }
        let sort = [
            (Column::Name, "Name"),
            (Column::Modified, modified),
            (Column::Type, "Type"),
            (Column::Size, "Size"),
        ]
        .into_iter()
        .map(|(column, name)| {
            let active = column == self.sort.column;
            let direction = if !active {
                ""
            } else if self.sort.descending {
                " ↓"
            } else {
                " ↑"
            };
            Entry::radio(
                &format!("{name}{direction}"),
                Command::SortBy(column),
                active,
            )
        })
        .collect();
        items.push(
            Entry::Submenu {
                label: "Sort by".into(),
                items: sort,
            }
            .with_icon(MenuIcon::Glyph('\u{E8CB}')),
        );
        if !drive_tiles && !self.columns_open() {
            let groups = [
                (None, "None"),
                (Some(Column::Name), "Name"),
                (Some(Column::Modified), modified),
                (Some(Column::Type), "Type"),
                (Some(Column::Size), "Size"),
            ];
            items.push(
                Entry::Submenu {
                    label: "Group by".into(),
                    items: groups
                        .into_iter()
                        .map(|(group, name)| {
                            Entry::radio(name, Command::GroupBy(group), self.sort.group == group)
                        })
                        .collect(),
                }
                .with_icon(MenuIcon::Glyph('\u{F168}')),
            );
        }
        items.extend([
            action("Refresh", Command::Refresh, Icon::Refresh.glyph(), true),
            Entry::Separator,
            action("Properties", Command::Properties, Icon::Info.glyph(), true),
            action(
                if selection == 1 && !bin {
                    "Show in File Explorer"
                } else {
                    "Open folder in File Explorer"
                },
                Command::Explorer,
                '\u{E8B7}',
                self.location.is_some() || selection == 1,
            ),
            action(
                "Show more options",
                Command::Shell,
                Icon::More.glyph(),
                true,
            ),
        ]);
        items
    }

    fn activate(&mut self, ui: &mut Ui, id: u32) -> Result<()> {
        if self.picker.is_some() {
            match id {
                NAME => return self.focus(Field::Name),
                ACCEPT => return self.pick_accept(false),
                DISMISS => {
                    self.request_close();
                    return Ok(());
                }
                REPLACE | KEEP => {
                    if let Some(p) = &mut self.picker
                        && let Some(path) = p.replace.take()
                        && id == REPLACE
                    {
                        p.finish(Answer::Choose {
                            paths: vec![path],
                            filter: p.current,
                            replace: true,
                        });
                    }
                    return Ok(());
                }
                _ => {}
            }
        }
        if let Some(action) = self.palette.as_ref().and_then(|p| p.action(id)) {
            return self.palette_action(action);
        }
        if let Some(action) = self.batch_rename.as_ref().and_then(|b| b.action(id)) {
            return self.batch_rename_action(action);
        }
        if let Some(action) = id
            .checked_sub(crate::progress::HIT_BASE)
            .and_then(|i| self.transfer_actions.get(i as usize).copied())
        {
            match action {
                crate::progress::CardAction::TogglePause(tid) => {
                    if let Some(card) = self.transfers.iter().find(|c| c.id == tid) {
                        use std::sync::atomic::Ordering;
                        let cur = card.state.load(Ordering::Relaxed);
                        if cur == crate::progress::STATE_RUNNING {
                            card.state
                                .store(crate::progress::STATE_PAUSED, Ordering::Relaxed);
                        } else if cur == crate::progress::STATE_PAUSED {
                            card.state
                                .store(crate::progress::STATE_RUNNING, Ordering::Relaxed);
                        }
                    }
                }
                crate::progress::CardAction::Cancel(tid) => {
                    if let Some(card) = self.transfers.iter().find(|c| c.id == tid) {
                        card.state.store(
                            crate::progress::STATE_CANCELLED,
                            std::sync::atomic::Ordering::Relaxed,
                        );
                    }
                }
            }
            return Ok(());
        }
        if (storage::BASE..ITEM).contains(&id) {
            return self.storage_hit(ui, id);
        }
        match id {
            LOOK_OPEN => {
                if let Some(index) = self.selection.items.first().copied() {
                    self.selection.focus = Some(index);
                    self.quick_look = true;
                }
            }
            LOOK_CLOSE => self.quick_look = false,
            LOOK_PREVIOUS | LOOK_NEXT => self.quick_step(id == LOOK_NEXT),
            NEW_TAB => self.new_tab(
                self.location
                    .as_ref()
                    .map_or_else(|| "shell:profile".into(), |l| l.path.clone()),
            )?,
            PREVIEW | PREVIEW_CLOSE => self.command(Command::Preview)?,
            crate::pane::SPLIT_BUTTON => self.command(Command::Split)?,
            id if (TAB..TAB + 32).contains(&id) => self.switch_tab((id - TAB) as usize)?,
            id if (TAB_CLOSE..TAB_CLOSE + 32).contains(&id) => {
                self.close_tab((id - TAB_CLOSE) as usize)?
            }
            BACK | FORWARD => self.travel(id == FORWARD)?,
            UP => {
                if let Some(parent) = self.location.as_ref().and_then(|l| l.parent.clone()) {
                    self.navigate(parent, true)?;
                }
            }
            ADDRESS => self.focus(Field::Address)?,
            SEARCH => self.focus(Field::Search)?,
            CLEAR_SEARCH => {
                self.search.set_text("")?;
                self.run_search();
                self.focus(Field::None)?;
            }
            EDIT_FIELD => self.editor.focus(),
            NEW => self.command(Command::NewFolder)?,
            CUT => self.command(Command::Cut)?,
            COPY => self.command(Command::Copy)?,
            PASTE => self.command(Command::Paste)?,
            RENAME => self.command(Command::Rename)?,
            DELETE => self.command(Command::Delete)?,
            RESTORE => self.command(Command::Restore)?,
            RESTORE_ALL => self.command(Command::RestoreAll)?,
            EMPTY_BIN => self.command(Command::EmptyBin)?,
            DETAILS => self.command(Command::Details)?,
            ICONS => self.command(Command::Icons)?,
            COLUMNS => self.command(Command::Columns)?,
            REFRESH => self.refresh()?,
            MORE | TAB_LIST | FILTER => {
                let rect = self
                    .surface
                    .shown()
                    .hits
                    .iter()
                    .find(|h| h.id == id)
                    .map(|h| h.rect)
                    .unwrap_or_default();
                let origin = native::origin(self.surface.hwnd());
                let at = (origin.0 + rect.left as i32, origin.1 + rect.bottom as i32);
                if id == FILTER
                    && let Some(p) = &self.picker
                {
                    let items = p
                        .filters
                        .iter()
                        .enumerate()
                        .map(|(i, filter)| {
                            Entry::radio(&filter.label, Command::Filter(i), i == p.current)
                        })
                        .collect();
                    self.menu
                        .open(ui, items, at, screen_at(at.0, at.1), &self.theme.tokens())?;
                } else if id == TAB_LIST {
                    self.focus(Field::None)?;
                    let items = self
                        .tabs
                        .iter()
                        .enumerate()
                        .map(|(i, tab)| {
                            let (_, label) = tab.presentation(&self.sidebar);
                            Entry::radio(
                                &format!("{}  {label}", i + 1),
                                Command::SelectTab(i),
                                i == self.active_tab,
                            )
                        })
                        .collect();
                    self.menu
                        .open(ui, items, at, screen_at(at.0, at.1), &self.theme.tokens())?;
                } else {
                    self.context(ui, at)?;
                }
            }
            MINIMIZE => self.surface.minimize(),
            MAXIMIZE => self.surface.toggle_maximize(),
            CLOSE => self.request_close(),
            id if (HEADER..HEADER + 4).contains(&id) => {
                let column = [Column::Name, Column::Modified, Column::Type, Column::Size]
                    [(id - HEADER) as usize];
                self.command(Command::SortBy(column))?;
            }
            id if (crate::pane::OTHER_HEADER..crate::pane::OTHER_HEADER + 4).contains(&id) => {
                let column = [Column::Name, Column::Modified, Column::Type, Column::Size]
                    [(id - crate::pane::OTHER_HEADER) as usize];
                self.swap_active_pane()?;
                self.command(Command::SortBy(column))?;
            }
            id if (SIDEBAR..CRUMB).contains(&id) => {
                if let Some((_, path, _)) = self.sidebar.get((id - SIDEBAR) as usize) {
                    if control() && self.picker.is_none() {
                        self.new_tab(path.clone())?;
                    } else {
                        self.navigate(path.clone(), true)?;
                    }
                }
            }
            id if (CRUMB..TAB).contains(&id) => {
                if let Some(path) = self.geometry.crumbs.get((id - CRUMB) as usize) {
                    self.navigate(path.clone(), true)?;
                }
            }
            id if id >= crate::columns::HIT_BASE => {
                let _ = self.column_hit(id)?;
            }
            id if id >= crate::pane::OTHER_ITEM => {
                let index = (id - crate::pane::OTHER_ITEM) as usize;
                self.swap_active_pane()?;
                self.selection.choose(index, false, false);
                self.open_selection()?;
            }
            id if id >= ITEM => {
                self.selection.choose((id - ITEM) as usize, false, false);
                self.open_selection()?;
            }
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn keyboard_menu_point(&self) -> (i32, i32) {
        let origin = native::origin(self.surface.hwnd());
        let row = self
            .geometry
            .rows
            .iter()
            .find(|(index, rect)| Some(*index) == self.selection.focus && !rect.is_empty())
            .map_or(self.geometry.viewport, |(_, rect)| *rect);
        let inset = 20.0 * self.surface.scale();
        (
            origin.0 + (row.left + inset.min(row.width() * 0.5)) as i32,
            origin.1 + (row.top + inset.min(row.height())) as i32,
        )
    }

    pub fn key(&mut self, ui: &mut Ui, key: u16, modifiers: native::Modifiers) -> Result<()> {
        self.name_at = None;
        if key == 0x7a && !modifiers.control && !modifiers.alt && !modifiers.shift {
            return self.command(Command::Fullscreen);
        }
        if self.picker.is_some() && self.pick_key(ui, key, modifiers)? {
            return Ok(());
        }
        if key == 0x1b && self.cancel_tab_drag() {
            self.interaction.pressed = None;
            return Ok(());
        }
        if self.picker.is_none() && modifiers.control
            && ((key == 0x50 && modifiers.shift) || (key == 0x4b && !modifiers.shift))
        {
            if self.palette.is_some() {
                self.close_palette()?;
            } else {
                self.open_palette()?;
            }
            return Ok(());
        }
        if self.palette.is_some() {
            let _ = self.palette_key(key)?;
            return Ok(());
        }
        if self.batch_rename.is_some() {
            let _ = self.batch_rename_key(key, modifiers)?;
            return Ok(());
        }
        if self.storage.active()
            && self.field == Field::None
            && self.storage_key(ui, key, modifiers)?
        {
            return Ok(());
        }
        if self.quick_look {
            match key {
                0x1b | 0x20 => self.quick_look = false,
                0x25 | 0x26 => self.quick_step(false),
                0x27 | 0x28 => self.quick_step(true),
                _ => {}
            }
            return Ok(());
        }
        if matches!(self.field, Field::Rename(_)) {
            match key {
                0x1b => self.focus(Field::None)?,
                0x0d => self.submit()?,
                0x09 => self.name_next(modifiers.shift)?,
                _ => {}
            }
            return Ok(());
        }
        if modifiers.alt && !modifiers.control {
            match key {
                0x0d if self.field == Field::None => self.command(Command::Properties)?,
                0x44 => self.focus(Field::Address)?,
                0x50 => self.command(Command::Preview)?,
                0x25 => self.activate(ui, BACK)?,
                0x27 => self.activate(ui, FORWARD)?,
                0x26 => self.activate(ui, UP)?,
                _ => {}
            }
            return Ok(());
        }
        if modifiers.control && !matches!(key, 0x21..=0x28) {
            match key {
                0x0d if self.field == Field::None => self.command(Command::OpenTab)?,
                0x20 if self.field == Field::None && !self.shown.is_empty() => {
                    let index = self.selection.focus.unwrap_or(0);
                    self.selection.choose(index, true, false);
                    self.interaction.focus = Some(ITEM + index as u32);
                    self.interaction.focus_visible = true;
                }
                0xbb | 0x6b => self.command(Command::IconZoom(1))?,
                0xbd | 0x6d => self.command(Command::IconZoom(-1))?,
                0x30 | 0x60 => self.command(Command::IconZoom(0))?,
                0x32 if modifiers.shift => self.command(Command::Icons)?,
                0x33 if modifiers.shift => self.command(Command::Columns)?,
                0x36 if modifiers.shift => self.command(Command::Details)?,
                0x31..=0x39 if !modifiers.shift => {
                    let tab = if key == 0x39 {
                        self.tabs.len() - 1
                    } else {
                        usize::from(key - 0x31)
                    };
                    self.switch_tab(tab)?;
                }
                0x52 => self.refresh()?,
                0x54 if modifiers.shift => self.reopen_tab()?,
                0x4b if modifiers.shift => self.duplicate_tab(self.active_tab)?,
                0x54 => self.activate(ui, NEW_TAB)?,
                0x57 => self.close_tab(self.active_tab)?,
                0x09 => {
                    let next = if modifiers.shift {
                        (self.active_tab + self.tabs.len() - 1) % self.tabs.len()
                    } else {
                        (self.active_tab + 1) % self.tabs.len()
                    };
                    self.switch_tab(next)?;
                }
                0x4c => self.focus(Field::Address)?,
                0x46 if modifiers.shift => {
                    self.focus(Field::Search)?;
                    if !self.query_text.starts_with("here:") {
                        self.search
                            .set_text(&format!("here: {}", self.query_text))?;
                        self.run_search();
                    }
                }
                0x45 | 0x46 => {
                    self.focus(Field::Search)?;
                    self.search.select_all();
                }
                0x41 if self.field == Field::None => {
                    self.selection.items = (0..self.shown.len()).collect();
                }
                0x43 if self.field == Field::None && modifiers.shift => {
                    self.command(Command::CopyPath)?
                }
                0x43 if self.field == Field::None => self.command(Command::Copy)?,
                0x58 if self.field == Field::None => self.command(Command::Cut)?,
                0x56 if self.field == Field::None => self.command(Command::Paste)?,
                0x59 | 0x5a if self.field == Field::None && !modifiers.alt => {
                    let redo = key == 0x59 || modifiers.shift;
                    self.command(if redo { Command::Redo } else { Command::Undo })?;
                }
                0x4e if modifiers.shift => self.command(Command::NewFolder)?,
                0x48 if self.field == Field::None => self.command(Command::HiddenItems)?,
                0x4e => {
                    if let Some(location) = &self.location {
                        Self::new_window(&location.path)?;
                    }
                }
                _ => {}
            }
            return Ok(());
        }
        match key {
            0x1b => {
                self.menu.close();
                if matches!(self.field, Field::Search | Field::None) && !self.query_text.is_empty()
                {
                    self.search.set_text("")?;
                    self.run_search();
                }
                self.focus(Field::None)?;
            }
            0x0d => self.submit()?,
            0x08 if self.field == Field::None => self.activate(ui, BACK)?,
            0x71 if self.field == Field::None => self.command(Command::Rename)?,
            0x72 => {
                self.focus(Field::Search)?;
                self.search.select_all();
            }
            0x73 => self.focus(Field::Address)?,
            0x74 if modifiers.shift && self.split.is_some() && self.field == Field::None => {
                self.command(Command::CopyOther)?
            }
            0x74 => self.refresh()?,
            0x75 if modifiers.shift && self.split.is_some() && self.field == Field::None => {
                self.command(Command::MoveOther)?
            }
            0x75 if self.field == Field::None => self.command(Command::Split)?,
            0x2e if self.field == Field::None => self.delete_selection(modifiers.shift)?,
            0x79 if modifiers.shift && self.field == Field::None => {
                self.menu_at = self.keyboard_menu_point();
                self.command(Command::Shell)?;
            }
            0x5d => self.context(ui, self.keyboard_menu_point())?,
            0x09 => {
                if self.field == Field::None && self.split.is_some() {
                    self.swap_active_pane()?;
                } else {
                    self.focus(match (&self.field, modifiers.shift) {
                        (Field::None, false) | (Field::Search, true) => Field::Address,
                        (Field::None, true) | (Field::Address, false) => Field::Search,
                        _ => Field::None,
                    })?;
                }
            }
            0x20 if self.field == Field::None => {
                self.quick_look = self
                    .selection
                    .focus
                    .and_then(|i| self.shown.get(i))
                    .is_some_and(|e| !e.directory);
            }
            0x21..=0x28
                if !self.shown.is_empty() && matches!(self.field, Field::None | Field::Search) =>
            {
                if self.field == Field::Search {
                    self.focus(Field::None)?;
                }
                if matches!(key, 0x25 | 0x27) && self.column_arrow(key)? {
                    return Ok(());
                }
                let list = &self.geometry.list;
                let current = self.selection.focus.unwrap_or(0).min(self.shown.len() - 1);
                let page = (self.geometry.viewport.height() / list.row.max(1.0))
                    .floor()
                    .max(1.0) as usize;
                let rows = |count, down| (0..count).fold(current, |at, _| list.step(at, down));
                let next = match key {
                    0x24 => 0,
                    0x23 => self.shown.len() - 1,
                    0x21 => rows(page, false),
                    0x22 => rows(page, true),
                    0x25 => current.saturating_sub(1),
                    0x27 => current + 1,
                    0x26 => rows(1, false),
                    _ if self.selection.focus.is_none() => 0,
                    _ => rows(1, true),
                }
                .min(self.shown.len() - 1);
                if modifiers.control && !modifiers.shift {
                    self.selection.focus = Some(next);
                } else {
                    self.selection.choose(
                        next,
                        modifiers.control && self.multiple(),
                        modifiers.shift && self.multiple(),
                    );
                }
                self.interaction.focus = Some(ITEM + next as u32);
                self.interaction.focus_visible = true;
                self.reveal(next);
            }
            _ => {}
        }
        Ok(())
    }

    pub fn type_select(&mut self, character: char) {
        if self.picker.is_some()
            && !self.tabs[0].path.is_empty()
            && matches!(self.field, Field::None | Field::Search)
            && character != ' '
            && !self.quick_look
        {
            let mut text = self.search.text().unwrap_or_default();
            text.push(character);
            let _ = self.search.set_text(&text);
            let _ = self.focus(Field::Search);
            self.search.select_range(
                text.encode_utf16().count() as u32..text.encode_utf16().count() as u32,
            );
            self.run_search();
            return;
        }
        if self.field != Field::None || self.shown.is_empty() || character == ' ' || self.quick_look
        {
            return;
        }
        if self.typed_at.elapsed() > Duration::from_millis(900) {
            self.typeahead.clear();
        }
        self.typed_at = Instant::now();
        self.typeahead.extend(character.to_lowercase());
        let cycle = self
            .typeahead
            .chars()
            .all(|c| c == character.to_lowercase().next().unwrap_or(character));
        let prefix = if cycle {
            character.to_lowercase().to_string()
        } else {
            self.typeahead.clone()
        };
        let start = if cycle {
            self.selection.focus.map_or(0, |n| n + 1)
        } else {
            0
        };
        if let Some(index) = (0..self.shown.len())
            .map(|n| (start + n) % self.shown.len())
            .find(|i| self.shown[*i].name.to_lowercase().starts_with(&prefix))
        {
            self.selection.choose(index, false, false);
            self.interaction.focus = Some(ITEM + index as u32);
            self.interaction.focus_visible = true;
            self.reveal(index);
        }
    }

    /// The scroll views on screen, the one on top first: their bars take the pointer before what
    /// lies under them.
    fn scroll_views(&mut self) -> Vec<&mut Scroll> {
        if let Some(palette) = &mut self.palette {
            return vec![&mut palette.scroll];
        }
        if let Some(rename) = &mut self.batch_rename {
            return vec![&mut rename.scroll];
        }
        if self.quick_look {
            return vec![&mut self.preview_scroll];
        }
        let columns = self.columns_open();
        let mut views = vec![&mut self.sidebar_scroll];
        if self.storage.active() {
            return views;
        }
        if !self.geometry.preview_pane.is_empty() {
            views.push(&mut self.preview_scroll);
        }
        if let Some(split) = &mut self.split {
            views.push(&mut split.other.scroll);
        }
        if columns {
            views.extend(self.columns.scrolls());
        }
        views.push(&mut self.scroll);
        views
    }

    /// Offers a pointer event to the scrollbars; whether one of them took it.
    fn scrollbars(&mut self, event: &Event) -> glaze_ui::Touch {
        use glaze_ui::Touch;
        let now = Instant::now();
        let mut seen = Touch::None;
        for view in self.scroll_views() {
            match view.pointer(event, now) {
                Touch::Taken => return Touch::Taken,
                Touch::Seen => seen = Touch::Seen,
                Touch::None => {}
            }
        }
        seen
    }

    pub fn event(&mut self, ui: &mut Ui, id: SurfaceId, event: Event) -> Result<bool> {
        if self.menu.owns(id) {
            if let Some(Outcome::Chosen(command)) = self.menu.handle(ui, id, &event) {
                self.command(command)?;
            }
            return Ok(true);
        }
        if id != self.surface.id() {
            return Ok(false);
        }
        if matches!(event, Event::Press(..) | Event::DoubleClick(..) | Event::Wheel(..)) {
            self.name_at = None;
        }
        let bars = if self.menu.is_open() || self.drag.is_some() || self.tab_drag.carry.is_some() {
            glaze_ui::Touch::None
        } else {
            self.scrollbars(&event)
        };
        if bars == glaze_ui::Touch::Taken {
            self.interaction.hover = None;
            return Ok(true);
        }
        let hit = |app: &Self, at: Point| {
            app.surface
                .shown()
                .hit_at(at)
                .filter(|h| h.enabled && h.actionable)
                .map(|h| h.id)
        };
        match event {
            Event::Release(_, Button::Middle | Button::Right) if self.picker.is_some() => {
                return Ok(false);
            }
            Event::Close => self.request_close(),
            Event::VisibilityChanged => return Ok(true),
            Event::Activated => {
                self.active_since = Instant::now();
                // Other programs delete too, and nothing watches the Recycle Bin.
                if self.in_bin() && !self.loading && !self.busy {
                    self.refresh()?;
                }
                return Ok(true);
            }
            Event::SettingChanged | Event::DpiChanged(_) => self.reload_look()?,
            Event::Key(key) => self.key(ui, key, native::Modifiers::read())?,
            Event::TextSubmit => {
                if self.palette.is_some() {
                    self.palette_key(0x0d)?;
                } else if self.batch_rename.is_some() {
                    self.batch_rename_key(
                        0x0d,
                        native::Modifiers {
                            control: false,
                            shift: false,
                            alt: false,
                        },
                    )?;
                } else {
                    self.submit()?;
                }
            }
            Event::TextChanged => {
                if self.palette.is_some() {
                    self.palette_sync_text()?;
                } else if self.batch_rename.is_some() {
                    self.batch_rename_sync_text()?;
                } else if self.field == Field::Search {
                    let text = self.search.text()?;
                    if text != self.query_text {
                        self.run_search();
                    }
                } else if matches!(self.field, Field::Rename(_)) {
                    let name = self.editor.text()?;
                    let wrong = shell::validate_name(&name).err().filter(|_| !name.is_empty());
                    self.error = wrong.map(|e| e.to_string());
                }
            }
            Event::Invoke(id) if self.picker.is_some() => {
                if let Some(AccessibilityAction::SetText(text)) =
                    self.surface.take_accessibility_action(id)
                {
                    match id {
                        NAME => {
                            if let Some(p) = &self.picker {
                                p.name.set_text(&text)?
                            }
                        }
                        ADDRESS => self
                            .backend
                            .ask_shell(move |_| Ok(Some(Reply::Picker(destination(text))))),
                        SEARCH => {
                            self.search.set_text(&text)?;
                            self.run_search();
                        }
                        _ => {}
                    }
                } else if let Some(index) = id.checked_sub(ITEM).map(|i| i as usize)
                    && let Some(entry) = self.shown.get(index)
                    && self
                        .picker
                        .as_ref()
                        .is_some_and(|p| p.mode == Mode::Folder || (p.several && !entry.directory))
                {
                    self.selection.choose(index, self.multiple(), false);
                    self.reveal(index);
                } else {
                    self.activate(ui, id)?;
                }
            }
            Event::Invoke(id) => self.activate(ui, id)?,
            Event::Focus(id) => {
                if id >= ITEM && ((id - ITEM) as usize) < self.shown.len() {
                    let index = (id - ITEM) as usize;
                    self.selection.focus = Some(index);
                    self.interaction.focus = Some(id);
                    self.interaction.focus_visible = true;
                    self.reveal(index);
                } else if self.picker.is_some() && !matches!(id, NAME | ADDRESS | SEARCH) {
                    self.interaction.focus = Some(id);
                    self.interaction.focus_visible = true;
                } else {
                    self.activate(ui, id)?;
                }
            }
            Event::Wheel(pointer, delta) => {
                self.leave_name()?;
                if let Some(pal) = &mut self.palette {
                    pal.scroll
                        .wheel(delta, self.surface.scale(), Instant::now());
                } else if let Some(br) = &mut self.batch_rename {
                    br.scroll.wheel(delta, self.surface.scale(), Instant::now());
                } else if self.storage.active() && self.storage.area.contains(pointer.at) {
                    if !self.storage.animating() {
                        if delta > 0 {
                            if let Some(id) = hit(self, pointer.at) {
                                self.storage_point(id, true)?;
                            }
                        } else {
                            self.storage_action(storage::Action::Up)?;
                        }
                    }
                } else if self.quick_look || self.geometry.preview_pane.contains(pointer.at) {
                    self.preview_scroll
                        .wheel(delta, self.surface.scale(), Instant::now());
                } else if control()
                    && !self.storage.active()
                    && !self.drive_tiles()
                    && self.preferences.view == View::Icons
                {
                    self.command(Command::IconZoom(if delta > 0 { 1 } else { -1 }))?;
                } else if self.columns_open()
                    && self
                        .columns
                        .scroll_at(pointer.at, delta, self.surface.scale())
                {
                } else if let Some(split) = &mut self.split
                    && split.other.rect.contains(pointer.at)
                {
                    split
                        .other
                        .scroll
                        .wheel(delta, self.surface.scale(), Instant::now());
                } else if pointer.at.x < self.geometry.viewport.left {
                    self.sidebar_scroll
                        .wheel(delta, self.surface.scale(), Instant::now());
                } else {
                    self.scroll
                        .wheel(delta, self.surface.scale(), Instant::now());
                }
            }
            Event::Press(pointer, Button::Left) => {
                self.menu.close();
                let target = hit(self, pointer.at);
                self.interaction.pressed = target;
                self.interaction.focus_visible = false;
                if target != Some(EDIT_FIELD) {
                    self.leave_name()?;
                }
                if self.picker.as_ref().is_some_and(|p| p.replace.is_some())
                    || self.palette.is_some()
                    || self.batch_rename.is_some()
                    || self.quick_look
                    || matches!(self.field, Field::Rename(_))
                {
                    if self.palette.is_some() && target.is_none() {
                        self.close_palette()?;
                    }
                    // Only the modal's own hits remain in the display list.
                    return Ok(true);
                } else if let Some(index) = self
                    .geometry
                    .columns
                    .iter()
                    .position(|x| (pointer.at.x - x).abs() < 5.0 * self.surface.scale())
                    && pointer.at.y >= self.geometry.viewport.top - 40.0 * self.surface.scale()
                    && pointer.at.y < self.geometry.viewport.top
                    && self.preferences.view == View::Details
                {
                    let widths = crate::view::column_widths(self, self.geometry.viewport.width());
                    // SAFETY: the separator drag stays with this live Files window.
                    unsafe {
                        SetCapture(self.surface.hwnd());
                    }
                    self.drag = Some(Drag::Column {
                        index,
                        start: pointer.at.x,
                        widths: widths.map(|v| v / self.surface.scale()),
                    });
                } else if let Some(id) = target.filter(|id| (TAB..TAB + 32).contains(id)) {
                    self.press_tab((id - TAB) as usize, pointer.at)?;
                } else if let Some(id) = target.filter(|id| *id >= crate::columns::HIT_BASE) {
                    let _ = self.column_hit(id)?;
                } else if let Some(id) = target.filter(|id| *id >= crate::pane::OTHER_ITEM) {
                    let index = (id - crate::pane::OTHER_ITEM) as usize;
                    self.swap_active_pane()?;
                    if !self.selection.items.contains(&index) || control() || shift() {
                        self.selection.choose(
                            index,
                            control() && self.multiple(),
                            shift() && self.multiple(),
                        );
                    } else {
                        self.selection.focus = Some(index);
                    }
                    self.drag = Some(Drag::Item { start: pointer.at, again: false });
                } else if self
                    .split
                    .as_ref()
                    .is_some_and(|s| s.other.rect.contains(pointer.at))
                    && target.is_none()
                {
                    self.swap_active_pane()?;
                    self.selection.clear();
                } else if let Some(id) = target.filter(|id| *id >= ITEM) {
                    self.focus(Field::None)?;
                    let index = (id - ITEM) as usize;
                    let again = self.picker.is_none()
                        && !control()
                        && !shift()
                        && self.geometry.name.is_some_and(|(i, name)| i == index && name.contains(pointer.at))
                        && self.selection.items.iter().eq([&index])
                        && self.active_since.elapsed() > Duration::from_millis(500);
                    if !self.selection.items.contains(&index) || control() || shift() {
                        self.selection.choose(
                            index,
                            control() && self.multiple(),
                            shift() && self.multiple(),
                        );
                    } else {
                        self.selection.focus = Some(index);
                    }
                    self.drag = Some(Drag::Item { start: pointer.at, again });
                } else if self.geometry.viewport.contains(pointer.at)
                    && !self.storage.active()
                    && target.is_none()
                {
                    self.focus(Field::None)?;
                    let initial = if control() {
                        self.selection.items.clone()
                    } else {
                        self.selection.clear();
                        BTreeSet::new()
                    };
                    let start = self.to_list(pointer.at);
                    if !self.multiple() {
                        return Ok(true);
                    }
                    if let Some(group) = self.geometry.list.heading_at(start.y) {
                        self.selection.focus = Some(group.start);
                        self.selection.anchor = Some(group.start);
                        self.selection.items = initial;
                        self.selection.items.extend(group);
                    } else {
                        self.drag = Some(Drag::Rubber {
                            start,
                            now: pointer.at,
                            initial,
                        });
                    }
                } else if target != Some(SEARCH)
                    && target != Some(ADDRESS)
                    && target != Some(NAME)
                {
                    self.focus(Field::None)?;
                }
            }
            Event::Move(pointer) if self.tab_drag.carry.is_some() => {
                return self.move_tab(ui, pointer.at, pointer.screen);
            }
            Event::Move(pointer) => {
                let hover = hit(self, pointer.at);
                let changed = self.interaction.hover != hover;
                self.interaction.hover = hover;
                match self.drag.as_mut() {
                    Some(Drag::Column {
                        index,
                        start,
                        widths,
                    }) => {
                        let delta = (pointer.at.x - *start) / self.surface.scale();
                        self.preferences.widths =
                            crate::view::resize_columns(*widths, *index, delta).to_vec();
                    }
                    Some(Drag::Rubber { now, .. }) => {
                        *now = pointer.at;
                        self.box_select();
                    }
                    Some(Drag::Item { start, .. })
                        if (pointer.at.x - start.x).abs() + (pointer.at.y - start.y).abs()
                            > 6.0 * self.surface.scale() =>
                    {
                        self.drag = None;
                        self.interaction.pressed = None;
                        // SAFETY: the current UI thread releases the mouse capture taken by its own surface.
                        let _ = unsafe { ReleaseCapture() };
                        let items = self.picked();
                        if self.picker.is_none() && !items.is_empty() {
                            self.pending_drag = Some(items);
                        }
                    }
                    _ => {
                        if !changed && bars == glaze_ui::Touch::None {
                            return Ok(false);
                        }
                    }
                }
            }
            Event::Release(pointer, Button::Left) if self.tab_drag.carry.is_some() => {
                self.interaction.pressed = None;
                self.drop_tab(pointer.screen)?;
            }
            Event::Release(pointer, Button::Left) => {
                let target = hit(self, pointer.at);
                let drag = self.drag.take();
                if matches!(drag, Some(Drag::Column { .. })) {
                    // SAFETY: release the header drag capture before persisting.
                    let _ = unsafe { ReleaseCapture() };
                    self.save_preferences()?;
                } else if matches!(drag, Some(Drag::Item { .. })) && !control() && !shift() {
                    if let Some(id) = target.filter(|id| *id >= crate::pane::OTHER_ITEM) {
                        let index = (id - crate::pane::OTHER_ITEM) as usize;
                        self.swap_active_pane()?;
                        if !self.selection.items.contains(&index) {
                            self.selection.choose(index, false, false);
                        } else {
                            self.selection.focus = Some(index);
                        }
                    } else if self
                        .split
                        .as_ref()
                        .is_some_and(|s| s.other.rect.contains(pointer.at))
                    {
                        self.swap_active_pane()?;
                        self.selection.clear();
                    } else if let Some(id) = target.filter(|id| *id >= ITEM) {
                        self.selection.choose((id - ITEM) as usize, false, false);
                        if matches!(drag, Some(Drag::Item { again: true, .. })) {
                            // SAFETY: reads a setting.
                            let double = unsafe { GetDoubleClickTime() };
                            self.name_at = Some(Instant::now() + Duration::from_millis(double.into()));
                        }
                    }
                } else if drag.is_none()
                    && target == self.interaction.pressed
                    && let Some(id) = target
                {
                    self.activate(ui, id)?;
                }
                self.interaction.pressed = None;
            }
            Event::Release(pointer, Button::Right) => {
                if self.palette.is_some() || self.batch_rename.is_some() || self.quick_look {
                    return Ok(false);
                }
                let target = hit(self, pointer.at);
                if matches!(self.field, Field::Rename(_)) {
                    if target == Some(EDIT_FIELD) {
                        return Ok(false);
                    }
                    self.leave_name()?;
                }
                if self.storage.active() && self.geometry.viewport.contains(pointer.at) {
                    if let Some(id) = target {
                        self.storage_point(id, false)?;
                    }
                    let origin = native::origin(self.surface.hwnd());
                    self.storage_menu(
                        ui,
                        (
                            origin.0 + pointer.at.x as i32,
                            origin.1 + pointer.at.y as i32,
                        ),
                    )?;
                    return Ok(true);
                }
                if let Some(id) = target.filter(|id| (TAB..TAB + 32).contains(id) || *id == NEW_TAB)
                {
                    let i = if id == NEW_TAB {
                        self.active_tab
                    } else {
                        (id - TAB) as usize
                    };
                    let origin = native::origin(self.surface.hwnd());
                    let at = (
                        origin.0 + pointer.at.x as i32,
                        origin.1 + pointer.at.y as i32,
                    );
                    let mut items = Vec::new();
                    if self.tabs.len() < 32 {
                        items.push(Entry::action(
                            "Duplicate tab (Ctrl+Shift+K)",
                            Command::DuplicateTab(i),
                        ));
                        if !self.closed_tabs.is_empty() {
                            items.push(Entry::action(
                                "Reopen closed tab (Ctrl+Shift+T)",
                                Command::ReopenTab,
                            ));
                        }
                    }
                    if self.tabs.len() > 1 {
                        items.push(Entry::action("Move to new window", Command::DetachTab(i)));
                    }
                    items.push(Entry::action("Close tab (Ctrl+W)", Command::CloseTab(i)));
                    self.focus(Field::None)?;
                    self.menu
                        .open(ui, items, at, screen_at(at.0, at.1), &self.theme.tokens())?;
                    return Ok(true);
                }
                if let Some(id) = target.filter(|id| *id >= crate::pane::OTHER_ITEM) {
                    let index = (id - crate::pane::OTHER_ITEM) as usize;
                    self.swap_active_pane()?;
                    if !self.selection.items.contains(&index) {
                        self.selection.choose(index, false, false);
                    } else {
                        self.selection.focus = Some(index);
                    }
                } else if self
                    .split
                    .as_ref()
                    .is_some_and(|s| s.other.rect.contains(pointer.at))
                {
                    self.swap_active_pane()?;
                    self.selection.clear();
                } else if let Some(id) = target.filter(|id| *id >= ITEM) {
                    let index = (id - ITEM) as usize;
                    if !self.selection.items.contains(&index) {
                        self.selection.choose(index, false, false);
                    } else {
                        self.selection.focus = Some(index);
                    }
                } else if self.geometry.viewport.contains(pointer.at) {
                    self.selection.clear();
                } else {
                    return Ok(false);
                }
                let origin = native::origin(self.surface.hwnd());
                self.context(
                    ui,
                    (
                        origin.0 + pointer.at.x as i32,
                        origin.1 + pointer.at.y as i32,
                    ),
                )?;
            }
            Event::Release(pointer, Button::Middle) => {
                if let Some(id) = hit(self, pointer.at) {
                    if (TAB..TAB + 32).contains(&id) {
                        self.close_tab((id - TAB) as usize)?;
                    } else if (SIDEBAR..CRUMB).contains(&id)
                        && let Some((_, path, _)) = self.sidebar.get((id - SIDEBAR) as usize)
                    {
                        self.new_tab(path.clone())?;
                    } else if (CRUMB..TAB).contains(&id)
                        && let Some(path) = self.geometry.crumbs.get((id - CRUMB) as usize)
                    {
                        self.new_tab(path.clone())?;
                    } else if id >= ITEM
                        && let Some(entry) =
                            self.shown.get((id - ITEM) as usize).filter(|e| e.directory)
                    {
                        self.new_tab(entry.path.clone())?;
                    }
                }
            }
            Event::DoubleClick(pointer, Button::Left) => {
                if self.storage.active()
                    && let Some(id) = hit(self, pointer.at)
                {
                    self.storage_point(id, true)?;
                    return Ok(true);
                }
                if let Some(id) = hit(self, pointer.at).filter(|id| *id >= crate::pane::OTHER_ITEM)
                {
                    let index = (id - crate::pane::OTHER_ITEM) as usize;
                    self.swap_active_pane()?;
                    self.selection.choose(index, false, false);
                    self.open_selection()?;
                } else if let Some(id) = hit(self, pointer.at).filter(|id| *id >= ITEM) {
                    self.selection.choose((id - ITEM) as usize, false, false);
                    self.open_selection()?;
                }
            }
            Event::Leave => {
                self.interaction.hover = None;
            }
            Event::CaptureLost => {
                self.cancel_tab_drag();
                self.drag = None;
                self.interaction.pressed = None;
            }
            Event::KeyUp(_) => return Ok(false),
            _ => {}
        }
        Ok(true)
    }

    pub fn reload_look(&mut self) -> Result<()> {
        self.theme = glaze_app::look::load(self.scheme_override);
        self.window_geometry = None;
        self.surface.set_background(glaze_app::parts::ground(self.theme.dark(), self.theme.color.surface));
        self.surface
            .set_frame(self.theme.scheme == Scheme::Dark, self.theme.color.surface);
        let field = self.field.clone();
        let search_text = self.search.text().unwrap_or_default();
        let address_text = (field == Field::Address)
            .then(|| self.address.text().ok())
            .flatten();
        let editor_text = matches!(field, Field::Rename(_))
            .then(|| self.editor.text().ok())
            .flatten();
        let previous_error = matches!(field, Field::Rename(_))
            .then(|| self.error.clone())
            .flatten();
        self.focus(Field::None)?;
        let create = || {
            TextField::new(
                self.surface.hwnd(),
                Rect::new(0.0, 0.0, 200.0, 24.0),
                false,
                self.theme.font.font(TextRole::Body).size * self.surface.scale(),
                self.theme.color.label,
            )
        };
        self.address = create()?;
        self.search = create()?;
        self.editor = create()?;
        if let Some(p) = &mut self.picker {
            let name = p.name.text()?;
            p.name = create()?;
            p.name.set_text(&name)?;
        }
        self.search.set_text(&search_text)?;
        self.focus(field)?;
        if let Some(text) = address_text {
            self.address.set_text(&text)?;
        }
        if let Some(text) = editor_text {
            self.editor.set_text(&text)?;
        }
        if let Some(error) = previous_error {
            self.error = Some(error);
        }
        if let Some(br) = &self.batch_rename {
            let active = br.active;
            self.focus_batch_field(active)?;
        } else if let Some(pal) = &self.palette {
            self.editor.set_text(&pal.query)?;
            if pal.proposal.is_none() {
                self.surface.set_text_field(Some(self.editor.clone()));
                native::field(true);
                self.editor.focus();
            }
        }
        self.rebuild_sidebar();
        Ok(())
    }

    pub fn replies(&mut self) -> Result<bool> {
        let mut changed = false;
        if let Some(service) = &self.preview_service {
            while let Ok((ticket, content)) = service.replies.try_recv() {
                if ticket == self.preview_ticket {
                    self.preview_content = Some(content);
                    let mut wrapped = self.preview_wrapped.borrow_mut();
                    wrapped.0 = 0;
                    wrapped.1.clear();
                    changed = true;
                }
            }
            if changed {
                self.place_preview_handler();
            }
        }
        let waits = self.preview_waits();
        changed |= std::mem::replace(&mut self.preview_waited, waits) != waits;
        while let Ok(reply) = self.backend.replies.try_recv() {
            match reply {
                Reply::Storage(stop, update)
                    if !stop.load(std::sync::atomic::Ordering::Relaxed) =>
                {
                    if !Arc::ptr_eq(&stop, &self.storage.stop) {
                        // Measured while another page is shown. Only the result is of use later.
                        if !matches!(update, storage::Update::Partial(_))
                            && let Some(parked) = self.storage.measured_by(&stop)
                        {
                            parked.receive(update);
                        }
                        continue;
                    }
                    // A press belongs to what was under it, so nothing moves until it ends.
                    if matches!(update, storage::Update::Partial(_))
                        && self.interaction.pressed.is_some()
                    {
                        continue;
                    }
                    let ready = matches!(update, storage::Update::Ready(_));
                    self.storage.receive(update);
                    if ready && self.storage.wants_scan() {
                        self.measure(storage::Mode::Scan)?;
                    }
                    changed = true;
                }
                Reply::Bin(action, moved, result) => {
                    self.busy = false;
                    self.storage.bin_done(action, moved, result);
                    self.cache = Default::default();
                    if !self.storage.active() {
                        self.refresh()?;
                    }
                    changed = true;
                }
                Reply::BatchRename(update) => {
                    if let Some(br) = &mut self.batch_rename {
                        br.receive(update);
                        let active = br.active;
                        let _ = self.focus_batch_field(active);
                        changed = true;
                    }
                }
                Reply::Palette(update) => {
                    if self.palette.is_some() {
                        self.palette_receive(update)?;
                        changed = true;
                    }
                }
                Reply::Index(progress) => {
                    changed |= self.index_progress != progress;
                    self.index_progress = progress;
                }
                Reply::DriveName { path, name } => {
                    self.drive_names.insert(path, Some(name));
                    self.rebuild_sidebar();
                    changed = true;
                }
                Reply::DriveSpace { path, space } => {
                    self.drive_spaces.insert(path, space);
                    changed = true;
                }
                Reply::Changed { path } => {
                    self.cache.invalidate(&path);
                    if let Some((watched, watch)) = &self.watch
                        && watched.eq_ignore_ascii_case(&path)
                    {
                        watch.acknowledge();
                    }
                    if self
                        .location
                        .as_ref()
                        .is_some_and(|location| location.path.eq_ignore_ascii_case(&path))
                    {
                        self.directory_dirty = true;
                        changed = true;
                    }
                }
                Reply::ColumnFolder { path, entries } => {
                    self.columns.store(&path, entries, &self.theme.motion);
                    changed = true;
                }
                Reply::OtherFolder {
                    epoch,
                    sort,
                    location,
                    entries,
                } => {
                    if let Some(split) = &mut self.split
                        && split.other_epoch == epoch
                    {
                        split.other.selection.remap(&split.other.shown, &entries);
                        split.other.location = Some(location);
                        split.other.sort = sort;
                        split.other.entries = entries.clone();
                        split.other.shown = entries;
                        split.other.loading = false;
                        split.other.error = None;
                        changed = true;
                    }
                }
                Reply::Folder {
                    epoch,
                    sort,
                    location,
                    entries,
                    complete,
                    elapsed_ms,
                } if epoch == self.epoch => {
                    if self.refreshing && !complete {
                        continue;
                    }
                    changed = true;
                    if location.filesystem
                        && self
                            .watch
                            .as_ref()
                            .is_none_or(|(path, _)| path != &location.path)
                    {
                        match self.backend.watch(location.path.clone()) {
                            Ok(watch) => self.watch = Some((location.path.clone(), watch)),
                            Err(error) => log::warn!("Watching {}: {error:#}", location.path),
                        }
                    }
                    if self.pending_history {
                        self.history.visit(location.path.clone());
                        self.pending_history = false;
                    }
                    if std::mem::take(&mut self.pending_order)
                        && let Some(order) = crate::order::of(&location.path)
                    {
                        self.sort = order;
                    }
                    self.set_window_title(&location.name);
                    self.drop_target
                        .destination
                        .lock()
                        .map(|mut d| *d = location.drop_path())
                        .ok();
                    self.drop_target
                        .enabled
                        .store(!self.busy, std::sync::atomic::Ordering::Relaxed);

                    if location.is_this_pc() {
                        for entry in entries.iter().filter(|e| shell::drive_root(&e.path)) {
                            if let Some((name, _, _)) = self
                                .sidebar
                                .iter_mut()
                                .find(|(_, path, _)| path.eq_ignore_ascii_case(&entry.path))
                            {
                                name.clone_from(&entry.name);
                            }
                        }
                    }
                    self.location = Some(location);
                    if let Some(location) = &self.location {
                        self.tabs[self.active_tab].path = location.path.clone();
                        self.tabs[self.active_tab].location = Some(location.clone());
                    }
                    self.loading = !complete;
                    if complete {
                        if let Some(location) = &self.location
                            && location.filesystem
                            && self.picker.is_none()
                            && !self.headless
                            && self.preferences.record_recent(&location.path)
                        {
                            let _ = self.preferences.save();
                        }
                        self.save_session_best_effort();
                        self.refreshing = false;
                    }
                    self.elapsed_ms = elapsed_ms;
                    self.entries = entries.clone();
                    if sort != self.sort {
                        if self.query_text.is_empty() {
                            self.query = self.backend.sort(
                                self.entries.clone(),
                                self.sort,
                                self.sizes.clone(),
                            );
                        } else {
                            self.query = self.search_again();
                        }
                    } else {
                        if complete {
                            self.remember_folder();
                        }
                        if self.query_text.is_empty() {
                            self.query = self.backend.cancel_query();
                            self.replace_shown(entries)?;
                            if complete || self.picker.is_none() {
                                let want = self.columns.pending_select.take();
                                self.asked.extend(want.map(|path| (path, false)));
                                self.show_asked();
                            }
                            if complete && !self.busy {
                                self.asked.clear();
                                self.name_next = None;
                            }
                            self.sync_columns();
                        } else {
                            self.query = self.search_again();
                        }
                    }
                    if complete {
                        log::info!("folder: {} entries in {elapsed_ms} ms", self.entries.len());
                    } else {
                        log::info!(
                            "folder first page: {} entries in {elapsed_ms} ms",
                            self.entries.len()
                        );
                    }
                }
                Reply::Search {
                    epoch,
                    query,
                    entries,
                    indexed,
                    notice,
                } if epoch == self.epoch && query == self.query => {
                    self.search_notice = notice;
                    changed = true;
                    if self.shown != entries {
                        self.replace_shown(entries.clone())?;
                    }
                    if !self.asked.is_empty() && !self.busy {
                        self.show_asked();
                    }
                    self.indexed = indexed;
                    if self.query_text.is_empty() {
                        self.entries = entries;
                        self.remember_folder();
                    }
                }
                Reply::Sizes { epoch, sizes } if epoch == self.epoch => {
                    changed = true;
                    self.sizes = sizes;
                    if self.sort.column == Column::Size || self.sort.group == Some(Column::Size) {
                        if self.query_text.is_empty() {
                            self.query = self.backend.sort(
                                self.entries.clone(),
                                self.sort,
                                self.sizes.clone(),
                            );
                        } else {
                            self.query = self.search_again();
                        }
                    } else {
                        self.remember_folder();
                    }
                }
                Reply::TransferProgress(snap) => {
                    if let Some(card) = self.transfers.iter_mut().find(|c| c.id == snap.id) {
                        card.verb = snap.verb;
                        if !snap.item.is_empty() {
                            card.item = snap.item;
                        }
                        if !snap.from.is_empty() {
                            card.from = snap.from;
                        }
                        if !snap.to.is_empty() {
                            card.to = snap.to;
                        }
                        card.done_bytes = snap.done_bytes;
                        card.total_bytes = snap.total_bytes;
                        card.done_items = snap.done_items;
                        card.total_items = snap.total_items;
                        card.speed_bps = snap.speed_bps;
                        changed = true;
                    }
                }
                Reply::TransferDone(id, result, back) => {
                    changed = true;
                    let undoable = back.is_some();
                    self.done(back, false);
                    if let Some(pos) = self.transfers.iter().position(|c| c.id == id) {
                        let card = self.transfers.remove(pos);
                        for dir in card.dirs {
                            self.cache.invalidate(&dir);
                        }
                    }
                    if let Some(location) = &self.location {
                        self.cache.invalidate(&location.path);
                    }
                    if self.loading {
                        self.directory_dirty = true;
                    } else {
                        self.refresh()?;
                    }
                    if self.split.is_some() {
                        self.refresh_other_pane();
                    }
                    match result {
                        Ok(()) if undoable => self.status = "Done. Ctrl+Z takes it back".into(),
                        Ok(()) => self.status = "Operation complete".into(),
                        Err(error) => {
                            glaze_desktop::health::shown(&error);
                            self.status = error;
                        }
                    }
                }
                Reply::Places(places) if !self.headless => {
                    self.places = places;
                    self.rebuild_sidebar();
                    changed = true;
                }
                Reply::Operation(result, back) => {
                    changed = true;
                    self.done(back, self.undoing);
                    self.complete_operation(result)?;
                }
                Reply::Paste(operation) => {
                    changed = true;
                    if self.busy {
                        self.status = "An operation is already running".into();
                    } else {
                        self.operation(operation)?;
                    }
                }
                Reply::Made(path) => {
                    changed = true;
                    if self.location.as_ref().is_some_and(|l| Path::new(&path).parent() == Some(Path::new(&l.path))) {
                        self.columns.pending_select = Some(path);
                        self.refresh()?;
                    }
                    self.status = "Pasted as a new file. F2 renames it".into();
                }
                Reply::Show(asked) => {
                    changed = true;
                    self.asked.push(asked);
                    if !self.query_text.is_empty() {
                        self.navigate(self.tabs[self.active_tab].path.clone(), false)?;
                    }
                    // Perhaps so new that it isn't listed yet.
                    if !self.loading && !self.show_asked() {
                        self.refresh()?;
                    }
                }
                Reply::ShellMenu(done) => {
                    changed = true;
                    self.shell_menu = false;
                    if let Err(message) = done {
                        self.fail(message);
                    }
                    self.refresh()?;
                }
                Reply::Picker(update) => {
                    changed = true;
                    self.pick_update(update)?;
                }
                Reply::Failed(message) => {
                    changed = true;
                    self.fail(message);
                }
                Reply::Error { epoch, message } if epoch == self.epoch => {
                    changed = true;
                    let was_refreshing = self.refreshing;
                    self.loading = false;
                    self.refreshing = false;
                    self.pending_history = false;
                    self.fail(message);
                    let failed_path = self.tabs[self.active_tab].path.clone();
                    self.cache.invalidate(&failed_path);
                    if was_refreshing {
                        self.location = None;
                        self.tabs[self.active_tab].location = None;
                        self.entries = Arc::default();
                        self.replace_shown(Arc::default())?;
                        self.sizes.clear();
                        self.drop_target
                            .enabled
                            .store(false, std::sync::atomic::Ordering::Relaxed);
                        self.drop_target
                            .destination
                            .lock()
                            .map(|mut d| *d = None)
                            .ok();
                    }
                }
                _ => {}
            }
        }
        while let Ok(reply) = self.backend.image_replies.try_recv() {
            if reply.epoch != self.epoch {
                continue;
            }
            changed = true;
            self.decorations.receive(reply.key, reply.decoration);
        }
        while let Ok(operation) = self.drop_target.requests.try_recv() {
            if self.picker.is_some() {
                if let Operation::Copy { paths, .. } = operation
                    && let Some(path) = paths.into_iter().next()
                {
                    self.backend
                        .ask_shell(move |_| Ok(Some(Reply::Picker(destination(path)))));
                }
            } else {
                self.operation(operation)?;
            }
            changed = true;
        }
        if self.directory_dirty && !self.loading && !self.busy {
            self.refresh()?;
            changed = true;
        }
        Ok(changed)
    }

    pub fn icon_size(&self) -> i32 {
        let dip = if self.drive_tiles() {
            32.0
        } else if self.preferences.view == View::Icons {
            self.preferences.icon_size.clamp(32, 256) as f32
        } else if self.preferences.density == crate::model::Density::Compact {
            16.0
        } else {
            20.0
        };
        (dip * self.surface.scale()).round().min(384.0) as i32
    }

    /// Where a drop goes to a folder other than the open one.
    fn drop_regions(&self, hits: &[glaze_ui::Hit]) -> Vec<transfer::DropRegion> {
        use transfer::Opens;
        let archive = self.in_archive();
        let takes = |entry: &FileEntry| {
            entry.directory && entry.from.is_none() && Path::new(&entry.path).is_absolute()
        };
        let region = |rect: Rect, path: String| transfer::DropRegion {
            rect,
            path,
            opens: Opens::Folder,
        };
        let mut regions = self
            .geometry
            .rows
            .iter()
            .filter_map(|(index, rect)| {
                self.shown
                    .get(*index)
                    .filter(|e| !archive && takes(e))
                    .map(|e| region(*rect, e.path.clone()))
            })
            .collect::<Vec<_>>();
        for hit in hits {
            let (path, opens) = match hit.id {
                id @ SIDEBAR..CRUMB => (
                    self.sidebar
                        .get((id - SIDEBAR) as usize)
                        .map(|(_, path, _)| path),
                    Opens::Folder,
                ),
                id @ CRUMB..TAB => (
                    self.geometry.crumbs.get((id - CRUMB) as usize),
                    Opens::Folder,
                ),
                id @ TAB..TAB_CLOSE => {
                    let index = (id - TAB) as usize;
                    (self.tabs.get(index).map(|t| &t.path), Opens::Tab(index))
                }
                _ => continue,
            };
            let open = self.location.as_ref().map(|l| l.path.as_str());
            if let Some(path) =
                path.filter(|path| Path::new(path).is_absolute() || trash::is(path))
            {
                regions.push(transfer::DropRegion {
                    rect: hit.rect,
                    path: path.clone(),
                    opens: if open == Some(path) || trash::is(path) && self.in_bin() {
                        Opens::Nothing
                    } else {
                        opens
                    },
                });
            }
        }
        if let Some(split) = &self.split {
            for (index, rect) in &split.other.rows {
                if let Some(e) = split
                    .other
                    .shown
                    .get(*index)
                    .filter(|e| takes(e))
                {
                    regions.push(region(*rect, e.path.clone()));
                }
            }
            if let Some(path) = split.other.location.as_ref().and_then(Location::drop_path)
                && !split.other.rect.is_empty()
            {
                regions.push(transfer::DropRegion {
                    rect: split.other.rect,
                    path,
                    opens: Opens::Nothing,
                });
            }
        }
        regions
    }

    pub fn request_images(&mut self) {
        if self.picker.is_some() {
            if let Ok(mut d) = self.drop_target.destination.lock() {
                *d = Some(RECENT.into())
            }
        }
        let regions = if self.picker.is_some() {
            Vec::new()
        } else {
            self.drop_regions(&self.surface.shown().hits)
        };
        if let Ok(mut targets) = self.drop_target.regions.lock() {
            *targets = regions;
        }
        let size = self.icon_size();
        let thumbnail = self.preferences.view == View::Icons && !self.drive_tiles();
        let rows = self
            .geometry
            .rows
            .iter()
            .filter_map(|(index, _)| self.shown.get(*index));
        if !self.in_archive() {
            self.decorations.request(rows, size, |path| self.backend.image(path, size, thumbnail));
        }
        if let Some(split) = &self.split {
            let other_size = (if split.other.drive_tiles() {
                32.0
            } else if split.other.view == View::Icons {
                self.preferences.icon_size.clamp(32, 256) as f32
            } else if self.preferences.density == crate::model::Density::Compact {
                16.0
            } else {
                20.0
            } * self.surface.scale())
            .round()
            .min(384.0) as i32;
            let other_thumb = split.other.view == View::Icons && !split.other.drive_tiles();
            let other_rows = split
                .other
                .rows
                .iter()
                .filter_map(|(index, _)| split.other.shown.get(*index));
            if !split.other.location.as_ref().is_some_and(Location::in_archive) {
                self.decorations.request(other_rows, other_size, |path| {
                    self.backend.image(path, other_size, other_thumb)
                });
            }
        }
    }

    pub fn tick(&mut self) -> (bool, Option<Duration>) {
        if self.name_at.is_some_and(|at| at <= Instant::now()) {
            self.name_at = None;
            // SAFETY: asks which window has the keys.
            let ours = unsafe { GetForegroundWindow() } == self.surface.hwnd();
            if ours && let Err(error) = self.command(Command::Rename) {
                self.fail(format!("{error:#}"));
            }
            return (ours, Some(Duration::ZERO));
        }
        let boxed = self.box_scroll(Instant::now());
        let a = self.scroll.tick(Instant::now());
        if a.0 {
            // The wheel moves the list under a selection box too.
            self.box_select();
        }
        let b = self.sidebar_scroll.tick(Instant::now());
        let c = self.preview_scroll.tick(Instant::now());
        let d = self
            .batch_rename
            .as_mut()
            .map_or((false, None), |b| b.scroll.tick(Instant::now()));
        let e = self
            .palette
            .as_mut()
            .map_or((false, None), |p| p.scroll.tick(Instant::now()));
        let f_tick = self
            .split
            .as_mut()
            .map_or((false, None), |s| s.other.scroll.tick(Instant::now()));
        let g_tick = self.columns.tick();
        let tabs = self.tick_tabs(Instant::now());
        let next = match (a.1, b.1) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        if self.storage.animating() {
            return (true, Some(Duration::from_millis(16)));
        }
        let next = next
            .into_iter()
            .chain(c.1)
            .chain(d.1)
            .chain(e.1)
            .chain(f_tick.1)
            .chain(g_tick.1)
            .chain(self.name_at)
            .min();
        let next = next
            .map(|at| at.saturating_duration_since(Instant::now()))
            .into_iter()
            .chain(tabs.1)
            .min();
        (
            boxed || tabs.0 || a.0 || b.0 || c.0 || d.0 || e.0 || f_tick.0 || g_tick.0,
            if boxed {
                Some(next.map_or(Duration::from_millis(16), |n| {
                    n.min(Duration::from_millis(16))
                }))
            } else {
                next
            },
        )
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.backdrop.close(self.surface.hwnd());
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(super) struct OleGuard;
    impl OleGuard {
        pub(super) fn init() -> Self {
            // SAFETY: this test thread initializes OLE once and balances it in Drop after app drop.
            unsafe {
                windows::Win32::System::Ole::OleInitialize(None).unwrap();
            }
            Self
        }
    }
    impl Drop for OleGuard {
        fn drop(&mut self) {
            // SAFETY: balances the successful OleInitialize on this test thread.
            unsafe {
                windows::Win32::System::Ole::OleUninitialize();
            }
        }
    }

    #[test]
    fn storage_recycle_requires_review() -> Result<()> {
        let _ole = OleGuard::init();
        let mut app = App::new(
            std::env::temp_dir().to_string_lossy().into_owned(),
            Some(Scheme::Dark),
        )?;
        app.storage = storage::fixture(8, 0);
        assert!(!app.storage.working);
        assert!(!app.busy);
        // Without opening Review, Action::Recycle must be ignored.
        app.storage_action(storage::Action::Recycle)?;
        assert!(!app.storage.working);
        assert!(!app.busy);
        Ok(())
    }

    /// Carries on until the workers have answered.
    fn wait(app: &mut App, done: impl Fn(&App) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !done(app) {
            let shows = || app.shown.iter().map(|entry| entry.name.as_str()).collect::<Vec<_>>();
            assert!(Instant::now() < end, "no answer in time: {} {:?} {:?}", app.status, shows(), app.selected_paths());
            std::thread::sleep(Duration::from_millis(5));
            app.replies().unwrap();
        }
    }

    #[test]
    fn create_makes_the_folder_and_a_folder_keeps_the_order_chosen_for_it() -> Result<()> {
        let _ole = OleGuard::init();
        let root = std::env::temp_dir().join(format!("glaze-files-order-{}", std::process::id()));
        std::fs::create_dir_all(root.join("inside"))?;
        for (name, days) in [("a.txt", 1), ("b.txt", 3), ("c.txt", 2)] {
            let file = std::fs::File::create(root.join(name))?;
            let day = Duration::from_secs(86_400);
            file.set_modified(std::time::UNIX_EPOCH + day * 20_000 + day * days)?;
        }
        let path = root.to_string_lossy().into_owned();
        let names = |app: &App| -> String {
            let files = app.shown.iter().filter(|entry| !entry.directory);
            files.filter_map(|entry| entry.name.chars().next()).collect()
        };
        let mut ui = Ui::new()?;
        crate::order::remember(&path, Sort::default())?;
        let mut app = App::new(path.clone(), Some(Scheme::Dark))?;
        wait(&mut app, |app| !app.loading);
        assert_eq!(names(&app), "abc");

        // It is made at once, and its name is typed over where it stands.
        app.command(Command::NewFolder)?;
        let made = root.join("New folder");
        let naming = |app: &App, path: &Path| matches!(&app.field, Field::Rename(at) if Path::new(at) == path);
        wait(&mut app, |app| naming(app, &made));
        assert!(made.is_dir());
        crate::view::draw(&mut app, &mut ui)?;
        assert!(!app.geometry.edit.is_empty() && app.geometry.viewport.contains(app.geometry.edit.center()));
        let id = app.surface.id();
        app.editor.set_text("Tri?p")?;
        app.event(&mut ui, id, Event::TextChanged)?;
        app.event(&mut ui, id, Event::TextSubmit)?;
        assert!(app.error.is_some() && naming(&app, &made));
        app.editor.set_text("Trip")?;
        app.event(&mut ui, id, Event::TextSubmit)?;
        let chosen = |app: &App, name: &str| app.selected_paths() == [root.join(name).to_string_lossy()];
        wait(&mut app, |app| !app.busy && chosen(app, "Trip"));
        assert!(root.join("Trip").is_dir() && !made.exists(), "{}", app.status);

        // Tab keeps a name and goes on to the next one; Esc leaves it as it was.
        app.command(Command::Rename)?;
        app.editor.set_text("Trips")?;
        app.key(&mut ui, 0x09, Default::default())?;
        wait(&mut app, |app| naming(app, &root.join("a.txt")) && !app.busy);
        assert!(root.join("Trips").is_dir());
        app.editor.set_text("z.txt")?;
        app.key(&mut ui, 0x1b, Default::default())?;
        assert!(app.field == Field::None && root.join("a.txt").exists());

        // The first click on a date puts the newest on top.
        app.command(Command::SortBy(Column::Modified))?;
        wait(&mut app, |app| names(app) == "bca");
        let newest = app.sort;
        // A folder without an order of its own follows the one chosen last, and one with an order
        // keeps it.
        app.navigate(root.join("inside").to_string_lossy().into_owned(), true)?;
        wait(&mut app, |app| !app.loading);
        assert_eq!(app.sort, newest);
        app.command(Command::SortBy(Column::Name))?;
        app.navigate(path.clone(), true)?;
        wait(&mut app, |app| !app.loading);
        assert_eq!(names(&app), "bca");
        drop(app);
        let mut app = App::new(path, Some(Scheme::Dark))?;
        wait(&mut app, |app| !app.loading);
        assert_eq!(names(&app), "bca");
        drop(app);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn searching_this_pc_uses_file_rows_and_preview_follows_the_selected_path() {
        let _ole = OleGuard::init();
        let mut app = App::new(
            std::env::temp_dir().to_string_lossy().into_owned(),
            Some(Scheme::Dark),
        )
        .unwrap();
        app.tabs[0].path = "shell:MyComputerFolder".into();
        assert!(app.drive_tiles());
        app.query_text = "budget".into();
        assert!(!app.drive_tiles());
        app.shown = Arc::new(
            ["budget.txt", "budget.csv"]
                .map(|name| FileEntry {
                    name: name.into(),
                    path: name.into(),
                    directory: false,
                    kind: "File".into(),
                    size: None,
                    hidden: false,
                    modified: 0,
                    from: None,
                })
                .to_vec(),
        );
        app.selection.choose(0, false, false);
        app.selection.focus = Some(1);
        assert_eq!(app.preview_entry().unwrap().name, "budget.txt");
        app.selection.choose(1, true, false);
        assert!(app.preview_entry().is_none());
        app.quick_look = true;
        assert_eq!(app.preview_entry().unwrap().name, "budget.csv");
    }

    #[test]
    #[ignore = "writes inspection PNGs to GLAZE_FILES_RENDER_DIR"]
    fn render_batch_rename() -> Result<()> {
        let _ole = OleGuard::init();
        let output = std::path::PathBuf::from(std::env::var("GLAZE_FILES_RENDER_DIR")?);
        std::fs::create_dir_all(&output)?;
        let mut ui = Ui::new()?;
        let mut app = App::new(output.to_string_lossy().into_owned(), Some(Scheme::Dark))?;
        let root = r"C:\Users\Alex\Photos";
        app.tabs = vec![crate::tabs::Tab::new(root.into())];
        app.active_tab = 0;
        app.location = Some(Location {
            path: root.into(),
            name: "Photos".into(),
            parent: Some(r"C:\Users\Alex".into()),
            filesystem: true,
        });
        app.loading = false;
        let entries: Vec<FileEntry> = [
            "IMG_0041.JPG",
            "IMG_0042.JPG",
            "IMG_0043.JPG",
            "IMG_0044.JPG",
            "IMG_0045.JPG",
            "Notes.txt",
        ]
        .into_iter()
        .map(|name| FileEntry {
            path: format!(r"{root}\{name}"),
            name: name.into(),
            directory: false,
            size: Some(crate::model::Size::Exact(2_400_000)),
            modified: 134100000000000000,
            kind: "JPEG image".into(),
            hidden: false,
            from: None,
        })
        .collect();
        app.entries = Arc::new(entries.clone());
        app.shown = app.entries.clone();
        for i in 0..5 {
            app.selection.items.insert(i);
        }
        app.open_batch_rename()?;
        if let Some(br) = &mut app.batch_rename {
            br.rules.find = "IMG_".into();
            br.rules.replace = "Coast_".into();
            br.rules.number = true;
            br.rules.start = 1;
            br.rules.pad = 2;
            br.rules.date = crate::batch_rename::DateMode::Prefix;
            br.rules.case = crate::batch_rename::CaseMode::Lower;
            br.provider = Some("Claude");
        }
        for (file, scheme, width, height, s, conflict) in [
            ("batch-rename-dark", Scheme::Dark, 1280., 800., 1., false),
            (
                "batch-rename-light-conflict",
                Scheme::Light,
                1280.,
                800.,
                1.,
                true,
            ),
            ("batch-rename-narrow", Scheme::Dark, 820., 720., 1., false),
        ] {
            app.theme = Theme::new(Style::Liquid, scheme, glaze_ui::theme::SYSTEM_BLUE);
            app.editor = TextField::new(
                app.surface.hwnd(),
                Rect::new(0.0, 0.0, 200.0, 24.0),
                false,
                app.theme.font.font(TextRole::Body).size * s,
                app.theme.color.label,
            )?;
            if let Some(br) = &mut app.batch_rename {
                if conflict {
                    br.rules.find = "IMG_0041".into();
                    br.rules.replace = "Notes".into();
                    br.rules.number = false;
                    br.rules.date = crate::batch_rename::DateMode::None;
                    br.rules.extension = "txt".into();
                } else {
                    br.rules.find = "IMG_".into();
                    br.rules.replace = "Coast_".into();
                    br.rules.number = true;
                    br.rules.date = crate::batch_rename::DateMode::Prefix;
                    br.rules.extension.clear();
                }
                let text = br.rules.find.clone();
                app.editor.set_text(&text)?;
            }
            let (w, h) = ((width * s) as u32, (height * s) as u32);
            let list = crate::view::compose_scaled(&mut app, &mut ui, (w, h), 12. * s, false, s);
            let image = glaze_ui::render(&mut ui, &list, w, h)?;
            glaze_ui::golden::write(&image, &output.join(format!("{file}.png")))?;
        }
        Ok(())
    }

    #[test]
    #[ignore = "writes inspection PNGs to GLAZE_FILES_RENDER_DIR"]
    fn render_palette() -> Result<()> {
        let _ole = OleGuard::init();
        let output = std::path::PathBuf::from(std::env::var("GLAZE_FILES_RENDER_DIR")?);
        std::fs::create_dir_all(&output)?;
        let mut ui = Ui::new()?;
        let mut app = App::new(output.to_string_lossy().into_owned(), Some(Scheme::Dark))?;
        let root = r"C:\Users\Alex\Photos";
        app.tabs = vec![
            crate::tabs::Tab::new(root.into()),
            crate::tabs::Tab::new(r"D:\Projects\Studio".into()),
            crate::tabs::Tab::new(r"storage:C:\".into()),
        ];
        app.active_tab = 0;
        app.preferences.pins = vec![r"D:\Projects\Studio".into()];
        app.preferences.recent = vec![r"C:\Users\Alex\Downloads".into(), r"D:\Archive".into()];
        app.location = Some(Location {
            path: root.into(),
            name: "Photos".into(),
            parent: Some(r"C:\Users\Alex".into()),
            filesystem: true,
        });
        app.loading = false;
        app.open_palette()?;
        for (file, scheme, mode) in [
            ("palette-dark", Scheme::Dark, 0),
            ("palette-ask-light", Scheme::Light, 1),
            ("palette-move-preview-dark", Scheme::Dark, 2),
        ] {
            app.theme = Theme::new(Style::Liquid, scheme, glaze_ui::theme::SYSTEM_BLUE);
            app.editor = TextField::new(
                app.surface.hwnd(),
                Rect::new(0.0, 0.0, 200.0, 24.0),
                false,
                app.theme.font.font(TextRole::Body).size,
                app.theme.color.label,
            )?;
            if let Some(pal) = &mut app.palette {
                pal.provider = Some("Claude");
                pal.proposal = None;
                match mode {
                    0 => {
                        pal.query.clear();
                        pal.highlighted = 0;
                        app.editor.set_text("")?;
                    }
                    1 => {
                        pal.query = "sort these photos by month".into();
                        app.editor.set_text(&pal.query)?;
                    }
                    _ => {
                        pal.proposal = Some(crate::palette::Proposal::Move {
                            summary: "Group 4 photos into monthly folders".into(),
                            folder: root.into(),
                            moves: vec![
                                (
                                    format!(r"{root}\IMG_001.JPG"),
                                    "IMG_001.JPG".into(),
                                    "2026-05".into(),
                                ),
                                (
                                    format!(r"{root}\IMG_002.JPG"),
                                    "IMG_002.JPG".into(),
                                    "2026-05".into(),
                                ),
                                (
                                    format!(r"{root}\IMG_003.JPG"),
                                    "IMG_003.JPG".into(),
                                    "2026-06".into(),
                                ),
                                (
                                    format!(r"{root}\IMG_004.JPG"),
                                    "IMG_004.JPG".into(),
                                    "2026-06".into(),
                                ),
                            ],
                            skipped: 0,
                        });
                    }
                }
            }
            let (w, h) = (1280u32, 800u32);
            let list = crate::view::compose_scaled(&mut app, &mut ui, (w, h), 12.0, false, 1.0);
            let image = glaze_ui::render(&mut ui, &list, w, h)?;
            glaze_ui::golden::write(&image, &output.join(format!("{file}.png")))?;
        }
        Ok(())
    }

    #[test]
    #[ignore = "writes inspection PNGs to GLAZE_FILES_RENDER_DIR"]
    fn render_split_pane() -> Result<()> {
        let _ole = OleGuard::init();
        let output = std::path::PathBuf::from(std::env::var("GLAZE_FILES_RENDER_DIR")?);
        std::fs::create_dir_all(&output)?;
        let mut ui = Ui::new()?;
        let mut app = App::new(output.to_string_lossy().into_owned(), Some(Scheme::Dark))?;
        let left_root = r"C:\Users\Alex\Projects";
        let right_root = r"D:\Archive\Exports";
        app.tabs = vec![crate::tabs::Tab::new(left_root.into())];
        app.active_tab = 0;
        app.location = Some(Location {
            path: left_root.into(),
            name: "Projects".into(),
            parent: Some(r"C:\Users\Alex".into()),
            filesystem: true,
        });
        app.loading = false;
        app.preferences.preview = false;
        let mk = |root: &str, items: &[(&str, bool, u64)]| -> Arc<Vec<FileEntry>> {
            Arc::new(
                items
                    .iter()
                    .map(|(n, dir, sz)| FileEntry {
                        path: format!(r"{root}\{n}"),
                        name: (*n).into(),
                        directory: *dir,
                        size: (!dir).then_some(crate::model::Size::Exact(*sz)),
                        modified: 134100000000000000,
                        kind: if *dir { "Folder" } else { "File" }.into(),
                        hidden: false,
                        from: None,
                    })
                    .collect(),
            )
        };
        app.shown = mk(
            left_root,
            &[
                ("Design", true, 0),
                ("Notes", true, 0),
                ("Roadmap.md", false, 18_400),
                ("Spec.pdf", false, 420_000),
                ("Budget.xlsx", false, 95_000),
            ],
        );
        app.entries = app.shown.clone();
        app.selection.choose(2, false, false);
        app.toggle_split()?;
        if let Some(split) = &mut app.split {
            split.other.path = right_root.into();
            split.other.location = Some(Location {
                path: right_root.into(),
                name: "Exports".into(),
                parent: Some(r"D:\Archive".into()),
                filesystem: true,
            });
            split.other.view = View::Icons;
            split.other.shown = mk(
                right_root,
                &[
                    ("2026-Q1", true, 0),
                    ("2026-Q2", true, 0),
                    ("North coast.mov", false, 780_000_000),
                    ("Cover.png", false, 4_200_000),
                    ("Release.zip", false, 64_000_000),
                ],
            );
            split.other.entries = split.other.shown.clone();
        }
        for (file, scheme, width, height) in [
            ("split-pane-dark", Scheme::Dark, 1280., 800.),
            ("split-pane-light", Scheme::Light, 1280., 800.),
        ] {
            app.theme = Theme::new(Style::Liquid, scheme, glaze_ui::theme::SYSTEM_BLUE);
            let (w, h) = (width as u32, height as u32);
            let list = crate::view::compose_scaled(&mut app, &mut ui, (w, h), 12.0, false, 1.0);
            assert!(list.hits.iter().any(|h| h.id >= crate::pane::OTHER_ITEM));
            assert!(
                list.hits
                    .iter()
                    .any(|h| (ITEM..crate::pane::OTHER_ITEM).contains(&h.id))
            );
            let image = glaze_ui::render(&mut ui, &list, w, h)?;
            glaze_ui::golden::write(&image, &output.join(format!("{file}.png")))?;
        }
        Ok(())
    }

    /// Exercise the production layout without presenting a window or saving a session.
    #[test]
    #[ignore = "writes inspection PNGs to GLAZE_FILES_RENDER_DIR"]
    fn render_storage() -> Result<()> {
        let _ole = OleGuard::init();
        let output = std::path::PathBuf::from(std::env::var("GLAZE_FILES_RENDER_DIR")?);
        std::fs::create_dir_all(&output)?;
        let mut ui = Ui::new()?;
        let mut app = App::new(output.to_string_lossy().into_owned(), Some(Scheme::Dark))?;
        app.sidebar = [
            ("Home", "shell:profile", Icon::Home),
            ("Desktop", "shell:Desktop", Icon::Desktop),
            ("Downloads", "shell:Downloads", Icon::Download),
            ("Documents", "shell:Personal", Icon::File),
            ("Pictures", "shell:My Pictures", Icon::Photo),
            ("Music", "shell:My Music", Icon::Music),
            ("Videos", "shell:My Video", Icon::Video),
            ("Storage", r"storage:C:\", storage::SYMBOL),
            ("This PC", "shell:MyComputerFolder", crate::tabs::COMPUTER),
            ("Studio (C:)", r"C:\", crate::tabs::DRIVE),
        ]
        .map(|(n, p, i)| (n.into(), p.into(), i))
        .into();
        app.tabs = vec![
            crate::tabs::Tab::new("shell:MyComputerFolder".into()),
            crate::tabs::Tab::new(r"storage:C:\".into()),
        ];
        app.active_tab = 1;
        app.location = Some(storage::location(r"C:\"));
        app.loading = false;
        for (file, scheme, width, height, s, count, page, show_list) in [
            (
                "storage-dark-1280x800",
                Scheme::Dark,
                1280.,
                800.,
                1.,
                8,
                0,
                false,
            ),
            (
                "storage-light-1280x800",
                Scheme::Light,
                1280.,
                800.,
                1.,
                8,
                1,
                false,
            ),
            (
                "storage-dark-1600x1000",
                Scheme::Dark,
                1600.,
                1000.,
                1.5,
                8,
                4,
                false,
            ),
            (
                "storage-light-1600x1000",
                Scheme::Light,
                1600.,
                1000.,
                1.5,
                8,
                2,
                false,
            ),
            (
                "storage-narrow-820-dark",
                Scheme::Dark,
                820.,
                720.,
                1.,
                8,
                0,
                false,
            ),
            (
                "storage-narrow-820-light",
                Scheme::Light,
                820.,
                720.,
                1.,
                8,
                1,
                true,
            ),
            (
                "storage-review-dark",
                Scheme::Dark,
                1280.,
                800.,
                1.,
                8,
                3,
                false,
            ),
            (
                "storage-empty-dark",
                Scheme::Dark,
                820.,
                720.,
                1.5,
                0,
                0,
                false,
            ),
            (
                "storage-single-light",
                Scheme::Light,
                1120.,
                720.,
                1.,
                1,
                2,
                false,
            ),
        ] {
            app.theme = Theme::new(Style::Liquid, scheme, glaze_ui::theme::SYSTEM_BLUE);
            app.storage = storage::fixture(count, page);
            app.storage.show_list = show_list;
            let (w, h) = ((width * s) as u32, (height * s) as u32);
            let list = crate::view::compose_scaled(&mut app, &mut ui, (w, h), 12. * s, false, s);
            assert!(list.hits.iter().any(|h| h.id >= storage::BASE));
            let image = glaze_ui::render(&mut ui, &list, w, h)?;
            glaze_ui::golden::write(&image, &output.join(format!("{file}.png")))?;
        }
        Ok(())
    }

    /// The page at the first updates of a real scan of GLAZE_FILES_SCAN.
    #[test]
    #[ignore = "reads GLAZE_FILES_SCAN and writes PNGs to GLAZE_FILES_RENDER_DIR"]
    fn render_a_running_scan() -> Result<()> {
        let _ole = OleGuard::init();
        let output = std::path::PathBuf::from(std::env::var("GLAZE_FILES_RENDER_DIR")?);
        let root = std::env::var("GLAZE_FILES_SCAN")?;
        let mut ui = Ui::new()?;
        let mut app = App::new(output.to_string_lossy().into_owned(), Some(Scheme::Dark))?;
        app.tabs = vec![crate::tabs::Tab::new(storage::address(&root))];
        app.location = Some(storage::location(&root));
        app.loading = false;
        app.theme = Theme::new(Style::Liquid, Scheme::Dark, glaze_ui::theme::SYSTEM_BLUE);
        app.storage.root = root.clone();
        app.storage.measuring = true;
        let (out, updates) = std::sync::mpsc::channel();
        let stop = app.storage.stop.clone();
        let started = Instant::now();
        std::thread::spawn(move || {
            storage::data::measure(&root, storage::Mode::Scan, &stop, &|u| drop(out.send(u)))
        });
        let mut shots = 0;
        for update in updates {
            let shown = matches!(update, storage::Update::Partial(_));
            app.storage.receive(update);
            if !shown {
                continue;
            }
            println!("update {shots} after {:?}", started.elapsed());
            std::thread::sleep(Duration::from_millis(if shots == 1 { 60 } else { 300 }));
            let list = crate::view::compose_scaled(&mut app, &mut ui, (1280, 800), 12., false, 1.);
            let image = glaze_ui::render(&mut ui, &list, 1280, 800)?;
            glaze_ui::golden::write(&image, &output.join(format!("scan-{shots}.png")))?;
            shots += 1;
            if shots == 4 {
                break;
            }
        }
        app.storage.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        anyhow::ensure!(shots > 1, "the scan was over before it showed anything");
        Ok(())
    }

    #[test]
    #[ignore = "writes inspection PNGs to GLAZE_FILES_RENDER_DIR"]
    fn render_files_views() -> Result<()> {
        use crate::{preview::Content, tabs::Tab};
        let _ole = OleGuard::init();
        let output = std::path::PathBuf::from(std::env::var("GLAZE_FILES_RENDER_DIR")?);
        std::fs::create_dir_all(&output)?;
        let mut ui = Ui::new()?;
        let mut app = App::new(output.to_string_lossy().into_owned(), Some(Scheme::Dark))?;
        let root = r"C:\Users\Alex\Downloads";
        app.tabs = [
            "shell:MyComputerFolder",
            root,
            r"D:\Projects",
            "shell:My Pictures",
        ]
        .map(|p| Tab::new(p.into()))
        .into();
        app.active_tab = 1;
        app.sidebar = [
            ("Home", r"C:\Users\Alex", Icon::Home),
            ("Desktop", r"C:\Users\Alex\Desktop", Icon::Desktop),
            ("Downloads", root, Icon::Download),
            ("Documents", "shell:Personal", Icon::File),
            ("Pictures", "shell:My Pictures", Icon::Photo),
            ("Music", "shell:My Music", Icon::Music),
            ("Videos", "shell:My Video", Icon::Video),
            ("This PC", "shell:MyComputerFolder", crate::tabs::COMPUTER),
            ("Local Disk (C:)", r"C:\", crate::tabs::DRIVE),
        ]
        .map(|(name, path, icon)| (name.into(), path.into(), icon))
        .into();
        app.location = Some(Location {
            path: root.into(),
            name: "Downloads".into(),
            parent: Some(r"C:\Users\Alex".into()),
            filesystem: true,
        });
        app.loading = false;
        app.preferences.preview = true;
        app.preferences.widths.clear();
        app.preferences.density = crate::model::Density::Compact;
        app.headless = true;
        app.shown = Arc::new(
            [
                "Archive",
                "Photos",
                "Projects",
                "Release notes.txt",
                "Wallpaper.jpg",
                "Winter trip.zip",
            ]
            .into_iter()
            .enumerate()
            .map(|(i, name)| FileEntry {
                name: name.into(),
                path: format!(r"{root}\{name}"),
                directory: i < 3,
                kind: [
                    "Folder",
                    "Folder",
                    "Folder",
                    "Text document",
                    "JPEG image",
                    "ZIP archive",
                ][i]
                    .into(),
                size: (i >= 3).then_some(crate::model::Size::Exact(
                    [0, 0, 0, 148, 1850000, 63700000][i],
                )),
                modified: 134100000000000000,
                hidden: false,
                from: None,
            })
            .collect(),
        );
        app.selection.choose(3, false, false);
        app.preview_content = Some(Content::Text {
            lines: [
                "Winter collection",
                "",
                "Review the selected photographs",
                "and export the album.",
                "",
                "Originals are in Photos.",
            ]
            .map(str::to_owned)
            .into(),
            truncated: false,
        });
        for (file, scheme, view, width) in [
            ("details-dark", Scheme::Dark, View::Details, 1280.0),
            ("icons-light", Scheme::Light, View::Icons, 1100.0),
            ("compact-light", Scheme::Light, View::Details, 900.0),
        ] {
            app.theme = Theme::new(Style::Liquid, scheme, glaze_ui::theme::SYSTEM_BLUE);
            app.preferences.view = view;
            let s = app.surface.scale();
            let (w, h) = ((width * s) as u32, (720.0 * s) as u32);
            let list = crate::view::compose(&mut app, &mut ui, w, h, 12.0 * s, false);
            let control = |id| list.hits.iter().find(|h| h.id == id).unwrap();
            assert_eq!(control(DETAILS).checked, Some(view == View::Details));
            assert_eq!(control(ICONS).checked, Some(view == View::Icons));
            assert!(control(DELETE).rect.right < control(DETAILS).rect.left);
            assert!(control(ICONS).rect.right < control(PREVIEW).rect.left);
            assert!(app.geometry.viewport.right < app.geometry.preview.left);
            assert!(
                control(TAB + 1)
                    .rect
                    .contains(control(TAB_CLOSE + 1).rect.center())
            );
            let image = glaze_ui::render(&mut ui, &list, w, h)?;
            glaze_ui::golden::write(&image, &output.join(format!("{file}.png")))?;
        }
        app.preferences.preview = false;
        app.preferences.view = View::Details;
        app.preferences.density = crate::model::Density::Compact;
        app.selection.clear();
        let rows = app.shown.clone();
        for (file, scheme, w, h, empty) in [
            ("reading-small-dark", Scheme::Dark, 760, 540, true),
            ("reading-small-light", Scheme::Light, 760, 540, false),
            ("reading-large-dark", Scheme::Dark, 1280, 720, false),
            ("reading-large-light", Scheme::Light, 1280, 720, true),
        ] {
            app.theme = Theme::new(Style::Liquid, scheme, glaze_ui::theme::SYSTEM_BLUE);
            app.query_text = "Winter".into();
            app.search.set_text(&app.query_text)?;
            app.indexed = true;
            app.search_notice = Some(crate::search::Notice::Index(glaze_index::Progress::Reading {
                drive: "D:".into(), files: 1_240_000, total: None,
            }));
            app.shown = if empty { Arc::default() } else { Arc::new(vec![rows[5].clone()]) };
            let list = crate::view::compose_scaled(&mut app, &mut ui, (w,h), 12., false, 1.);
            let image = glaze_ui::render(&mut ui, &list, w, h)?;
            glaze_ui::golden::write(&image, &output.join(format!("{file}.png")))?;
        }
        Ok(())
    }

    /// An app showing a Recycle Bin of made-up items, without reading the real one.
    fn bin_app() -> Result<App> {
        let mut app = App::new(
            std::env::temp_dir().to_string_lossy().into_owned(),
            Some(Scheme::Dark),
        )?;
        app.location = Some(Location {
            path: "::{645FF040-5081-101B-9F08-00AA002F954E}".into(),
            name: "Recycle Bin".into(),
            parent: None,
            filesystem: false,
        });
        app.tabs[0] = crate::tabs::Tab::new(trash::PATH.into());
        app.epoch = u64::MAX;
        app.loading = false;
        app.sort = crate::order::of(trash::PATH).unwrap();
        let midnight = shell::days().midnight;
        app.shown = Arc::new(
            [
                ("Holiday plans.docx", r"D:\Documents\Travel", 48_200, "Word document", 0),
                ("Old project", r"D:\Projects", 184_000_000, "File folder", 0),
                ("Screenshot 14.png", r"C:\Users\Alex\Pictures", 2_310_000, "PNG image", 1),
                ("setup.exe", r"C:\Users\Alex\Downloads", 91_400_000, "Application", 3),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (name, from, size, kind, days))| FileEntry {
                path: format!(r"C:\$Recycle.Bin\S-1-5-21-1\$R{i}ABCDE"),
                name: name.into(),
                directory: i == 1,
                size: Some(crate::model::Size::Exact(size)),
                modified: (midnight + (14 - i as i64 * 2) * 36_000_000_000 - days * 864_000_000_000)
                    as u64,
                kind: kind.into(),
                hidden: false,
                from: Some(from.into()),
            })
            .collect(),
        );
        app.entries = app.shown.clone();
        Ok(app)
    }

    #[test]
    fn the_recycle_bin_offers_to_put_things_back() -> Result<()> {
        let _ole = OleGuard::init();
        let mut ui = Ui::new()?;
        let mut app = bin_app()?;
        assert!(app.sort.descending && app.sort.column == Column::Modified);
        assert!(app.sidebar.iter().any(|(name, path, _)| name == "Recycle Bin" && trash::is(path)));
        // Columns stays the choice for folders, but the bin is a list.
        app.preferences.view = View::Columns;
        assert!(!app.columns_open());
        let mut compose = |app: &mut App, width| {
            crate::view::compose_scaled(app, &mut ui, (width, 700), 12.0, false, 1.0)
        };
        let enabled = |list: &DisplayList, id| {
            list.hits.iter().find(|h| h.id == id).map(|h| h.enabled)
        };
        for width in [1280, 900] {
            app.selection.clear();
            let list = compose(&mut app, width);
            assert_eq!(enabled(&list, RESTORE), Some(false));
            assert_eq!(enabled(&list, RESTORE_ALL), Some(true));
            assert_eq!(enabled(&list, EMPTY_BIN), Some(true));
            assert!(enabled(&list, NEW).is_none() && enabled(&list, COLUMNS).is_none());
            app.selection.choose(0, false, false);
            assert_eq!(enabled(&compose(&mut app, width), RESTORE), Some(true));
        }

        // The usual commands would work on the made-up file names in there.
        assert!(!app.can_modify_selection() && !app.can_rename_selection());
        let labels = |items: Vec<Entry<Command>>| -> Vec<String> {
            let label = |item| match item {
                Entry::Action { label, .. } => Some(label),
                Entry::Iconic { item, .. } => match *item {
                    Entry::Action { label, .. } => Some(label),
                    _ => None,
                },
                _ => None,
            };
            items.into_iter().filter_map(label).collect()
        };
        assert_eq!(labels(app.menu_items())[0], "Restore", "first on a right click");
        let unknown = Some(MenuIcon::Glyph(Icon::Undo.glyph()));
        assert!(app.menu_items().iter().all(|item| item.icon() != unknown.as_ref()));
        assert_eq!(
            labels(app.bin_actions()),
            ["Restore", "Quick look", "Cut", "Copy original path", "Delete permanently…"]
        );
        app.selection.clear();
        assert_eq!(labels(app.bin_actions()), ["Restore all items", "Empty Recycle Bin…"]);

        // A file opens in Quick Look, where nothing can be saved into the bin; a folder waits.
        app.selection.choose(0, false, false);
        app.open_selection()?;
        assert!(app.quick_look);
        app.selection.choose(1, false, false);
        app.open_selection()?;
        assert!(!app.quick_look && app.status.contains("Restore this folder"));
        assert_eq!(app.shown[1].known_path(), r"D:\Projects\Old project");

        // Things can be dropped on the bin, but not into a deleted folder.
        let list = compose(&mut app, 1280);
        let regions = app.drop_regions(&list.hits);
        assert!(regions.iter().any(|r| trash::is(&r.path)));
        assert!(!regions.iter().any(|r| trash::holds(&r.path)));
        Ok(())
    }

    #[test]
    #[ignore = "writes inspection PNGs to GLAZE_FILES_RENDER_DIR"]
    fn render_the_recycle_bin() -> Result<()> {
        let _ole = OleGuard::init();
        let output = std::path::PathBuf::from(std::env::var("GLAZE_FILES_RENDER_DIR")?);
        std::fs::create_dir_all(&output)?;
        let mut ui = Ui::new()?;
        let mut app = bin_app()?;
        app.sidebar.retain(|(_, _, icon)| *icon != Icon::Pin);
        for (_, path, _) in &mut app.sidebar {
            if !trash::is(path) {
                *path = String::new();
            }
        }
        for (file, scheme, view, width, chosen) in [
            ("bin-dark", Scheme::Dark, View::Details, 1280, Some(0)),
            ("bin-light", Scheme::Light, View::Details, 1100, None),
            ("bin-narrow", Scheme::Dark, View::Details, 900, Some(1)),
            ("bin-icons", Scheme::Light, View::Icons, 1100, Some(2)),
            ("bin-empty", Scheme::Dark, View::Details, 1100, None),
        ] {
            app.theme = Theme::new(Style::Liquid, scheme, glaze_ui::theme::SYSTEM_BLUE);
            app.preferences.view = view;
            app.selection.clear();
            if let Some(index) = chosen {
                app.selection.choose(index, false, false);
            }
            if file == "bin-empty" {
                app.shown = Arc::default();
            }
            let list =
                crate::view::compose_scaled(&mut app, &mut ui, (width, 640), 12.0, false, 1.0);
            let image = glaze_ui::render(&mut ui, &list, width, 640)?;
            glaze_ui::golden::write(&image, &output.join(format!("{file}.png")))?;
            let items = app.menu_items();
            let tokens = app.theme.tokens();
            let layout = glaze_ui::menu::layout(&items, &tokens, 1.0, &mut ui.text);
            let list = glaze_ui::menu::view(&items, &layout, Some(0), &tokens);
            let (w, h) = layout.size();
            let image = glaze_ui::render(&mut ui, &list, w as u32 + 64, h as u32 + 64)?;
            glaze_ui::golden::write(&image, &output.join(format!("{file}-menu.png")))?;
        }
        Ok(())
    }

    #[test]
    #[ignore = "writes inspection PNGs to GLAZE_FILES_RENDER_DIR"]
    fn render_columns() -> Result<()> {
        let _ole = OleGuard::init();
        let output = std::path::PathBuf::from(std::env::var("GLAZE_FILES_RENDER_DIR")?);
        std::fs::create_dir_all(&output)?;
        let mut ui = Ui::new()?;
        let mut app = App::new(output.to_string_lossy().into_owned(), Some(Scheme::Dark))?;
        let user = r"C:\Users\Alex";
        let proj = r"C:\Users\Alex\Projects";
        let studio = r"C:\Users\Alex\Projects\Studio";
        app.tabs = vec![crate::tabs::Tab::new(studio.into())];
        app.active_tab = 0;
        app.location = Some(Location {
            path: studio.into(),
            name: "Studio".into(),
            parent: Some(proj.into()),
            filesystem: true,
        });
        app.loading = false;
        app.preferences.preview = false;
        app.preferences.view = View::Columns;
        let mk = |root: &str, items: &[(&str, bool, u64, &str)]| -> Arc<Vec<FileEntry>> {
            Arc::new(
                items
                    .iter()
                    .map(|(n, dir, sz, kind)| FileEntry {
                        path: format!(r"{root}\{n}"),
                        name: (*n).into(),
                        directory: *dir,
                        size: (!dir).then_some(crate::model::Size::Exact(*sz)),
                        modified: 134100000000000000,
                        kind: (*kind).into(),
                        hidden: false,
                        from: None,
                    })
                    .collect(),
            )
        };
        app.columns.store(
            user,
            mk(
                user,
                &[
                    ("Desktop", true, 0, "Folder"),
                    ("Documents", true, 0, "Folder"),
                    ("Downloads", true, 0, "Folder"),
                    ("Projects", true, 0, "Folder"),
                ],
            ),
            &app.theme.motion,
        );
        app.columns.store(
            proj,
            mk(
                proj,
                &[
                    ("Archive", true, 0, "Folder"),
                    ("Notes", true, 0, "Folder"),
                    ("Studio", true, 0, "Folder"),
                    ("README.md", false, 2400, "Markdown"),
                ],
            ),
            &app.theme.motion,
        );
        app.shown = mk(
            studio,
            &[
                ("Assets", true, 0, "Folder"),
                ("Clips", true, 0, "Folder"),
                ("Release notes.md", false, 4820, "Markdown"),
                ("Storyboard.pdf", false, 2_450_000, "PDF document"),
                ("Mix.wav", false, 18_200_000, "WAV audio"),
            ],
        );
        app.entries = app.shown.clone();
        app.selection.choose(2, false, false);
        app.preview_content = Some(crate::preview::Content::Text {
            lines: [
                "# Studio Release Notes",
                "",
                "- Updated color grade for North coast",
                "- Final stereo master exported",
                "- Checked subtitle timings",
            ]
            .map(str::to_owned)
            .into(),
            truncated: false,
        });
        for (file, scheme) in [
            ("columns-dark", Scheme::Dark),
            ("columns-light", Scheme::Light),
        ] {
            app.theme = Theme::new(Style::Liquid, scheme, glaze_ui::theme::SYSTEM_BLUE);
            let (w, h) = (1280u32, 800u32);
            let list = crate::view::compose_scaled(&mut app, &mut ui, (w, h), 12.0, false, 1.0);
            assert!(list.hits.iter().any(|h| h.id >= crate::columns::HIT_BASE));
            let image = glaze_ui::render(&mut ui, &list, w, h)?;
            glaze_ui::golden::write(&image, &output.join(format!("{file}.png")))?;
        }
        Ok(())
    }

    #[test]
    #[ignore = "writes inspection PNGs to GLAZE_FILES_RENDER_DIR"]
    fn render_icon_sizes() -> Result<()> {
        let _ole = OleGuard::init();
        let output = std::path::PathBuf::from(std::env::var("GLAZE_FILES_RENDER_DIR")?);
        std::fs::create_dir_all(&output)?;
        let mut ui = Ui::new()?;
        let mut app = App::new(output.to_string_lossy().into_owned(), Some(Scheme::Dark))?;
        let root = r"C:\Users\Alex\Pictures";
        app.tabs = vec![crate::tabs::Tab::new(root.into())];
        app.active_tab = 0;
        app.location = Some(Location {
            path: root.into(),
            name: "Pictures".into(),
            parent: Some(r"C:\Users\Alex".into()),
            filesystem: true,
        });
        app.loading = false;
        app.preferences.preview = false;
        app.shown = Arc::new(
            [
                ("Albums", true, 0),
                ("Raw", true, 0),
                ("Coastline.jpg", false, 4_200_000),
                ("Harbor.png", false, 6_100_000),
                ("Studio.psd", false, 38_000_000),
                ("Sunset.webp", false, 1_900_000),
                ("Portrait.heic", false, 3_400_000),
                ("Notes.txt", false, 840),
            ]
            .into_iter()
            .map(|(n, dir, sz)| FileEntry {
                path: format!(r"{root}\{n}"),
                name: n.into(),
                directory: dir,
                size: (!dir).then_some(crate::model::Size::Exact(sz)),
                modified: 134100000000000000,
                kind: if dir { "Folder" } else { "Image" }.into(),
                hidden: false,
                from: None,
            })
            .collect(),
        );
        app.entries = app.shown.clone();
        app.selection.choose(2, false, false);
        for (file, view, icon_size, density, scheme) in [
            (
                "icons-large-dark",
                View::Icons,
                192u16,
                crate::model::Density::Comfortable,
                Scheme::Dark,
            ),
            (
                "icons-small-light",
                View::Icons,
                48u16,
                crate::model::Density::Comfortable,
                Scheme::Light,
            ),
            (
                "details-compact-dark",
                View::Details,
                72u16,
                crate::model::Density::Compact,
                Scheme::Dark,
            ),
        ] {
            app.theme = Theme::new(Style::Liquid, scheme, glaze_ui::theme::SYSTEM_BLUE);
            app.preferences.view = view;
            app.preferences.icon_size = icon_size;
            app.preferences.density = density;
            let (w, h) = (1280u32, 800u32);
            let list = crate::view::compose_scaled(&mut app, &mut ui, (w, h), 12.0, false, 1.0);
            let image = glaze_ui::render(&mut ui, &list, w, h)?;
            glaze_ui::golden::write(&image, &output.join(format!("{file}.png")))?;
        }
        Ok(())
    }

    #[test]
    #[ignore = "writes inspection PNGs to GLAZE_FILES_RENDER_DIR"]
    fn render_copy_progress() -> Result<()> {
        let _ole = OleGuard::init();
        let output = std::path::PathBuf::from(std::env::var("GLAZE_FILES_RENDER_DIR")?);
        std::fs::create_dir_all(&output)?;
        let mut ui = Ui::new()?;
        let mut app = App::new(output.to_string_lossy().into_owned(), Some(Scheme::Dark))?;
        let root = r"C:\Users\Alex\Projects";
        app.tabs = vec![crate::tabs::Tab::new(root.into())];
        app.active_tab = 0;
        app.location = Some(Location {
            path: root.into(),
            name: "Projects".into(),
            parent: Some(r"C:\Users\Alex".into()),
            filesystem: true,
        });
        app.loading = false;
        app.shown = Arc::new(
            [
                ("Design", true, 0),
                ("North coast.mov", false, 2_400_000_000),
                ("Archive.zip", false, 640_000_000),
                ("Spec.pdf", false, 420_000),
            ]
            .into_iter()
            .map(|(n, dir, sz)| FileEntry {
                path: format!(r"{root}\{n}"),
                name: n.into(),
                directory: dir,
                size: (!dir).then_some(crate::model::Size::Exact(sz)),
                modified: 134100000000000000,
                kind: if dir { "Folder" } else { "File" }.into(),
                hidden: false,
                from: None,
            })
            .collect(),
        );
        app.entries = app.shown.clone();
        app.transfers = vec![
            crate::progress::TransferCard {
                id: 1,
                verb: "Copying",
                item: "North coast.mov".into(),
                from: "Projects".into(),
                to: "Archive".into(),
                done_bytes: 1_450_000_000,
                total_bytes: 2_400_000_000,
                done_items: 1,
                total_items: 3,
                speed_bps: 148_000_000.0,
                state: Arc::new(std::sync::atomic::AtomicU8::new(
                    crate::progress::STATE_RUNNING,
                )),
                dirs: Vec::new(),
                started: std::time::Instant::now() - std::time::Duration::from_secs(9),
            },
            crate::progress::TransferCard {
                id: 2,
                verb: "Moving",
                item: "Archive.zip".into(),
                from: "Downloads".into(),
                to: "Backup".into(),
                done_bytes: 210_000_000,
                total_bytes: 640_000_000,
                done_items: 1,
                total_items: 1,
                speed_bps: 0.0,
                state: Arc::new(std::sync::atomic::AtomicU8::new(
                    crate::progress::STATE_PAUSED,
                )),
                dirs: Vec::new(),
                started: std::time::Instant::now() - std::time::Duration::from_secs(9),
            },
        ];
        for (file, scheme) in [
            ("copy-progress-dark", Scheme::Dark),
            ("copy-progress-light", Scheme::Light),
        ] {
            app.theme = Theme::new(Style::Liquid, scheme, glaze_ui::theme::SYSTEM_BLUE);
            let (w, h) = (1280u32, 800u32);
            let list = crate::view::compose_scaled(&mut app, &mut ui, (w, h), 12.0, false, 1.0);
            assert!(list.hits.iter().any(|h| h.id >= crate::progress::HIT_BASE));
            let image = glaze_ui::render(&mut ui, &list, w, h)?;
            glaze_ui::golden::write(&image, &output.join(format!("{file}.png")))?;
        }
        Ok(())
    }

    /// A folder of `count` files, written over the last weeks, grouped by date.
    fn grouped(count: usize) -> Result<App> {
        let mut app = App::new(r"C:\Users\Alex\Downloads".into(), Some(Scheme::Dark))?;
        app.location = Some(Location {
            path: r"C:\Users\Alex\Downloads".into(),
            name: "Downloads".into(),
            parent: Some(r"C:\Users\Alex".into()),
            filesystem: true,
        });
        app.loading = false;
        app.preferences.view = View::Details;
        app.sort.group = Some(Column::Modified);
        let kinds = ["PDF", "PNG", "ZIP", "DOCX"];
        let mut entries: Vec<_> = (0..count)
            .map(|i| FileEntry {
                path: format!(r"C:\Users\Alex\Downloads\Item {i}.pdf"),
                name: format!("Item {}.{}", i + 1, kinds[i % 4].to_lowercase()),
                directory: false,
                size: Some(crate::model::Size::Exact(40_000 << (i % 12))),
                modified: (shell::days().midnight - (i * i) as i64 * 20_000_000_000 + 1) as u64,
                kind: format!("{} file", kinds[i % 4]),
                hidden: false,
                from: None,
            })
            .collect();
        app.sort.apply(&mut entries);
        app.shown = Arc::new(entries);
        app.entries = app.shown.clone();
        Ok(app)
    }

    #[test]
    fn a_selection_box_keeps_what_has_scrolled_out_of_sight() -> Result<()> {
        let _ole = OleGuard::init();
        let mut ui = Ui::new()?;
        let mut app = grouped(400)?;
        let size = (1000, 700);
        crate::view::compose_scaled(&mut app, &mut ui, size, 12.0, false, 1.0);
        let view = app.geometry.viewport;
        let start = app.to_list(Point::new(view.left + 5.0, view.top + 60.0));
        let below = Point::new(view.left + 300.0, view.bottom + 400.0);
        app.drag = Some(Drag::Rubber {
            start,
            now: below,
            initial: BTreeSet::new(),
        });
        let mut now = Instant::now();
        while app.box_scroll(now) {
            now += Duration::from_millis(16);
        }
        assert_eq!(
            app.scroll.offset(now),
            app.geometry.list.height() - view.height()
        );
        assert_eq!(
            app.selection.items.iter().copied().collect::<Vec<_>>(),
            (app.geometry.list.at(start.y)..400).collect::<Vec<_>>(),
            "everything from where it began, though most of it is out of sight"
        );
        crate::view::compose_scaled(&mut app, &mut ui, size, 12.0, false, 1.0);
        assert!(app.geometry.rows.len() < 40, "only what shows is drawn");
        Ok(())
    }

    #[test]
    fn a_held_drag_lights_up_its_target_and_opens_it() -> Result<()> {
        let _ole = OleGuard::init();
        let mut ui = Ui::new()?;
        let mut app = grouped(20)?;
        let mut entries = app.shown.as_ref().clone();
        entries[2].directory = true;
        app.shown = Arc::new(entries);
        app.tabs.push(crate::tabs::Tab::new(r"D:\Archive".into()));
        app.tabs[0].path = r"C:\Users\Alex\Downloads".into();
        app.active_tab = 0;
        let mut draw = |app: &mut App| {
            let list = crate::view::compose_scaled(app, &mut ui, (1000, 700), 12.0, false, 1.0);
            let regions = app.drop_regions(&list.hits);
            *app.drop_target.regions.lock().unwrap() = regions;
        };
        draw(&mut app);
        let place = |app: &App, path: &str| {
            let regions = app.drop_target.regions.lock().unwrap();
            let region = regions.iter().find(|r| r.path == path).unwrap();
            region.rect.center()
        };
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        let folder = app.shown[2].path.clone();
        let on = place(&app, &folder);
        assert!(app.drag_over(on, true, after(0))?);
        assert!(app.drag_hover.is_some());
        assert!(!app.drag_over(on, true, after(100))?, "nothing new to draw");
        assert!(app.drag_over(on, false, after(200))?);
        assert!(app.drag_hover.is_none(), "a folder is no target for itself");

        // A tab opens sooner, even for the folder the items come from.
        let tab = place(&app, r"D:\Archive");
        app.drag_over(tab, false, after(300))?;
        app.drag_over(tab, false, after(800))?;
        assert_eq!(app.active_tab, 0);
        app.drag_over(tab, false, after(950))?;
        assert_eq!(app.active_tab, 1);
        assert!(app.drag_end() && !app.drag_end());
        Ok(())
    }

    /// Three tabs in a window that is never shown, and the strip as the view lays it out.
    fn three_tabs(ui: &mut Ui) -> Result<App> {
        let mut app = grouped(12)?;
        app.carried_from = Some(Default::default()); // no session of its own
        for path in [r"D:\Archive", r"D:\Music"] {
            let mut tab = crate::tabs::Tab::new(path.into());
            tab.loaded = true;
            tab.location = Some(Location {
                path: path.into(),
                name: path[3..].into(),
                parent: None,
                filesystem: true,
            });
            app.tabs.push(tab);
        }
        crate::view::compose_scaled(&mut app, ui, (1280, 800), 12.0, false, 1.0);
        Ok(app)
    }

    #[test]
    fn a_dragged_tab_takes_the_place_it_is_dropped_at() -> Result<()> {
        let _ole = OleGuard::init();
        let mut ui = Ui::new()?;
        let mut app = three_tabs(&mut ui)?;
        let strip = app.tab_drag.strip.area;
        let step = app.tab_drag.strip.step;
        let y = strip.center().y;
        let paths = |app: &App| app.tabs.iter().map(|t| t.path.clone()).collect::<Vec<_>>();
        let before = paths(&app);

        app.press_tab(0, Point::new(strip.left + 20.0, y))?;
        assert!(!app.move_tab(&mut ui, Point::new(strip.left + 22.0, y), (0, 0))?, "a click");
        app.move_tab(&mut ui, Point::new(strip.left + 20.0 + step * 1.2, y), (0, 0))?;
        assert_eq!(app.tab_drag.gap(), Some(1));
        app.drop_tab((0, 0))?;
        assert_eq!(paths(&app), [&before[1], &before[0], &before[2]].map(Clone::clone));
        assert_eq!(app.active_tab, 1, "the moved tab stays the open one");

        // Escape puts it back.
        app.press_tab(1, Point::new(strip.left + step + 20.0, y))?;
        app.move_tab(&mut ui, Point::new(strip.left + step * 2.5, y), (0, 0))?;
        assert!(app.cancel_tab_drag() && !app.cancel_tab_drag());
        assert_eq!(app.active_tab, 1);
        Ok(())
    }

    #[test]
    fn another_windows_tab_shows_its_place_and_lands_there() -> Result<()> {
        use crate::tab_drag::Message;
        let _ole = OleGuard::init();
        let mut ui = Ui::new()?;
        let mut app = three_tabs(&mut ui)?;
        let (left, top) = native::origin(app.surface.hwnd());
        let strip = app.tab_drag.strip.area;
        let at = |place: f32| {
            let x = strip.left + app.tab_drag.strip.step * (place + 0.5);
            (left + x as i32, top + strip.center().y as i32)
        };
        let ((x, y), below) = (at(1.0), top + 400);
        let over = |x, y| Message::Over { x, y, name: "Films".into(), path: r"E:\Films".into() };
        assert_eq!(app.tab_message(over(x, y))?, (true, true));
        assert_eq!(app.tab_message(over(x + 3, y))?, (true, false), "nothing new to draw");
        assert_eq!(app.tab_drag.gap(), Some(1));
        assert_eq!(app.tab_message(over(x, below))?, (false, true), "only the strip takes tabs");
        assert_eq!(app.tab_message(Message::Drop { x, y: below, path: r"E:\Films".into() })?, (false, true));
        assert_eq!(app.tabs.len(), 3);
        assert_eq!(app.tab_message(Message::Drop { x, y, path: r"E:\Films".into() })?, (true, true));
        assert_eq!((app.active_tab, app.tabs[1].path.as_str()), (1, r"E:\Films"));
        Ok(())
    }

    #[test]
    fn windows_gets_our_picture_of_the_dragged_files() -> Result<()> {
        use windows::Win32::UI::{Shell::SHDRAGIMAGE, WindowsAndMessaging::SendMessageW};
        let _ole = OleGuard::init();
        let mut ui = Ui::new()?;
        let mut app = three_tabs(&mut ui)?;
        app.selection.choose(2, false, false);
        let picture = app.drag_picture(&mut ui, 3).unwrap();
        let (size, grab) = ((picture.image.width as i32, picture.image.height as i32), picture.grab);
        assert!(grab.0 < size.0 && grab.1 < size.1);
        let ask = || {
            let mut into = SHDRAGIMAGE::default();
            // SAFETY: our own window and a writable structure for the synchronous call.
            let given = unsafe {
                SendMessageW(
                    app.surface.hwnd(),
                    transfer::image_message(),
                    None,
                    Some(windows::Win32::Foundation::LPARAM(&raw mut into as isize)),
                )
            };
            (given.0, into.sizeDragImage.cx, into.sizeDragImage.cy)
        };
        assert_eq!(ask(), (0, 0, 0), "no drag, no picture");
        transfer::offer(Some(picture));
        assert_eq!(ask(), (1, size.0, size.1));
        Ok(())
    }

    #[test]
    #[ignore = "writes inspection PNGs to GLAZE_FILES_RENDER_DIR"]
    fn render_drags() -> Result<()> {
        use crate::tab_drag::{Message, picture};
        let _ole = OleGuard::init();
        let output = std::path::PathBuf::from(std::env::var("GLAZE_FILES_RENDER_DIR")?);
        std::fs::create_dir_all(&output)?;
        let mut ui = Ui::new()?;
        for scheme in [Scheme::Dark, Scheme::Light] {
            let mut app = three_tabs(&mut ui)?;
            app.theme = Theme::new(Style::Liquid, scheme, glaze_ui::theme::SYSTEM_BLUE);
            let tone = if scheme == Scheme::Dark { "dark" } else { "light" };
            let shot = |app: &mut App, ui: &mut Ui, name: &str| -> Result<()> {
                crate::view::compose_scaled(app, ui, (1280, 800), 12.0, false, 1.0);
                std::thread::sleep(Duration::from_millis(170)); // tabs at rest
                let list = crate::view::compose_scaled(app, ui, (1280, 800), 12.0, false, 1.0);
                let image = glaze_ui::render(ui, &list, 1280, 800)?;
                glaze_ui::golden::write(&image, &output.join(format!("drag-{name}-{tone}.png")))
            };
            let strip = app.tab_drag.strip.area;
            let y = strip.center().y;
            app.press_tab(0, Point::new(strip.left + 20.0, y))?;
            app.move_tab(&mut ui, Point::new(strip.left + 300.0, y + 4.0), (0, 0))?;
            shot(&mut app, &mut ui, "strip")?;
            app.cancel_tab_drag();
            let (left, top) = native::origin(app.surface.hwnd());
            app.tab_message(Message::Over {
                x: left + strip.left as i32 + 330,
                y: top + y as i32,
                name: "Films".into(),
                path: r"E:\Films".into(),
            })?;
            shot(&mut app, &mut ui, "guest")?;
            app.tab_message(Message::Left)?;
            app.selection.choose(3, false, false);
            app.selection.choose(5, true, false);
            app.carrying = true;
            let list = crate::view::compose_scaled(&mut app, &mut ui, (1280, 800), 12.0, false, 1.0);
            *app.drop_target.regions.lock().unwrap() = app.drop_regions(&list.hits);
            app.drag_over(app.geometry.viewport.center(), true, Instant::now())?;
            shot(&mut app, &mut ui, "files")?;
            let rows: Vec<_> = app.shown.iter().take(6).map(|e| (e, None)).collect();
            let (list, size, _) =
                picture(&mut ui, &app.theme, 1.5, (Icon::Download, "Downloads"), &rows);
            let image = glaze_ui::render(&mut ui, &list, size.0, size.1)?;
            glaze_ui::golden::write(&image, &output.join(format!("drag-ghost-{tone}.png")))?;
            for count in [1, 12] {
                let started = Instant::now();
                let picture = app.drag_picture(&mut ui, count).unwrap();
                println!("picture of {count}: {:?}", started.elapsed());
                glaze_ui::golden::write(&picture.image, &output.join(format!("drag-card{count}-{tone}.png")))?;
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "measures how long a drag takes to start"]
    fn drag_start_costs() -> Result<()> {
        let _ole = OleGuard::init();
        let paths: Vec<_> = std::fs::read_dir(r"C:\Windows\System32")?
            .flatten()
            .filter(|e| e.path().is_file())
            .map(|e| native::Picked::read(&e.path().to_string_lossy()))
            .take(2000)
            .collect();
        for count in [1, 20, 200, 2000] {
            let started = Instant::now();
            let data = transfer::data_object(&paths[..count.min(paths.len())])?;
            println!("{count} items: {:?}", started.elapsed());
            drop(data);
        }
        Ok(())
    }

    #[test]
    #[ignore = "measures what a frame of a large folder costs"]
    fn list_costs() -> Result<()> {
        let _ole = OleGuard::init();
        let mut ui = Ui::new()?;
        ui.text.grow_to(640);
        for count in [500, 5_000, 50_000] {
            let mut app = grouped(count)?;
            for group in [None, Some(Column::Modified), Some(Column::Type)] {
                app.sort.group = group;
                let mut entries = app.shown.as_ref().clone();
                let at = Instant::now();
                app.sort.apply(&mut entries);
                let sorted = at.elapsed();
                app.shown = Arc::new(entries);
                let mut frame = |app: &mut App| -> Result<Duration> {
                    let mut times = Vec::new();
                    for _ in 0..30 {
                        let at = Instant::now();
                        crate::view::compose_scaled(app, &mut ui, (1280, 800), 12.0, false, 1.0);
                        times.push(at.elapsed());
                    }
                    times.sort();
                    Ok(times[15])
                };
                let plain = frame(&mut app)?;
                app.drag = Some(Drag::Rubber {
                    start: Point::new(0.0, 0.0),
                    now: Point::new(900.0, 1e7),
                    initial: BTreeSet::new(),
                });
                let at = Instant::now();
                app.box_select();
                let boxed = at.elapsed();
                assert_eq!(app.selection.items.len(), count);
                let selected = frame(&mut app)?;
                app.drag = None;
                app.selection.clear();
                println!(
                    "{count:>6} {group:?}: sort {sorted:?}, frame {plain:?}, box {boxed:?}, frame with all selected {selected:?}"
                );
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "writes inspection PNGs to GLAZE_FILES_RENDER_DIR"]
    fn render_groups() -> Result<()> {
        let _ole = OleGuard::init();
        let output = std::path::PathBuf::from(std::env::var("GLAZE_FILES_RENDER_DIR")?);
        std::fs::create_dir_all(&output)?;
        let mut ui = Ui::new()?;
        let mut app = grouped(40)?;
        for (file, scheme, view, group) in [
            (
                "groups-details-dark",
                Scheme::Dark,
                View::Details,
                Column::Modified,
            ),
            (
                "groups-details-light",
                Scheme::Light,
                View::Details,
                Column::Type,
            ),
            (
                "groups-icons-dark",
                Scheme::Dark,
                View::Icons,
                Column::Modified,
            ),
            (
                "groups-icons-light",
                Scheme::Light,
                View::Icons,
                Column::Size,
            ),
        ] {
            app.theme = Theme::new(Style::Liquid, scheme, glaze_ui::theme::SYSTEM_BLUE);
            app.preferences.view = view;
            app.sort.group = Some(group);
            let mut entries = app.shown.as_ref().clone();
            app.sort.apply(&mut entries);
            app.shown = Arc::new(entries);
            app.selection.choose(3, false, false);
            let list =
                crate::view::compose_scaled(&mut app, &mut ui, (1280, 800), 12.0, false, 1.0);
            // The next picture shows a drag held over Pictures.
            *app.drop_target.regions.lock().unwrap() = app.drop_regions(&list.hits);
            app.drag_over(Point::new(100.0, 340.0), true, Instant::now())?;
            let image = glaze_ui::render(&mut ui, &list, 1280, 800)?;
            glaze_ui::golden::write(&image, &output.join(format!("{file}.png")))?;
        }
        Ok(())
    }

    #[test]
    fn a_finishing_operation_does_not_cancel_a_new_navigation() {
        let _ole = OleGuard::init();
        let path = std::path::Path::new(r"C:\glaze-targets\files\scratch")
            .join(format!("navigation-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        let path_text = path.to_string_lossy().into_owned();
        let mut app = App::new(path_text.clone(), Some(Scheme::Dark)).unwrap();
        app.history.visit(path_text.clone());
        app.location = Some(Location {
            path: path_text,
            name: "Old folder".into(),
            parent: None,
            filesystem: true,
        });
        app.loading = false;
        app.busy = true;
        app.navigate("shell:MyComputerFolder".into(), true).unwrap();
        let navigation = app.epoch;
        assert!(
            app.location.is_none(),
            "cache-miss navigation must not leave the old location active"
        );
        app.complete_operation(Ok(())).unwrap();
        assert_eq!(
            app.epoch, navigation,
            "operation completion replaced the requested folder"
        );
        assert!(app.loading && app.directory_dirty);
        assert!(app.drop_target.destination.lock().unwrap().is_none());
        assert_eq!(app.return_to_current(), app.history.current());
        app.travel(false).unwrap();
        assert_eq!(Some(app.tabs[0].path.as_str()), app.history.current());
        assert!(!app.history.can_back());
        drop(app);
        let _ = std::fs::remove_dir(path);
    }

    #[test]
    fn reopen_restores_query_and_history_without_retaining_large_file_lists() {
        let _ole = OleGuard::init();
        let path = std::env::temp_dir().to_string_lossy().into_owned();
        let mut app = App::new(path.clone(), Some(Scheme::Dark)).unwrap();
        app.history.visit("shell:profile".into());
        app.history.visit(path.clone());
        app.query_text = "notes".into();
        app.saved_session = (vec![path.clone(), path.clone()], 1);
        app.duplicate_tab(0).unwrap();
        assert_eq!(app.query_text, "notes");
        app.saved_session = (vec![path.clone()], 0);
        app.close_tab(1).unwrap();
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.closed_tabs.len(), 1);
        assert!(!app.closed_tabs[0].loaded);
        assert!(app.closed_tabs[0].entries.is_empty());
        app.saved_session = (vec![path.clone(), path], 1);
        app.reopen_tab().unwrap();
        assert_eq!(app.active_tab, 1);
        assert_eq!(app.query_text, "notes");
        assert!(app.history.can_back());
        assert!(app.closed_tabs.is_empty());
    }

    #[test]
    fn switching_tabs_preserves_refreshing_snapshot_and_modal_cancel_clears_error() {
        let _ole = OleGuard::init();
        let path = std::path::Path::new(r"C:\glaze-targets\files\scratch")
            .join(format!("tabs-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        let path_text = path.to_string_lossy().into_owned();
        let mut app = App::new(path_text.clone(), Some(Scheme::Dark)).unwrap();
        let entry = FileEntry {
            path: path.join("notes.txt").to_string_lossy().into_owned(),
            name: "notes.txt".into(),
            directory: false,
            size: Some(crate::model::Size::Exact(12)),
            modified: 1,
            kind: "TXT file".into(),
            hidden: false,
            from: None,
        };
        let entries = Arc::new(vec![entry]);
        app.location = Some(Location {
            path: path_text.clone(),
            name: "Scratch".into(),
            parent: None,
            filesystem: true,
        });
        app.entries = entries.clone();
        app.shown = entries;
        app.selection.choose(0, false, false);
        app.loading = true;
        app.refreshing = true;
        app.tabs
            .push(crate::tabs::Tab::new("shell:MyComputerFolder".into()));
        // Keep session persistence a no-op during the test.
        app.saved_session = (app.tabs.iter().map(|t| t.path.clone()).collect(), 1);
        app.switch_tab(1).unwrap();
        app.saved_session = (app.tabs.iter().map(|t| t.path.clone()).collect(), 0);
        app.switch_tab(0).unwrap();
        assert_eq!(
            app.location.as_ref().map(|l| l.path.as_str()),
            Some(path_text.as_str())
        );
        assert_eq!(app.shown.len(), 1);
        assert_eq!(app.selection.focus, Some(0));
        assert!(app.refreshing);

        app.focus(Field::Rename(app.shown[0].path.clone())).unwrap();
        app.error = Some("A name is needed".into());
        app.focus(Field::None).unwrap();
        assert!(app.error.is_none());

        drop(app);
        let _ = std::fs::remove_dir(path);
    }

    #[test]
    fn drive_roots_block_mutation_and_completed_operations_invalidate_cache() {
        let _ole = OleGuard::init();
        let path = std::path::Path::new(r"C:\glaze-targets\files\scratch")
            .join(format!("ops-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        let path_text = path.to_string_lossy().into_owned();
        let mut app = App::new(path_text.clone(), Some(Scheme::Dark)).unwrap();
        app.shown = Arc::new(vec![
            FileEntry {
                path: r"C:\".into(),
                name: "Local Disk (C:)".into(),
                directory: true,
                size: None,
                modified: 0,
                kind: "Drive".into(),
                hidden: false,
                from: None,
            },
            FileEntry {
                path: path.join("item.txt").to_string_lossy().into_owned(),
                name: "item.txt".into(),
                directory: false,
                size: Some(crate::model::Size::Exact(4)),
                modified: 0,
                kind: "TXT file".into(),
                hidden: false,
                from: None,
            },
        ]);
        app.selection.choose(0, false, false);
        assert!(!app.can_modify_selection());
        assert!(!app.can_rename_selection());
        app.selection.choose(1, false, false);
        assert!(app.can_modify_selection());
        assert!(app.can_rename_selection());

        let dest = path.join("sub").to_string_lossy().into_owned();
        app.cache.insert(crate::tabs::Folder {
            location: Location {
                path: dest.clone(),
                name: "sub".into(),
                parent: Some(path_text.clone()),
                filesystem: true,
            },
            entries: Arc::default(),
            sort: Sort::default(),
            sizes: HashMap::new(),
        });
        assert!(app.cache.get(&dest, Sort::default()).is_some());
        app.operation_dirs = App::operation_directories(&Operation::Copy {
            paths: vec![path.join("item.txt").to_string_lossy().into_owned()],
            destination: dest.clone(),
            moving: true,
        });
        app.loading = true;
        app.complete_operation(Ok(())).unwrap();
        assert!(app.cache.get(&dest, Sort::default()).is_none());

        drop(app);
        let _ = std::fs::remove_dir(path);
    }
}
