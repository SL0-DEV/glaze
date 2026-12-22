//! glaze-board: Transparency Board, Glaze's on-demand transparent screen overlay whiteboard.
//!
//! ```text
//! glaze-board               open Transparency Board (or focus/unpin if already open)
//! glaze-board --toggle      toggle Transparency Board open/closed
//! glaze-board --clear-session  delete temporary boot-session boards immediately
//! ```
//!
//! Runs strictly on demand (0 MB RAM, 0% CPU when closed), draws on software Direct2D with no
//! GPU vendor driver loaded, and persists boards across open/close cycles for the active Windows
//! boot session only (deleted on shutdown/reboot).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::cell::Cell;
use std::process::ExitCode;

use anyhow::{Context, Result};
use glaze_board::app::App;
use glaze_board::session::SessionStore;
use glaze_ui::{FileWatch, Ui, next_event};
use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_CLASS_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, MSG,
    MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, PostMessageW,
    QS_ALLINPUT, RegisterClassExW, TranslateMessage, WINDOW_EX_STYLE, WM_APP, WM_CLOSE,
    WM_ENDSESSION, WM_QUERYENDSESSION, WM_QUIT, WNDCLASSEXW, WS_OVERLAPPEDWINDOW,
};
use windows::core::{PCWSTR, w};

const CONTROL_CLASS: PCWSTR = w!("glaze.board.control");
const INSTANCE_MUTEX: PCWSTR = w!("Local\\glaze-board");

const WM_BOARD_TOGGLE: u32 = WM_APP + 1;
const WM_BOARD_SHOW: u32 = WM_APP + 2;
const WM_LOOK_RELOAD: u32 = WM_APP + 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ControlSignal {
    None,
    ToggleClose,
    Show,
    ReloadLook,
    Close,
    Shutdown,
}

thread_local! {
    static PENDING_SIGNAL: Cell<ControlSignal> = const { Cell::new(ControlSignal::None) };
}

fn set_signal(sig: ControlSignal) {
    // Shutdown / Close take precedence over Show / ReloadLook.
    PENDING_SIGNAL.with(|slot| {
        let cur = slot.get();
        let next = match (cur, sig) {
            (ControlSignal::Shutdown, _) | (_, ControlSignal::Shutdown) => ControlSignal::Shutdown,
            (ControlSignal::Close, _) | (_, ControlSignal::Close) => ControlSignal::Close,
            (ControlSignal::ToggleClose, _) | (_, ControlSignal::ToggleClose) => {
                ControlSignal::ToggleClose
            }
            _ => sig,
        };
        slot.set(next);
    });
}

fn take_signal() -> ControlSignal {
    PENDING_SIGNAL.with(|slot| slot.replace(ControlSignal::None))
}

