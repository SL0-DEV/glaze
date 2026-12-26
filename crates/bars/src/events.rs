//! Broadcasts and app-bar reservations. The visible windows belong to `glaze-ui`;
//! these hidden windows only receive Windows' notifications and reserve work area.

use std::sync::OnceLock;
use std::time::Instant;

use anyhow::Result;
use glaze_desktop::Rect;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::{ABM_WINDOWPOSCHANGED, APPBARDATA, SHAppBarMessage};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::appbar::{AppBar, Edge};

pub const APPBAR: u32 = WM_APP + 421;
pub const DISPLAY: u32 = WM_APP + 422;
pub const EXPLORER: u32 = WM_APP + 423;
pub const POWER: u32 = WM_APP + 424;
pub const TIME: u32 = WM_APP + 425;
pub const SHELL: u32 = WM_APP + 426;
pub const SETTINGS: u32 = WM_APP + 427;
pub const TRASH: u32 = WM_APP + 428;
const CLASS: PCWSTR = w!("glaze.bars.services");

/// A hidden top-level window (message-only windows miss system broadcasts).
pub struct Broadcast(HWND);

impl Broadcast {
    pub fn new() -> Result<Self> {
        let hwnd = window(true)?;
        // SAFETY: our own top-level window; callbacks only post to its thread.
        unsafe {
            let _ = RegisterShellHookWindow(hwnd);
        }
        Ok(Self(hwnd))
    }

    pub fn hwnd(&self) -> HWND {
        self.0
    }
}

