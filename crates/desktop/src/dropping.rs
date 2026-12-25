//! Files, pictures, links and text dragged onto Glaze's own windows from any program.
//!
//! Windows calls in the middle of the UI thread's message loop, so a call only notes what
//! happened ([`next`]) and gives the last [`answer`]. The window's owner says a new one whenever
//! the pointer is over something else; Windows asks again many times a second.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result};
use windows::Win32::Foundation::{HWND, POINT, POINTL};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IDataObject};
use windows::Win32::System::Ole::{
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl, OleInitialize,
    RegisterDragDrop, RevokeDragDrop,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{
    CLSID_DragDropHelper, DROPIMAGE_COPY, DROPIMAGE_INVALID, DROPIMAGE_LINK, DROPIMAGE_MOVE, IDropTargetHelper,
};
use windows::core::{Ref, implement};

use crate::data_object;

/// What happened, with the window it was over and where on the screen.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Over { window: isize, at: (i32, i32) },
    Left,
    /// What never was a file is one now, in the shelf's folder.
    Dropped { window: isize, at: (i32, i32), files: Vec<PathBuf> },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sign {
    Copy,
    Move,
    Link,
}

/// What a drop would do here, said beside the pointer.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub sign: Sign,
    /// With `%1` where `place` belongs.
    pub words: &'static str,
    pub place: String,
}

#[derive(Default)]
struct State {
    ole: bool,
    windows: BTreeMap<isize, IDropTarget>,
    steps: VecDeque<Step>,
    files: Vec<PathBuf>,
    answer: Option<Answer>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

/// Takes drops on exactly these windows from now on. Cheap while they stay the same.
pub fn follow(windows: impl IntoIterator<Item = isize>) {
    STATE.with_borrow_mut(|state| {
        let mut old = std::mem::take(&mut state.windows);
        for window in windows {
            let target = old.remove(&window).or_else(|| {
                accept(&mut state.ole, window).inspect_err(|e| log::warn!("no drops on {window:#x}: {e:#}")).ok()
            });
            if let Some(target) = target {
                state.windows.insert(window, target);
            }
        }
        for window in old.into_keys() {
            // SAFETY: one of ours; a window that is gone just fails.
            let _ = unsafe { RevokeDragDrop(HWND(window as _)) };
        }
    });
}

fn accept(ole: &mut bool, window: isize) -> Result<IDropTarget> {
    // SAFETY: joins OLE on this UI thread once, for its life; the window is its own.
    unsafe {
        if !*ole {
            OleInitialize(None).context("joining OLE")?;
            *ole = true;
        }
        let target: IDropTarget = Target {
            window,
            helper: CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER).ok(),
            over: RefCell::default(),
        }
        .into();
        RegisterDragDrop(HWND(window as _), &target)?;
        Ok(target)
    }
}

/// The oldest thing that happened and wasn't taken yet.
pub fn next() -> Option<Step> {
    STATE.with_borrow_mut(|state| state.steps.pop_front())
}

/// The files of the drag that is over a window now. None: it carries something else.
pub fn carried() -> Vec<PathBuf> {
    STATE.with_borrow(|state| state.files.clone())
}

/// What a drop at the last place would do. `None`: nothing.
pub fn answer(answer: Option<Answer>) {
    STATE.with_borrow_mut(|state| state.answer = answer);
}

fn note(step: Step) {
    STATE.with_borrow_mut(|state| {
        // Only the newest place counts.
        if let (Step::Over { .. }, Some(Step::Over { .. })) = (&step, state.steps.back()) {
            state.steps.pop_back();
        }
        state.steps.push_back(step);
    });
}

#[implement(IDropTarget)]
struct Target {
    window: isize,
    /// Draws the other program's picture of what is dragged over our window.
    helper: Option<IDropTargetHelper>,
    over: RefCell<Option<Over>>,
}

struct Over {
    data: IDataObject,
    allowed: DROPEFFECT,
    at: (i32, i32),
    said: Option<Answer>,
}

