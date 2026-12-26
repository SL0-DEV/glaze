//! Puts text where the cursor is, in whichever program has the keyboard: short text is typed, the
//! rest is pasted, and the clipboard has its own content back afterwards.

use std::time::Duration;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, GlobalFree, HANDLE, HGLOBAL, HWND, WAIT_OBJECT_0,
};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardSequenceNumber,
    OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Threading::{
    CreateEventW, EVENT_MODIFY_STATE, GetCurrentProcess, INFINITE, OpenEventW, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION, SetEvent, WaitForMultipleObjects,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, SendInput, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_LEFT, VK_LWIN, VK_MENU,
    VK_RWIN, VK_SHIFT, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ES_PASSWORD, GUITHREADINFO, GWL_STYLE, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowLongPtrW,
    GetWindowThreadProcessId,
};
use windows::core::{PCWSTR, w};

/// `dwExtraInfo` of the keys Glaze presses itself ("mypa"), so its keyboard hook lets them by.
pub const OURS: usize = 0x6D79_7061;

/// Longer text, and any with a line break, is pasted: some programs take a second for a typed
/// page, and Enter sends the message in a chat.
const TYPED: usize = 200;

/// What a paste needs is read within this time, also by programs that take a moment.
const READ: Duration = Duration::from_millis(700);

/// Takes `erase` characters before the cursor back, writes `text` there, and puts the cursor `back`
/// characters before its end. Waits for held keys and for the paste: not on a thread that draws.
/// Whether it was written: not into a password field, an administrator's window or the bare desktop,
/// and not while Ctrl, Alt, Shift or the Windows key stay down.
pub fn insert(text: &str, erase: usize, back: usize) -> bool {
    if !let_go() || on_desktop() || in_password() || in_administrator() {
        return false;
    }
    let text = text.replace("\r\n", "\n");
    let mut keys: Vec<INPUT> = Vec::new();
    for _ in 0..erase {
        keys.extend(press(VK_BACK, KEYBD_EVENT_FLAGS(0)));
    }
    let left = (0..back).flat_map(|_| press(VK_LEFT, KEYEVENTF_EXTENDEDKEY));
    if !text.contains('\n') && text.encode_utf16().count() <= TYPED {
        keys.extend(text.encode_utf16().flat_map(|unit| [character(unit, KEYBD_EVENT_FLAGS(0)), character(unit, KEYEVENTF_KEYUP)]));
        keys.extend(left);
        return send(&keys);
    }
    let mut before = Held::take();
    let wide: Vec<u8> = text.replace('\n', "\r\n").encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    let ours = Held(vec![(UNICODE_TEXT, wide), (named(NO_HISTORY), vec![0; 4])]);
    let Some(number) = ours.put() else { return false };
    let [v, v_up] = press(VK_V, KEYBD_EVENT_FLAGS(0));
    let [ctrl, ctrl_up] = press(VK_CONTROL, KEYBD_EVENT_FLAGS(0));
    keys.extend([ctrl, v, v_up, ctrl_up]);
    keys.extend(left);
    let sent = send(&keys);
    std::thread::sleep(READ);
    // Something copied in the meantime stays.
    // SAFETY: a read-only query.
    if unsafe { GetClipboardSequenceNumber() } == number {
        // It is in the history already.
        let mark = named(NO_HISTORY);
        if !before.0.is_empty() && before.0.iter().all(|(format, _)| *format != mark) {
            before.0.push((mark, vec![0; 4]));
        }
        before.put();
    }
    sent
}

/// Waits a second for Ctrl, Alt, Shift and the Windows key to come up: with one of them the typed
/// keys are shortcuts.
fn let_go() -> bool {
    for _ in 0..100 {
        // SAFETY: read-only queries of the keyboard.
        if [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN].iter().all(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) } >= 0) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

/// Whether Ctrl and the Windows key are both down: somebody holds them to speak.
pub fn talk_keys_held() -> bool {
    // SAFETY: read-only queries of the keyboard.
    let down = |key: VIRTUAL_KEY| unsafe { GetAsyncKeyState(i32::from(key.0)) } < 0;
    down(VK_CONTROL) && (down(VK_LWIN) || down(VK_RWIN))
}

