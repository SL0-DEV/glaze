//! What can be done with a result besides opening it, and the Windows calls behind that.

use std::path::Path;

use glaze_bars::config::Pinned;
use glaze_bars::system;
use glaze_ui::icons::Icon;
use windows::Win32::Foundation::{CloseHandle, HANDLE};

use super::item::{Item, Run};

#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    Open,
    Admin(String),
    Location(String),
    Copy(String),
    Paste(String),
    CopyClip(usize),
    /// Pastes a clip's text without its look.
    PlainClip(usize),
    /// Chooses a clip as the next of several, or takes that back.
    MarkClip(usize),
    DeleteClip(usize),
    /// Keeps a clip as a snippet.
    SaveClip(usize),
    /// Pins to the launcher, or takes the pin away.
    Pin(Pinned),
    PinToDock(Pinned),
    ShortName,
    Forget,
    Hide,
    CloseWindow(isize),
    MinimizeWindow(isize),
    /// A small live picture of it on top.
    LiveWindow(isize),
    ForceQuit(isize),
    /// What a snippet unfolds from.
    Short,
    DeleteSnippet,
    DeleteLink,
    /// Keeps where the windows are now under a layout's name.
    UpdateLayout(String),
    DeleteLayout(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    pub name: String,
    pub icon: Icon,
    /// The keys that do it without the list.
    pub keys: &'static str,
    pub act: Act,
}

/// What the launcher knows about a result.
pub struct Known<'a> {
    pub pinned: bool,
    pub short_name: Option<&'a str>,
    /// Whether earlier choices lift it.
    pub learned: bool,
    /// Whether choosing pastes.
    pub pastes: bool,
    /// It is one of the links.
    pub link: bool,
    pub clip: Option<Clipped>,
}

/// What the launcher knows about a clip.
#[derive(Default)]
pub struct Clipped {
    pub marked: bool,
    pub styled: bool,
    /// A link without its trackers.
    pub clean: Option<String>,
}