impl Target_Impl {
    fn hwnd(&self) -> HWND {
        HWND(self.window as _)
    }

    fn moved(&self, at: &POINTL) {
        let at = (at.x, at.y);
        if let Some(over) = self.over.borrow_mut().as_mut()
            && over.at != at
        {
            over.at = at;
            note(Step::Over { window: self.window, at });
        }
    }

    /// The last answer as an effect, in words too when it is a new one.
    fn effect(&self) -> DROPEFFECT {
        let mut over = self.over.borrow_mut();
        let Some(over) = over.as_mut() else { return DROPEFFECT_NONE };
        let answer = STATE.with_borrow(|state| state.answer.clone());
        // A move is ours to do: said back, the other program would delete its files.
        let effect = [DROPEFFECT_COPY, DROPEFFECT_LINK].into_iter().find(|e| answer.is_some() && over.allowed.contains(*e));
        if answer != over.said {
            match &answer {
                Some(Answer { sign, words, place }) if effect.is_some() => {
                    let image = match sign {
                        Sign::Copy => DROPIMAGE_COPY,
                        Sign::Move => DROPIMAGE_MOVE,
                        Sign::Link => DROPIMAGE_LINK,
                    };
                    data_object::describe(&over.data, image, words, place);
                }
                _ => data_object::describe(&over.data, DROPIMAGE_INVALID, "", ""),
            }
            over.said = answer;
        }
        effect.unwrap_or(DROPEFFECT_NONE)
    }
}

fn point(at: &POINTL) -> POINT {
    POINT { x: at.x, y: at.y }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(&self, data: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, at: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        let taken = data.as_ref().filter(|data| data_object::can_be_kept(data));
        let files = taken.and_then(|data| data_object::files(data).ok()).unwrap_or_default();
        STATE.with_borrow_mut(|state| {
            state.files = files.into_iter().map(PathBuf::from).filter(|path| path.is_absolute()).collect();
            state.answer = None;
        });
        *self.over.borrow_mut() = taken.map(|data| Over {
            data: data.clone(),
            // SAFETY: OLE supplies a valid effect for the length of the call.
            allowed: unsafe { *effect },
            at: (at.x, at.y),
            said: None,
        });
        if taken.is_some() {
            note(Step::Over { window: self.window, at: (at.x, at.y) });
        }
        // SAFETY: as above.
        unsafe { *effect = DROPEFFECT_NONE };
        if let (Some(helper), Some(data)) = (&self.helper, data.as_ref()) {
            // SAFETY: our own window, a live data object and a point on this stack.
            let _ = unsafe { helper.DragEnter(self.hwnd(), data, &point(at), DROPEFFECT_NONE) };
        }
        Ok(())
    }

    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, at: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        self.moved(at);
        let chosen = self.effect();
        // SAFETY: OLE supplies a writable effect for the length of the call.
        unsafe { *effect = chosen };
        if let Some(helper) = &self.helper {
            // SAFETY: a point on this stack.
            let _ = unsafe { helper.DragOver(&point(at), chosen) };
        }
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        if let Some(over) = self.over.take() {
            data_object::describe(&over.data, DROPIMAGE_INVALID, "", "");
            note(Step::Left);
        }
        if let Some(helper) = &self.helper {
            // SAFETY: balances DragEnter on this thread.
            let _ = unsafe { helper.DragLeave() };
        }
        Ok(())
    }

    fn Drop(&self, data: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, at: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        let chosen = self.effect();
        if let (Some(helper), Some(data)) = (&self.helper, data.as_ref()) {
            // SAFETY: a live data object and a point on this stack.
            let _ = unsafe { helper.Drop(data, &point(at), chosen) };
        }
        let over = self.over.take();
        let taken = over.filter(|_| chosen != DROPEFFECT_NONE).and_then(|over| {
            take(&over.data, &glaze_config::shelf::new_file).inspect_err(|e| log::warn!("a drop was lost: {e:#}")).ok()
        });
        let took = taken.as_ref().is_some_and(|files| !files.is_empty());
        note(match taken {
            Some(files) if took => Step::Dropped { window: self.window, at: (at.x, at.y), files },
            _ => Step::Left,
        });
        // SAFETY: OLE supplies a writable effect for the length of the call.
        unsafe { *effect = if took { chosen } else { DROPEFFECT_NONE } };
        Ok(())
    }
}

