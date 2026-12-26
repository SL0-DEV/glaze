use crate::{
    block::{self, NOTE, TAG},
    document::{self, Document, Session},
    editor::{self, Dress, Editor},
    grid::Grid,
    library::{self, Note, Settings},
    markdown,
    open::{self, Content, Kind, Opened},
    page::{self, Page, Picture, Reader, Wanted},
    pdf::{self, Pdf},
    print::{Printer, Work},
    search::{Match, Panel, Search, Task},
    section::Section,
    spell::{self, Fix, Job},
    view,
};
use anyhow::{Context, Result};
use glaze_app::{
    Handle, Model, Pool, Window,
    glaze_ui::{
        FileWatch, Image, dialog,
        el::{El, Modifiers},
    },
    kit::{TabEvent, TabStripState},
    ocr::Word,
    picture,
};
use glaze_writing::Page as _;
use std::{
    cell::RefCell,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::SystemTime,
};
use windows::{
    Win32::{
        Foundation::HWND,
        UI::{Controls::RichEdit::EM_REDO, Shell::ShellExecuteW, WindowsAndMessaging::*},
    },
    core::{HSTRING, PCWSTR, w},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    New,
    Plain,
    NewTab,
    Bar(BarMenu),
    Exit,
    Today,
    Section(bool),
    Open,
    Save,
    SaveAs,
    Export,
    Close,
    Next,
    Back,
    Find,
    Replace,
    Again,
    Previous,
    Line,
    Notes,
    Side,
    Zoom(i32),
    Wrap,
    Date,
    Print,
    SavePdf,
    Escape,
    Font,
    Numbers,
    Spelling,
    /// Takes one of the words offered for a misspelt one.
    Correct(usize),
    /// Accepts a word: always, or for now.
    KeepWord(bool),
    Dark,
    /// Between reading and writing.
    Read,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    PastePlain,
    All,
    /// Marks around the chosen words.
    Mark(&'static str),
    /// A mark the line begins with.
    Begin(&'static str),
    Link,
    /// The menu of what can be done to the text, at a point of the window.
    Menu(i32, i32),
    Folder,
}
pub fn shortcut(key: u16, mods: Modifiers) -> Option<Action> {
    use Action::*;
    Some(if mods.ctrl && !mods.alt {
        match key {
            78 => NewTab,
            84 => Plain,
            68 => Today,
            33 | 34 => Section(key == 34),
            79 => Open,
            83 if mods.shift => SaveAs,
            83 => Save,
            87 | 115 => Close,
            9 if mods.shift => Back,
            9 => Next,
            70 if mods.shift => Notes,
            70 => Find,
            72 => Replace,
            71 => Line,
            80 => Print,
            220 => Side,
            69 => Read,
            66 => Mark("**"),
            73 => Mark("*"),
            75 => Link,
            49 => Begin("# "),
            50 => Begin("## "),
            51 => Begin("### "),
            76 => Begin("- [ ] "),
            187 | 107 => Zoom(10),
            189 | 109 => Zoom(-10),
            48 | 96 => Zoom(0),
            _ => return None,
        }
    } else {
        match key {
            121 if !mods.shift => Bar(BarMenu::File),
            70 if mods.alt => Bar(BarMenu::File),
            69 if mods.alt => Bar(BarMenu::Edit),
            86 if mods.alt => Bar(BarMenu::View),
            90 if mods.alt => Wrap,
            114 if mods.shift => Previous,
            114 => Again,
            116 => Date,
            27 => Escape,
            _ => return None,
        }
    })
}

pub enum Message {
    Edit(isize),
    Typed(u64, u16),
    PagePoint(u64, f32, f32),
    Caret,
    Focus,
    /// The text has the keys now, by a click in it.
    Writing,
    Action(Action),
    /// Something to tell the person.
    Say(String),
    Open(Vec<PathBuf>),
    Loaded(Vec<Result<Opened>>),
    Session(Result<(Session, Vec<Document>)>),
    Saved(u64, u64, bool, Result<Kept>),
    SaveTo(u64, PathBuf, bool),
    Watch(u64, PathBuf, Option<FileWatch>),
    Disk(u64, PathBuf, Option<SystemTime>),
    Compared(u64, u64, Option<SystemTime>, Result<String>),
    Reload(u64, u64, bool, Result<Opened>),
    /// What a text reads as now.
    Ready(u64, u64, Result<Content>),
    Count(u64, u64, (usize, usize)),
    /// A search in a version of a tab's text: what was looked for, and how it went.
    Found(u64, u64, Search, Task, Result<Match>),
    Closed(Result<()>),
    Picture(u64, String, Option<Arc<Image>>),
    PdfPage(u64, usize, pdf::Shape, Arc<Image>),
    PdfWords(u64, usize, Result<Vec<Word>>),
    Unlocked(u64, Result<Option<pdf::Loaded>>),
    /// The notes changed on disk.
    Stale,
    Notes(Vec<Note>),
    NotesWatch(glaze_fswatch::Watch),
    NotesFound(String, Vec<(Note, String)>),
    /// A picture was pasted: its bytes, and then how the note names it.
    Pasted(Vec<u8>),
    Kept(u64, Result<String>),
    /// Words that seem misspelt, in a version of a tab's text.
    Spelled(u64, u64, Vec<Range<i32>>),
    /// A menu was asked for on one of them, and what to offer there.
    Misspelt(Range<i32>, (i32, i32)),
    Offers(Fix, (i32, i32)),
    /// A click with Ctrl on a line, and where in it.
    Follow(String, usize),
    Folder(PathBuf),
}
/// Where a document was saved, when, and the name it was given from its words.
pub struct Kept {
    pub path: PathBuf,
    pub modified: SystemTime,
    pub named: Option<String>,
}

/// What a tab shows.
pub enum Show {
    /// Its text, in the editor.
    Text,
    Page(Page),
    Grid(Grid),
    Pdf(RefCell<Pdf>),
    /// A PDF's password, as typed so far, and whether the last one was wrong.
    Locked(String, bool),
}

pub struct Tab {
    pub id: u64,
    pub doc: Document,
    pub kind: Kind,
    pub show: Show,
    /// One of the person's notes: it saves itself.
    pub note: bool,
    /// The name its file got from its first line, while it still follows that.
    named: Option<String>,
    pub section: Section,
    pub edit: Option<Rc<Editor>>,
    pub dirty: bool,
    pub conflict: bool,
    /// When the file in conflict was last changed, as the watcher found it.
    disk: Option<SystemTime>,
    pub version: u64,
    pub pending: bool,
    pub count: (usize, usize),
    pub saving: bool,
    watch: Option<FileWatch>,
}
impl Tab {
    fn new(id: u64, doc: Document, kind: Kind) -> Self {
        Self {
            id,
            section: Section::at(&doc.text, 0),
            doc,
            kind,
            show: Show::Text,
            note: false,
            named: None,
            edit: None,
            dirty: false,
            conflict: false,
            disk: None,
            version: 0,
            pending: false,
            count: (0, 0),
            saving: false,
            watch: None,
        }
    }
    /// An empty note, not in the folder until something is written.
    fn note(id: u64) -> Self {
        Self { note: true, ..Self::new(id, Document::default(), Kind::Markdown) }
    }
    pub fn name(&self) -> String {
        match (&self.doc.path, self.note) {
            (Some(path), true) => path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
            (None, true) => {
                let name = library::name_of(&self.doc.text);
                if self.doc.text.trim().is_empty() { "New note".into() } else { name }
            }
            _ => self.doc.name(),
        }
    }
    pub fn changed(&mut self) {
        self.version += 1;
        self.dirty = true;
        self.pending = true;
    }
    fn edited(&self) -> bool {
        self.edit.as_ref().is_some_and(|e| e.modified())
    }
    fn blank(&self) -> bool {
        self.doc.path.is_none() && !self.dirty && !self.edited()
    }
    fn sync(&mut self) -> Result<()> {
        // Native edits can precede the queued EN_CHANGE notification.
        if !self.pending && self.edited() {
            self.changed();
        }
        if self.pending {
            if let Some(edit) = &self.edit {
                let part = edit.text()?;
                if self.section.whole(&self.doc.text) {
                    self.section.bytes.end = part.len();
                    self.doc.text = Arc::new(part);
                } else {
                    self.section.write(Arc::make_mut(&mut self.doc.text), &part)
                }
                edit.saved();
            }
            self.pending = false
        }
        Ok(())
    }
    /// Another text in place of all of it.
    fn set(&mut self, text: String) {
        self.section = Section::at(&text, 0);
        self.doc.text = Arc::new(text);
        self.edit = None;
        self.changed();
        self.pending = false;
    }
    pub fn grid(&mut self) -> Option<&mut Grid> {
        match &mut self.show {
            Show::Grid(g) => Some(g),
            _ => None,
        }
    }
    pub fn pdf(&mut self) -> Option<&mut Pdf> {
        match &mut self.show {
            Show::Pdf(p) => Some(p.get_mut()),
            _ => None,
        }
    }
    pub fn page(&mut self) -> Option<&mut Page> {
        match &mut self.show {
            Show::Page(p) => Some(p),
            _ => None,
        }
    }
    pub fn writing(&self) -> bool {
        matches!(self.show, Show::Text)
    }
    /// Whether formatting marks mean something in what is being written.
    pub fn formats(&self) -> bool {
        self.writing() && matches!(self.kind, Kind::Markdown)
    }
    pub fn notepad(&self) -> bool {
        self.writing() && !self.formats()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarMenu {
    File,
    Edit,
    View,
}

/// An open menu, and where it was asked for.
#[derive(Clone, PartialEq)]
pub enum OpenMenu {
    File,
    Bar(BarMenu),
    Encoding,
    Endings,
    Edit(f32, f32),
    Note(PathBuf, f32, f32),
}

pub struct App {
    pub window: Window,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub strip: TabStripState,
    pub panel: Option<Panel>,
    pub menu: Option<OpenMenu>,
    pub search: Search,
    /// What a search said of a version of a tab's text: which match of how many.
    pub matched: Option<(u64, u64, String)>,
    /// A replacement is on its way; the match after it is looked for next.
    look_on: bool,
    pub settings: Settings,
    pub dark_pages: bool,
    /// Whether the sidebar shows, and in it the headings of what is read instead of the notes.
    pub side: bool,
    pub contents: bool,
    /// The first line or page in sight, when the view last ran.
    top: usize,
    pub zoom: usize,
    pub notice: String,
    pub comparison: Option<String>,
    pub loading: usize,
    pub closing: bool,
    pub parent: Option<HWND>,
    pub pictures: Pool<Wanted>,
    /// Started with the first text to check.
    spelling: Option<Pool<Job>>,
    /// The misspelt word the open menu is about.
    pub fix: Option<Fix>,
    pub notes: Arc<Vec<Note>>,
    pub query: String,
    pub found: Option<Vec<(Note, String)>>,
    /// The notes folder is being read, and must be again.
    scan: Option<bool>,
    folder: Option<PathBuf>,
    folder_watch: Option<glaze_fswatch::Watch>,
    handle: Handle<Message>,
    session: Option<Session>,
    serial: u64,
    restoring: bool,
    quit: bool,
    blank_start: bool,
}

fn same_file(a: &Path, b: &Path) -> bool {
    let key = |path: &Path| {
        let path = path.to_string_lossy().replace('/', "\\").to_lowercase();
        let path = path.trim_end_matches('\\');
        if let Some(rest) = path.strip_prefix(r"\\?\unc\") {
            format!(r"\\{rest}")
        } else {
            path.strip_prefix(r"\\?\").unwrap_or(path).to_owned()
        }
    };
    a == b || key(a) == key(b)
}

#[test]
fn a_file_reopened_from_the_shell_keeps_its_original_tab() {
    assert!(same_file(Path::new(r"\\?\D:\Notes\File.TXT"), Path::new("d:/notes/file.txt")));
    assert!(same_file(Path::new(r"\\?\UNC\host\share\file"), Path::new(r"\\host\share\file")));
    assert!(!same_file(Path::new("d:/notes/file.txt"), Path::new("d:/other/file.txt")));
}

impl App {
    pub fn new(args: &[String], handle: Handle<Message>) -> Result<Self> {
        let plain = args == ["--plain"];
        let paths = args.iter().filter(|s| !plain && s.as_str() != "--separate").map(PathBuf::from).collect::<Vec<_>>();
        let settings = Settings::load();
        let blank = paths.is_empty();
        let mut app = Self {
            window: Window::default(),
            tabs: vec![if plain { Tab::new(0, Document::default(), Kind::Plain) } else { Tab::note(0) }],
            active: 0,
            strip: TabStripState::default(),
            panel: None,
            menu: None,
            search: Search::default(),
            matched: None,
            look_on: false,
            dark_pages: settings.dark_pages,
            // A file opened from somewhere else has the window to itself.
            side: settings.side && blank && !plain,
            contents: false,
            top: 0,
            zoom: 100,
            notice: String::new(),
            comparison: None,
            loading: 0,
            closing: false,
            parent: None,
            pictures: page::pictures(&handle),
            spelling: None,
            fix: None,
            notes: Arc::default(),
            query: String::new(),
            found: None,
            scan: None,
            folder: settings.notes().map_err(|e| log::warn!("no folder for notes: {e:#}")).ok(),
            folder_watch: None,
            handle,
            session: None,
            serial: 0,
            restoring: false,
            quit: false,
            blank_start: blank,
            settings,
        };
        if app.side {
            app.read_notes();
        }
        if !blank {
            app.open(paths)
        }
        Ok(app)
    }
    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }
    pub fn current(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }
    fn index(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }
    /// How wide the document's part of the window is.
    pub fn room(&self) -> f32 {
        self.window.size().0 - if self.sided() { view::SIDE } else { 0.0 }
    }
    /// Whether there is room for the sidebar that was asked for.
    pub fn sided(&self) -> bool {
        self.side && self.window.size().0 >= 420.0 + view::SIDE
    }

    fn count(&self, i: usize) {
        let t = &self.tabs[i];
        let (id, v, s) = (t.id, t.version, t.doc.text.clone());
        let paper = match &t.show {
            Show::Page(p) if matches!(t.kind, Kind::Fixed) => Some(block::plain(&p.paper.blocks)),
            _ => None,
        };
        if paper.is_some() || !s.is_empty() || v > 0 {
            self.handle.spawn("note-count", move |h| {
                let s = paper.as_deref().unwrap_or(&s);
                h.send(Message::Count(id, v, (s.chars().count(), s.split_whitespace().count())))
            });
        }
    }
    /// A pause in writing: takes the text over, and keeps it if it is a note.
    pub fn refresh(&mut self) {
        if let Err(e) = self.current().sync() {
            self.notice = e.to_string();
            return;
        }
        self.count(self.active);
        let searching = matches!(self.panel, Some(Panel::Find | Panel::Replace));
        if searching && self.tab().writing() && self.matched.as_ref().is_none_or(|m| m.1 != self.tab().version) {
            self.look(false);
        }
        self.spell(None);
        self.keep(self.active, false);
        self.name();
    }
    /// Checks the spelling of what is being written, on a thread of its own.
    fn spell(&mut self, keep: Option<(String, bool)>) {
        let t = &self.tabs[self.active];
        let Some(e) = t.edit.as_ref().filter(|_| t.writing()) else { return };
        let part = t.section.bytes.clone();
        let words = match t.kind {
            Kind::Markdown => true,
            // Logs and settings are written by programs.
            Kind::Plain => t.doc.path.as_ref().is_none_or(|p| p.extension().is_none_or(|e| e.eq_ignore_ascii_case("txt"))),
            _ => false,
        };
        if !words || !self.settings.spelling || part.len() > spell::LONGEST || self.window.is_headless() {
            return e.misspelt(Vec::new());
        }
        let job = Job::Check { tab: t.id, version: t.version, text: t.doc.text.clone(), part, keep };
        let pool = self.spelling.get_or_insert_with(|| spell::pool(&self.handle));
        pool.push(job);
        pool.keep(1);
    }
    fn name(&mut self) {
        let app = if self.tab().notepad() { "Notepad" } else { "Notes" };
        let title = format!("{} — {app}", self.tab().name());
        self.window.set_title(title);
    }
    fn watch(&self, i: usize) {
        if self.window.is_headless() {
            return;
        }
        let t = &self.tabs[i];
        let Some(path) = t.doc.path.clone() else {
            return;
        };
        let id = t.id;
        self.handle.spawn("note-watch", move |h| {
            let tx = h.clone();
            let p = path.clone();
            let watch = FileWatch::new(&path, move || {
                tx.send(Message::Disk(id, p.clone(), document::modified(&p)))
            })
            .ok();
            h.send(Message::Disk(id, path.clone(), document::modified(&path)));
            h.send(Message::Watch(id, path, watch));
        })
    }
    pub fn open(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() || self.closing {
            return;
        }
        if let [path] = &paths[..]
            && let Some(i) = self.tabs.iter().position(|t| t.doc.path.as_ref().is_some_and(|p| same_file(p, path)))
        {
            self.activate(i);
            return;
        }
        self.loading += 1;
        self.handle.spawn("notes-open", move |h| {
            let open = |p: PathBuf| {
                let name = p.file_name().unwrap_or(p.as_os_str()).to_string_lossy().into_owned();
                open::open(std::path::absolute(&p)?).with_context(|| format!("Could not open {name}"))
            };
            h.send(Message::Loaded(paths.into_iter().map(open).collect()))
        })
    }
    fn remember(&mut self, path: PathBuf) {
        if self.ours(&path) {
            return;
        }
        self.settings.recent.retain(|p| !same_file(p, &path));
        self.settings.recent.insert(0, path);
        self.settings.recent.truncate(12);
    }
    /// Whether a file is one of the notes.
    fn ours(&self, path: &Path) -> bool {
        library::is_note(path) && self.folder.as_ref().is_some_and(|f| path.starts_with(f))
    }
    fn add(&mut self, opened: Opened, dirty: bool) {
        if !dirty && let Some(path) = &opened.doc.path
            && let Some(i) = self.tabs.iter().position(|t| t.doc.path.as_ref().is_some_and(|p| same_file(p, path)))
        {
            self.activate(i);
            return;
        }
        self.serial += 1;
        let Opened { doc, kind, content } = opened;
        let mut tab = Tab::new(self.serial, doc, kind);
        tab.dirty = dirty;
        if let Some(path) = tab.doc.path.clone() {
            tab.note = matches!(kind, Kind::Markdown) && self.ours(&path);
            self.remember(path)
        }
        // Notes open to be written in, everything else to be read.
        if !dirty && !tab.note && !(tab.kind.reads() && tab.doc.text.is_empty()) && let Some(content) = content {
            tab.show = self.showing(tab.id, content);
        }
        let locked = matches!(tab.show, Show::Locked(..));
        self.push(tab);
        if locked {
            self.window.focus("password");
        }
    }
    fn push(&mut self, tab: Tab) {
        if self.tabs.len() == 1 && self.tab().blank() {
            self.tabs[0] = tab
        } else {
            self.tabs.push(tab)
        }
        let i = self.tabs.len() - 1;
        // Beside a document, its headings say more than the notes do.
        self.contents = !self.tabs[i].note;
        self.count(i);
        self.watch(i);
        self.activate(i);
    }
    fn showing(&self, id: u64, content: Content) -> Show {
        match content {
            Content::Page(paper) => Show::Page(Page::new(paper)),
            Content::Sheets(sheets) => Show::Grid(Grid::new(sheets)),
            Content::Pdf(document) => Show::Pdf(RefCell::new(Pdf::new(id, document, &self.handle))),
            Content::Locked => Show::Locked(String::new(), false),
        }
    }
    /// Reads the tab's text again for its page.
    fn derive(&self, i: usize) {
        let t = &self.tabs[i];
        let (id, v, kind, doc, breaks) = (t.id, t.version, t.kind, t.doc.clone(), t.note);
        self.handle.spawn("note-read", move |h| {
            h.send(Message::Ready(id, v, open::read(kind, &doc, breaks)));
        });
    }
    pub fn activate(&mut self, i: usize) {
        if i >= self.tabs.len() || self.closing {
            return;
        }
        if i != self.active && self.active < self.tabs.len() {
            if self.current().sync().is_ok() {
                self.keep(self.active, false);
            }
            if let Some(e) = &self.tab().edit {
                e.hide()
            }
            self.contents = !self.tabs[i].note;
        }
        self.active = i;
        self.comparison = None;
        self.menu = None;
        self.panel = if self.tab().conflict {
            Some(Panel::Disk)
        } else {
            None
        };
        self.name();
        let id = self.tab().id;
        self.window.reveal(format!("tabs/tab/{id}"));
        if self.tab().note {
            self.read_notes();
        }
        if let Some(hwnd) = self.parent
            && self.tab().edit.is_none()
            && self.tab().writing()
        {
            let t = self.tab();
            let dress = match t.kind {
                Kind::Markdown => Some(Dress::Markdown),
                Kind::Code(rules) => Some(Dress::Code(rules)),
                _ => None,
            };
            match Editor::new(hwnd, &t.doc.text[t.section.bytes.clone()], dress) {
                Ok(e) => self.current().edit = Some(e),
                Err(e) => self.notice = e.to_string(),
            }
            self.spell(None);
        }
        self.focus();
    }
    pub fn strip_event(&mut self, event: TabEvent) {
        let at = |m: &Self, id: &str| id.parse().ok().and_then(|id| m.index(id));
        match event {
            TabEvent::Select(id) => _ = at(self, &id).map(|i| self.activate(i)),
            TabEvent::Close(id) => {
                if let Some(i) = at(self, &id) {
                    self.activate(i);
                    self.action(Action::Close);
                }
            }
            TabEvent::Reorder(id, to) => {
                if let Some(from) = at(self, &id)
                    && to < self.tabs.len()
                {
                    let here = self.tab().id;
                    let tab = self.tabs.remove(from);
                    self.tabs.insert(to, tab);
                    self.active = self.index(here).unwrap_or(0);
                }
            }
            // Dragged out of the strip: a window of its own.
            TabEvent::TornOut(id) => {
                if let Some(i) = at(self, &id).filter(|_| self.tabs.len() > 1) {
                    self.activate(i);
                    if let (Some(path), false) = (&self.tab().doc.path, self.tab().dirty)
                        && let Ok(program) = std::env::current_exe()
                        && std::process::Command::new(program).args(["--separate", "--"]).arg(path).spawn().is_ok()
                    {
                        self.discard();
                    }
                }
            }
            TabEvent::New => self.action(Action::NewTab),
        }
    }
    /// Gives the keyboard to what is written or read, so keys scroll a page right away.
    fn focus(&mut self) {
        if self.menu.is_some() {
            return;
        }
        let key = match &self.tab().show {
            Show::Page(_) => "page",
            Show::Pdf(_) => "pages",
            Show::Grid(_) => "grid",
            Show::Text => {
                if let Some(e) = &self.tab().edit {
                    e.request_focus()
                } else if self.window.is_headless() && self.tab().doc.text.is_empty() {
                    self.window.focus("document");
                }
                return;
            }
            Show::Locked(..) => return,
        };
        self.window.focus(key);
    }
    /// Hands the keyboard to the window's own controls.
    pub fn leave_text(&self) {
        if let Some(e) = &self.tab().edit {
            e.toolbar_focus()
        }
    }
    pub fn return_to_text(&mut self) {
        if self.panel.is_none() && self.tab().writing() {
            self.focus();
        }
    }
    pub fn dismiss(&mut self) {
        self.comparison = None;
        self.panel = None;
        self.menu = None;
        self.focus()
    }
    pub fn discard(&mut self) {
        if self.tab().saving {
            return;
        }
        let plain = self.tab().notepad();
        self.tabs.remove(self.active);
        if self.tabs.is_empty() {
            self.serial += 1;
            self.tabs.push(if plain { Tab::new(self.serial, Document::default(), Kind::Plain) } else { Tab::note(self.serial) });
        }
        self.active = self.active.min(self.tabs.len() - 1);
        self.activate(self.active)
    }
    /// Keeps a note in its folder. Nothing is asked: that is what makes it a note.
    fn keep(&mut self, i: usize, close: bool) {
        let headless = self.window.is_headless();
        let Some(folder) = self.folder.clone() else { return };
        let t = &mut self.tabs[i];
        if !t.note || !t.dirty || t.saving || t.conflict || headless {
            return;
        }
        if t.doc.path.is_none() && t.doc.text.trim().is_empty() {
            return;
        }
        t.saving = true;
        let (id, v, doc, named) = (t.id, t.version, t.doc.clone(), t.named.clone());
        self.handle.spawn("note-keep", move |h| {
            h.send(Message::Saved(id, v, close, library::keep(&folder, &doc, named.as_deref())));
        });
    }
    pub fn save(&mut self, as_new: bool, close: bool) {
        if self.tab().saving || self.closing || matches!(self.tab().kind, Kind::Fixed) {
            return;
        }
        self.dismiss();
        if let Err(e) = self.current().sync() {
            self.notice = e.to_string();
            return;
        }
        let t = self.tab();
        let id = t.id;
        if !as_new && t.conflict {
            self.panel = Some(Panel::Disk);
            return;
        }
        if !as_new && t.note {
            self.keep(self.active, close);
            return;
        }
        if !as_new && let Some(path) = t.doc.path.clone() {
            self.write(id, path, close);
            return;
        }
        let name = match (&t.doc.path, t.note) {
            (Some(_), _) => t.doc.name(),
            (None, true) => format!("{}.md", t.name()),
            _ => "Untitled.txt".into(),
        };
        self.ask_name(&name, move |path| Message::SaveTo(id, path, close));
    }
    /// Where the shown document lies, for the windows that ask for another. Notes have no place
    /// that people go to.
    fn folder(&self) -> Option<PathBuf> {
        let t = self.tab();
        t.doc.path.as_deref().filter(|_| !t.note).and_then(Path::parent).map(Path::to_owned)
    }
    fn ask_name(&mut self, name: &str, then: impl Fn(PathBuf) -> Message + 'static) {
        let (h, name, folder) = (self.handle.clone(), name.to_owned(), self.folder());
        self.window.modal(move |_| {
            if let Some(path) = dialog::save_file("Save as", folder.as_deref(), &name) {
                h.send(then(path))
            }
        });
    }
    /// Keeps a document that is only read as a Markdown file, for writing in.
    fn export(&mut self) {
        let Show::Page(page) = &self.tab().show else { return };
        let text = block::markdown(&page.paper.blocks, str::to_owned);
        let name = Path::new(&self.tab().doc.name()).with_extension("").to_string_lossy().into_owned();
        self.serial += 1;
        let mut tab = Tab::note(self.serial);
        tab.set(if text.starts_with("# ") { text } else { format!("# {name}\n\n{text}") });
        self.tabs.push(tab);
        self.activate(self.tabs.len() - 1);
        self.refresh();
    }
    fn write(&mut self, id: u64, path: PathBuf, close: bool) {
        let Some(i) = self.index(id) else { return };
        let t = &mut self.tabs[i];
        if t.saving {
            return;
        }
        if let Err(e) = t.sync() {
            self.notice = e.to_string();
            return;
        }
        t.saving = true;
        let doc = t.doc.clone();
        let v = t.version;
        let headless = self.window.is_headless();
        self.handle.spawn("note-save", move |h| {
            let result = if path.metadata().is_ok_and(|m| m.permissions().readonly()) {
                Err(anyhow::anyhow!(
                    "This file is read-only. Save a copy instead."
                ))
            } else if headless {
                Err(anyhow::anyhow!("Open a window to save this file."))
            } else {
                doc.save(&path)
            };
            h.send(Message::Saved(id, v, close, result.map(|modified| Kept { path, modified, named: None })))
        });
    }
    /// Files dropped on the window: a picture goes into the note it was dropped on.
    pub fn dropped(&mut self, paths: &[PathBuf]) {
        let into = self.tab().formats() && self.tab().edit.is_some();
        let (pictures, files): (Vec<_>, Vec<_>) = paths.iter().cloned().partition(|p| into && picture::is_picture(p));
        for path in pictures {
            self.handle.spawn("note-picture", move |h| {
                h.send(match std::fs::read(&path) {
                    Ok(bytes) => Message::Pasted(bytes),
                    Err(error) => Message::Say(glaze_app::explain(&error.into())),
                });
            });
        }
        self.open(files);
    }
    /// The words searched for changed: by `typing`, or by opening the search with some in it,
    /// which leaves the caret where it is.
    pub fn look(&mut self, typing: bool) {
        self.matched = None;
        let query = self.search.query.clone();
        let line = matches!(self.panel, Some(Panel::Line));
        match &mut self.current().show {
            Show::Text if !query.is_empty() && !line => {
                self.search_text(if typing { Task::Look } else { Task::Count })
            }
            Show::Page(p) => {
                p.search(&query);
                if let Some(first) = p.hits.first() {
                    p.show(*first);
                }
            }
            Show::Grid(g) => g.search(&query),
            Show::Pdf(p) => {
                let p = p.get_mut();
                p.search(&query, p.rows.top());
                if let Some(hit) = p.find.hits.first() {
                    p.show(hit.0);
                }
            }
            _ => {}
        }
    }
    pub fn find(&mut self, task: Task) {
        self.notice.clear();
        if self.search.query.is_empty() {
            self.action(Action::Find);
            return;
        }
        let forward = task != Task::Previous;
        let line = self.search.query.trim().parse::<usize>().ok();
        match &mut self.current().show {
            Show::Text => {}
            Show::Page(p) => return p.step(forward),
            Show::Pdf(p) if task == Task::Line => {
                p.get_mut().show(line.unwrap_or(1).max(1) - 1);
                return self.dismiss();
            }
            Show::Pdf(p) => {
                let p = p.get_mut();
                if let Some(page) = p.step(forward) {
                    p.show(page);
                }
                return;
            }
            _ => return,
        }
        self.search_text(task);
    }
    fn search_text(&mut self, task: Task) {
        if let Err(e) = self.current().sync() {
            self.notice = e.to_string();
            return;
        }
        let t = self.tab();
        let (id, v, s) = (t.id, t.version, t.doc.text.clone());
        let range = t.edit.as_ref().map(|e| e.selection()).unwrap_or_default();
        let offset = t.section.offset;
        let query = self.search.clone();
        self.handle.spawn("note-find", move |h| {
            let result = query.run(&s, (offset + range.cpMin, offset + range.cpMax), task);
            h.send(Message::Found(id, v, query, task, result))
        });
    }
    pub fn compare(&mut self) {
        if let Err(error) = self.current().sync() {
            self.notice = error.to_string();
            return;
        }
        let t = self.tab();
        let Some(path) = t.doc.path.clone() else { return };
        let (id, version, disk, doc) = (t.id, t.version, t.disk, t.doc.clone());
        self.handle.spawn("note-compare", move |h| {
            h.send(Message::Compared(id, version, disk, crate::compare::disk(&doc, &path)));
        });
    }
    pub fn reload(&mut self) {
        if let Err(error) = self.current().sync() {
            self.notice = error.to_string();
            return;
        }
        let (id, path) = (self.tab().id, self.tab().doc.path.clone());
        let version = self.tab().version;
        if let Some(path) = path {
            self.handle.spawn("note-reload", move |h| {
                h.send(Message::Reload(id, version, true, open::open(path)))
            });
        }
    }
    pub fn keep_mine(&mut self) {
        let t = self.current();
        t.doc.modified = t.disk;
        t.conflict = false;
        t.dirty = true;
        self.dismiss();
        self.keep(self.active, false);
    }

    /// Reads the notes folder, now or once the reading under way is done.
    pub fn read_notes(&mut self) {
        if self.scan.is_some() || (self.folder_watch.is_some() && !self.notes.is_empty()) {
            return;
        }
        self.scan_notes();
    }
    fn scan_notes(&mut self) {
        if let Some(again) = &mut self.scan {
            *again = true;
            return;
        }
        let Some(folder) = self.folder.clone() else { return };
        self.scan = Some(false);
        let old = self.notes.clone();
        let watch = self.folder_watch.is_none() && !self.window.is_headless();
        self.handle.spawn("notes-scan", move |h| {
            // Watched first, so nothing is missed between the two.
            if watch && folder.is_dir() {
                let tx = h.clone();
                match glaze_fswatch::Watch::directory(&folder, true, move |_| tx.send(Message::Stale)) {
                    Ok(watch) => h.send(Message::NotesWatch(watch)),
                    Err(error) => log::warn!("watching the notes: {error:#}"),
                }
            }
            h.send(Message::Notes(library::scan(&folder, &old)));
        });
    }
    pub fn search_notes(&mut self, query: &str) {
        self.query = query.into();
        if query.trim().is_empty() {
            self.found = None;
            return;
        }
        let (notes, query) = (self.notes.clone(), self.query.clone());
        self.handle.spawn("notes-search", move |h| {
            let found = library::search(&notes, &query);
            h.send(Message::NotesFound(query, found));
        });
    }
    /// The notes that link to the one being read.
    pub fn linked(&self) -> Vec<&Note> {
        let t = self.tab();
        let Some(path) = t.doc.path.as_ref().filter(|_| t.note) else { return Vec::new() };
        let to_here = |n: &&Note| {
            n.path != *path && n.links.iter().any(|l| library::find(&self.notes, l).is_some_and(|n| n.path == *path))
        };
        self.notes.iter().filter(to_here).collect()
    }
    pub fn pin(&mut self, path: &Path) {
        let pins = &mut self.settings.pins;
        let had = pins.len();
        pins.retain(|p| p != path);
        if pins.len() == had {
            pins.push(path.into());
        }
        self.store();
    }
    fn store(&self) {
        if self.window.is_headless() {
            return;
        }
        let settings = self.settings.clone();
        self.handle.spawn("notes-settings", move |_| {
            if let Err(error) = settings.save() {
                log::warn!("keeping the settings of Notes: {error:#}");
            }
        });
    }
    /// Puts a file in the Recycle Bin, and closes it if it is open.
    pub fn recycle(&mut self, path: PathBuf) {
        let h = self.handle.clone();
        if let Some(i) = self.tabs.iter().position(|t| t.doc.path.as_ref() == Some(&path)) {
            // What is on disk is what goes: nothing may write it back.
            self.tabs[i].watch = None;
            self.tabs[i].dirty = false;
            self.tabs[i].edit = None;
            self.activate(i);
            self.discard();
        }
        self.window.modal(move |hwnd| match glaze_app::files::recycle(hwnd, &[path]) {
            Ok(_) => h.send(Message::Stale),
            Err(error) => h.send(Message::Say(glaze_app::explain(&error))),
        });
    }
    /// A new note that begins with a heading, or the note of that name.
    fn note_named(&mut self, name: &str, heading: &str) {
        if let Some(note) = library::find(&self.notes, name) {
            return self.open(vec![note.path.clone()]);
        }
        self.serial += 1;
        let mut tab = Tab::note(self.serial);
        let text = format!("# {heading}\n\n");
        tab.section = Section::at(&text, 0);
        tab.doc.text = Arc::new(text);
        // Its name is the link's, whatever the heading becomes.
        if let Some(folder) = &self.folder {
            tab.doc.path = Some(folder.join(format!("{}.md", library::name_of(name))));
        }
        self.push(tab);
        if let Some(e) = &self.tab().edit {
            let end = e.len() as i32;
            e.select(end, end);
        }
    }

    /// Asks for a printer, or for a PDF file's name, and prints what the tab shows.
    fn print(&mut self, edit: Option<Rc<Editor>>, file: bool) {
        let (h, folder) = (self.handle.clone(), self.folder());
        let t = self.tab();
        let name = t.doc.name();
        let pdf = Path::new(&name).with_extension("pdf").to_string_lossy().into_owned();
        let ask = move |owner, pages| -> Result<Option<Printer>> {
            if !file {
                return Ok(Printer::ask(owner, pages));
            }
            let path = dialog::save_file("Save as PDF", folder.as_deref(), &pdf);
            path.map(|p| Printer::file(&p)).transpose()
        };
        let work = match &t.show {
            // Formatted as it reads, not with its marks.
            Show::Text if file && t.kind.reads() => match open::read(t.kind, &t.doc, t.note) {
                Ok(Content::Page(paper)) => Work::Page(paper),
                Ok(Content::Sheets(sheets)) => Work::Page(Grid::new(sheets).paper()),
                Ok(_) => return,
                Err(error) => {
                    self.notice = glaze_app::explain(&error);
                    return;
                }
            },
            Show::Text => {
                let Some(e) = edit else { return };
                let full = (!t.section.whole(&t.doc.text)).then(|| t.doc.text.clone());
                return self.window.modal(move |owner| {
                    let print = || -> Result<()> {
                        let Some(printer) = ask(owner, None)? else { return Ok(()) };
                        let whole = full.map(|text| Editor::new(e.parent(), &text, None)).transpose()?;
                        whole.as_ref().unwrap_or(&e).print(&printer, &name)
                    };
                    if let Err(error) = print() {
                        h.send(Message::Say(glaze_app::explain(&error)));
                    }
                });
            }
            Show::Page(page) => Work::Page(page.paper.clone()),
            Show::Grid(grid) => Work::Page(grid.paper()),
            Show::Pdf(pdf) => Work::Pdf(pdf.borrow().document.clone()),
            Show::Locked(..) => return,
        };
        let pages = if let Work::Pdf(document) = &work { Some(document.pages()) } else { None };
        self.window.modal(move |owner| {
            let printer = match ask(owner, pages) {
                Ok(Some(printer)) => printer,
                Ok(None) => return,
                Err(error) => return h.send(Message::Say(glaze_app::explain(&error))),
            };
            h.send(Message::Say(if file { "Saving…".into() } else { format!("Printing {name}…") }));
            h.spawn("print", move |h| {
                h.send(Message::Say(match work.print(&printer, &name) {
                    Ok(()) if file => "The PDF was saved.".into(),
                    Ok(()) => format!("{name} was sent to the printer."),
                    Err(error) => glaze_app::explain(&error),
                }));
            });
        });
    }
}
impl Reader for App {
    fn fetch(&self, wanted: Wanted) -> Picture {
        self.pictures.push(wanted);
        Picture::Asked
    }
    fn tick(&mut self, at: usize, done: bool) {
        let i = self.active;
        if let Some(text) = markdown::tick(&self.tab().doc.text, at, done) {
            self.current().set(text);
            self.derive(i);
            self.keep(i, false);
        }
    }
    fn copy(&mut self, text: &str) {
        if let Some(owner) = self.parent
            && !text.is_empty()
            && let Err(error) = picture::copy_text(owner, &text.replace('\n', "\r\n"))
        {
            self.notice = glaze_app::explain(&error);
        }
    }
    /// Goes where a link leads. Nothing is run: only addresses, documents and pictures open.
    fn follow(&mut self, link: &str) {
        if self.window.is_headless() {
            return;
        }
        if let Some(name) = link.strip_prefix(NOTE) {
            self.read_notes();
            return self.note_named(name, name.rsplit('/').next().unwrap_or(name));
        }
        if let Some(tag) = link.strip_prefix(TAG) {
            self.side = true;
            self.contents = false;
            self.read_notes();
            return self.search_notes(&format!("#{tag}"));
        }
        let folder = self.tab().doc.path.as_deref().and_then(Path::parent).map(Path::to_owned);
        if let Some(page) = self.current().page() {
            let inside = link.strip_prefix('#').unwrap_or(link);
            if let Some(block) = page.paper.anchors.get(inside).or_else(|| page.paper.anchors.get(link)) {
                return page.show_block(*block);
            }
        }
        let lower = link.to_ascii_lowercase();
        if ["https://", "http://", "mailto:"].iter().any(|s| lower.starts_with(s)) {
            return shell_open(link);
        }
        if link.starts_with('#') || lower.contains("://") {
            return;
        }
        let Some(path) = folder.and_then(|f| open::beside(&f, link)) else { return };
        if picture::is_picture(&path) {
            shell_open(&path.to_string_lossy());
        } else {
            self.open(vec![path]);
        }
    }
}
impl App {
    pub fn action(&mut self, a: Action) {
        if self.closing {
            return;
        }
        use Action::*;
        if let Bar(which) = a {
            if self.tab().notepad() {
                self.leave_text();
                let next = OpenMenu::Bar(which);
                self.menu = (self.menu.as_ref() != Some(&next)).then_some(next);
                if self.menu.is_none() {
                    self.focus();
                }
            }
            return;
        }
        self.notice.clear();
        self.menu = None;
        let edit = self.tab().edit.clone().filter(|_| self.tab().writing());
        let formats = self.tab().formats();
        match a {
            // What is done to the text leaves an open search open.
            Mark(mark) => {
                if let Some(e) = edit.filter(|_| formats) {
                    e.mark(mark);
                    e.request_focus();
                }
                return;
            }
            Begin(mark) => {
                if let Some(e) = edit.filter(|_| formats) {
                    e.begin(mark);
                    e.request_focus();
                }
                return;
            }
            Link => {
                if let Some(e) = edit.filter(|_| formats) {
                    e.link();
                    e.request_focus();
                }
                return;
            }
            Undo | Redo | Cut | Copy | Paste | PastePlain | All => {
                if let Some(e) = &edit {
                    match a {
                        Undo => e.command(WM_UNDO),
                        Redo => e.command(EM_REDO),
                        Cut if !e.copy(true) => e.command(WM_CUT),
                        Copy if !e.copy(false) => e.command(WM_COPY),
                        Paste => e.command(WM_PASTE),
                        PastePlain => e.paste(true),
                        All => e.all(),
                        _ => {}
                    }
                    e.request_focus();
                } else {
                    let text = match &mut self.current().show {
                        Show::Grid(g) if a == All => {
                            g.all();
                            String::new()
                        }
                        Show::Grid(g) => g.text(),
                        Show::Pdf(p) => p.get_mut().text(),
                        _ => String::new(),
                    };
                    self.copy(&text);
                }
                return;
            }
            Menu(x, y) => {
                let scale = self.window.scale();
                self.menu = Some(OpenMenu::Edit(x as f32 / scale, y as f32 / scale));
                self.fix = None;
                return;
            }
            _ => {}
        }
        self.panel = None;
        match a {
            // Only a text has lines to go to, and a PDF pages.
            Line if !matches!(self.tab().show, Show::Text | Show::Pdf(_)) => {}
            Section(next) => {
                if let Err(e) = self.current().sync() {
                    self.notice = e.to_string();
                    return;
                }
                let t = self.tab();
                let at = if next {
                    t.section.bytes.end
                } else {
                    t.section.previous(&t.doc.text)
                };
                if at >= t.doc.text.len() || at == t.section.bytes.start {
                    return;
                }
                let mut section = crate::section::Section::at(&t.doc.text, at);
                if !next {
                    section.bytes.end = t.section.bytes.start
                }
                self.current().section = section;
                self.current().edit = None;
                self.activate(self.active);
            }
            New | Plain | NewTab => {
                self.serial += 1;
                let tab = if a == Plain || (a == NewTab && self.tab().notepad()) {
                    self.side = false;
                    Tab::new(self.serial, Document::default(), Kind::Plain)
                } else {
                    Tab::note(self.serial)
                };
                self.tabs.push(tab);
                self.activate(self.tabs.len() - 1);
            }
            Exit => { self.may_close(); }
            Today => {
                let now = glaze_app::when::local(SystemTime::now());
                let name = format!("{:04}-{:02}-{:02}", now.wYear, now.wMonth, now.wDay);
                self.note_named(&name, &glaze_app::when::date(&now));
            }
            Open => {
                let (h, folder) = (self.handle.clone(), self.folder());
                self.window
                    .modal(move |_| h.send(Message::Open(dialog::pick_files("Open", folder.as_deref(), true))))
            }
            Save | SaveAs => self.save(a == SaveAs, false),
            Export => self.export(),
            Close => self.close(),
            Next => self.activate((self.active + 1) % self.tabs.len()),
            Back => self.activate((self.active + self.tabs.len() - 1) % self.tabs.len()),
            Find | Replace | Line => {
                self.panel = Some(match a {
                    Replace if self.tab().writing() => Panel::Replace,
                    Line => Panel::Line,
                    _ => Panel::Find,
                });
                if matches!(a, Line) {
                    self.search.query.clear()
                } else if let Some(e) = &edit {
                    // What is chosen is most often what is meant.
                    let chosen = e.selected();
                    if !chosen.is_empty() && !chosen.contains('\n') && chosen.len() < 200 {
                        self.search.query = chosen;
                    }
                }
                self.look(false);
                self.window.focus("query");
            }
            Again => self.find(Task::Next),
            Previous => self.find(Task::Previous),
            Notes => {
                self.side = true;
                self.contents = false;
                self.read_notes();
                self.leave_text();
                self.window.focus("notes/query");
                return;
            }
            Side => {
                self.side = !self.side;
                self.settings.side = self.side;
                if self.side {
                    self.read_notes();
                }
                self.store();
            }
            Zoom(n) => {
                self.zoom = if n == 0 {
                    100
                } else {
                    (self.zoom as i32 + n).clamp(30, 500) as usize
                }
            }
            Wrap => self.settings.wrap = !self.settings.wrap,
            Numbers => self.settings.numbers = !self.settings.numbers,
            Spelling => {
                self.settings.spelling = !self.settings.spelling;
                self.spell(None);
            }
            Correct(i) => {
                let fix = self.fix.take();
                if let (Some(e), Some(fix)) = (&edit, fix)
                    && let Some(word) = fix.offers.get(i).filter(|_| e.word(&fix.place) == fix.word)
                {
                    e.correct(&fix.place, word);
                }
            }
            KeepWord(always) => {
                if let Some(fix) = self.fix.take() {
                    self.spell(Some((fix.word, always)));
                }
            }
            Dark => {
                self.dark_pages = !self.dark_pages;
                self.settings.dark_pages = self.dark_pages;
            }
            Date => {
                let time = glaze_app::when::local(SystemTime::now());
                let stamp = format!(
                    "{} {}",
                    glaze_app::when::time(&time),
                    glaze_app::when::date(&time)
                );
                if let Some(e) = &edit {
                    e.replace(&stamp)
                }
            }
            Print => {
                if let Err(e) = self.current().sync() {
                    self.notice = e.to_string();
                    return;
                }
                self.print(edit, false);
            }
            SavePdf => {
                if let Err(e) = self.current().sync() {
                    self.notice = e.to_string();
                    return;
                }
                self.print(edit, true);
            }
            Escape => {
                self.search_notes("");
                self.dismiss();
            }
            Font => {
                self.panel = Some(Panel::Font);
                self.window.focus("font")
            }
            Read => self.switch(),
            Folder => {
                let h = self.handle.clone();
                let start = self.folder.clone();
                self.window.modal(move |_| {
                    if let Some(folder) = dialog::pick_folder("Where notes are kept", start.as_deref()) {
                        h.send(Message::Folder(folder))
                    }
                });
            }
            _ => {}
        }
        if self.panel.is_none() {
            self.focus()
        } else {
            self.leave_text()
        }
    }
    pub fn reveal(&self, path: PathBuf) {
        self.handle.spawn("note-reveal", move |h| {
            if let Err(error) = glaze_app::files::reveal(&path) {
                h.send(Message::Say(glaze_app::explain(&error)));
            }
        });
    }
    fn close(&mut self) {
        if let Err(e) = self.current().sync() {
            self.notice = e.to_string();
            return;
        }
        let i = self.active;
        let t = self.tab();
        let empty = t.doc.path.is_none() && t.doc.text.trim().is_empty();
        if !t.dirty || t.note && empty {
            self.discard();
        } else if t.note && !t.conflict {
            self.keep(i, true);
        } else {
            self.panel = Some(Panel::Close);
        }
    }
    /// The first character received by a page in the portable input path.
    pub fn start_writing(&mut self, c: char) {
        let Show::Page(page) = &self.tab().show else { return };
        let at = page.source();
        self.switch();
        if let Some(e) = &self.tab().edit {
            e.replace(c.encode_utf8(&mut [0; 4]));
        } else if self.window.is_headless() && self.tab().doc.text.is_char_boundary(at) {
            let t = self.current();
            Arc::make_mut(&mut t.doc.text).insert(at, c);
            t.section.bytes.end += c.len_utf8();
            t.changed();
            self.refresh();
            self.window.focus("document");
        }
    }
    /// From writing to reading, or back, at the same place.
    fn switch(&mut self) {
        if !self.tab().kind.reads() {
            return;
        }
        if self.tab().writing() {
            if let Err(e) = self.current().sync() {
                self.notice = e.to_string();
                return;
            }
            self.keep(self.active, false);
            self.derive(self.active);
            return;
        }
        let at = match &self.tab().show {
            Show::Page(p) => p.source(),
            _ => 0,
        };
        let t = self.current();
        if !t.section.bytes.contains(&at) && at != t.section.bytes.end && t.doc.text.is_char_boundary(at) {
            t.section = Section::at(&t.doc.text, at);
            t.edit = None;
        }
        self.current().show = Show::Text;
        self.contents = false;
        self.activate(self.active);
        let t = self.tab();
        if let Some(e) = &t.edit
            && let Some(prefix) = t.doc.text.get(t.section.bytes.start..at)
        {
            let at = prefix.encode_utf16().count() as i32;
            e.select(at, at);
        }
    }
    pub fn unlock(&mut self) {
        let t = self.tab();
        let (Show::Locked(password, _), Some(path)) = (&t.show, t.doc.path.clone()) else { return };
        let (id, password) = (t.id, password.clone());
        self.handle.spawn("notes-open", move |h| {
            h.send(Message::Unlocked(id, pdf::load(&path, Some(&password))));
        });
    }

    fn receive(&mut self, message: Message) -> Result<()> {
        match message {
            Message::Say(e) => self.notice = e,
            Message::Caret => {}
            Message::PagePoint(id, x, y) => {
                if self.tab().id == id && let Some(page) = self.current().page() {
                    page.point.set(Some(glaze_app::glaze_ui::Point::new(x, y)));
                }
            }
            Message::Typed(id, unit) if self.tab().id == id => {
                if matches!(self.tab().show, Show::Page(_)) && self.tab().kind.reads() {
                    self.switch();
                }
                if self.tab().writing() && let Some(e) = &self.tab().edit {
                    e.type_unit(unit);
                }
            }
            Message::Typed(..) => {}
            Message::Spelled(id, version, places) => {
                let tab = self.tabs.iter().find(|t| t.id == id && t.version == version);
                if let Some(e) = tab.and_then(|t| t.edit.as_ref()) {
                    e.misspelt(places);
                }
            }
            Message::Misspelt(place, at) => {
                if let (Some(e), Some(pool)) = (&self.tab().edit, &self.spelling) {
                    pool.push(Job::Offer(Fix { word: e.word(&place), place, offers: Vec::new() }, at));
                }
            }
            Message::Offers(fix, at) => {
                self.action(Action::Menu(at.0, at.1));
                self.fix = Some(fix);
            }
            Message::Focus => {
                if self.panel.is_none() && self.menu.is_none() {
                    self.focus()
                }
            }
            Message::Writing => self.window.blur(),
            Message::Action(a) => self.action(a),
            Message::Open(paths) => self.open(paths),
            Message::Loaded(docs) => {
                self.loading -= 1;
                for doc in docs {
                    match doc {
                        Ok(doc) => self.add(doc, false),
                        Err(e) => self.notice = glaze_app::explain(&e),
                    }
                }
                if self.tab().edit.is_none() && self.parent.is_some() {
                    self.activate(self.active)
                }
            }
            Message::Session(session) => {
                self.restoring = false;
                let (session, docs) = session?;
                self.session = Some(session);
                for doc in docs {
                    let kind = doc.path.as_deref().map_or(Kind::Plain, Kind::of);
                    self.add(Opened { doc, kind, content: None }, true)
                }
            }
            Message::Edit(hwnd) => {
                if let Some(t) = self
                    .tabs
                    .iter_mut()
                    .find(|t| t.edit.as_ref().is_some_and(|e| e.hwnd.0 as isize == hwnd))
                {
                    t.changed();
                    if std::mem::take(&mut self.look_on) {
                        self.look(true);
                    }
                }
            }
            Message::SaveTo(id, path, close) => {
                if let Some(i) = self.index(id) {
                    let kind = Kind::of(&path);
                    self.tabs[i].note = self.ours(&path);
                    self.tabs[i].named = None;
                    // Another ending may mean another way to write.
                    if std::mem::discriminant(&kind) != std::mem::discriminant(&self.tabs[i].kind) && !matches!(kind, Kind::Fixed) {
                        self.tabs[i].sync()?;
                        self.tabs[i].kind = kind;
                        self.tabs[i].show = Show::Text;
                        self.tabs[i].edit = None;
                        self.activate(self.active);
                    }
                }
                self.write(id, path, close)
            }
            Message::Saved(id, v, close, result) => {
                if let Some(i) = self.index(id) {
                    let t = &mut self.tabs[i];
                    t.saving = false;
                    let kept = result?;
                    t.doc.modified = Some(kept.modified);
                    let moved = t.doc.path.as_ref() != Some(&kept.path);
                    t.doc.path = Some(kept.path.clone());
                    t.named = kept.named;
                    t.conflict = false;
                    t.dirty = t.version != v || t.edited();
                    let (dirty, note) = (t.dirty, t.note);
                    self.remember(kept.path);
                    if close && !dirty {
                        if i == self.active {
                            self.discard()
                        } else {
                            self.tabs.remove(i);
                            if i < self.active {
                                self.active -= 1
                            }
                        }
                    } else {
                        if moved {
                            self.watch(i);
                        }
                        if i == self.active {
                            self.name();
                        }
                    }
                    if note && self.folder_watch.is_none() {
                        // The first note made the folder.
                        self.scan_notes();
                    }
                }
            }
            Message::Watch(id, path, w) => {
                if let Some(i) = self.index(id)
                    && self.tabs[i].doc.path.as_ref() == Some(&path)
                {
                    self.tabs[i].watch = w
                }
            }
            Message::Compared(id, version, disk, result) => {
                let t = self.tab();
                if self.panel == Some(Panel::Disk) && (t.id, t.version, t.disk) == (id, version, disk) {
                    self.comparison = Some(result?);
                    self.leave_text();
                    self.window.focus("comparison");
                }
            }
            Message::Disk(id, path, modified) => {
                if let Some(i) = self.index(id) {
                    let t = &mut self.tabs[i];
                    if !t.saving && t.doc.path.as_ref() == Some(&path) && t.doc.modified != modified
                    {
                        if t.dirty || t.edited() || modified.is_none() {
                            t.conflict = true;
                            t.disk = modified;
                            if self.active == i {
                                self.comparison = None;
                                self.panel = Some(Panel::Disk)
                            }
                        } else {
                            let v = t.version;
                            self.handle.spawn("note-reload", move |h| {
                                h.send(Message::Reload(id, v, false, open::open(path)))
                            });
                        }
                    }
                }
            }
            Message::Reload(id, v, confirmed, result) => {
                if let Some(i) = self.index(id) {
                    let opened = result?;
                    let t = &mut self.tabs[i];
                    if t.saving || t.doc.path != opened.doc.path {
                        return Ok(());
                    }
                    if t.version != v || t.edited() || (t.dirty && !confirmed) {
                        t.conflict = true;
                        t.disk = opened.doc.modified;
                        if i == self.active {
                            self.panel = Some(Panel::Disk)
                        }
                    } else {
                        let write = !matches!(opened.kind, Kind::Fixed)
                            && (t.writing() || opened.doc.text.is_empty() || opened.content.is_none());
                        t.kind = opened.kind;
                        t.note &= matches!(t.kind, Kind::Markdown);
                        t.section = Section::at(&opened.doc.text, 0);
                        t.doc = opened.doc;
                        t.edit = None;
                        t.dirty = false;
                        t.pending = false;
                        t.conflict = false;
                        t.version += 1;
                        if write {
                            t.show = Show::Text;
                        } else if let Some(content) = opened.content {
                            let show = self.showing(id, content);
                            self.show(i, show);
                        }
                        self.count(i);
                        if i == self.active {
                            self.activate(i)
                        }
                    }
                }
            }
            Message::Ready(id, v, content) => {
                if let Some(i) = self.index(id)
                    && self.tabs[i].version == v
                {
                    let show = self.showing(id, content?);
                    let at = self.tabs[i].edit.as_ref().map(|e| self.tabs[i].section.bytes.start + e.byte());
                    let wrote = self.tabs[i].writing();
                    self.show(i, show);
                    let t = &mut self.tabs[i];
                    if let (true, Some(at), Show::Page(page)) = (wrote, at, &t.show) {
                        page.show_source(at);
                    }
                    if let Some(e) = &t.edit {
                        e.toolbar_focus();
                        e.hide();
                    }
                    if self.panel.is_some() {
                        self.look(false);
                    } else if wrote && i == self.active {
                        self.focus()
                    }
                }
            }
            Message::Count(id, v, count) => {
                if let Some(i) = self.index(id)
                    && self.tabs[i].version == v
                {
                    self.tabs[i].count = count
                }
            }
            Message::Found(id, v, search, task, result) => {
                // Typing went on: the answer to the last letter is still to come.
                let late = matches!(task, Task::Look | Task::Count) && search != self.search;
                if self.tab().id == id && self.tab().version == v && !late {
                    // Beside the field, while it is there to say it.
                    if matches!(self.panel, Some(Panel::Find | Panel::Replace)) {
                        let said = match &result {
                            Ok(hit) if task == Task::Count => format!("{} found", glaze_app::parts::count(hit.place.1)),
                            Ok(hit) => format!("{} of {}", hit.place.0, glaze_app::parts::count(hit.place.1)),
                            Err(e) if e.to_string() == "No matches." => "Not found".into(),
                            Err(e) => e.to_string().trim_end_matches('.').to_owned(),
                        };
                        self.matched = Some((id, v, said));
                        if result.is_err() {
                            return Ok(());
                        }
                    }
                    let hit = result?;
                    if task == Task::Count {
                        return Ok(());
                    }
                    self.look_on = matches!(task, Task::Replace | Task::All);
                    let t = self.tab();
                    if !t.section.whole(&t.doc.text) {
                        if hit.end == -1 {
                            if let Some(s) = hit.insert {
                                self.current().set(s);
                                self.count(self.active);
                                self.activate(self.active);
                            }
                            return Ok(());
                        }
                        if hit.start < t.section.offset
                            || hit.end
                                > t.section.offset
                                    + t.doc.text[t.section.bytes.clone()].encode_utf16().count()
                                        as i32
                        {
                            let panel = self.panel;
                            self.current().section =
                                Section::containing(&self.tab().doc.text, hit.start, hit.end);
                            self.current().edit = None;
                            self.activate(self.active);
                            self.panel = panel;
                        }
                    }
                    if let Some(e) = &self.tab().edit {
                        let offset = self.tab().section.offset;
                        e.select(hit.start - offset, hit.end - offset);
                        if let Some(s) = hit.insert {
                            e.replace(&s)
                        }
                    }
                    if self.panel == Some(Panel::Line) {
                        self.dismiss()
                    }
                }
            }
            Message::Closed(result) => {
                self.closing = false;
                result?;
                self.window.close();
            }
            Message::Picture(id, name, image) => {
                if let Some(page) = self.index(id).and_then(|i| self.tabs[i].page()) {
                    page.picture(name, image);
                }
            }
            Message::PdfPage(id, page, shape, image) => {
                if let Some(pdf) = self.index(id).and_then(|i| self.tabs[i].pdf()) {
                    pdf.drawn(page, shape, image);
                }
            }
            Message::PdfWords(id, page, words) => {
                if let Some(pdf) = self.index(id).and_then(|i| self.tabs[i].pdf()) {
                    let found = pdf.find.hits.len();
                    // A page Windows can't read has no words; the search goes on without it.
                    let words = words.map_err(|e| log::warn!("reading a page: {e:#}")).unwrap_or_default();
                    pdf.known(page, words);
                    if found == 0 && let Some(hit) = pdf.find.hits.first() {
                        pdf.show(hit.0);
                    }
                }
            }
            Message::Unlocked(id, result) => {
                if let Some(i) = self.index(id) {
                    let show = match result? {
                        Some(document) => self.showing(id, Content::Pdf(document)),
                        None => Show::Locked(String::new(), true),
                    };
                    self.tabs[i].show = show;
                    if i == self.active {
                        self.focus()
                    }
                }
            }
            Message::Stale => self.scan_notes(),
            Message::NotesWatch(watch) => self.folder_watch = Some(watch),
            Message::Notes(notes) => {
                self.notes = Arc::new(notes);
                if self.scan.take() == Some(true) {
                    self.scan_notes();
                }
                if self.found.is_some() {
                    self.search_notes(&self.query.clone());
                }
            }
            Message::NotesFound(query, found) => {
                if query == self.query {
                    self.found = Some(found)
                }
            }
            Message::Pasted(bytes) => {
                self.current().sync()?;
                let t = self.tab();
                let (id, name) = (t.id, t.name());
                let beside = t.doc.path.as_deref().and_then(Path::parent).map(Path::to_owned);
                let folder = beside.or_else(|| self.folder.clone().filter(|_| t.note));
                let folder = folder.context("Save this file first, so the picture has a place beside it.")?;
                self.handle.spawn("note-picture", move |h| {
                    h.send(Message::Kept(id, library::keep_picture(&folder, &library::name_of(&name), &bytes)));
                });
            }
            Message::Kept(id, name) => {
                let name = name?;
                if let Some(e) = self.index(id).and_then(|i| self.tabs[i].edit.clone()) {
                    e.replace(&format!("![]({name})"));
                }
            }
            Message::Follow(line, at) => {
                // The link under the pointer, as the page would have it.
                let blocks = markdown::read(&line, false);
                let spans = blocks.iter().filter_map(|b| match &b.kind {
                    block::Kind::Text(s) | block::Kind::Heading(_, s) => Some(s),
                    _ => None,
                });
                let mut links: Vec<_> = spans.flatten().filter_map(|s| Some((s.style.link.clone()?, s.text.clone()))).collect();
                // Its words, or its address, are where the click was.
                let near = |words: &str| line.match_indices(words).any(|(i, w)| (i.saturating_sub(2)..=i + w.len() + 2).contains(&at));
                links.sort_by_key(|(link, words)| {
                    let address = link.strip_prefix(NOTE).or_else(|| link.strip_prefix(TAG)).unwrap_or(link);
                    !(near(words) || near(address))
                });
                if let Some((link, _)) = links.first() {
                    self.follow(&link.clone());
                }
            }
            Message::Folder(folder) => {
                self.settings.folder = Some(folder.clone());
                self.folder = Some(folder);
                self.folder_watch = None;
                self.notes = Arc::default();
                self.store();
                self.scan_notes();
            }
        }
        Ok(())
    }
    /// Shows something else in a tab, at the same place when it is the same document.
    fn show(&mut self, i: usize, show: Show) {
        let t = &mut self.tabs[i];
        t.show = match (std::mem::replace(&mut t.show, Show::Text), show) {
            (Show::Page(old), Show::Page(new)) => Show::Page(new.after(old)),
            (_, new) => new,
        };
    }
}
/// Opens an address or a picture in the person's own app for it.
fn shell_open(what: &str) {
    // SAFETY: only what a person clicked; callers let through addresses and pictures.
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(what), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

impl Model for App {
    type Message = Message;
    fn window(&mut self) -> &mut Window {
        &mut self.window
    }
    fn view(&self) -> El<Self> {
        let t = self.tab();
        let reading = t.kind.reads() && matches!(t.show, Show::Page(_)) && self.panel.is_none() && self.menu.is_none();
        editor::reading(reading.then_some(t.id));
        view::page(self)
    }
    fn shortcut(&mut self, event: &glaze_app::glaze_ui::Event, mods: Modifiers) -> bool {
        if let glaze_app::glaze_ui::Event::Key(key) = event
            && let Some(OpenMenu::Bar(menu)) = self.menu
        {
            use BarMenu::*;
            let next = match (*key, menu) {
                (37, File) | (39, Edit) => View,
                (37, Edit) | (39, View) => File,
                (37, View) | (39, File) => Edit,
                (70, _) => File,
                (69, _) => Edit,
                (86, _) => View,
                _ => return false,
            };
            self.action(Action::Bar(next));
            return true;
        }
        if let glaze_app::glaze_ui::Event::Key(k) = event
            && self.menu.is_none()
            && let Some(action) = shortcut(*k, mods)
        {
            self.action(action);
            return true;
        }
        false
    }
    fn watched_scroll(&self) -> Option<&'static str> {
        match self.tab().show {
            Show::Pdf(_) => Some("pages"),
            Show::Page(_) if self.contents => Some("page"),
            _ => None,
        }
    }
    /// The page number and the marked heading change only with the first line in sight.
    fn scrolled(&mut self, _: f32) -> bool {
        let top = match &self.tab().show {
            Show::Pdf(pdf) => pdf.borrow().rows.top(),
            Show::Page(page) => page.rows.top(),
            _ => return false,
        };
        std::mem::replace(&mut self.top, top) != top
    }
    fn opened(&mut self, args: &[String]) {
        if args == ["--plain"] {
            self.action(Action::Plain);
        } else if args.is_empty() {
            self.action(Action::NewTab);
        } else {
            self.open(args.iter().map(PathBuf::from).collect());
        }
    }
    fn attached(&mut self, parent: HWND) {
        if let Err(e) = editor::attach(parent, self.handle.clone()) {
            self.notice = e.to_string();
            return;
        }
        self.parent = Some(parent);
        if self.blank_start {
            self.activate(0);
        }
        self.restoring = true;
        let restore = self.blank_start && !std::env::args().take_while(|a| a != "--").any(|a| a == "--inactive");
        self.handle.spawn("notes-restore", move |h| {
            let session = document::folder().and_then(|d| {
                if restore {
                    Session::claim(&d)
                } else {
                    Session::new(&d).map(|s| (s, vec![]))
                }
            });
            h.send(Message::Session(session))
        });
    }
    fn message(&mut self, msg: Message) {
        if let Err(e) = self.receive(msg) {
            self.notice = glaze_app::explain(&e)
        }
        if self.quit && !self.restoring && !self.tabs.iter().any(|t| t.saving) {
            self.quit = false;
            self.may_close();
        }
    }
    fn may_close(&mut self) -> bool {
        if self.window.is_headless() {
            return true;
        }
        if self.closing {
            return false;
        }
        if self.restoring || self.tabs.iter().any(|t| t.saving) {
            self.quit = true;
            return false;
        }
        let (mut drafts, mut notes) = (vec![], vec![]);
        for t in &mut self.tabs {
            if t.edited() {
                t.changed()
            }
            if t.dirty {
                if let Err(e) = t.sync() {
                    self.notice = e.to_string();
                    return false;
                }
                let empty = t.doc.path.is_none() && t.doc.text.trim().is_empty();
                if t.note && !t.conflict && !empty {
                    notes.push((t.doc.clone(), t.named.clone()));
                } else if !empty {
                    drafts.push(t.doc.clone());
                }
            }
        }
        let path = self.session.as_ref().map(|s| s.path.clone());
        let settings = self.settings.clone();
        let folder = self.folder.clone();
        self.closing = true;
        self.handle.spawn("notes-close", move |h| {
            for (doc, named) in notes {
                let kept = folder.as_ref().context("no folder for notes").and_then(|f| library::keep(f, &doc, named.as_deref()));
                if let Err(error) = kept {
                    log::warn!("a note became a draft: {error:#}");
                    drafts.push(doc);
                }
            }
            let store = || -> Result<()> {
                if let Some(path) = path {
                    Session::store(&path, &drafts)?
                } else if !drafts.is_empty() {
                    Session::store(&Session::new(&document::folder()?)?.path, &drafts)?
                }
                if let Err(error) = settings.save() {
                    log::warn!("keeping the settings of Notes: {error:#}");
                }
                Ok(())
            };
            h.send(Message::Closed(
                store().context("Could not keep these drafts"),
            ))
        });
        false
    }
}