/// What can be done with `item`, the first being what Enter does.
pub fn of(item: &Item, known: &Known) -> Vec<Action> {
    let mut all = Vec::new();
    let mut add = |name: &str, icon: Icon, keys: &'static str, act: Act| all.push(Action { name: name.into(), icon, keys, act });
    let verb = match item.verb() {
        "Paste" if !known.pastes => "Copy",
        verb => verb,
    };
    add(verb, Icon::ChevronRight, "Enter", Act::Open);
    match &item.run {
        Run::App { path, packaged } => {
            let own = path.starts_with("shell:") || path.contains("://");
            if !packaged && !path.contains("://") {
                add("Run as administrator", Icon::Lock, "", Act::Admin(path.clone()));
            }
            if !own {
                add("Show in folder", Icon::Folder, "", Act::Location(path.clone()));
                add("Copy path", Icon::Copy, "Ctrl Shift C", Act::Copy(path.clone()));
            }
            let pin = Pinned { path: path.clone(), name: Some(item.name.clone()) };
            add(if known.pinned { "Unpin" } else { "Pin" }, Icon::Pin, "", Act::Pin(pin.clone()));
            add("Add to the dock", Icon::Desktop, "", Act::PinToDock(pin));
        }
        Run::File { path, directory } => {
            add("Show in folder", Icon::Folder, "", Act::Location(path.clone()));
            add("Copy path", Icon::Copy, "Ctrl Shift C", Act::Copy(path.clone()));
            add("Copy name", Icon::Copy, "", Act::Copy(item.name.clone()));
            if !directory && [".exe", ".bat", ".cmd", ".msi"].iter().any(|end| path.to_ascii_lowercase().ends_with(end)) {
                add("Run as administrator", Icon::Lock, "", Act::Admin(path.clone()));
            }
            add("Pin", Icon::Pin, "", Act::Pin(Pinned { path: path.clone(), name: Some(item.name.clone()) }));
        }
        Run::Window(window) => {
            add("Close window", Icon::Close, "", Act::CloseWindow(*window));
            add("Minimize", Icon::Window, "", Act::MinimizeWindow(*window));
            add("Keep it live on top", Icon::Eye, "", Act::LiveWindow(*window));
            add("End the app", Icon::Power, "", Act::ForceQuit(*window));
        }
        Run::Layout(name) => {
            add("Save the windows as they are now", Icon::Refresh, "", Act::UpdateLayout(name.clone()));
            add("Delete layout", Icon::Delete, "", Act::DeleteLayout(name.clone()));
        }
        Run::Clip(at) => {
            let clip = known.clip.as_ref();
            if let Some(clean) = clip.and_then(|clip| clip.clean.clone()) {
                add(if known.pastes { "Paste without trackers" } else { "Copy without trackers" }, Icon::Globe, "Ctrl Shift V", Act::Paste(clean));
            } else if clip.is_some_and(|clip| clip.styled) {
                add(if known.pastes { "Paste as plain text" } else { "Copy as plain text" }, Icon::File, "Ctrl Shift V", Act::PlainClip(*at));
            }
            add(if clip.is_some_and(|clip| clip.marked) { "Leave out" } else { "Choose several" }, Icon::Check, "Space", Act::MarkClip(*at));
            if known.pastes {
                add("Copy", Icon::Copy, "", Act::CopyClip(*at));
            }
            add("Keep as a snippet", Icon::Quote, "", Act::SaveClip(*at));
            add("Delete", Icon::Delete, "", Act::DeleteClip(*at));
        }
        Run::Snippet(text) => {
            add("Copy", Icon::Copy, "Ctrl Shift C", Act::Copy(text.clone()));
            add("Unfold it while typing", Icon::Edit, "", Act::Short);
            add("Delete snippet", Icon::Delete, "", Act::DeleteSnippet);
        }
        Run::Emoji(emoji) => add("Copy", Icon::Copy, "Ctrl Shift C", Act::Copy((*emoji).into())),
        Run::Address(address) => {
            add("Copy address", Icon::Copy, "Ctrl Shift C", Act::Copy(address.clone()));
            if known.link {
                add("Delete link", Icon::Delete, "", Act::DeleteLink);
            }
        }
        Run::Tool(_) | Run::Page(_) | Run::Studio(_) | Run::Do(_) | Run::Theme(_) | Run::Clock(_) | Run::Plan(_) | Run::Terminal(_) | Run::Ask | Run::Copy(_) => {}
    }
    if item.remembered() {
        match known.short_name {
            Some(name) => add(&format!("Change short name “{name}”"), Icon::Edit, "", Act::ShortName),
            None => add("Give it a short name", Icon::Edit, "", Act::ShortName),
        }
        if known.learned {
            add("Reset its ranking", Icon::Undo, "", Act::Forget);
        }
        add("Hide from results", Icon::Remove, "", Act::Hide);
    }
    all
}

// ---- Opening -----------------------------------------------------------------------------------

/// Opens a file, folder or app. Folders and File Explorer go to our own Files once it was made
/// the default. That is looked up on a worker: a share that is away must not hold up the launcher.
pub fn open(path: &str, name: &str) {
    let path = path.to_owned();
    if !glaze_config::Config::load().is_ok_and(|c| c.experimental.files_default) {
        system::open(path);
        return;
    }
    let explorer = name.eq_ignore_ascii_case("File Explorer") || name.eq_ignore_ascii_case("Files");
    let _ = std::thread::Builder::new().name("launcher-folder".into()).spawn(move || {
        let folder = if explorer {
            Some("shell:profile")
        } else {
            let folder = Path::new(&path).is_dir() || (path.starts_with("shell:") && !path.starts_with("shell:AppsFolder"));
            folder.then_some(path.as_str())
        };
        if !folder.is_some_and(|folder| super::item::launch("files", &["--", folder])) {
            system::open(path);
        }
    });
}