/// The files of a drop. What is a file already stays where it is, unless the program that made
/// it for this drag deletes it right after; `new_file` names a place for the rest.
fn take(data: &IDataObject, new_file: &dyn Fn(&str) -> Result<PathBuf>) -> Result<Vec<PathBuf>> {
    let files = data_object::files(data).unwrap_or_default();
    let mut files: Vec<_> = files.into_iter().map(PathBuf::from).filter(|path| path.is_absolute()).collect();
    if !files.is_empty() {
        // As the disk has them: Windows and `%TEMP%` may spell the same folder differently.
        let real = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        let temporary = real(&std::env::temp_dir());
        for path in &mut files {
            if real(path).starts_with(&temporary)
                && let Some(name) = path.file_name()
            {
                let kept = new_file(&name.to_string_lossy())?;
                keep(path, &kept)?;
                *path = kept;
            }
        }
        return Ok(files);
    }
    let virtual_files = data_object::virtual_files(data);
    if !virtual_files.is_empty() {
        return write(&virtual_files, new_file, |file| data_object::contents(data, file));
    }
    let Some(text) = data_object::text(data) else { return Ok(Vec::new()) };
    let (name, content) = as_file(&text);
    let path = new_file(&name)?;
    std::fs::write(&path, content)?;
    Ok(vec![path])
}

/// Links rather than copies, which takes no time and no space and outlives the other name.
fn keep(from: &Path, to: &Path) -> Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)?.flatten() {
            keep(&entry.path(), &to.join(entry.file_name()))?;
        }
    } else if std::fs::hard_link(from, to).is_err() {
        std::fs::copy(from, to).with_context(|| from.display().to_string())?;
    }
    Ok(())
}

/// Writes files that are only in the other program, with the folders they are in. Returns what
/// is at the top.
fn write(
    files: &[data_object::Virtual],
    new_file: &dyn Fn(&str) -> Result<PathBuf>,
    contents: impl Fn(&data_object::Virtual) -> Option<Vec<u8>>,
) -> Result<Vec<PathBuf>> {
    let mut tops: Vec<(String, PathBuf)> = Vec::new();
    for file in files {
        let mut parts = Path::new(&file.name).components();
        let Some(Component::Normal(top)) = parts.next() else { continue };
        let rest = parts.as_path();
        // Only ever below the place it got.
        if !rest.components().all(|part| matches!(part, Component::Normal(_))) {
            continue;
        }
        let top = top.to_string_lossy().into_owned();
        let root = match tops.iter().find(|(name, _)| *name == top) {
            Some((_, root)) => root.clone(),
            None => {
                let root = new_file(&top)?;
                tops.push((top, root.clone()));
                root
            }
        };
        let path = if rest.as_os_str().is_empty() { root } else { root.join(rest) };
        if file.folder {
            std::fs::create_dir_all(&path)?;
            continue;
        }
        std::fs::create_dir_all(path.parent().context("no folder")?)?;
        let bytes = contents(file).with_context(|| format!("{} did not arrive", file.name))?;
        std::fs::write(&path, bytes)?;
    }
    Ok(tops.into_iter().map(|(_, path)| path).collect())
}

