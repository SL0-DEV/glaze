//! What Windows says about other programs' windows, and the one place that moves them.

use std::sync::atomic::{AtomicBool, Ordering};

use glaze_config::tiling::{Rect, WindowId};
use glaze_desktop::tiling_recovery::Identity;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_CLOAKED_SHELL, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
    TokenIntegrityLevel,
};
use windows::Win32::System::Threading::{
    OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PWSTR};

use super::rules::Rules;

/// Glaze's own that belong to the desktop.
const OURS: [&str; 3] = ["glaze-studio.exe", "glaze-capture.exe", "glaze-setup.exe"];

pub fn hwnd(window: WindowId) -> HWND {
    HWND(window.0 as usize as _)
}

pub fn id(window: HWND) -> WindowId {
    WindowId(window.0 as usize as u64)
}

pub fn front() -> HWND {
    // SAFETY: no preconditions.
    unsafe { GetForegroundWindow() }
}

/// Whether there is still such a window.
pub fn is_there(h: HWND) -> bool {
    // SAFETY: a read-only query.
    unsafe { IsWindow(Some(h)) }.as_bool()
}

pub fn is_shown(h: HWND) -> bool {
    // SAFETY: a read-only query; a stale handle isn't shown.
    unsafe { IsWindowVisible(h) }.as_bool()
}

pub fn is_minimized(h: HWND) -> bool {
    // SAFETY: as above.
    unsafe { IsIconic(h) }.as_bool()
}

pub fn is_maximized(h: HWND) -> bool {
    // SAFETY: as above.
    unsafe { IsZoomed(h) }.as_bool()
}

fn styles(h: HWND) -> (u32, u32) {
    // SAFETY: read-only queries; a stale handle has no style.
    unsafe { (GetWindowLongPtrW(h, GWL_STYLE) as u32, GetWindowLongPtrW(h, GWL_EXSTYLE) as u32) }
}

/// Over all other windows, always.
pub fn is_pinned(h: HWND) -> bool {
    styles(h).1 & WS_EX_TOPMOST.0 != 0
}

/// Hidden although it is shown: 0 if it isn't.
pub fn cloaked(h: HWND) -> u32 {
    let mut cloaked = 0u32;
    // SAFETY: writes one u32 to a local.
    let _ = unsafe { DwmGetWindowAttribute(h, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4) };
    cloaked
}

/// On another of Windows' virtual desktops.
pub fn is_elsewhere(h: HWND) -> bool {
    cloaked(h) & DWM_CLOAKED_SHELL != 0
}

/// Put away by its own program: Windows' store apps are closed like this.
pub fn is_put_away(h: HWND) -> bool {
    let cloaked = cloaked(h);
    cloaked != 0 && cloaked & DWM_CLOAKED_SHELL == 0
}

/// The process that a window belongs to.
pub fn process(h: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: writes to a local.
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    pid
}

pub fn pointer() -> Option<(f64, f64)> {
    let mut at = POINT::default();
    // SAFETY: writes to a local.
    unsafe { GetCursorPos(&mut at) }.ok()?;
    Some((f64::from(at.x), f64::from(at.y)))
}

pub fn rect(r: RECT) -> Rect {
    let (x, y) = (f64::from(r.left), f64::from(r.top));
    Rect { x, y, w: f64::from(r.right) - x, h: f64::from(r.bottom) - y }
}

pub fn outer(h: HWND) -> Option<Rect> {
    let mut r = RECT::default();
    // SAFETY: writes to a local; a stale handle fails.
    unsafe { GetWindowRect(h, &mut r) }.ok()?;
    Some(rect(r))
}

/// What is seen of a window. Windows adds an invisible border for resizing.
pub fn frame(h: HWND) -> Option<Rect> {
    let mut r = RECT::default();
    let size = size_of::<RECT>() as u32;
    // SAFETY: writes one RECT to a local.
    match unsafe { DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut r).cast(), size) } {
        Ok(()) => Some(rect(r)),
        Err(_) => outer(h),
    }
}

/// That border: what to add to the left, the top, the width and the height.
pub fn border(h: HWND) -> Option<[f64; 4]> {
    let (outer, frame) = (outer(h)?, frame(h)?);
    Some([outer.x - frame.x, outer.y - frame.y, outer.w - frame.w, outer.h - frame.h])
}

/// Its scale: 1 at 100 %.
pub fn scale(h: HWND) -> f64 {
    // SAFETY: a read-only query; 0 for a stale handle.
    f64::from(unsafe { GetDpiForWindow(h) }).max(96.0) / 96.0
}