fn main() -> ExitCode {
    glaze_desktop::init_logging();
    glaze_desktop::enable_dpi_awareness();
    glaze_desktop::quit_on_ctrl_c();
    let _ = glaze_ui::set_identity(glaze_ui::Identity {
        prefix: "glaze.ui",
        desktop_classes: &["glaze.wallpaper.glass"],
    });
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            log::error!("Transparency Board: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let mut toggle = false;
    let mut clear_session = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--toggle" => toggle = true,
            "--clear-session" => clear_session = true,
            "--show" => toggle = false,
            _ => {}
        }
    }

    if clear_session {
        let store = SessionStore::system()?;
        store.clear()?;
        return Ok(());
    }

    // Single-instance check: if Transparency Board is already running, ask it to toggle/show.
    // SAFETY: named per-session mutex held for the lifetime of this process.
    let _mutex = unsafe { CreateMutexW(None, true, INSTANCE_MUTEX)? };
    // SAFETY: reads the calling thread's last error immediately after CreateMutexW.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        notify_existing(toggle);
        return Ok(());
    }

    let control = ControlWindow::new()?;
    let store = SessionStore::system()?;
    let mut ui = Ui::new()?;
    let mut app = App::new(&mut ui, store)?;

    let control_hwnd = control.hwnd.0 as usize;
    let mut watches = Vec::new();
    for path in [
        glaze_config::path(),
        glaze_bars::config::path(),
        glaze_tweaks::palette::path(),
    ]
    .into_iter()
    .flatten()
    {
        if let Ok(watch) = FileWatch::new(&path, move || {
            // SAFETY: posts a notification without borrowed pointers; fails harmlessly if closed.
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(control_hwnd as _)),
                    WM_LOOK_RELOAD,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        }) {
            watches.push(watch);
        }
    }

    // Verify Glaze Rule 1: no hardware GPU vendor drivers loaded into this CPU surface process.
    let drivers = glaze_ui::modules::gpu_drivers();
    if !drivers.is_empty() {
        log::error!("GPU drivers loaded into glaze-board: {drivers:?}");
    }

    let mut msg = MSG::default();
    while !app.closing {
        // SAFETY: standard message pump for windows owned by this UI thread.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    app.close_and_save();
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        match take_signal() {
            ControlSignal::None => {}
            ControlSignal::Shutdown => {
                app.handle_shutdown();
                break;
            }
            ControlSignal::Close | ControlSignal::ToggleClose => {
                app.close_and_save();
                break;
            }
            ControlSignal::Show => {
                app.show_and_focus(&mut ui)?;
            }
            ControlSignal::ReloadLook => {
                app.reload_look();
                app.present(&mut ui)?;
            }
        }
        if app.closing {
            break;
        }
        while let Some((id, event)) = next_event() {
            app.handle_event(&mut ui, id, event)?;
            if app.closing {
                break;
            }
        }
        if app.closing {
            break;
        }
        let timeout = app.tick(&mut ui);
        // Zero idle CPU: sleep until input, IPC message, or pending save debounce fires.
        // SAFETY: waits only on this thread's own message queue.
        unsafe {
            MsgWaitForMultipleObjectsEx(None, timeout, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
    }

    drop(watches);
    drop(app);
    drop(control);
    Ok(())
}

fn notify_existing(toggle: bool) {
    // SAFETY: plain window lookup and asynchronous message post to the running instance.
    unsafe {
        if let Ok(hwnd) = FindWindowW(CONTROL_CLASS, PCWSTR::null())
            && !hwnd.is_invalid()
        {
            let msg = if toggle {
                WM_BOARD_TOGGLE
            } else {
                WM_BOARD_SHOW
            };
            let _ = PostMessageW(Some(hwnd), msg, WPARAM(0), LPARAM(0));
        }
    }
}

/// Hidden top-level control window receiving single-instance IPC, `WM_CLOSE` (from `glaze-core`'s
/// companion shutdown), and `WM_ENDSESSION` (to wipe temporary boot-session files on shutdown).
struct ControlWindow {
    hwnd: HWND,
}

impl ControlWindow {
    fn new() -> Result<Self> {
        // SAFETY: static window class and wndproc; destroyed on Drop on the same UI thread.
        let hwnd = unsafe {
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(control_proc),
                hInstance: GetModuleHandleW(None)?.into(),
                lpszClassName: CONTROL_CLASS,
                ..Default::default()
            };
            if RegisterClassExW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(windows::core::Error::from_thread()).context("RegisterClassExW");
            }
            // Hidden top-level WS_OVERLAPPEDWINDOW (never shown): receives WM_ENDSESSION on
            // shutdown and WM_CLOSE from glaze-core's companions::close graceful shutdown path.
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                CONTROL_CLASS,
                w!("Glaze Transparency Board"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
            .context("creating board control window")?
        };
        Ok(Self { hwnd })
    }
}

impl Drop for ControlWindow {
    fn drop(&mut self) {
        // SAFETY: owns this hidden window on the creating UI thread.
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

unsafe extern "system" fn control_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_BOARD_TOGGLE => {
            set_signal(ControlSignal::ToggleClose);
            LRESULT(0)
        }
        WM_BOARD_SHOW => {
            set_signal(ControlSignal::Show);
            LRESULT(0)
        }
        WM_LOOK_RELOAD => {
            set_signal(ControlSignal::ReloadLook);
            LRESULT(0)
        }
        WM_CLOSE => {
            set_signal(ControlSignal::Close);
            LRESULT(0)
        }
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION if wparam.0 != 0 => {
            // System is shutting down or signing out: wipe temporary board data right away.
            let _ = glaze_desktop::boot_session::clear_all();
            set_signal(ControlSignal::Shutdown);
            LRESULT(0)
        }
        // SAFETY: forwards all unhandled messages unchanged.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