/// Runs a command line in the terminal, which stays open to show what it says.
pub fn terminal(line: &str) {
    use std::os::windows::process::CommandExt;
    const NEW_CONSOLE: u32 = 0x0000_0010;
    let home = std::env::var_os("USERPROFILE").unwrap_or_default();
    let started = std::process::Command::new("powershell.exe").args(["-NoLogo", "-NoExit", "-Command", line]).current_dir(home).creation_flags(NEW_CONSOLE).spawn();
    if let Err(e) = started {
        log::warn!("launcher: terminal: {e}");
    }
}

pub fn run_as_admin(path: &str) {
    let path = path.to_owned();
    // It waits until the person has answered Windows' question. A no is no mistake.
    std::thread::spawn(move || {
        let _ = glaze_desktop::opening::open("runas", &path, None, system::folder_of(&path).as_ref());
    });
}

/// Opens the folder `path` is in with it selected.
pub fn show_in_folder(path: &str) {
    let path = path.to_owned();
    std::thread::spawn(move || {
        if let Err(error) = glaze_desktop::opening::show_in_folder(Path::new(&path)) {
            log::warn!("showing something in its folder: {error}");
        }
    });
}

/// Ends the process of `window`, asked for and confirmed by the person.
pub fn force_quit(window: isize) {
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let mut id = 0;
    // SAFETY: a stale window gives no process; the handle is ours and closed here.
    unsafe {
        GetWindowThreadProcessId(system::hwnd(window), Some(&mut id));
        if id == 0 || id == std::process::id() {
            return;
        }
        match OpenProcess(PROCESS_TERMINATE, false, id) {
            Ok(process) => {
                let _ = TerminateProcess(process, 1);
                let _ = CloseHandle(process);
            }
            Err(e) => log::warn!("launcher: ending process {id}: {e}"),
        }
    }
}

// ---- Settings ----------------------------------------------------------------------------------

/// Writes one of the launcher's settings; whether that worked.
pub fn save(field: &str, value: impl serde::Serialize) -> bool {
    glaze_bars::config::path()
        .and_then(|path| glaze_bars::config::set_field(&path, "launcher", field, value))
        .inspect_err(|e| log::warn!("launcher {field}: {e:#}"))
        .is_ok()
}

pub fn pin_to_dock(pin: Pinned) -> bool {
    let done = glaze_bars::config::path().and_then(|path| {
        let mut pins = glaze_bars::BarsConfig::load(&path)?.dock.pinned.unwrap_or_default();
        if !pins.iter().any(|p| p.path.eq_ignore_ascii_case(&pin.path)) {
            pins.push(pin);
        }
        glaze_bars::config::set_field(&path, "dock", "pinned", pins)
    });
    done.inspect_err(|e| log::warn!("launcher: dock pins: {e:#}")).is_ok()
}

// ---- The clipboard -----------------------------------------------------------------------------

const UNICODE_TEXT: u32 = 13;

/// Opens the clipboard for `work`, trying again while another app holds it.
fn with_clipboard<T>(work: impl FnOnce() -> Option<T>) -> Option<T> {
    use windows::Win32::System::DataExchange::{CloseClipboard, OpenClipboard};
    for _ in 0..5 {
        // SAFETY: opened for this thread, closed below on every path.
        if unsafe { OpenClipboard(None) }.is_ok() {
            let done = work();
            // SAFETY: the clipboard opened above.
            let _ = unsafe { CloseClipboard() };
            return done;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    None
}

pub fn copy(text: &str) -> bool {
    put(text, false)
}

/// Copies what should not stay in the clipboard's history, such as a sign-in code.
pub fn copy_secret(text: &str) -> bool {
    put(text, true)
}

fn put(text: &str, secret: bool) -> bool {
    use windows::Win32::System::DataExchange::{EmptyClipboard, RegisterClipboardFormatW, SetClipboardData};
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    with_clipboard(|| {
        // SAFETY: the block holds all of `wide`; Windows owns it once it is set.
        unsafe {
            EmptyClipboard().ok()?;
            let block = GlobalAlloc(GMEM_MOVEABLE, size_of_val(wide.as_slice())).ok()?;
            let to = GlobalLock(block);
            if to.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), to.cast(), wide.len());
            let _ = GlobalUnlock(block);
            if secret {
                // Windows and other keepers of a history look only for its presence.
                let mark = RegisterClipboardFormatW(windows::core::w!("ExcludeClipboardContentFromMonitorProcessing"));
                let _ = GlobalAlloc(GMEM_MOVEABLE, 4).and_then(|empty| SetClipboardData(mark, Some(HANDLE(empty.0))));
            }
            SetClipboardData(UNICODE_TEXT, Some(HANDLE(block.0))).ok().map(|_| ())
        }
    })
    .is_some()
}

