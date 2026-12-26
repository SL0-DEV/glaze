//! The app's state, and everything it can do.
use crate::{
    actions::{Action, Outcome, Review},
    editor::{self, Editor, Mode},
    export::Export,
    library::{self, Library, Photo, Thumbs},
    narrow,
    viewer::{self, Opened, Viewer},
};
use anyhow::{Context, Result};
use glaze_app::{
    Handle, Model, Pool, Window, files,
    glaze_ui::{
        Image, Rect, dialog,
        el::{self, El, Handled, KeyCode, Tx},
        icons::Icon,
    },
    kit::{Menu, MenuItem, Toast, Toaster},
    ocr::Reading,
    picture::{self, Format},
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

const F5: KeyCode = KeyCode(0x74);
const F11: KeyCode = KeyCode(0x7A);
const PLUS: [KeyCode; 2] = [KeyCode(0xBB), KeyCode(0x6B)];
const MINUS: [KeyCode; 2] = [KeyCode(0xBD), KeyCode(0x6D)];

/// What workers and dialogs send back.
pub enum Message {
    Action(PathBuf, Result<Outcome>),
    DescribeCapture,
    Files(Vec<Photo>, bool),
    Folder(PathBuf),
    Developed(std::sync::Arc<Image>, crate::edit::Changes, Image),
    /// The words of a picture, and whether they were read once more, better.
    Read(PathBuf, Result<Vec<glaze_app::ocr::Word>>, bool),
    Private(
        std::sync::Arc<Image>,
        crate::edit::Changes,
        Result<Vec<glaze_app::ocr::Detail>>,
    ),
    /// What a filter left, and what else it can be narrowed down by.
    Filtered(u64, Vec<Photo>, Vec<(narrow::Rule, usize)>, library::Inside),
    Scanned {
        scan: u64,
        /// These begin a new list; others go behind the ones before.
        first: bool,
        /// `None`: they couldn't be looked up.
        photos: Option<Vec<Photo>>,
        last: bool,
    },
    Small {
        path: PathBuf,
        side: u32,
        image: Option<Image>,
    },
    Opened {
        path: PathBuf,
        whole: bool,
        result: Result<Opened, String>,
    },
    /// The other pictures in the opened one's folder, by name.
    Around(Vec<Photo>),
    /// Files or a folder to show: dropped, or picked in a dialog.
    Show(PathBuf),
    Edit(Option<PathBuf>, Box<Image>),
    Prepared(Option<PathBuf>, Result<Image>),
    Estimate(u64, bool, Result<String>),
    Exported(Result<Vec<PathBuf>>),
    Gone(PathBuf),
    /// Something worth a line, with a file to show when there is one.
    Say(Icon, String, Option<PathBuf>),
    /// The editor's work is over, and didn't lead to a file.
    Finished,
}

struct Note {
    id: u64,
    icon: Icon,
    text: String,
    file: Option<PathBuf>,
}

pub struct Photos {
    pub window: Window,
    hidden: bool,
    pub owner: isize,
    /// Writes the lists of paths Photos keeps, by the file each is in.
    lists: Pool<(&'static str, std::collections::BTreeSet<PathBuf>)>,
    pub review: Option<Review>,
    pub provider: Option<&'static str>,
    pub handle: Handle<Message>,
    pub library: Library,
    /// The grid's small pictures, and the strip's smaller ones.
    pub thumbs: Thumbs,
    pub small: Thumbs,
    opener: Pool<viewer::Job>,
    pub viewer: Option<Viewer>,
    pub editor: Option<Editor>,
    /// A picture's menu, where it was asked for.
    pub menu: Option<(PathBuf, (f32, f32))>,
    /// The list of folders to leave out, or to take back.
    pub leaving: Option<library::Leaving>,
    /// The filter's panel is open.
    pub narrowing: bool,
    notes: Vec<Note>,
    next_note: u64,
    export_id: u64,
    pub export: Option<Export>,
    pub estimates: Pool<Export>,
}

impl Photos {
    pub fn new(args: &[String], handle: Handle<Message>) -> Result<Self> {
        let mut app = Self {
            window: Window::default(),
            hidden: false,
            owner: 0,
            lists: Pool::new(
                &handle,
                "photo-lists",
                1,
                |(name, paths): (&'static str, std::collections::BTreeSet<PathBuf>), h| {
                    let result = (|| -> Result<()> {
                        let dir = glaze_config::dir()?;
                        std::fs::create_dir_all(&dir)?;
                        let temp = dir.join(format!("{name}-{}.tmp", std::process::id()));
                        std::fs::write(&temp, serde_json::to_vec(&paths)?)?;
                        std::fs::rename(temp, dir.join(name))?;
                        Ok(())
                    })();
                    if let Err(e) = result {
                        h.send(problem(&e));
                    }
                },
            ),
            review: None,
            provider: glaze_assist::ready(),
            library: Library::new(),
            thumbs: Thumbs::new(&handle, 3),
            small: Thumbs::new(&handle, 1),
            opener: viewer::pool(&handle),
            viewer: None,
            editor: None,
            menu: None,
            leaving: None,
            narrowing: false,
            notes: Vec::new(),
            next_note: 0,
            export_id: 0,
            export: None,
            estimates: Pool::new(&handle, "export-preview", 1, |e: Export, h| {
                h.send(Message::Estimate(e.generation, picture::webp_encoder(), e.preview()));
            }),
            handle,
        };
        match args {
            [] => app.reload(),
            [flag] if flag == "--capture" || flag == "--describe-capture" => {
                let describe = flag == "--describe-capture";
                app.handle.spawn("glaze-read", move |handle| {
                    match picture::read(std::io::stdin().lock()) {
                        Ok(image) => {
                            handle.send(Message::Edit(None, Box::new(image)));
                            if describe {
                                handle.send(Message::DescribeCapture);
                            }
                        }
                        Err(why) => handle.send(problem(&why)),
                    }
                })
            }
            [flag, dir] if flag == "--history" => {
                app.thumbs.contain = true;
                app.library.show_history(PathBuf::from(dir));
                app.reload();
            }
            [flag, file] if flag == "--fixture" && Path::new(file).is_dir() => {
                app.library.places.clear();
                app.show_path(Path::new(file));
            }
            [flag, file] if flag == "--fixture" => app.handle.spawn("fixture", {
                let file = PathBuf::from(file);
                move |h| match picture::open(&file) {
                    Ok(p) => h.send(Message::Edit(None, Box::new(p.image))),
                    Err(e) => h.send(problem(&e)),
                }
            }),
            [flag, file] if flag == "--edit" => app.edit_file(std::path::absolute(file)?),
            [flag, a, b] if flag == "--compare" => {
                let mut v = Viewer::new(vec![Photo::read(Path::new(a))?, Photo::read(Path::new(b))?], 0, true);
                v.compare = true;
                app.viewer = Some(v);
            }
            [flag, path] if matches!(flag.as_str(), "--describe" | "--suggest-name") => {
                let path = std::path::absolute(path)?;
                app.show_path(&path);
                app.review(
                    path,
                    if flag == "--describe" {
                        Action::Describe
                    } else {
                        Action::Suggest
                    },
                );
            }
            paths => app.open_paths(paths.iter().map(PathBuf::from).collect()),
        }
        Ok(app)
    }

    // ---- Where the person is --------------------------------------------------------------

    pub fn visit(&mut self, place: usize) {
        self.library.filter = library::Filter::Pictures;
        self.library.source = Default::default();
        self.library.generation += 1;
        self.library.selected.clear();
        self.library.here = place;
        self.library.photos.clear();
        self.library.arrange(&self.window, &self.thumbs);
        self.reload();
    }
    pub fn reload(&mut self) {
        self.library.load(&self.handle);
    }
    fn show_path(&mut self, path: &Path) {
        self.open_paths(vec![path.to_owned()]);
    }
    fn open_paths(&mut self, paths: Vec<PathBuf>) {
        if self.editor.as_ref().is_some_and(|e| e.is_changed() || e.saving)
            || self.review.is_some()
            || self.export.is_some()
        {
            self.note(Icon::Info, "Finish this edit before opening pictures.".into(), None);
            return;
        }
        self.handle.spawn("open-pictures", move |h| {
            let single = paths.len() == 1;
            let mut images = vec![];
            for path in paths {
                let Ok(path) = std::path::absolute(path) else { continue };
                if path.is_dir() {
                    if single {
                        h.send(Message::Folder(path));
                        return;
                    }
                    images.extend(
                        library::scan(&path, false)
                            .into_iter()
                            .filter(|p| picture::is_picture(&p.path)),
                    );
                } else if picture::is_picture(&path)
                    && let Ok(p) = Photo::read(&path)
                {
                    images.push(p);
                }
            }
            if images.is_empty() {
                h.send(Message::Say(
                    Icon::Warning,
                    "Choose an available picture or folder.".into(),
                    None,
                ));
                return;
            }
            let folder = images[0].path.parent().map(Path::to_owned);
            h.send(Message::Files(images, single));
            if single && let Some(folder) = folder {
                let mut photos = library::scan(&folder, false);
                photos.retain(|p| !library::video(&p.path));
                photos.sort_by_cached_key(|p| natural(&p.name()));
                h.send(Message::Around(photos));
            }
        });
    }
    pub fn open_at(&mut self, index: usize) {
        let Some(photo) = self.library.photos.get(index) else {
            return;
        };
        if library::video(&photo.path) {
            let path = photo.path.clone();
            self.handle.spawn("video", move |h| {
                use std::os::windows::process::CommandExt;
                let result = std::env::current_exe().and_then(|exe| {
                    std::process::Command::new(exe.with_file_name("glaze-media.exe"))
                        .creation_flags(0x08000000)
                        .arg(path)
                        .spawn()
                });
                if let Err(e) = result {
                    h.send(problem(&e.into()));
                }
            });
            return;
        }
        self.viewer = Some(if let Some(group) = self.library.burst(index) {
            Viewer::new(group, 0, true)
        } else if self.library.history {
            let images: Vec<_> = self
                .library
                .photos
                .iter()
                .filter(|p| !library::video(&p.path))
                .cloned()
                .collect();
            let at = images.iter().position(|p| p.path == photo.path).unwrap_or(0);
            Viewer::new(images, at, true)
        } else {
            Viewer::new(self.library.photos.clone(), index, true)
        });
        self.load_viewer();
    }
    pub fn compare(&mut self) {
        let chosen = self.library.chosen();
        if chosen.len() != 2 || chosen.iter().any(|p| library::video(&p.path)) {
            return;
        }
        let mut v = Viewer::new(chosen, 0, true);
        v.compare = true;
        self.viewer = Some(v);
        self.load_viewer();
    }
    pub fn star(&mut self, path: PathBuf) {
        let stars = &mut self.library.favorites;
        if !stars.remove(&path) {
            stars.insert(path);
        }
        self.lists.push((library::FAVORITES, stars.clone()));
        if self.library.filter == library::Filter::Stars {
            self.library.filter(&self.handle);
        }
    }
    /// Takes a folder out of "Everything", or back in.
    pub fn leave_out(&mut self, folder: PathBuf) {
        self.library.leave_out(folder, &self.handle);
        self.lists.push((library::LEFT_OUT, self.library.left_out.clone()));
    }
    pub fn show(&mut self, index: usize) {
        if let Some(viewer) = &mut self.viewer {
            viewer.go(index);
            self.load_viewer();
        }
    }
    pub fn step(&mut self, by: isize) {
        if let Some(to) = self.viewer.as_ref().and_then(|v| v.at.checked_add_signed(by)) {
            self.show(to);
        }
    }
    /// Loads what the viewer needs now, and names the window after it.
    pub fn load_viewer(&mut self) {
        if self.hidden || self.editor.is_some() {
            return;
        }
        if let Some(viewer) = &mut self.viewer {
            self.thumbs.size(0);
            viewer.load(&self.window, &self.opener);
            let name = viewer.photo().map(Photo::name);
            self.window
                .set_title(name.map_or("Photos".into(), |name| format!("{name} - Photos")));
        }
    }
    /// One step out: of the editor, full screen, the viewer.
    pub fn leave(&mut self) {
        if let Some(editor) = &mut self.editor {
            if editor.saving {
                return;
            }
            if editor.is_changed() {
                editor.leaving = true;
            } else {
                self.close_editor();
            }
        } else if self.window.is_fullscreen() {
            self.window.toggle_fullscreen();
        } else if let Some(viewer) = self.viewer.take() {
            self.library.arrange(&self.window, &self.thumbs);
            self.window.set_title("Photos");
            if viewer.from_library {
                let index = viewer
                    .photo()
                    .and_then(|p| self.library.photos.iter().position(|other| other.path == p.path))
                    .unwrap_or(viewer.at);
                self.library.reveal(index);
            } else if self.library.photos.is_empty() {
                let folder = viewer.photo().and_then(|p| p.path.parent().map(Path::to_owned));
                if let Some(folder) = folder {
                    self.library.go(folder);
                }
                self.visit(self.library.here);
            }
        }
    }
    pub fn close_editor(&mut self) {
        self.editor = None;
        self.load_viewer();
        if self.viewer.is_none() && self.library.photos.is_empty() {
            self.reload();
        }
    }
    pub fn zoom(&mut self, factor: f32) {
        if let Some(viewer) = &mut self.viewer {
            viewer.zoom(factor, None, &self.window);
        }
        self.load_viewer();
    }
    pub fn actual(&mut self) {
        if let Some(viewer) = &mut self.viewer {
            viewer.actual(None, &self.window);
        }
        self.load_viewer();
    }
    pub fn slideshow(&mut self) {
        if let Some(v) = &mut self.viewer {
            v.slideshow = !v.slideshow;
            if v.slideshow {
                v.compare = false;
                v.clear_text();
                v.info = false;
            }
            v.wake();
        }
    }
    pub fn read_text(&mut self) {
        let Some(v) = &mut self.viewer else { return };
        if v.words.is_some() {
            v.clear_text();
            return;
        }
        v.compare = false;
        v.slideshow = false;
        let Some(path) = v.photo().map(|p| p.path.clone()) else {
            return;
        };
        self.handle.spawn("read-photo", move |h| {
            let p = match picture::open(&path) {
                Ok(p) => p,
                Err(error) => return h.send(Message::Read(path, Err(error), false)),
            };
            let (sx, sy) = (p.size.0 as f32 / p.image.width as f32, p.size.1 as f32 / p.image.height as f32);
            let mut again = false;
            glaze_app::ocr::read_for(&[&p.image], &mut |reading| {
                let Reading::Words(_, words) = reading else { return };
                let words = words.and_then(glaze_app::ocr::some).map(|mut words| {
                    for word in &mut words {
                        let b = word.bounds;
                        word.bounds = Rect::new(b.left * sx, b.top * sy, b.width() * sx, b.height() * sy);
                    }
                    words
                });
                h.send(Message::Read(path.clone(), words, std::mem::replace(&mut again, true)));
            });
        });
    }
    pub fn toggle_info(&mut self) {
        if let Some(viewer) = &mut self.viewer {
            viewer.info = !viewer.info;
        }
        self.load_viewer();
    }

    // ---- Files ----------------------------------------------------------------------------

    pub fn pick_file(&mut self) {
        let (handle, start) = (self.handle.clone(), self.folder());
        self.window.modal(move |_| {
            if let Some(path) = dialog::pick_files("Open a picture", start.as_deref(), false)
                .into_iter()
                .next()
            {
                handle.send(Message::Show(path));
            }
        });
    }
    pub fn pick_folder(&mut self) {
        let (handle, start) = (self.handle.clone(), self.folder());
        self.window.modal(move |_| {
            if let Some(path) = dialog::pick_folder("Open a folder of pictures", start.as_deref()) {
                handle.send(Message::Show(path));
            }
        });
    }
    fn folder(&self) -> Option<PathBuf> {
        self.library.place().map(|p| p.folder.clone()).filter(|folder| !folder.as_os_str().is_empty())
    }
    pub fn delete_current(&mut self) {
        if let Some(path) = self.viewer.as_ref().and_then(Viewer::photo).map(|p| p.path.clone()) {
            self.delete(path);
        }
    }
    fn delete(&mut self, path: PathBuf) {
        let handle = self.handle.clone();
        self.window
            .modal(move |owner| {
                let owner = owner.0 as isize;
                glaze_app::aside("photos-delete", move || match files::recycle(windows::Win32::Foundation::HWND(owner as _), std::slice::from_ref(&path)) {
                    Ok(true) => handle.send(Message::Gone(path)),
                    Ok(false) => {}
                    Err(why) => handle.send(problem(&why)),
                });
            });
    }
    pub fn reveal(&mut self, path: PathBuf) {
        let handle = self.handle.clone();
        glaze_app::aside("photos-reveal", move || {
            if let Err(why) = files::reveal(&path) {
                handle.send(problem(&why));
            }
        });
    }

    // ---- Editing --------------------------------------------------------------------------

    pub fn edit(&mut self) {
        let photo = self
            .viewer
            .as_ref()
            .filter(|v| v.current().is_some())
            .and_then(Viewer::photo);
        if let Some(path) = photo.map(|p| p.path.clone()) {
            self.edit_file(path);
        }
    }
    fn edit_file(&mut self, path: PathBuf) {
        self.handle
            .spawn("glaze-edit", move |handle| match picture::open(&path) {
                Ok(picture) => handle.send(Message::Edit(Some(path), Box::new(picture.image))),
                Err(why) => handle.send(problem(&why)),
            });
    }
    /// Copies the edited picture, or the file on show.
    pub fn copy(&mut self) {
        let owner = self.owner;
        let copied = move |image: Result<Image>, handle: &Handle<Message>| {
            let copied = image.and_then(|image| picture::copy(windows::Win32::Foundation::HWND(owner as _), &image));
            handle.send(match copied {
                Ok(()) => Message::Say(Icon::Copy, "Copied".into(), None),
                Err(why) => problem(&why),
            });
            handle.send(Message::Finished);
        };
        if let Some(editor) = &mut self.editor {
            if editor.reviewing() || editor.saving {
                return;
            }
            editor.finish(&self.handle, copied);
        } else if let Some(path) = self.viewer.as_ref().and_then(Viewer::photo).map(|p| p.path.clone()) {
            self.copy_file(path);
        }
    }
    fn copy_file(&mut self, path: PathBuf) {
        let owner = self.owner;
        self.handle.spawn("glaze-copy", move |handle| {
            let copied = picture::open(&path)
                .and_then(|p| picture::copy(windows::Win32::Foundation::HWND(owner as _), &p.image));
            handle.send(match copied {
                Ok(()) => Message::Say(Icon::Copy, "Copied".into(), None),
                Err(why) => problem(&why),
            });
        });
    }
    pub fn save_copy(&mut self) {
        if self.export.is_some() {
            return;
        }
        if let Some(editor) = &mut self.editor {
            if editor.saving || editor.reviewing() {
                return;
            }
            let path = editor.path.clone();
            editor.finish(&self.handle, move |image, h| h.send(Message::Prepared(path, image)));
            return;
        }
        let paths = if let Some(v) = &self.viewer {
            v.photo().map(|p| p.path.clone()).into_iter().collect::<Vec<_>>()
        } else {
            self.library.chosen().into_iter().map(|p| p.path).collect()
        };
        if paths.is_empty() || paths.iter().any(|p| library::video(p)) {
            return;
        }
        self.export_id += 1;
        self.export = Some(Export::new(paths, None, self.export_id));
    }

    pub fn change_export(&mut self, change: impl FnOnce(&mut Export)) {
        if let Some(e) = &mut self.export
            && !e.saving
        {
            self.export_id += 1;
            change(e);
            e.generation = self.export_id;
            e.pending = true;
            e.estimate = "Calculating size…".into();
        }
    }
    pub fn cancel_export(&mut self) {
        if !self.export.as_ref().is_some_and(|e| e.saving) {
            self.export = None;
            self.estimates.keep(0);
        }
    }

    fn note(&mut self, icon: Icon, text: String, file: Option<PathBuf>) {
        self.next_note += 1;
        self.notes.push(Note {
            id: self.next_note,
            icon,
            text,
            file,
        });
        if self.notes.len() > 3 {
            self.notes.remove(0);
        }
    }
    fn dismiss(&mut self, id: u64) {
        self.notes.retain(|n| n.id != id);
    }
    fn notes(&self) -> Toaster<Self> {
        self.notes.iter().fold(Toaster::new(), |stack, note| {
            let id = note.id;
            let mut toast = Toast::new(format!("note/{id}"), note.text.clone()).icon(note.icon);
            if let Some(file) = note.file.clone() {
                toast = toast.action("Show in folder", move |m: &mut Self| {
                    m.reveal(file.clone());
                    m.dismiss(id);
                });
            }
            stack.child(toast.timeout(Duration::from_secs(5), move |m: &mut Self| m.dismiss(id)))
        })
    }
    fn picture_menu(&self, path: &Path) -> Menu<Self> {
        let item = |label, icon, shortcut: &'static str, run: fn(&mut Self, PathBuf)| {
            let path = path.to_owned();
            let mut item = MenuItem::new(label).icon(icon).on_press(move |m: &mut Self| {
                m.menu = None;
                run(m, path.clone());
            });
            if !shortcut.is_empty() {
                item = item.shortcut(shortcut);
            }
            item
        };
        if self.library.history || library::video(path) {
            let mut menu = Menu::new();
            if !library::video(path) {
                menu = menu
                    .item(item("Edit", Icon::Edit, "E", Self::edit_file))
                    .item(item("Copy", Icon::Copy, "Ctrl+C", Self::copy_file))
                    .item(item("Copy text", Icon::Notes, "", |m, p| {
                        m.library.copy_reading(p, &m.handle, m.owner)
                    }))
                    .item(item("Pin on top", Icon::Pin, "", |m, p| {
                        m.handle.spawn("pin", move |h| {
                            use std::os::windows::process::CommandExt;
                            let result = std::env::current_exe().and_then(|exe| {
                                std::process::Command::new(exe.with_file_name("glaze-capture.exe"))
                                    .creation_flags(0x08000000)
                                    .arg("--pin")
                                    .arg(p)
                                    .spawn()
                            });
                            if let Err(e) = result {
                                h.send(problem(&e.into()));
                            }
                        })
                    }));
                if self.provider.is_some() {
                    menu = menu
                        .item(item("Describe…", Icon::Sparkles, "", |m, p| {
                            m.review(p, Action::Describe)
                        }))
                        .item(item("Suggest a name…", Icon::Edit, "", |m, p| {
                            m.review(p, Action::Suggest)
                        }));
                }
            }
            return menu
                .item(item("Rename…", Icon::Edit, "F2", |m, p| m.review(p, Action::Rename)))
                .item(item("Show in folder", Icon::Folder, "", Self::reveal))
                .item(item("Move to Recycle Bin", Icon::Delete, "Del", Self::delete))
                .on_dismiss(|m| m.menu = None);
        }
        let menu = Menu::new()
            .item(item(
                if self.library.favorites.contains(path) {
                    "Remove from favorites"
                } else {
                    "Add to favorites"
                },
                Icon::Heart,
                "",
                Self::star,
            ))
            .item(item("Edit", Icon::Edit, "E", |m, path| m.edit_file(path)))
            .item(item("Save a copy…", Icon::Download, "Ctrl+S", |m, path| {
                if m.viewer.is_some() || !m.library.chosen().iter().any(|p| p.path == path) {
                    m.export_id += 1;
                    m.export = Some(Export::new(vec![path], None, m.export_id));
                } else {
                    m.save_copy();
                }
            }))
            .item(item("Copy", Icon::Copy, "Ctrl+C", |m, path| m.copy_file(path)))
            .item(item(
                "Rotate right to PNG",
                glaze_app::icons::TURN_RIGHT,
                "",
                |m, path| {
                    m.handle.spawn("rotate", move |h| {
                        let result = (|| -> Result<Vec<PathBuf>> {
                            let image = picture::open(&path)?.image;
                            let mut changes = crate::edit::Changes::new((image.width, image.height));
                            changes.turn(true);
                            let mut job = Export::new(vec![path], Some(changes.develop(&image)), 0);
                            job.format = Format::Png;
                            job.save()
                        })();
                        h.send(match result {
                            Ok(paths) => {
                                Message::Say(Icon::Check, "Rotated copy saved".into(), paths.into_iter().next())
                            }
                            Err(e) => problem(&e),
                        });
                    });
                },
            ))
            .item(item("Rename…", Icon::Edit, "F2", |m, p| m.review(p, Action::Rename)))
            .item(item("Open with…", Icon::Apps, "", |m, p| m.shell(p, false)))
            .item(item("Print…", Icon::File, "Ctrl+P", |m, p| m.shell(p, true)))
            .item(item("Set as wallpaper…", Icon::Desktop, "", |m, p| {
                m.review(p, Action::Wallpaper)
            }));
        let menu = if self.provider.is_some() {
            menu.item(item("Describe…", Icon::Sparkles, "", |m, p| {
                m.review(p, Action::Describe)
            }))
        } else {
            menu
        };
        let mut menu = menu.item(item("Show in folder", Icon::Folder, "", |m, path| m.reveal(path)));
        if self.viewer.is_none() && self.library.place().is_some_and(library::Place::is_everywhere) {
            let path = path.to_owned();
            menu = menu.item(MenuItem::new("Leave out a folder…").icon(glaze_app::icons::EYE_OFF).on_press(
                move |m: &mut Self| {
                    if let Some((_, at)) = m.menu.take() {
                        m.leaving = Some(library::Leaving::Out(m.library.folders_of(&path), at));
                    }
                },
            ));
        }
        menu.separator()
            .item(item("Move to Recycle Bin", Icon::Delete, "Del", |m, path| {
                m.delete(path)
            }))
            .on_dismiss(|m| m.menu = None)
    }
}

fn problem(why: &anyhow::Error) -> Message {
    log::warn!("{why:#}");
    Message::Say(Icon::Warning, glaze_app::explain(why), None)
}

/// Where a copy goes: beside the original, or among the screenshots.
pub fn copy_name(from: Option<&Path>) -> Result<PathBuf> {
    let Some(from) = from else {
        let folder = files::known(&windows::Win32::UI::Shell::FOLDERID_Screenshots)
            .or_else(|| files::known(&windows::Win32::UI::Shell::FOLDERID_Pictures))
            .context("Windows has no Pictures folder")?;
        return files::free_name(&folder, "Screenshot", "png");
    };
    let stem = from.file_stem().unwrap_or_default().to_string_lossy();
    // Only PNG and JPEG are written; the rest become PNG so nothing is lost.
    let ending = if Format::of(from) == Format::Jpeg { "jpg" } else { "png" };
    files::free_name(
        from.parent().context("the picture has no folder")?,
        &format!("{stem} edited"),
        ending,
    )
}

/// A name's order as people count: "img 9" before "img 10".
fn natural(name: &str) -> Vec<(u64, String)> {
    let mut parts = Vec::new();
    let mut rest = name;
    while !rest.is_empty() {
        let words = rest.find(|c: char| c.is_ascii_digit()).unwrap_or(rest.len());
        let digits = rest[words..]
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len() - words);
        let number = rest[words..words + digits].parse().unwrap_or(0);
        parts.push((number, rest[..words].to_lowercase()));
        rest = &rest[words + digits..];
    }
    // Compare the words before the number that follows them.
    parts
        .into_iter()
        .flat_map(|(number, words)| [(0, words), (number, String::new())])
        .collect()
}