impl Drop for Broadcast {
    fn drop(&mut self) {
        // SAFETY: our own window on its creating thread.
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

/// The reservation remains full width even when the visible bar floats inside it.
pub struct Reservation {
    appbar: Option<AppBar>,
    hwnd: HWND,
    edge: Edge,
}

impl Reservation {
    pub fn new(edge: Edge) -> Result<Self> {
        let hwnd = window(false)?;
        Ok(Self {
            appbar: AppBar::register(hwnd, edge, APPBAR),
            hwnd,
            edge,
        })
    }

    pub fn reserve(&mut self, monitor: Rect, thickness: i32) -> Rect {
        self.try_reserve(monitor, thickness)
            .unwrap_or_else(|| crate::appbar::settle(monitor, self.edge, thickness))
    }

    /// Registration can fail while Explorer is restarting or servicing another callback.
    /// Keep the owned HWND and retry; geometry alone does not reserve Windows' work area.
    pub fn try_reserve(&mut self, monitor: Rect, thickness: i32) -> Option<Rect> {
        if self.appbar.is_none() {
            self.appbar = AppBar::register(self.hwnd, self.edge, APPBAR);
        }
        self.appbar.as_mut()?.try_reserve(monitor, thickness)
    }

    pub fn reregister(&mut self) {
        self.appbar = None;
        self.appbar = AppBar::register(self.hwnd, self.edge, APPBAR);
    }

    pub fn needs_repair(&self, work: Rect) -> bool {
        self.appbar
            .as_ref()
            .is_none_or(|appbar| appbar.needs_repair(work))
    }

    pub fn repair_due(&self, work: Rect, now: Instant) -> bool {
        self.appbar
            .as_ref()
            .is_none_or(|appbar| appbar.repair_due(work, now))
    }

    pub fn next_repair(&self) -> Option<Instant> {
        self.appbar.as_ref().and_then(AppBar::next_repair)
    }

    pub fn observe_work(&mut self, work: Rect) {
        if let Some(appbar) = &mut self.appbar {
            appbar.observe_work(work);
        }
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.appbar = None;
        // SAFETY: unregistered before its owned window is destroyed.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// Creates a hidden top-level service window. Only the single `broadcast` listener forwards
/// system-wide broadcasts (`TaskbarCreated`, display, power, settings, shell); reservation
/// windows only forward their own `APPBAR` callbacks so multi-monitor setups do not duplicate
/// broadcasts once per bar.
fn window(broadcast: bool) -> Result<HWND> {
    // SAFETY: static procedure/class; each window is destroyed by its creating thread.
    unsafe {
        let info = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc),
            hInstance: GetModuleHandleW(None)?.into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&info);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            CLASS,
            w!("Glaze bar services"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )?;
        if broadcast {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 1);
        }
        Ok(hwnd)
    }
}

const DBT_DEVNODES_CHANGED: usize = 0x0007;
const DBT_CONFIGCHANGED: usize = 0x0018;
const DBT_DEVICEARRIVAL: usize = 0x8000;
const DBT_DEVICEREMOVECOMPLETE: usize = 0x8004;

fn taskbar_created_msg() -> u32 {
    static MSG: OnceLock<u32> = OnceLock::new();
    // SAFETY: static registered window message name.
    *MSG.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

fn shell_hook_msg() -> u32 {
    static MSG: OnceLock<u32> = OnceLock::new();
    // SAFETY: static registered window message name.
    *MSG.get_or_init(|| unsafe { RegisterWindowMessageW(w!("SHELLHOOK")) })
}

/// Maps a system broadcast on the hidden broadcast window to our thread notification message.
fn broadcast_notification(msg: u32, wp: usize, taskbar_created: u32, shell_hook: u32) -> u32 {
    match msg {
        WM_DISPLAYCHANGE | WM_DPICHANGED => DISPLAY,
        WM_DEVICECHANGE
            if matches!(
                wp,
                DBT_DEVNODES_CHANGED
                    | DBT_CONFIGCHANGED
                    | DBT_DEVICEARRIVAL
                    | DBT_DEVICEREMOVECOMPLETE
            ) =>
        {
            DISPLAY
        }
        WM_POWERBROADCAST => POWER,
        WM_TIMECHANGE => TIME,
        WM_SETTINGCHANGE if wp as u32 == SPI_SETWORKAREA.0 => DISPLAY,
        WM_SETTINGCHANGE => SETTINGS,
        crate::trash::WM_TRASH_NOTIFY => TRASH,
        _ if taskbar_created != 0 && msg == taskbar_created => EXPLORER,
        // Only what the bars act on: a window flashing (HSHELL_FLASH) and the input language
        // (HSHELL_LANGUAGE); `proc` has the windows that come to the front. The rest arrives for every window any app creates, moves or
        // retitles; re-posting it would wake the loop a second time for nothing.
        _ if shell_hook != 0 && msg == shell_hook => match wp {
            0x8006 | 8 => SHELL,
            _ => 0,
        },
        _ => 0,
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: registered message names are static; thread posts never run app code.
    unsafe {
        if msg == APPBAR {
            let _ = PostThreadMessageW(GetCurrentThreadId(), APPBAR, wp, lp);
            return LRESULT(0);
        }
        let is_broadcast = GetWindowLongPtrW(hwnd, GWLP_USERDATA) != 0;
        if is_broadcast {
            let shell_hook = shell_hook_msg();
            let notification = broadcast_notification(msg, wp.0, taskbar_created_msg(), shell_hook);
            if notification != 0 {
                let _ = PostThreadMessageW(GetCurrentThreadId(), notification, wp, lp);
                return LRESULT(0);
            }
            if shell_hook != 0 && msg == shell_hook {
                // HSHELL_WINDOWACTIVATED, HSHELL_RUDEAPPACTIVATED
                if matches!(wp.0, 4 | 0x8004) {
                    glaze_desktop::win_events::came_to_front(lp.0);
                }
                return LRESULT(0);
            }
        } else if msg == WM_WINDOWPOSCHANGED {
            let mut data = APPBARDATA {
                cbSize: size_of::<APPBARDATA>() as u32,
                hWnd: hwnd,
                ..Default::default()
            };
            SHAppBarMessage(ABM_WINDOWPOSCHANGED, &mut data);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broadcast_maps_device_and_display_changes_to_display_reconciliation() {
        for wp in [
            DBT_DEVNODES_CHANGED,
            DBT_CONFIGCHANGED,
            DBT_DEVICEARRIVAL,
            DBT_DEVICEREMOVECOMPLETE,
        ] {
            assert_eq!(broadcast_notification(WM_DEVICECHANGE, wp, 0xC001, 0xC002), DISPLAY);
        }
        assert_eq!(broadcast_notification(WM_DEVICECHANGE, 0x0019, 0xC001, 0xC002), 0);
        assert_eq!(broadcast_notification(WM_DISPLAYCHANGE, 0, 0xC001, 0xC002), DISPLAY);
        assert_eq!(broadcast_notification(WM_DPICHANGED, 0, 0xC001, 0xC002), DISPLAY);
        assert_eq!(
            broadcast_notification(WM_SETTINGCHANGE, SPI_SETWORKAREA.0 as usize, 0xC001, 0xC002),
            DISPLAY
        );
        assert_eq!(broadcast_notification(WM_SETTINGCHANGE, 0, 0xC001, 0xC002), SETTINGS);
        assert_eq!(broadcast_notification(0xC001, 0, 0xC001, 0xC002), EXPLORER);
        assert_eq!(broadcast_notification(0xC002, 0x8006, 0xC001, 0xC002), SHELL);
        assert_eq!(broadcast_notification(0xC002, 1, 0xC001, 0xC002), 0);
    }
}