/// The name of the window's class; empty for one that is gone.
fn class(window: HWND) -> String {
    let mut name = [0_u16; 64];
    // SAFETY: a buffer of the length passed.
    let length = unsafe { GetClassNameW(window, &mut name) }.max(0) as usize;
    String::from_utf16_lossy(&name[..length])
}

/// Whether no program is in front, only the desktop or the taskbar, where typed text gets lost.
fn on_desktop() -> bool {
    // SAFETY: a read-only query.
    let front = unsafe { GetForegroundWindow() };
    matches!(class(front).as_str(), "" | "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd")
}

/// Whether the cursor is in one of Windows' own password fields. Browsers don't say without
/// switching their accessibility on, which slows them down.
fn in_password() -> bool {
    let mut about = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    // SAFETY: a sized out structure and a buffer of the length passed; a stale window reads as empty.
    unsafe {
        if GetGUIThreadInfo(0, &mut about).is_err() || about.hwndFocus.is_invalid() {
            return false;
        }
        class(about.hwndFocus).to_ascii_lowercase().contains("edit") && GetWindowLongPtrW(about.hwndFocus, GWL_STYLE) & ES_PASSWORD as isize != 0
    }
}

/// Whether the window in front belongs to an administrator's program, which hears nothing of keys
/// pressed by an ordinary one.
fn in_administrator() -> bool {
    // SAFETY: query handles that are closed here. A program that doesn't even say is above us.
    unsafe {
        let mut id = 0;
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut id));
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) else { return id != 0 };
        let elevated = |process: HANDLE| {
            let mut token = HANDLE::default();
            OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
            let (mut about, mut size) = (TOKEN_ELEVATION::default(), 0);
            let asked = GetTokenInformation(
                token,
                TokenElevation,
                Some((&raw mut about).cast()),
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut size,
            );
            let _ = CloseHandle(token);
            asked.ok().map(|()| about.TokenIsElevated != 0)
        };
        let theirs = elevated(process).unwrap_or(true);
        let _ = CloseHandle(process);
        theirs && elevated(GetCurrentProcess()) != Some(true)
    }
}

fn input(key: KEYBDINPUT) -> INPUT {
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { dwExtraInfo: OURS, ..key } } }
}

/// `key` down and up.
fn press(key: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> [INPUT; 2] {
    [flags, flags | KEYEVENTF_KEYUP].map(|flags| input(KEYBDINPUT { wVk: key, dwFlags: flags, ..Default::default() }))
}

/// One UTF-16 unit, whatever the keyboard layout.
fn character(unit: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    input(KEYBDINPUT { wScan: unit, dwFlags: flags | KEYEVENTF_UNICODE, ..Default::default() })
}

fn send(inputs: &[INPUT]) -> bool {
    // SAFETY: a valid input array and its element size.
    unsafe { SendInput(inputs, size_of::<INPUT>() as i32) as usize == inputs.len() }
}

const UNICODE_TEXT: u32 = 13;
/// Keepers of a clipboard history look only for its presence.
const NO_HISTORY: PCWSTR = w!("ExcludeClipboardContentFromMonitorProcessing");
/// More than this isn't kept while something is pasted.
const MOST: usize = 64 << 20;

fn named(name: PCWSTR) -> u32 {
    // SAFETY: a static, terminated string.
    unsafe { RegisterClipboardFormatW(name) }
}

/// What the clipboard holds: text with its look, pictures and files.
#[derive(Debug, PartialEq)]
struct Held(Vec<(u32, Vec<u8>)>);

impl Held {
    fn take() -> Self {
        // CF_DIB, CF_UNICODETEXT, CF_HDROP and CF_DIBV5. Windows makes the older ones from them, and
        // the rest are handles, or the private business of the program that copied.
        let mut wanted = vec![8, UNICODE_TEXT, 15, 17, named(NO_HISTORY)];
        wanted.extend([w!("HTML Format"), w!("Rich Text Format"), w!("PNG"), w!("Preferred DropEffect"), w!("Shell IDList Array")].map(named));
        let held = with_clipboard(|| {
            let mut held = Vec::new();
            let (mut format, mut room) = (0, MOST);
            loop {
                // SAFETY: the clipboard is open.
                format = unsafe { EnumClipboardFormats(format) };
                if format == 0 {
                    return Some(held);
                }
                if wanted.contains(&format)
                    && let Some(bytes) = read(format)
                {
                    room = room.checked_sub(bytes.len())?;
                    held.push((format, bytes));
                }
            }
        });
        Self(held.unwrap_or_default())
    }

    /// Puts it on the clipboard; the clipboard's number afterwards.
    fn put(&self) -> Option<u32> {
        if self.0.is_empty() {
            return None;
        }
        with_clipboard(|| {
            // SAFETY: the clipboard is open; each block holds all of its bytes, and Windows owns it once it is set.
            unsafe {
                EmptyClipboard().ok()?;
                for (format, bytes) in &self.0 {
                    let block = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)).ok()?;
                    let to = GlobalLock(block);
                    if to.is_null() {
                        return None;
                    }
                    std::ptr::copy_nonoverlapping(bytes.as_ptr(), to.cast(), bytes.len());
                    let _ = GlobalUnlock(block);
                    if SetClipboardData(*format, Some(HANDLE(block.0))).is_err() {
                        let _ = GlobalFree(Some(block));
                    }
                }
            }
            Some(())
        })?;
        // SAFETY: a read-only query.
        Some(unsafe { GetClipboardSequenceNumber() })
    }
}