/// Text as a file: an address becomes a link that opens it.
fn as_file(text: &str) -> (String, String) {
    let text = text.trim();
    let address = ["https://", "http://"].iter().find_map(|scheme| text.strip_prefix(scheme));
    if let Some(rest) = address.filter(|_| !text.contains(char::is_whitespace)) {
        let site = rest.split(['/', '?', '#']).next().unwrap_or(rest);
        return (format!("{site}.url"), format!("[InternetShortcut]\r\nURL={text}\r\n"));
    }
    let start: String = text.lines().next().unwrap_or_default().chars().take(40).collect();
    // A dot in it is no ending.
    (format!("{}.txt", start.trim_end_matches(['.', ' '])), text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use data_object::Virtual;

    /// An own folder for a test, and names in it.
    struct Place(PathBuf);
    impl Place {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("glaze-drop-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }
        fn file(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }
    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn text_and_addresses_become_files() {
        let (name, content) = as_file(" https://example.com/a?b=c ");
        assert_eq!((name.as_str(), content.as_str()), ("example.com.url", "[InternetShortcut]\r\nURL=https://example.com/a?b=c\r\n"));
        assert_eq!(as_file("Remember this.\nAnd that.").0, "Remember this.txt");
        assert_eq!(as_file("https://example.com and more").0, "https://example.com and more.txt");
    }

    #[test]
    fn files_out_of_an_archive_stay_below_their_place() {
        let place = Place::new("virtual");
        let file = |name: &str, folder| Virtual::new(name, folder);
        let files = [file("Trip", true), file(r"Trip\Day 1\a.txt", false), file("b.txt", false), file(r"..\c.txt", false), file(r"Trip\..\..\d.txt", false)];
        let made = write(&files, &|name| Ok(place.file(name)), |file| Some(file.name.clone().into_bytes())).unwrap();
        assert_eq!(made, [place.file("Trip"), place.file("b.txt")]);
        assert_eq!(std::fs::read_to_string(place.file(r"Trip\Day 1\a.txt")).unwrap(), r"Trip\Day 1\a.txt");
        assert_eq!(std::fs::read_dir(&place.0).unwrap().count(), 2);
    }

    #[test]
    fn a_drag_says_what_it_does_and_a_file_made_for_it_is_kept() {
        // SAFETY: joins OLE for this test's thread.
        unsafe { OleInitialize(None).unwrap() };
        let place = Place::new("target");
        let (from, kept) = (place.file("made for this.txt"), place.file("kept.txt"));
        std::fs::write(&from, "hello").unwrap();
        let data = crate::drag::carrying(std::slice::from_ref(&from), None).unwrap();
        let target: IDropTarget = Target { window: 7, helper: None, over: RefCell::default() }.into();
        let at = |x| POINTL { x, y: 5 };
        let mut effect = DROPEFFECT_COPY;
        // SAFETY: calls on this thread's own objects, as OLE makes them.
        unsafe {
            target.DragEnter(&data, MODIFIERKEYS_FLAGS(1), at(10), &mut effect).unwrap();
            assert_eq!(effect, DROPEFFECT_NONE);
            // Windows says it in its own spelling.
            assert!(matches!(&carried()[..], [one] if one.as_os_str().eq_ignore_ascii_case(&from)));
            target.DragOver(MODIFIERKEYS_FLAGS(1), at(20), &mut effect).unwrap();
            // The same place again is nothing new.
            target.DragOver(MODIFIERKEYS_FLAGS(1), at(20), &mut effect).unwrap();
            assert_eq!(next(), Some(Step::Over { window: 7, at: (20, 5) }));
            assert_eq!(next(), None);
            answer(Some(Answer { sign: Sign::Copy, words: "Keep on the %1", place: "shelf".into() }));
            effect = DROPEFFECT_COPY;
            target.DragOver(MODIFIERKEYS_FLAGS(1), at(20), &mut effect).unwrap();
            assert_eq!(effect, DROPEFFECT_COPY);
            target.DragLeave().unwrap();
        }
        assert_eq!(next(), Some(Step::Left));
        let files = take(&data, &|_| Ok(kept.clone())).unwrap();
        std::fs::remove_file(&from).unwrap();
        assert_eq!(files, [kept.clone()]);
        assert_eq!(std::fs::read_to_string(kept).unwrap(), "hello");
    }
}