impl Model for Photos {
    type Message = Message;

    fn window(&mut self) -> &mut Window {
        &mut self.window
    }
    fn view(&self) -> El<Self> {
        if self.hidden {
            return el::el();
        }
        let page = if let Some(editor) = &self.editor {
            editor::view(self, editor)
        } else if let Some(viewer) = &self.viewer {
            viewer::view(self, viewer)
        } else {
            library::view(self)
        };
        page.on_key(keys)
            .on_drop_files(|m, paths| m.open_paths(paths.to_vec()))
            .dropping(|page| page.border(2.0, el::token::ACCENT))
            .overlay(
                self.menu
                    .as_ref()
                    .map(|(path, (x, y))| self.picture_menu(path).overlay().at(*x, *y)),
            )
            .overlay(library::leaving(self))
            .overlay(self.review.as_ref().map(Review::view))
            .overlay(self.export.as_ref().map(Export::view))
            .overlay(self.notes().build())
    }
    fn attached(&mut self, hwnd: windows::Win32::Foundation::HWND) {
        self.owner = hwnd.0 as isize;
    }
    fn shown(&mut self, visible: bool) {
        self.hidden = !visible;
        if visible {
            self.resized();
        } else {
            self.thumbs.size(0);
            self.small.size(0);
            self.opener.keep(0);
            if let Some(v) = &mut self.viewer {
                v.suspend();
            }
        }
    }
    fn resized(&mut self) {
        if self.hidden {
            return;
        }
        self.library.arrange(&self.window, &self.thumbs);
        self.small.size((44.0 * self.window.scale()).ceil() as u32);
        self.load_viewer();
    }
    fn watched_scroll(&self) -> Option<&'static str> {
        (self.editor.is_none() && self.viewer.is_none()).then_some("grid")
    }
    fn scrolled(&mut self, offset: f32) -> bool {
        self.library.scrolled(offset)
    }
    fn shortcut(&mut self, event: &glaze_app::glaze_ui::Event, mods: el::Modifiers) -> bool {
        use glaze_app::glaze_ui::Event;
        if matches!(event, Event::KeyUp(32) | Event::Deactivated)
            && let Some(e) = &mut self.editor
            && e.before
        {
            e.before = false;
            return true;
        }
        if self.viewer.is_none()
            && self.editor.is_none()
            && self.menu.is_none()
            && self.export.is_none()
            && self.review.is_none()
            && mods.ctrl
            && let glaze_app::glaze_ui::Event::Wheel(_, delta) = event
        {
            self.library.resize(*delta, &self.window, &self.thumbs);
            return true;
        }
        false
    }
    fn may_close(&mut self) -> bool {
        if self.export.as_ref().is_some_and(|e| e.saving) || self.review.as_ref().is_some_and(|r| r.busy) {
            return false;
        }
        match &mut self.editor {
            Some(editor) if editor.is_changed() => {
                editor.leaving = true;
                false
            }
            _ => true,
        }
    }
    fn message(&mut self, message: Message) {
        match message {
            Message::Read(path, result, again) => {
                if let Some(v) = &mut self.viewer
                    && v.photo().is_some_and(|p| p.path == path)
                {
                    match result {
                        // They may have been put away meanwhile, or some of them chosen.
                        Ok(words) if again => {
                            if v.words.is_some() && v.selected_text().is_none() {
                                v.words = Some(words);
                            }
                        }
                        Err(_) if again => {}
                        Ok(words) => {
                            v.words = Some(words);
                            self.note(Icon::Notes, "Drag over text, then press Ctrl+C.".into(), None);
                        }
                        Err(e) => self.note(Icon::Warning, e.to_string(), None),
                    }
                }
            }
            Message::Developed(draft, changes, image) => {
                if let Some(e) = &mut self.editor {
                    e.developed(&draft, &changes, image);
                }
            }
            Message::Private(image, changes, result) => {
                if let Some(e) = self.editor.as_mut().filter(|e| e.accepts(&image)) {
                    e.checking = false;
                    if e.changes != changes {
                        self.note(Icon::Info, "Picture changed. Check again.".into(), None);
                    } else {
                        match result {
                            Ok(details) if details.is_empty() => self.note(
                                Icon::Info,
                                "Nothing detected. Check the picture before sharing.".into(),
                                None,
                            ),
                            Ok(details) => e.proposals = details,
                            Err(e) => self.note(Icon::Warning, e.to_string(), None),
                        }
                    }
                }
            }
            Message::Scanned { scan, first, photos, last } if scan == self.library.scan => {
                self.library.scanned(first, photos, last, &self.handle);
            }
            Message::Scanned { .. } => {}
            Message::Filtered(generation, photos, choices, inside) => {
                if generation == self.library.generation {
                    self.library.inside = inside;
                    self.library.choices = choices;
                    self.library.set_results(photos);
                    self.library.arrange(&self.window, &self.thumbs);
                }
            }
            Message::Small { path, side, image } => {
                // Each keeps only its own size.
                self.small.put(path.clone(), side, image.clone());
                self.thumbs.put(path, side, image);
            }
            Message::Opened { path, whole, result } => {
                if self.hidden || self.editor.is_some() {
                    return;
                }
                if let Some(viewer) = &mut self.viewer {
                    viewer.take(path, whole, result);
                }
                self.load_viewer();
            }
            Message::Folder(path) => {
                self.library.history = false;
                self.thumbs.contain = false;
                self.editor = None;
                self.viewer = None;
                self.library.go(path);
                self.visit(self.library.here);
            }
            Message::Files(photos, single) => {
                if !self.editor.as_ref().is_some_and(Editor::is_changed) {
                    self.editor = None;
                    self.viewer = Some(Viewer::new(photos, 0, !single && !self.library.photos.is_empty()));
                    self.load_viewer();
                }
            }
            Message::Action(path, result) => {
                let Some(review) = &mut self.review else {
                    return;
                };
                review.busy = false;
                match result {
                    Err(error) => review.error = error.to_string(),
                    Ok(Outcome::Suggestion(value)) => {
                        review.provider = None;
                        review.value = value;
                        self.window.focus("answer");
                    }
                    Ok(Outcome::Renamed(new)) => {
                        self.review = None;
                        if self.library.favorites.remove(&path) {
                            self.star(new.clone());
                        }
                        if let Some(v) = &mut self.viewer {
                            for photo in &mut v.photos {
                                if photo.path == path {
                                    photo.path = new.clone();
                                }
                            }
                        }
                        self.load_viewer();
                        if !self.library.photos.is_empty() {
                            self.reload();
                        }
                        self.note(Icon::Check, "Picture renamed".into(), Some(new));
                    }
                    Ok(Outcome::Done(message)) => {
                        self.review = None;
                        self.note(Icon::Check, message.into(), None);
                    }
                }
            }
            Message::Around(photos) => {
                if let Some(viewer) = self.viewer.as_mut().filter(|v| !v.from_library)
                    && let Some(at) = photos.iter().position(|p| Some(p) == viewer.photo())
                {
                    (viewer.photos, viewer.at) = (photos, at);
                    self.load_viewer();
                }
            }
            Message::Show(path) => self.show_path(&path),
            Message::DescribeCapture => {
                if let Some(e) = &self.editor
                    && e.path.is_none()
                {
                    let original = e.original.clone();
                    self.review(PathBuf::new(), Action::Describe);
                    if let Some(r) = &mut self.review {
                        r.capture = Some(original);
                    }
                }
            }
            Message::Edit(path, image) => {
                // A screenshot is opened to be marked up, a photo to be cropped.
                let mode = if path.is_none() { Mode::Draw } else { Mode::Crop };
                self.menu = None;
                let mut editor = Editor::new(path, *image, mode);
                editor.attach(&self.handle, &self.window);
                if let Some(v) = &mut self.viewer {
                    v.suspend();
                }
                self.editor = Some(editor);
            }
            Message::Prepared(path, image) => {
                if let Some(editor) = &mut self.editor {
                    editor.saving = false;
                    match image {
                        Ok(image) => {
                            self.export_id += 1;
                            self.export = Some(Export::new(path.into_iter().collect(), Some(image), self.export_id));
                        }
                        Err(e) => self.note(Icon::Warning, e.to_string(), None),
                    }
                }
            }
            Message::Estimate(id, webp, estimate) => {
                if let Some(e) = &mut self.export
                    && e.generation == id
                {
                    e.webp = webp;
                    e.estimate = estimate.unwrap_or_else(|e| e.to_string());
                }
            }
            Message::Exported(result) => match result {
                Ok(paths) => {
                    self.export = None;
                    self.note(
                        Icon::Check,
                        if paths.len() == 1 {
                            "Saved a copy".into()
                        } else {
                            format!("Saved {} copies", paths.len())
                        },
                        paths.first().cloned(),
                    );
                    if self.editor.take().is_some() && self.viewer.is_none() {
                        if let Some(path) = paths.first() {
                            self.show_path(path);
                        }
                    } else if self.viewer.is_none() {
                        self.reload();
                    } else {
                        self.load_viewer();
                    }
                }
                Err(error) => {
                    if let Some(e) = &mut self.export {
                        e.saving = false;
                        e.estimate = glaze_app::explain(&error);
                    }
                }
            },
            Message::Gone(path) => {
                self.thumbs.forget(&path);
                self.small.forget(&path);
                std::sync::Arc::make_mut(&mut self.library.source).retain(|p| p.path != path);
                self.library.selected.clear();
                self.library.photos.retain(|p| p.path != path);
                self.library.arrange(&self.window, &self.thumbs);
                if self.viewer.as_mut().is_some_and(|v| !v.remove(&path)) {
                    self.leave();
                }
                self.load_viewer();
                self.note(Icon::Delete, "Moved to the Recycle Bin".into(), None);
            }
            Message::Say(icon, text, file) => self.note(icon, text, file),
            Message::Finished => {
                if let Some(editor) = &mut self.editor {
                    editor.saving = false;
                }
            }
        }
    }
}

