//! Picker mode shares navigation, the list and all preview work with Files.
use super::*;
use anyhow::{Context, ensure};
use std::{path::PathBuf, sync::mpsc::Sender};
#[path = "dialog.rs"]
pub(crate) mod dialog;

pub const RECENT: &str = "glaze:recent";
pub const PICTURE: &str = "glaze:clipboard.png";
pub const NAME: u32 = 50;
pub const FILTER: u32 = 51;
pub const ACCEPT: u32 = 52;
pub const DISMISS: u32 = 53;
pub const REPLACE: u32 = 54;
pub const KEEP: u32 = 55;

#[derive(PartialEq, Clone, Copy, Debug)]
pub enum Mode {
    Open,
    Save,
    Folder,
}

pub struct Filter {
    pub label: String,
    endings: Vec<String>,
}

impl Filter {
    // The common dialog exposes the description, not the underlying filter.
    // Leave complex patterns with Windows rather than silently broadening them.
    pub fn parse(label: String) -> Option<Self> {
        let patterns = label.strip_suffix(')')?.rsplit_once('(')?.1;
        let mut endings = Vec::new();
        for pattern in patterns.split(';').map(str::trim) {
            if matches!(pattern, "*" | "*.*") {
                endings.clear();
                break;
            }
            let suffix = pattern.strip_prefix("*.")?;
            if suffix.is_empty() || suffix.contains(['*', '?', '/', '\\', ':']) {
                return None;
            }
            endings.push(format!(".{suffix}"));
        }
        Some(Self { label, endings })
    }

    fn accepts(&self, name: &str) -> bool {
        self.endings.is_empty()
            || self.endings.iter().any(|e| {
                name.get(name.len().saturating_sub(e.len())..)
                    .is_some_and(|tail| tail.eq_ignore_ascii_case(e))
            })
    }
}

pub enum Answer {
    Cancel,
    Windows,
    /// One of the asking program's own buttons.
    Extra(usize),
    Choose {
        paths: Vec<String>,
        filter: usize,
        replace: bool,
    },
}

pub struct Request {
    pub mode: Mode,
    pub title: String,
    pub button: String,
    pub name: String,
    pub filters: Vec<Filter>,
    pub current: usize,
    /// What the asking program's own buttons say.
    pub extras: Vec<String>,
    pub answers: Sender<Answer>,
}

pub struct Picker {
    pub mode: Mode,
    pub title: String,
    pub button: String,
    pub filters: Vec<Filter>,
    pub current: usize,
    pub extras: Vec<String>,
    pub several: bool,
    pub replace: Option<String>,
    pub answers: Sender<Answer>,
    pub name: TextField,
    pub pending: bool,
    pub picture: Option<u32>,
    selected: Option<String>,
}

impl Picker {
    pub fn new(request: Request, name: TextField) -> Self {
        let Request {
            mode,
            title,
            button,
            filters,
            current,
            extras,
            answers,
            ..
        } = request;
        Self {
            mode,
            title,
            button,
            filters,
            current,
            extras,
            several: false,
            replace: None,
            answers,
            name,
            pending: false,
            picture: None,
            selected: None,
        }
    }

    pub fn save(&self) -> bool {
        self.mode == Mode::Save
    }

    fn accepts(&self, name: &str) -> bool {
        self.mode != Mode::Folder
            && self
                .filters
                .get(self.current)
                .is_none_or(|f| f.accepts(name))
    }

    pub fn visible(&self, entries: Arc<Vec<FileEntry>>) -> Arc<Vec<FileEntry>> {
        let clip = entries.first().is_some_and(|e| e.path == PICTURE);
        if !clip
            && self.mode != Mode::Folder
            && self
                .filters
                .get(self.current)
                .is_none_or(|f| f.endings.is_empty())
        {
            return entries;
        }
        Arc::new(
            entries
                .iter()
                .filter(|e| {
                    e.directory
                        || if e.path == PICTURE {
                            self.mode == Mode::Open && self.accepts("Picture.png")
                        } else {
                            self.accepts(&e.name)
                        }
                })
                .cloned()
                .collect(),
        )
    }

    fn ending(&self) -> Option<&str> {
        self.filters
            .get(self.current)?
            .endings
            .first()
            .map(String::as_str)
    }