/// The open clipboard's content in `format`.
fn read(format: u32) -> Option<Vec<u8>> {
    // SAFETY: the block belongs to the open clipboard; reading stops at its size.
    unsafe {
        let block = HGLOBAL(GetClipboardData(format).ok()?.0);
        let size = GlobalSize(block);
        let from = GlobalLock(block).cast::<u8>();
        if from.is_null() || size > MOST {
            return None;
        }
        let bytes = std::slice::from_raw_parts(from, size).to_vec();
        let _ = GlobalUnlock(block);
        Some(bytes)
    }
}

/// Opens the clipboard for `work`, trying again for a moment while another program holds it.
fn with_clipboard<T>(work: impl FnOnce() -> Option<T>) -> Option<T> {
    for _ in 0..20 {
        // SAFETY: opened for this thread, closed below on every path.
        if unsafe { OpenClipboard(None) }.is_ok() {
            let done = work();
            // SAFETY: the clipboard opened above.
            let _ = unsafe { CloseClipboard() };
            return done;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    None
}

/// What the program that writes down speech (docs/dictation.md) is told by the keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Told {
    /// Pressed again: write what was said, or listen anew.
    Again,
    /// Let go after they were held: write what was said.
    Up,
    /// They were for something else.
    Forget,
}

impl Told {
    const ALL: [Self; 3] = [Self::Again, Self::Up, Self::Forget];

    /// The event that says it. The first is there while a program listens.
    fn event(self) -> PCWSTR {
        match self {
            Self::Again => w!("Local\\glaze-dictation"),
            Self::Up => w!("Local\\glaze-dictation-up"),
            Self::Forget => w!("Local\\glaze-dictation-forget"),
        }
    }
}

/// This process is the one that listens, until it ends.
pub struct Listening([isize; Told::ALL.len()]);

impl Listening {
    /// `None`: another one does already.
    pub fn begin() -> Option<Self> {
        // SAFETY: named events of this session; the handles stay with the process, or are closed.
        unsafe {
            let first = CreateEventW(None, false, false, Told::Again.event()).ok()?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(first);
                return None;
            }
            let [up, forget] = [Told::Up, Told::Forget].map(|told| CreateEventW(None, false, false, told.event()));
            Some(Self([first, up.ok()?, forget.ok()?].map(|event| event.0 as isize)))
        }
    }

    /// Calls `then` with what the keys say, each time.
    pub fn on_keys(self, mut then: impl FnMut(Told) + Send + 'static) {
        let _ = std::thread::Builder::new().name("dictation-key".into()).spawn(move || {
            let events = self.0.map(|event| HANDLE(event as _));
            // SAFETY: the events outlive the thread: nothing closes them.
            while let Some(told) =
                Told::ALL.get(unsafe { WaitForMultipleObjects(&events, false, INFINITE) }.0.wrapping_sub(WAIT_OBJECT_0.0) as usize)
            {
                then(*told);
            }
        });
    }
}

/// Tells the program that listens. `false`: none does.
pub fn tell_listener(told: Told) -> bool {
    // SAFETY: opened and closed here.
    unsafe {
        let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, told.event()) else { return false };
        let set = SetEvent(event).is_ok();
        let _ = CloseHandle(event);
        set
    }
}
