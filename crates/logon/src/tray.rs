//! The window programs take for the taskbar (`Shell_TrayWnd`). It keeps the app bars' bands and
//! says yes to tray icons; Glaze's tray host sits above it and shows them, as it does above
//! Explorer's.

use std::cell::{OnceCell, RefCell};
use std::ffi::c_void;
use std::sync::mpsc::{Sender, channel};

use anyhow::{Context, Result};
use glaze_bars::tray_data::{self as wire, APPBARDATA_SIZE};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, RegisterWaitForSingleObject, WT_EXECUTEONLYONCE,
};
use windows::Win32::UI::Shell::{SHLockShared, SHUnlockShared};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

use crate::appbars::{AppBars, Rect};

/// `ABN_POSCHANGED`: something else took or left room at an edge.
const MOVED: usize = 1;
/// A program with an app bar has ended.
const GONE: u32 = WM_APP + 1;
/// The desktop is up: its thread, which this window shares, enters it in Windows' list.
const LIST: u32 = WM_APP + 2;

thread_local! {
    static BARS: RefCell<AppBars> = RefCell::default();
    static WORK: OnceCell<Sender<Vec<Rect>>> = const { OnceCell::new() };
}

/// Makes the window on this thread, below the screen like a hidden taskbar.
pub fn create() -> Result<HWND> {
    // SAFETY: our own classes and windows, on the thread that pumps their messages.
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        for (name, proc) in [
            (w!("Shell_TrayWnd"), window as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT),
            (w!("TrayNotifyWnd"), plain),
        ] {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: instance,
                lpszClassName: name,
                style: CS_DBLCLKS,
                ..Default::default()
            });
        }
        let (w, h) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let (style, ex) = (WS_POPUP | WS_CLIPSIBLINGS, WS_EX_TOPMOST | WS_EX_TOOLWINDOW);
        let tray = CreateWindowExW(ex, w!("Shell_TrayWnd"), None, style, 0, h, w, 1, None, None, Some(instance), None)
            .context("creating the taskbar's window")?;
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("TrayNotifyWnd"),
            None,
            WS_CHILD | WS_CLIPSIBLINGS,
            0,
            0,
            1,
            1,
            Some(tray),
            None,
            Some(instance),
            None,
        )?;
        Ok(tray)
    }
}

/// Has the desktop's thread enter it in Windows' list of shell windows.
pub fn list_desktop(tray: isize) {
    // SAFETY: a post to our own window.
    let _ = unsafe { PostMessageW(Some(HWND(tray as *mut c_void)), LIST, WPARAM(0), LPARAM(0)) };
}

/// Asks every program to add its tray icons and reserve its bands, as after Explorer's start.
pub fn announce() {
    // SAFETY: a broadcast that waits for nobody.
    unsafe {
        let _ = SendNotifyMessageW(HWND_BROADCAST, RegisterWindowMessageW(w!("TaskbarCreated")), WPARAM(0), LPARAM(0));
    }
}