/// The smallest that is seen of it, at 100 %. One that is busy says nothing.
fn least(h: HWND, border: [f64; 4]) -> (f64, f64) {
    let mut info = MINMAXINFO::default();
    // SAFETY: Windows copies this message's structure to the other process and back; `info` outlives the call.
    unsafe {
        let to = LPARAM(&raw mut info as isize);
        SendMessageTimeoutW(h, WM_GETMINMAXINFO, WPARAM(0), to, SMTO_ABORTIFHUNG | SMTO_BLOCK, 20, None);
    }
    let seen = |size: i32, border: f64| ((f64::from(size) - border) / scale(h)).max(0.0);
    (seen(info.ptMinTrackSize.x, border[2]), seen(info.ptMinTrackSize.y, border[3]))
}

/// Whether a window could be one that is arranged: only what Windows knows without asking it.
pub fn could_be(h: HWND) -> bool {
    // SAFETY: a read-only query; a stale handle has no root.
    let top = unsafe { GetAncestor(h, GA_ROOT) } == h;
    let (style, ex) = styles(h);
    top && is_shown(h)
        && style & WS_CAPTION.0 == WS_CAPTION.0
        && style & WS_CHILD.0 == 0
        && ex & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_TOPMOST.0) == 0
}

/// A window that is arranged.
#[derive(Debug)]
pub struct Found {
    pub identity: Identity,
    /// The name of its program's file.
    pub exe: String,
    pub owner: Option<WindowId>,
    /// It stays where its program puts it: a dialog, or one that can't be resized.
    pub floating: bool,
    pub frame: Rect,
    pub border: [f64; 4],
    pub least: (f64, f64),
}

/// The name of the file of a window's program, if its windows may be arranged at all.
fn exe(h: HWND, class: &str) -> Option<String> {
    let pid = Some(process(h)).filter(|pid| *pid != 0 && *pid != std::process::id())?;
    let app = (class == "ApplicationFrameWindow").then(|| store_app(h)).flatten();
    let (exe, integrity) = program(app.unwrap_or(pid))?;
    // Windows wouldn't let it be moved, and a Glaze that runs as administrator leaves it alone too.
    if integrity > MEDIUM {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Ordering::Relaxed) {
            log::info!("windows that run as administrator are not arranged");
        }
        return None;
    }
    Some(exe).filter(|exe| !OURS.contains(&exe.as_str()))
}

/// The same for the dock's menu, and none for a window that floats in any case.
pub fn choosable(h: HWND) -> Option<String> {
    let class = glaze_bars::apps::class_name(h);
    let exe = exe(h, &class)?;
    let rule = Rules::load().of(&exe, &class, &title(h));
    (could_be(h) && !rule.ignore && !rule.float).then_some(exe)
}

/// What is known of a window that is to be arranged; none for one that isn't. The cheap questions
/// come first.
pub fn find(h: HWND, rules: &Rules) -> Option<Found> {
    if !could_be(h) || is_minimized(h) || cloaked(h) != 0 {
        return None;
    }
    let (style, ex) = styles(h);
    let class = glaze_bars::apps::class_name(h);
    let of_windows = ["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd", "#32768", "Windows.UI.Core.CoreWindow"];
    if of_windows.contains(&class.as_str()) {
        return None;
    }
    let identity = Identity::of(h)?;
    let exe = exe(h, &class)?;
    let rule = rules.of(&exe, &class, &title(h));
    let ours = class.starts_with("glaze.");
    if rule.ignore || ex & WS_EX_LAYERED.0 != 0 && !rule.layered && !ours {
        return None;
    }
    let (frame, border) = (frame(h)?, border(h)?);
    if frame.w < 32.0 || frame.h < 32.0 {
        return None;
    }
    let owner = owner(h).map(id);
    let fixed = style & WS_THICKFRAME.0 == 0;
    let floating = !rule.force && (owner.is_some() || rule.float || fixed || class == "#32770");
    let least = if floating || is_maximized(h) { (0.0, 0.0) } else { least(h, border) };
    Some(Found { identity, exe, owner, floating, frame, border, least })
}

/// The window that a window belongs to.
fn owner(h: HWND) -> Option<HWND> {
    // SAFETY: a read-only query.
    unsafe { GetWindow(h, GW_OWNER) }.ok().filter(|h| !h.is_invalid())
}

/// Small windows of a window that aren't arranged, such as a browser's bubbles, and their corners.
pub fn bubbles(of: HWND) -> Vec<(HWND, Rect)> {
    let its = all().into_iter().filter(|&h| owner(h) == Some(of) && is_shown(h) && !could_be(h));
    its.filter_map(|h| Some((h, outer(h)?))).collect()
}

pub fn put(h: HWND, x: f64, y: f64) {
    let how = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSIZE | SWP_ASYNCWINDOWPOS;
    // SAFETY: a stale handle just fails.
    let _ = unsafe { SetWindowPos(h, None, x.round() as i32, y.round() as i32, 0, 0, how) };
}

pub fn title(h: HWND) -> String {
    let mut text = [0; 512];
    // SAFETY: writes to a local; for a window of another process Windows answers this itself.
    let n = unsafe { GetWindowTextW(h, &mut text) };
    String::from_utf16_lossy(&text[..n.max(0) as usize])
}

