//! Glaze's own open and save windows in place of Windows' ones: always in Glaze's own programs
//! ([`own`]), and in others when the person chose so ([`watch`]).
//!
//! The one who sees a file dialog open starts Files for it and registers recovery before masking
//! it. Either of the two can restore it independently.
use crate::win_events::Subscription;
use std::{os::windows::io::AsRawHandle, process::Child, time::Duration};
use windows::{
    Win32::{
        Foundation::*,
        Security::*,
        System::Threading::*,
        UI::{
            Shell::{
                FOLDERID_Documents, FOLDERID_Pictures, FOLDERID_ProgramFiles, IFileDialog, IShellItem, KF_FLAG_DEFAULT,
                SHGetKnownFolderItem,
            },
            WindowsAndMessaging::*,
        },
    },
    core::{BOOL, PWSTR, w},
};

const MARK: windows::core::PCWSTR = w!("glaze.picker");
/// On the picker's window: the dialog whose place it takes.
const FOR: windows::core::PCWSTR = w!("glaze.picker.for");

/// Runs `show`, which opens one of Windows' file dialogs on this thread, with Glaze's in its place.
pub fn own<T>(show: impl FnOnce() -> T) -> T {
    struct Hook(HHOOK);
    impl Drop for Hook {
        fn drop(&mut self) {
            // SAFETY: the hook set below, on the thread that set it.
            let _ = unsafe { UnhookWindowsHookEx(self.0) };
        }
    }
    unsafe extern "system" fn created(code: i32, window: WPARAM, about: LPARAM) -> LRESULT {
        if code == HCBT_CREATEWND as i32 {
            // SAFETY: Windows passes what the window is created with, for as long as this call.
            let (dialog, child) = unsafe {
                let about = &*(*(about.0 as *const CBT_CREATEWNDW)).lpcs;
                (about.lpszClass.0 as usize == DIALOG, about.style as u32 & WS_CHILD.0 != 0)
            };
            if dialog && !child {
                let _ = std::thread::Builder::new()
                    .name("file-dialog".into())
                    // The first dialog of a program can take long to load. It ends when it shows.
                    .spawn(move || start(HWND(window.0 as _), Duration::from_secs(3)));
            }
        }
        // SAFETY: passes the call on unchanged.
        unsafe { CallNextHookEx(None, code, window, about) }
    }
    // SAFETY: a hook for this thread only, taken back when `show` returns.
    let _hook = unsafe { SetWindowsHookExW(WH_CBT, Some(created), None, GetCurrentThreadId()) }.map(Hook);
    show()
}

/// Where a dialog for files with `endings` ("*.png;*.jpg") starts as long as Windows remembers no
/// folder for the program. Without it Windows takes the folder the program was started in.
pub fn begin(dialog: &IFileDialog, endings: &str) {
    let folder = if ["*.png", "*.jpg", "*.mp4"].iter().any(|kind| endings.contains(kind)) {
        FOLDERID_Pictures
    } else if endings.contains("*.exe") {
        FOLDERID_ProgramFiles
    } else {
        FOLDERID_Documents
    };
    // SAFETY: COM calls on the caller's dialog, on its thread.
    unsafe {
        if let Ok(folder) = SHGetKnownFolderItem::<IShellItem>(&folder, KF_FLAG_DEFAULT, None) {
            let _ = dialog.SetDefaultFolder(&folder);
        }
    }
}

/// The class of every dialog, by its number.
const DIALOG: usize = 32770;

pub fn watch() -> Subscription {
    Subscription::new(|event| {
        let window = HWND(event.window as _);
        // SAFETY: read-only class queries. Ignore stale handles.
        let dialog = event.event == EVENT_OBJECT_CREATE
            && unsafe { GetClassWord(window, GCW_ATOM.0) as usize == DIALOG && GetAncestor(window, GA_ROOT) == window };
        if dialog {
            let _ = std::thread::Builder::new()
                .name("file-dialog".into())
                .spawn(move || {
                    let dialog = HWND(event.window as _);
                    if !ours(pid(dialog)) {
                        start(dialog, Duration::from_millis(200))
                    }
                });
        }
    })
}

fn pid(h: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: the writable process id lives through the call.
    unsafe {
        GetWindowThreadProcessId(h, Some(&mut pid));
    }
    pid
}

fn owner(h: HWND) -> u32 {
    // SAFETY: a process id stored by start, never dereferenced.
    unsafe { GetPropW(h, MARK).0 as u32 }
}

/// Whether a program is one of Glaze's, which take care of their own dialogs.
fn ours(id: u32) -> bool {
    let Ok(here) = std::env::current_exe() else { return false };
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    // SAFETY: the handle is local and closed after its last use; the buffer outlives the call.
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) else { return false };
        let read = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length);
        let _ = CloseHandle(process);
        if read.is_err() {
            return false;
        }
    }
    let path = std::path::PathBuf::from(String::from_utf16_lossy(&path[..length as usize]));
    path.parent() == here.parent()
}

/// Says that `picker` takes the place of `dialog`.
pub fn stand_in(picker: HWND, dialog: HWND) {
    // SAFETY: a property of our own window, gone with it.
    let _ = unsafe { SetPropW(picker, FOR, Some(HANDLE(dialog.0))) };
}

/// The dialog in whose place `window` stands, if it does.
pub fn stands_for(window: HWND) -> Option<HWND> {
    // SAFETY: a query; a stale handle has no properties.
    let dialog = HWND(unsafe { GetPropW(window, FOR) }.0);
    (!dialog.is_invalid()).then_some(dialog)
}