/// The keys that work wherever the focus is.
fn keys(m: &mut Photos, key: KeyCode, tx: &mut Tx) -> Handled {
    // Escape is the open filter's before it is the selection's.
    if m.export.is_some() || m.review.is_some() || m.narrowing && key == KeyCode::ESCAPE {
        return Handled::No;
    }
    if m.editor.is_none() && (key == KeyCode(0x71) || tx.modifiers().ctrl && key == KeyCode::of('P')) {
        if let Some(photo) = m
            .viewer
            .as_ref()
            .and_then(Viewer::photo)
            .or_else(|| m.library.focused())
        {
            let p = photo.path.clone();
            if key == KeyCode(0x71) {
                m.review(p, Action::Rename);
            } else if !library::video(&p) {
                m.shell(p, true);
            }
        }
        return Handled::Yes;
    }
    if tx.modifiers().ctrl && key == KeyCode::of('S') {
        m.save_copy();
        return Handled::Yes;
    }
    if m.editor.is_some() {
        return editor::keys(m, key, tx);
    }
    if let Some(v) = &mut m.viewer {
        if key == KeyCode::TAB {
            v.keyboard = true;
            v.wake();
        }
        if key == KeyCode::ESCAPE && (v.words.is_some() || v.slideshow || v.compare) {
            v.clear_text();
            v.slideshow = false;
            v.compare = false;
            v.wake();
            return Handled::Yes;
        }
        if tx.modifiers().ctrl && key == KeyCode::of('C') && v.words.is_some() {
            if let Some(text) = v.selected_text() {
                let owner = m.owner;
                m.handle.spawn("copy-text", move |h| {
                    h.send(
                        match picture::copy_text(windows::Win32::Foundation::HWND(owner as _), &text) {
                            Ok(()) => Message::Say(Icon::Copy, "Copied text".into(), None),
                            Err(e) => problem(&e),
                        },
                    );
                });
            }
            return Handled::Yes;
        }
    }
    let ctrl = tx.modifiers().ctrl;
    let letter = |c| key == KeyCode::of(c);
    if ctrl && letter('O') {
        m.pick_file();
    } else if key == F5 {
        m.reload();
    } else if m.viewer.is_none() {
        if let Some(path) = m.library.focused().map(|p| p.path.clone()) {
            if key == KeyCode::DELETE && m.library.selected.len() == 1 {
                m.delete(path);
                return Handled::Yes;
            }
            if !library::video(&path) {
                if ctrl && letter('C') {
                    m.copy_file(path);
                    return Handled::Yes;
                }
                if !ctrl && letter('E') {
                    m.edit_file(path);
                    return Handled::Yes;
                }
            }
        }
        if ctrl && letter('F') {
            tx.focus("search");
            return Handled::Yes;
        }
        if ctrl && letter('A') {
            m.library.selected = (0..m.library.photos.len()).collect();
            return Handled::Yes;
        }
        if key == KeyCode::ESCAPE {
            m.library.selected.clear();
            return Handled::Yes;
        }
        if key == KeyCode::ENTER && m.library.selected.len() == 2 {
            m.compare();
            return Handled::Yes;
        }
        // Arrows start on the first picture when nothing has the focus yet.
        return if matches!(key, KeyCode::DOWN | KeyCode::RIGHT) {
            library::first(m, tx)
        } else {
            Handled::No
        };
    } else {
        match key {
            KeyCode::ESCAPE => m.leave(),
            KeyCode::LEFT => m.step(-1),
            KeyCode::RIGHT => m.step(1),
            KeyCode::HOME => m.show(0),
            KeyCode::END => m.show(m.viewer.as_ref().map_or(0, |v| v.photos.len().saturating_sub(1))),
            KeyCode::DELETE => m.delete_current(),
            KeyCode::SPACE => m.slideshow(),
            _ if letter('T') && !ctrl => m.read_text(),
            F11 => m.window.toggle_fullscreen(),
            _ if PLUS.contains(&key) => m.zoom(1.4),
            _ if MINUS.contains(&key) => m.zoom(1.0 / 1.4),
            _ if ctrl && letter('C') => m.copy(),
            _ if ctrl => return Handled::No,
            _ if letter('0') => {
                if let Some(viewer) = &mut m.viewer {
                    viewer.fit();
                }
            }
            _ if letter('1') => m.actual(),
            _ if letter('F') => m.window.toggle_fullscreen(),
            _ if letter('I') => m.toggle_info(),
            _ if letter('E') => m.edit(),
            _ => return Handled::No,
        }
    }
    Handled::Yes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_count_the_way_people_do() {
        let mut names = ["IMG 10.jpg", "img 9.jpg", "a.png", "IMG 9 b.jpg", "10.jpg", "9.jpg"];
        names.sort_by_cached_key(|n| natural(n));
        assert_eq!(
            names,
            ["9.jpg", "10.jpg", "a.png", "IMG 9 b.jpg", "img 9.jpg", "IMG 10.jpg"]
        );
    }

    #[test]
    fn a_copy_stands_beside_the_original_in_a_format_that_keeps_it() -> Result<()> {
        let name = |from: &str| copy_name(Some(Path::new(from)));
        assert_eq!(name(r"C:\nowhere\a.JPEG")?, Path::new(r"C:\nowhere\a edited.jpg"));
        assert_eq!(name(r"C:\nowhere\b.heic")?, Path::new(r"C:\nowhere\b edited.png"));
        Ok(())
    }
}