    pub fn finish(&mut self, answer: Answer) {
        if !self.pending || matches!(answer, Answer::Cancel | Answer::Windows | Answer::Extra(_)) {
            self.pending = true;
            let _ = self.answers.send(answer);
        }
    }
}

pub enum Update {
    Ready(dialog::Start),
    Several(bool),
    Path(String, Option<String>),
    Replace(String),
    Submit(Vec<String>),
    Error(String),
}

impl App {
    pub fn picker_starting_selection(&mut self) -> Result<()> {
        if let Some(p) = &self.picker {
            match p.mode {
                Mode::Save => self.focus(Field::Name)?,
                Mode::Open if self.tabs[0].path != RECENT => {
                    let name = p.name.text()?;
                    if !name.is_empty() {
                        self.columns.pending_select = Some(
                            Path::new(&self.tabs[0].path)
                                .join(name)
                                .to_string_lossy()
                                .into_owned(),
                        );
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn read_selection_mode(&self, list: usize) {
        self.backend.ask_shell(move |_| {
            Ok(Some(Reply::Picker(Update::Several(
                dialog::several(list).unwrap_or(false),
            ))))
        });
    }

    pub fn multiple(&self) -> bool {
        self.picker.as_ref().is_none_or(|p| p.several)
    }

    pub fn pick_update(&mut self, update: Update) -> Result<()> {
        let Some(p) = &mut self.picker else {
            return Ok(());
        };
        match update {
            Update::Ready(start) => {
                let mode = start.request.mode;
                p.name.set_text(&start.request.name)?;
                *p = Picker::new(start.request, p.name.clone());
                self.navigate(start.path, true)?;
                self.picker_starting_selection()?;
                if mode == Mode::Open {
                    self.read_selection_mode(start.list);
                }
            }
            Update::Several(ok) => p.several = ok && p.mode == Mode::Open,
            Update::Path(folder, file) => {
                self.columns.pending_select = file;
                self.navigate(folder, true)?;
            }
            Update::Replace(path) => {
                p.pending = false;
                p.replace = Some(path);
                self.focus(Field::None)?;
                // The Enter that saved, pressed twice, must not cost a file.
                self.interaction.focus = Some(KEEP);
                self.interaction.focus_visible = true;
            }
            Update::Submit(paths) => {
                p.pending = false;
                p.finish(Answer::Choose {
                    paths,
                    filter: p.current,
                    replace: false,
                });
            }
            Update::Error(message) => {
                p.pending = false;
                self.fail(message);
            }
        }
        Ok(())
    }

    pub fn picker_selection(&mut self) -> Result<()> {
        let selected = self
            .single_item()
            .filter(|e| !e.directory)
            .map(|e| e.path.clone());
        if let Some(p) = &mut self.picker
            && p.save()
            && selected != p.selected
        {
            if let Some(path) = &selected {
                let name = if self.location.as_ref().is_some_and(|l| l.filesystem)
                    && self.query_text.is_empty()
                {
                    Path::new(path)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(path)
                } else {
                    path
                };
                p.name.set_text(name)?;
            }
            p.selected = selected;
        }
        Ok(())
    }

    pub fn pick_filter(&mut self, index: usize) -> Result<()> {
        let Some(p) = &mut self.picker else {
            return Ok(());
        };
        if index >= p.filters.len() || index == p.current {
            return Ok(());
        }
        p.current = index;
        if p.save()
            && let Some(suffix) = p.ending()
        {
            let mut path = PathBuf::from(p.name.text()?);
            if path.set_extension(&suffix[1..]) {
                p.name.set_text(&path.to_string_lossy())?;
            }
        }
        self.run_search();
        Ok(())
    }

    pub fn pick_accept(&mut self, enter: bool) -> Result<()> {
        self.picker_selection()?;
        let single = self.single_item();
        if let Some(folder) = single.filter(|e| e.directory)
            && (enter || self.picker.as_ref().is_some_and(|p| p.mode != Mode::Folder))
            && self.field != Field::Name
        {
            return self.navigate(folder.path.clone(), true);
        }
        let mut paths = self.selected_paths();
        let Some(p) = &mut self.picker else {
            return Ok(());
        };
        if p.pending {
            return Ok(());
        }
        let here = self
            .location
            .as_ref()
            .filter(|l| l.filesystem)
            .map(|l| l.path.clone());
        match p.mode {
            Mode::Save => {
                let name = p.name.text()?;
                let mut path = PathBuf::from(name.trim().trim_matches('"'));
                ensure!(!path.as_os_str().is_empty(), "Enter a file name");
                if !path.is_absolute() {
                    path = Path::new(&here.context("Choose a folder first")?).join(path);
                }
                if path.extension().is_none()
                    && let Some(suffix) = p.ending()
                {
                    path.set_extension(&suffix[1..]);
                }
                shell::validate_name(
                    path.file_name()
                        .and_then(|n| n.to_str())
                        .context("Enter a file name")?,
                )?;
                paths = vec![path.to_string_lossy().into_owned()];
            }
            Mode::Folder if paths.is_empty() => paths.push(here.context("Choose a folder first")?),
            Mode::Open => {
                ensure!(!paths.is_empty(), "Choose a file first");
                ensure!(
                    self.selection
                        .items
                        .iter()
                        .all(|&i| !self.shown[i].directory),
                    "Choose files only"
                );
            }
            _ => {}
        }
        ensure!(paths.len() == 1 || p.several, "Choose one item");
        let save = p.save();
        let picture = p.picture;
        p.pending = true;
        self.error = None;
        self.backend.ask_shell(move |_| {
            let checked = (|| -> Result<Update> {
                if save && Path::new(&paths[0]).try_exists()? {
                    return Ok(Update::Replace(paths.remove(0)));
                }
                for path in &mut paths {
                    if path == PICTURE {
                        *path = clipboard::save(picture)?;
                    }
                }
                Ok(Update::Submit(paths))
            })();
            Ok(Some(Reply::Picker(
                checked.unwrap_or_else(|e| Update::Error(e.to_string())),
            )))
        });
        Ok(())
    }

    pub fn pick_key(&mut self, ui: &mut Ui, key: u16, m: native::Modifiers) -> Result<bool> {
        if self.tabs[0].path.is_empty() && key != 0x1b {
            return Ok(true);
        }
        if self.quick_look || matches!(self.field, Field::Rename(_)) {
            return Ok(false);
        }
        if self.picker.as_ref().is_some_and(|p| p.replace.is_some()) {
            match key {
                0x1b => self.activate(ui, KEEP)?,
                0x0d | 0x20 => self.activate(ui, self.interaction.focus.unwrap_or(KEEP))?,
                // Tab and the arrows go to the other button.
                0x09 | 0x25 | 0x27 => {
                    let other = if self.interaction.focus == Some(REPLACE) { KEEP } else { REPLACE };
                    self.interaction.focus = Some(other);
                    self.interaction.focus_visible = true;
                }
                _ => {}
            }
            return Ok(true);
        }
        match key {
            0x1b if self.query_text.is_empty() && self.field != Field::Address => {
                self.request_close()
            }
            0x0d | 0x20
                if self.field == Field::None
                    && self.interaction.focus_visible
                    && self.interaction.focus.is_some_and(|id| id < ITEM) =>
            {
                if let Some(id) = self.interaction.focus {
                    self.activate(ui, id)?
                }
            }
            0x0d if matches!(self.field, Field::None | Field::Name) => self.pick_accept(true)?,
            0x09 => {
                let mut order = vec![
                    ADDRESS, SEARCH, ITEM, NAME, FILTER, DISMISS, ACCEPT, NEW, PREVIEW, MORE,
                ];
                order.retain(|id| {
                    *id == ITEM
                        || self
                            .surface
                            .shown()
                            .hits
                            .iter()
                            .any(|h| h.id == *id && h.enabled)
                });
                let current = match self.field {
                    Field::Address => ADDRESS,
                    Field::Search => SEARCH,
                    Field::Name => NAME,
                    _ => self
                        .interaction
                        .focus
                        .filter(|id| *id < ITEM)
                        .unwrap_or(ITEM),
                };
                let i = order.iter().position(|&id| id == current).unwrap_or(0);
                let next = order[(i + if m.shift { order.len() - 1 } else { 1 }) % order.len()];
                self.focus(match next {
                    ADDRESS => Field::Address,
                    SEARCH => Field::Search,
                    NAME => Field::Name,
                    _ => Field::None,
                })?;
                self.interaction.focus = Some(next);
                self.interaction.focus_visible = true;
            }
            0x56 if m.control && self.field == Field::None => self
                .backend
                .ask_shell(|_| Ok(Some(Reply::Picker(destination(clipboard::path()?))))),
            0x41 | 0x20 if m.control && !self.multiple() => {}
            0x4e if m.control && m.shift => self.command(Command::NewFolder)?,
            0x57 if m.control => self.request_close(),
            0x30..=0x39 | 0x4b | 0x54 | 0x4e | 0x58 | 0x5a | 0x48 | 0x50 if m.control => {}
            0x71 | 0x75 | 0x2e | 0x79 | 0x5d => {}
            _ => return Ok(false),
        }
        Ok(true)
    }
}

pub fn destination(path: String) -> Update {
    let p = Path::new(&path);
    if p.is_file()
        && let Some(parent) = p.parent()
    {
        Update::Path(parent.to_string_lossy().into_owned(), Some(path))
    } else {
        Update::Path(path, None)
    }
}

pub fn recent_folders(entries: &[FileEntry], history: &[String]) -> Arc<Vec<FileEntry>> {
    let parents = entries.iter().take(256).filter_map(|e| {
        let parent = Path::new(&e.path).parent()?;
        Some((parent.to_str()?, e.modified))
    });
    let mut seen = std::collections::HashSet::new();
    let folders = parents
        .chain(history.iter().map(|s| (s.as_str(), 0)))
        .filter(|(path, _)| Path::new(path).is_absolute() && seen.insert(path.to_ascii_lowercase()))
        .map(|(path, modified)| FileEntry {
            path: path.into(),
            name: Path::new(path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(path)
                .into(),
            directory: true,
            size: None,
            modified,
            kind: "Folder".into(),
            hidden: false,
            from: None,
        })
        .collect();
    Arc::new(folders)
}

pub fn recent(cancel: impl Fn() -> bool, first: impl FnOnce(Vec<FileEntry>)) -> Vec<FileEntry> {
    use windows::Win32::UI::Shell::*;
    let mut entries = Vec::new();
    for id in [
        FOLDERID_Downloads,
        FOLDERID_Screenshots,
        FOLDERID_Desktop,
        FOLDERID_Documents,
        FOLDERID_Pictures,
    ] {
        if cancel() {
            break;
        }
        let Some(path) = shell::known_folder(&id) else {
            continue;
        };
        let location = Location {
            path,
            name: String::new(),
            parent: None,
            filesystem: true,
        };
        if let Ok(files) = shell::enumerate(&location, &cancel, |_| {}) {
            entries.extend(files.into_iter().filter(|e| !e.directory && !e.hidden));
        }
    }
    entries.sort_by_key(|e| std::cmp::Reverse(e.modified));
    if clipboard::sequence().is_some() {
        entries.insert(
            0,
            FileEntry {
                path: PICTURE.into(),
                name: "Copied picture".into(),
                directory: false,
                size: None,
                modified: u64::MAX,
                kind: "PNG".into(),
                hidden: false,
                from: None,
            },
        );
    }
    // Show local results even if the optional index needs its full deadline.
    first(entries.iter().take(256).cloned().collect());
    let search = glaze_index::Request::Search {
        query: "file: ext:png,jpg,jpeg,webp,gif,heic,svg,pdf,txt,md,docx,xlsx,pptx,csv,zip,mp3,wav,mp4,mov".into(),
        limit: 256,
    };
    if !cancel()
        && let Ok(response) = glaze_index::pipe::request(&search, 250)
    {
        for hit in response.hits {
            let path = hit.path.to_ascii_lowercase();
            if hit.excluded
                || path.contains("\\appdata\\")
                || path.contains("\\windows\\")
                || path.contains("\\$recycle.bin\\")
                || hit.name.starts_with(['.', '~'])
            {
                continue;
            }
            entries.push(FileEntry {
                path: hit.path,
                name: hit.name,
                directory: false,
                hidden: false,
                from: None,
                kind: "File".into(),
                size: Some(crate::model::Size::indexed(
                    hit.size,
                    hit.size_unknown,
                    hit.excluded,
                )),
                modified: (u64::from(hit.modified) + 11_644_473_600) * 10_000_000,
            });
        }
        entries.sort_by_key(|e| std::cmp::Reverse(e.modified));
    }
    let mut seen = std::collections::HashSet::new();
    entries.retain(|e| seen.insert(e.path.to_ascii_lowercase()));
    entries
}

pub use clipboard::{sequence, thumbnail};
#[path = "picker_clipboard.rs"]
mod clipboard;

#[cfg(test)]
#[path = "picker/tests.rs"]
mod tests;