fn ordinary(id: u32) -> bool {
    // SAFETY: both handles are local and closed after their last use.
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) else {
            return false;
        };
        let mut token = HANDLE::default();
        let opened = OpenProcessToken(process, TOKEN_QUERY, &mut token);
        let _ = CloseHandle(process);
        if opened.is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut size = 0;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some((&raw mut elevation).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        );
        let _ = CloseHandle(token);
        ok.is_ok() && elevation.TokenIsElevated == 0
    }
}

/// Starts Files for `dialog` if it is one for files: that shows `within` this time, or by the
/// dialog being on the screen that it is another.
fn start(dialog: HWND, within: Duration) {
    let id = pid(dialog);
    if id == 0 || owner(dialog) != 0 || !ordinary(id) || crate::fullscreen_app_in_front() {
        return;
    }
    // These hidden controls survive the switch from the shared template to
    // Save or Folder. The original filename and type controls can vanish in 1 ms.
    let until = std::time::Instant::now() + within;
    while std::time::Instant::now() < until {
        // SAFETY: query only. Never change the dialog on a tentative match.
        unsafe {
            if pid(dialog) != id || IsWindowVisible(dialog).as_bool() {
                return;
            }
            if [1120, 1093, 1095]
                .iter()
                .all(|&id| GetDlgItem(Some(dialog), id).is_ok())
            {
                let Ok(exe) = std::env::current_exe() else {
                    return;
                };
                let Ok(child) = std::process::Command::new(exe.with_file_name("glaze-files.exe"))
                    .arg("--pick")
                    .arg((dialog.0 as usize).to_string())
                    .spawn()
                else {
                    return;
                };
                guard(dialog, id, child);
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

struct Wait {
    child: Child,
    dialog: usize,
    registered: std::sync::mpsc::Receiver<usize>,
}

fn guard(dialog: HWND, id: u32, child: Child) {
    let handle = HANDLE(child.as_raw_handle());
    let picker = child.id();
    let (send, registered) = std::sync::mpsc::channel();
    let context = Box::into_raw(Box::new(Wait {
        child,
        dialog: dialog.0 as usize,
        registered,
    }));
    let mut wait = HANDLE::default();
    // SAFETY: the one-shot callback takes ownership of the child (and its
    // handle). Even an immediate process exit waits for publication of MARK.
    unsafe {
        if RegisterWaitForSingleObject(
            &mut wait,
            handle,
            Some(exited),
            Some(context.cast()),
            INFINITE,
            WT_EXECUTEONLYONCE,
        )
        .is_err()
        {
            drop(Box::from_raw(context));
            return;
        }
        if pid(dialog) == id
            && owner(dialog) == 0
            && SetPropW(dialog, MARK, Some(HANDLE(picker as _))).is_ok()
            && !conceal(dialog, picker)
        {
            restore(dialog, picker);
        }
        let _ = send.send(wait.0 as usize);
    }
}

unsafe extern "system" fn exited(raw: *mut core::ffi::c_void, _: bool) {
    // SAFETY: WT_EXECUTEONLYONCE transfers this allocation exactly once.
    let wait = unsafe { Box::from_raw(raw.cast::<Wait>()) };
    if let Ok(handle) = wait.registered.recv() {
        // SAFETY: nonblocking unregistration of this callback's wait.
        let _ = unsafe { UnregisterWait(HANDLE(handle as _)) };
    }
    restore(HWND(wait.dialog as _), wait.child.id());
}

pub fn recover() {
    unsafe extern "system" fn inspect(h: HWND, _: LPARAM) -> BOOL {
        let id = owner(h);
        if id != 0 {
            // SAFETY: the process handle is used for a nonblocking liveness check only.
            let alive = unsafe {
                OpenProcess(PROCESS_SYNCHRONIZE, false, id).is_ok_and(|process| {
                    let running = WaitForSingleObject(process, 0) == WAIT_TIMEOUT;
                    let _ = CloseHandle(process);
                    running
                })
            };
            if !alive {
                restore(h, id)
            }
        }
        true.into()
    }
    // SAFETY: synchronous enumeration on this desktop with no borrowed data.
    let _ = unsafe { EnumWindows(Some(inspect), LPARAM(0)) };
}

pub fn claimed(h: HWND) -> bool {
    owner(h) == std::process::id()
}

fn conceal(h: HWND, picker: u32) -> bool {
    // SAFETY: only change a marked, originally non-layered window. Both the
    // picker and the waiting shell know how to undo this exact change.
    unsafe {
        let style = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        if style & WS_EX_LAYERED.0 != 0 || IsWindowVisible(h).as_bool() {
            return false;
        }
        if SetPropW(h, w!("glaze.picker.layer"), Some(HANDLE(1usize as _))).is_err() {
            return false;
        }
        SetWindowLongW(h, GWL_EXSTYLE, (style | WS_EX_LAYERED.0) as i32);
        owner(h) == picker && SetLayeredWindowAttributes(h, COLORREF(0), 0, LWA_ALPHA).is_ok()
    }
}

pub fn release(h: HWND) {
    restore(h, std::process::id())
}

fn restore(h: HWND, id: u32) {
    if id == 0 || owner(h) != id {
        return;
    }
    // SAFETY: leave every style bit we didn't set alone. Keep MARK until
    // visibility is restored so recovery is possible even during cleanup.
    unsafe {
        if !GetPropW(h, w!("glaze.picker.layer")).is_invalid() {
            let _ = SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA);
            let style = GetWindowLongW(h, GWL_EXSTYLE) as u32;
            SetWindowLongW(h, GWL_EXSTYLE, (style & !WS_EX_LAYERED.0) as i32);
            let _ = RemovePropW(h, w!("glaze.picker.layer"));
            let _ = SetForegroundWindow(h);
        }
        let _ = RemovePropW(h, MARK);
    }
}