/// The program of a store app, whose window belongs to Windows' frame for them.
fn store_app(frame: HWND) -> Option<u32> {
    unsafe extern "system" fn core(h: HWND, pid: LPARAM) -> BOOL {
        if glaze_bars::apps::class_name(h) != "Windows.UI.Core.CoreWindow" {
            return true.into();
        }
        // SAFETY: `pid` is the local of the call below, which waits for this.
        unsafe { GetWindowThreadProcessId(h, Some(&mut *(pid.0 as *mut u32))) };
        false.into()
    }
    let mut pid = 0u32;
    // SAFETY: as above.
    let _ = unsafe { EnumChildWindows(Some(frame), Some(core), LPARAM(&raw mut pid as isize)) };
    (pid != 0).then_some(pid)
}

/// What programs run with that weren't started as administrator.
const MEDIUM: u32 = 0x2000;

/// The name of a program's file and its integrity level.
fn program(pid: u32) -> Option<(String, u32)> {
    // SAFETY: read-only queries into buffers of the size that is told; both handles are closed.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut path = [0; 1024];
        let mut len = path.len() as u32;
        let named = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len);
        let mut token = HANDLE::default();
        let opened = OpenProcessToken(process, TOKEN_QUERY, &mut token);
        let _ = CloseHandle(process);
        opened.ok()?;
        // The label and its SID, aligned.
        let mut label = [0u64; 16];
        let mut size = 0;
        let read = GetTokenInformation(token, TokenIntegrityLevel, Some(label.as_mut_ptr().cast()), size_of_val(&label) as u32, &mut size);
        let _ = CloseHandle(token);
        named.ok()?;
        read.ok()?;
        let sid = (*label.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        let last = u32::from(*GetSidSubAuthorityCount(sid)).checked_sub(1)?;
        let path = String::from_utf16_lossy(&path[..len as usize]);
        let exe = path.rsplit('\\').next().unwrap_or_default().to_lowercase();
        Some((exe, *GetSidSubAuthority(sid, last)))
    }
}

/// A window the person (or its program) has given the whole screen, or pinned over all others. It
/// keeps its place among the others and isn't touched until that ends.
pub fn is_on_its_own(h: HWND) -> bool {
    if is_pinned(h) || is_maximized(h) {
        return true;
    }
    styles(h).0 & WS_CAPTION.0 != WS_CAPTION.0
        && frame(h).is_some_and(|r| {
            let covered = |m: &glaze_desktop::Rect| {
                let m = super::parking::area(*m);
                r.x <= m.x + 1.0 && r.y <= m.y + 1.0 && r.x + r.w >= m.x + m.w - 1.0 && r.y + r.h >= m.y + m.h - 1.0
            };
            glaze_desktop::monitors().iter().any(covered)
        })
}

/// Where a window goes.
#[derive(Debug, Clone, Copy)]
pub struct Placement {
    pub window: WindowId,
    /// What is seen of it.
    pub rect: Rect,
    pub border: [f64; 4],
    /// It is maximized, and won't be any more.
    pub restore: bool,
}

impl Placement {
    /// Moves the window, and in front of no other. It does it when it gets to it, so one that hangs
    /// holds up nothing.
    pub fn apply(&self) {
        let h = hwnd(self.window);
        let r = self.rect;
        if self.restore {
            let to = glaze_desktop::Rect {
                x: r.x.round() as i32,
                y: r.y.round() as i32,
                width: r.w.round() as i32,
                height: r.h.round() as i32,
            };
            if let Some(shape) = glaze_bars::arrange::Shape::of(h) {
                shape.go(h, to);
            }
            return;
        }
        if !is_shown(h) || is_minimized(h) || is_on_its_own(h) {
            return;
        }
        let [x, y, w, h_] = self.border;
        let [x, y, w, h_] = [r.x + x, r.y + y, r.w + w, r.h + h_].map(|v| v.round() as i32);
        // SAFETY: a stale handle just fails.
        let done = unsafe { SetWindowPos(h, None, x, y, w, h_, SWP_NOACTIVATE | SWP_NOZORDER | SWP_ASYNCWINDOWPOS) };
        if let Err(e) = done {
            log::info!("a window could not be moved: {e}");
        }
    }
}

/// Every window that isn't in another one, the topmost first.
pub fn all() -> Vec<HWND> {
    unsafe extern "system" fn add(h: HWND, all: LPARAM) -> BOOL {
        // SAFETY: `all` is the local of the call below, which waits for this.
        unsafe { (*(all.0 as *mut Vec<HWND>)).push(h) };
        true.into()
    }
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: as above.
    let _ = unsafe { EnumWindows(Some(add), LPARAM(&raw mut all as isize)) };
    all
}

/// Whether two are the same place, but for what rounding makes of it.
pub fn near(a: Rect, b: Rect) -> bool {
    [a.x - b.x, a.y - b.y, a.w - b.w, a.h - b.h].iter().all(|d| d.abs() < 2.0)
}