unsafe extern "system" fn plain(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: the default for our own window.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn window(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_COPYDATA => {
            // SAFETY: Windows hands us a readable block of the size it says, for this call.
            let (kind, bytes) = unsafe {
                let data = &*(lparam.0 as *const COPYDATASTRUCT);
                if data.lpData.is_null() {
                    return LRESULT(0);
                }
                (data.dwData, std::slice::from_raw_parts(data.lpData.cast::<u8>(), data.cbData as usize))
            };
            match kind {
                wire::COPYDATA_APPBAR => LRESULT(app_bar(hwnd, bytes) as isize),
                wire::COPYDATA_NOTIFY => LRESULT(1),
                _ => LRESULT(0),
            }
        }
        // Windows gives every screen all of its room back when screens change.
        WM_DISPLAYCHANGE => {
            tell_others(0);
            apply_work();
            LRESULT(0)
        }
        GONE => {
            forget_dead();
            LRESULT(0)
        }
        LIST => {
            crate::desktop::enter_in_list();
            LRESULT(0)
        }
        WM_ENDSESSION if wparam.0 != 0 => {
            crate::start::signing_out();
            LRESULT(0)
        }
        // SAFETY: the default for our own window.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn app_bar(tray: HWND, bytes: &[u8]) -> usize {
    let Some(message) = wire::parse_appbar(bytes) else { return 0 };
    let at = |offset: usize| i32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
    let (hwnd, edge) = (message.hwnd, at(wire::APPBAR_EDGE) as u32);
    let rect: Rect = std::array::from_fn(|i| at(wire::APPBAR_RECT + 4 * i));
    let on = at(wire::APPBAR_RECT + 16) != 0;
    match message.message {
        // ABM_NEW
        0 => {
            forget_dead();
            // The callback message sits between the window and the edge.
            let new = BARS.with_borrow_mut(|b| b.add(hwnd, at(wire::APPBAR_HWND + 4) as u32));
            if new {
                watch(tray, window_of(hwnd));
            }
            new as usize
        }
        // ABM_REMOVE
        1 => {
            if BARS.with_borrow_mut(|b| b.remove(hwnd)) {
                tell_others(hwnd);
                apply_work();
            }
            1
        }
        wire::ABM_QUERYPOS => {
            let fit = BARS.with_borrow(|b| b.fit(hwnd, edge, rect, screen_of(rect)));
            answer(message, edge, fit)
        }
        wire::ABM_SETPOS => {
            let Some(band) = BARS.with_borrow_mut(|b| b.set(hwnd, edge, rect, screen_of(rect))) else { return 0 };
            tell_others(hwnd);
            apply_work();
            answer(message, edge, band)
        }
        wire::ABM_GETTASKBARPOS => {
            // SAFETY: queries.
            let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
            answer(message, crate::appbars::BOTTOM, [0, h, w, h])
        }
        wire::ABM_GETAUTOHIDEBAR | wire::ABM_GETAUTOHIDEBAREX => {
            BARS.with_borrow(|b| b.hiding(edge)).map_or(0, |h| window_of(h).0 as usize)
        }
        // ABM_SETAUTOHIDEBAR and ABM_SETAUTOHIDEBAREX
        8 | 12 => BARS.with_borrow_mut(|b| b.set_hiding(hwnd, edge, on)) as usize,
        wire::ABM_GETSTATE => 0,
        // ABM_ACTIVATE, ABM_WINDOWPOSCHANGED and ABM_SETSTATE ask for nothing here.
        _ => 1,
    }
}

/// Writes a band into the memory the asking program shares for the answer.
fn answer(message: wire::AppBarMessage, edge: u32, rect: Rect) -> usize {
    // SAFETY: the sender's block of this size, locked and unlocked here.
    unsafe {
        let data = SHLockShared(HANDLE(message.shared as usize as *mut c_void), message.pid);
        if data.is_null() {
            return 0;
        }
        wire::write_taskbar_pos(std::slice::from_raw_parts_mut(data.cast::<u8>(), APPBARDATA_SIZE), edge, rect);
        let _ = SHUnlockShared(data);
    }
    1
}

fn window_of(hwnd: u32) -> HWND {
    HWND(hwnd as i32 as isize as *mut c_void)
}

fn screen_of([left, top, right, bottom]: Rect) -> Rect {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: queries into a local.
    unsafe {
        let _ = GetMonitorInfoW(MonitorFromRect(&RECT { left, top, right, bottom }, MONITOR_DEFAULTTONEAREST), &mut info);
    }
    let r = info.rcMonitor;
    [r.left, r.top, r.right, r.bottom]
}

fn tell_others(hwnd: u32) {
    for bar in BARS.with_borrow(|b| b.others(hwnd).collect::<Vec<_>>()) {
        // SAFETY: a post, which waits for nobody.
        let _ = unsafe { PostMessageW(Some(window_of(bar.hwnd)), bar.callback, WPARAM(MOVED), LPARAM(0)) };
    }
}

/// Tells Windows what is left of each screen. Windows then asks every window about it and waits
/// for the slow ones, so a thread of its own does that.
fn apply_work() {
    let areas = glaze_desktop::monitors().into_iter().map(|m| {
        let screen = [m.x, m.y, m.x + m.width, m.y + m.height];
        BARS.with_borrow(|b| b.work(screen))
    });
    let areas = areas.collect();
    WORK.with(|work| {
        let work = work.get_or_init(|| {
            let (work, asked) = channel::<Vec<Rect>>();
            std::thread::spawn(move || {
                while let Ok(mut areas) = asked.recv() {
                    while let Ok(newer) = asked.try_recv() {
                        areas = newer;
                    }
                    for &[left, top, right, bottom] in &areas {
                        let mut rect = RECT { left, top, right, bottom };
                        // SAFETY: a rect alive through the call.
                        let set = unsafe { SystemParametersInfoW(SPI_SETWORKAREA, 0, Some((&raw mut rect).cast()), SPIF_SENDCHANGE) };
                        if let Err(error) = set {
                            log::warn!("reserving room at a screen's edge: {error}");
                        }
                    }
                    crate::store_apps::fit_maximized();
                    crate::desktop::keep_icons_in(&areas);
                }
            });
            work
        });
        let _ = work.send(areas);
    });
}

/// A program that crashes never gives its band back itself. The message's own process is no help:
/// Glaze's tray host passes on what other programs send.
fn watch(tray: HWND, bar: HWND) {
    unsafe extern "system" fn ended(tray: *mut c_void, _: bool) {
        // SAFETY: a post to our own window.
        let _ = unsafe { PostMessageW(Some(HWND(tray)), GONE, WPARAM(0), LPARAM(0)) };
    }
    // SAFETY: the handles stay open until the program ends, for the one call back that needs them.
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(bar, Some(&mut pid));
        let mut wait = HANDLE::default();
        let watched = OpenProcess(PROCESS_SYNCHRONIZE, false, pid).and_then(|process| {
            RegisterWaitForSingleObject(&mut wait, process, Some(ended), Some(tray.0), INFINITE, WT_EXECUTEONLYONCE)
        });
        if let Err(error) = watched {
            log::warn!("watching a program with an app bar: {error}");
        }
    }
}

fn forget_dead() {
    // SAFETY: a query.
    let dead = BARS.with_borrow(|b| b.others(0).filter(|b| !unsafe { IsWindow(Some(window_of(b.hwnd))) }.as_bool()).collect::<Vec<_>>());
    if dead.is_empty() {
        return;
    }
    log::info!("{} app bar(s) of an ended program given back", dead.len());
    for bar in dead {
        BARS.with_borrow_mut(|b| b.remove(bar.hwnd));
    }
    tell_others(0);
    apply_work();
}