/// The text on the clipboard, when there is any.
pub fn copied() -> Option<String> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::GetClipboardData;
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    let text = with_clipboard(|| {
        // SAFETY: the block belongs to the open clipboard; reading stops at its size.
        unsafe {
            let block = HGLOBAL(GetClipboardData(UNICODE_TEXT).ok()?.0);
            let from = GlobalLock(block).cast::<u16>();
            if from.is_null() {
                return None;
            }
            let wide = std::slice::from_raw_parts(from, GlobalSize(block) / 2);
            let end = wide.iter().position(|c| *c == 0).unwrap_or(wide.len());
            let text = String::from_utf16_lossy(&wide[..end]);
            let _ = GlobalUnlock(block);
            Some(text)
        }
    })?;
    (!text.trim().is_empty()).then_some(text)
}

/// A snippet's text with `{date}`, `{time}` and `{clipboard}` filled in, and how many characters
/// before its end the cursor goes (`{cursor}`).
pub fn filled(text: &str) -> (String, usize) {
    use crate::widgets::time::{Stamp, date_label};
    if !text.contains('{') {
        return (text.to_owned(), 0);
    }
    let now = Stamp::now();
    let mut text = text
        .replace("{date}", &date_label(now.date, false))
        .replace("{time}", &now.clock(&glaze_bars::clock::preferences(), false));
    if text.contains("{clipboard}") {
        text = text.replace("{clipboard}", &copied().unwrap_or_default());
    }
    let Some(at) = text.find("{cursor}") else { return (text, 0) };
    let back = text[at..].replace("{cursor}", "").replace("\r\n", "\n").chars().count();
    (text.replace("{cursor}", ""), back)
}

/// Writes the snippet whose short was typed in the short's place (on a worker: it waits for held
/// keys, and for the program that pastes).
pub fn unfold(text: &str, hit: &glaze_bars::flyouts::unfold::Hit) {
    let (mut text, mut back) = filled(text);
    if hit.capital {
        let mut rest = text.chars();
        text = rest.next().map(|c| c.to_uppercase().chain(rest).collect()).unwrap_or_default();
    }
    if let Some(then) = hit.then {
        text.push(then);
        back += usize::from(back > 0);
    }
    let erase = hit.erase;
    let _ = std::thread::Builder::new().name("unfold".into()).spawn(move || glaze_desktop::typing::insert(&text, erase, back));
}

/// Presses Ctrl+V once `window` is in front again (on a worker), and moves the cursor `back`
/// characters. Nothing is pressed when another window came up instead: the text is on the
/// clipboard either way.
pub fn press_paste(window: isize, back: usize) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_CONTROL, VK_LEFT, VK_V};
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    if window == 0 {
        return;
    }
    for _ in 0..70 {
        // SAFETY: a read-only query.
        if unsafe { GetForegroundWindow() } == system::hwnd(window) {
            // The window's own focus settles a moment after it comes to the front.
            std::thread::sleep(std::time::Duration::from_millis(40));
            system::keys(&[VK_CONTROL, VK_V]);
            (0..back).for_each(|_| system::keys(&[VK_LEFT]));
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::filled;

    #[test]
    fn the_cursor_goes_where_a_snippet_says() {
        assert_eq!(filled("Dear {x}"), ("Dear {x}".into(), 0));
        assert_eq!(filled("Dear {cursor},\r\nbye 👋"), ("Dear ,\r\nbye 👋".into(), 7));
        assert_eq!(filled("{cursor}"), (String::new(), 0));
        assert!(!filled("{date} {time}").0.contains('{'));
    }
}
