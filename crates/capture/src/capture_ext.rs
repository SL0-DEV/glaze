//! Companion extension for Windows' own capture engine (`Win+Shift+S` / `Print Screen`).
//!
//! When Glaze is not replacing Windows Snipping Tool (`capture.shortcuts == false`), Glaze's
//! keyboard hook observes `Win+Shift+S` and `Print Screen` without swallowing them and launches
//! `glaze-capture --capture-ext`:
//! - If Transparency Board is closed, shows a lightweight, non-activating, capture-excluded
//!   floating pill beside Windows Snipping Tool so the user can jump straight into live drawing.
//! - If Transparency Board is already open, `BoardHost::begin_windows_capture_pass` temporarily
//!   hides only the floating toolbar (leaving drawings on screen) until Windows Snipping Tool
//!   finishes.

use anyhow::Result;
use glaze_app::{
    Model, Overlay, Place, Window,
    glaze_ui::{
        Cursor, Event, Rect, Rgba, Role, ShadowLevel, SurfaceId, TextRole,
        el::{self, Align, El, Justify, el, row, text, token},
        icons::Icon,
    },
    icons,
    kit::Button,
};
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM, TRUE},
        System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
        UI::{
            Input::KeyboardAndMouse::{
                INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_ESCAPE,
            },
            WindowsAndMessaging::{
                EnumWindows, GWL_EXSTYLE, GetWindowLongW, GetWindowThreadProcessId, HWND_TOPMOST,
                IsIconic, IsWindowVisible, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
                SetWindowDisplayAffinity, SetWindowPos, WDA_EXCLUDEFROMCAPTURE, WS_EX_TOPMOST,
            },
        },
    },
    core::{BOOL, PWSTR},
};

pub const PILL_SIZE: (f32, f32) = (252.0, 44.0);
const POLL_INTERVAL: Duration = Duration::from_millis(150);
/// Dismiss if Windows' capture overlay never appears (e.g. Print Screen copied directly to clipboard).
const IDLE_TIMEOUT: Duration = Duration::from_secs(5);
/// Hard safety ceiling so the extension pill can never linger indefinitely.
const MAX_LIFETIME: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureExtAction {
    OpenBoard(usize),
    Dismiss,
}

#[derive(Default)]
struct CaptureExtPill {
    window: Window,
    open_board: bool,
    dismiss: bool,
}

impl Model for CaptureExtPill {
    type Message = ();
    fn window(&mut self) -> &mut Window {
        &mut self.window
    }
    fn message(&mut self, (): ()) {}

    fn view(&self) -> El<Self> {
        pill_view(
            |m: &mut Self| m.open_board = true,
            |m: &mut Self| m.dismiss = true,
        )
    }
}

fn pill_view<M: 'static>(
    on_open: impl Fn(&mut M) + 'static,
    on_dismiss: impl Fn(&mut M) + 'static,
) -> El<M> {
    row()
        .key("capture-ext-pill")
        .w_full()
        .h_full()
        .pad_x(10.0)
        .gap(8.0)
        .radius(14.0)
        .align(Align::Center)
        .fill(el::Paint::Theme(|t| t.color.elevated.with_alpha(1.0)))
        .border(1.0, token::SEPARATOR)
        .shadow_level(ShadowLevel::Popover)
        .cursor(Cursor::Arrow)
        .child(el::icon(icons::BOARD).size(16.0).color(token::ACCENT))
        .child(
            text("Board")
                .font(TextRole::Callout)
                .color(token::LABEL)
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            Button::new("Draw live")
                .key("capture-ext-draw")
                .on_press(on_open)
                .build(),
        )
        .child(
            row()
                .key("capture-ext-close")
                .size(26.0)
                .radius(7.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .role(Role::Button)
                .label("Dismiss")
                .tooltip("Dismiss")
                .color(token::SECONDARY)
                .cascade_ink()
                .on_press(on_dismiss)
                .child(el::icon(Icon::Close).size(13.0)),
        )
}

/// Hosts the floating, capture-excluded Transparency Board extension pill alongside Windows' own
/// Snipping Tool overlay.
pub struct CaptureExtHost {
    overlay: Overlay<CaptureExtPill>,
    monitor_index: usize,
    opened_at: Instant,
    next_poll: Instant,
    saw_overlay: bool,
    raised_over_overlay: bool,
}

impl CaptureExtHost {
    pub fn open() -> Result<Self> {
        let monitors = glaze_desktop::monitor_infos();
        anyhow::ensure!(!monitors.is_empty(), "No active display found");
        let pointer = crate::screen::pointer();
        let monitor_index = monitors
            .iter()
            .position(|m| {
                pointer.0 >= m.rect.x
                    && pointer.0 < m.rect.x + m.rect.width
                    && pointer.1 >= m.rect.y
                    && pointer.1 < m.rect.y + m.rect.height
            })
            .unwrap_or(0);
        let monitor = &monitors[monitor_index];
        let scale = (monitor.dpi as f32 / 96.0).max(1.0);
        let size = (
            (PILL_SIZE.0 * scale).round() as u32,
            (PILL_SIZE.1 * scale).round() as u32,
        );
        // Anchor top-right so it sits cleanly beside Windows Snipping Tool's top-center bar.
        let x = monitor.work.x + monitor.work.width - size.0 as i32 - (20.0 * scale).round() as i32;
        let y = monitor.work.y + (18.0 * scale).round() as i32;
        let place = Place {
            at: (x.max(monitor.work.x + 8), y),
            size,
            scale,
        };
        let overlay = Overlay::new(
            "Transparency Board Extension",
            false,
            CaptureExtPill::default(),
            place,
        )?;
        // Exclude the extension pill from Windows Snipping Tool captures so screenshots stay clean.
        // SAFETY: applies display affinity only to this process's own top-level popup window.
        let _ = unsafe { SetWindowDisplayAffinity(overlay.hwnd(), WDA_EXCLUDEFROMCAPTURE) };
        raise_topmost(overlay.hwnd());

        let now = Instant::now();
        Ok(Self {
            overlay,
            monitor_index,
            opened_at: now,
            next_poll: now + POLL_INTERVAL,
            saw_overlay: false,
            raised_over_overlay: false,
        })
    }

    /// Resets the timeout when Windows capture keys are pressed again while the pill is open.
    pub fn refresh(&mut self) {
        self.opened_at = Instant::now();
        self.saw_overlay = false;
        self.raised_over_overlay = false;
        raise_topmost(self.overlay.hwnd());
    }

    pub fn input(&mut self, id: SurfaceId, event: &Event) {
        if id == self.overlay.id() {
            if matches!(event, Event::Close) {
                self.overlay.touch(|m| m.dismiss = true);
                return;
            }
            self.overlay.handle(event);
        }
    }

    pub fn step(&mut self) -> Result<(Option<Instant>, Option<CaptureExtAction>)> {
        let mut wake = self.overlay.frame()?;
        let (open_board, dismiss) = self.overlay.touch(|m| (m.open_board, m.dismiss));
        if open_board {
            dismiss_windows_capture_overlay();
            return Ok((None, Some(CaptureExtAction::OpenBoard(self.monitor_index))));
        }
        if dismiss {
            return Ok((None, Some(CaptureExtAction::Dismiss)));
        }

        let now = Instant::now();
        if now >= self.next_poll {
            self.next_poll = now + POLL_INTERVAL;
            let active = windows_capture_overlay_active();
            if active {
                self.saw_overlay = true;
                if !self.raised_over_overlay {
                    self.raised_over_overlay = true;
                    raise_topmost(self.overlay.hwnd());
                }
            } else if self.saw_overlay {
                return Ok((None, Some(CaptureExtAction::Dismiss)));
            }
            let elapsed = now.saturating_duration_since(self.opened_at);
            if (!self.saw_overlay && elapsed >= IDLE_TIMEOUT) || elapsed >= MAX_LIFETIME {
                return Ok((None, Some(CaptureExtAction::Dismiss)));
            }
        }
        wake = Some(wake.map_or(self.next_poll, |w| w.min(self.next_poll)));
        Ok((wake, None))
    }
}

/// Pure classifier matching Windows' live capture overlay windows without false-matching an open
/// post-capture Snipping Tool editor window.
pub fn is_windows_capture_window(exe_name: &str, ex_style: u32) -> bool {
    if exe_name.eq_ignore_ascii_case("ScreenClippingHost.exe") {
        return true;
    }
    exe_name.eq_ignore_ascii_case("SnippingTool.exe") && (ex_style & WS_EX_TOPMOST.0) != 0
}

/// Returns true while Windows' own Snipping Tool / Screen Clipping capture overlay is visible.
pub fn windows_capture_overlay_active() -> bool {
    unsafe extern "system" fn each(hwnd: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` points to a stack bool alive for the duration of EnumWindows.
        let found = unsafe { &mut *(found.0 as *mut bool) };
        // SAFETY: read-only window & process-name queries on an enumerated top-level window.
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return TRUE;
            }
            let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 || pid == std::process::id() {
                return TRUE;
            }
            let Ok(proc_handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                return TRUE;
            };
            let mut buf = [0u16; 512];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(
                proc_handle,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
            .is_ok();
            let _ = CloseHandle(proc_handle);
            if !ok {
                return TRUE;
            }
            let full = String::from_utf16_lossy(&buf[..len as usize]);
            let base = full.rsplit(['\\', '/']).next().unwrap_or(&full);
            if is_windows_capture_window(base, ex_style) {
                *found = true;
                return BOOL(0);
            }
        }
        TRUE
    }
    let mut found = false;
    // SAFETY: synchronous window enumeration with local state.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&raw mut found as isize)) };
    found
}

/// Sends Escape to cleanly dismiss an active Windows Snipping Tool overlay before opening
/// Transparency Board.
fn dismiss_windows_capture_overlay() {
    if !windows_capture_overlay_active() {
        return;
    }
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VK_ESCAPE,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let inputs = [key(Default::default()), key(KEYEVENTF_KEYUP)];
    // SAFETY: fixed stack array of two valid keyboard INPUT structs.
    let _ = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
}

fn raise_topmost(hwnd: HWND) {
    // SAFETY: repositions only our own top-level overlay window without stealing focus.
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    };
}

/// Headless fixture (`--fixture capture-ext`) showing the floating Windows capture extension pill.
#[derive(Default)]
pub struct CaptureExtFixture {
    window: Window,
}

impl Model for CaptureExtFixture {
    type Message = ();
    fn window(&mut self) -> &mut Window {
        &mut self.window
    }
    fn message(&mut self, (): ()) {}

    fn view(&self) -> El<Self> {
        let win = self.window.size();
        let w = if win.0 > 0.0 { win.0 } else { 1280.0 };
        el()
            .key("capture-ext-fixture")
            .w_full()
            .h_full()
            .child(
                el::paint(|f, rect, _| {
                    // Simulated dimmed Windows Snipping Tool backdrop + top-center Windows bar stub.
                    f.push(glaze_app::glaze_ui::Op::Fill {
                        rect,
                        radius: 0.0,
                        color: Rgba::new(0.08, 0.09, 0.12, 1.0),
                    });
                    let bar_w = 290.0;
                    let bar = Rect::new((rect.width() - bar_w) / 2.0, 18.0, bar_w, 44.0);
                    f.push(glaze_app::glaze_ui::Op::Fill {
                        rect: bar,
                        radius: 10.0,
                        color: Rgba::new(0.18, 0.19, 0.22, 0.92),
                    });
                })
                .absolute(0.0, 0.0)
                .w_full()
                .h_full(),
            )
            .child(
                el().absolute((w - PILL_SIZE.0 - 20.0).max(12.0), 18.0)
                    .w(PILL_SIZE.0)
                    .h(PILL_SIZE.1)
                    .child(pill_view(|_: &mut Self| {}, |_: &mut Self| {})),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_capture_classifier_matches_only_live_capture_overlays() {
        assert!(is_windows_capture_window("ScreenClippingHost.exe", 0));
        assert!(is_windows_capture_window("screenclippinghost.exe", WS_EX_TOPMOST.0));
        assert!(is_windows_capture_window("SnippingTool.exe", WS_EX_TOPMOST.0));
        assert!(
            !is_windows_capture_window("SnippingTool.exe", 0),
            "ordinary Snipping Tool editor window must not be treated as live capture overlay"
        );
        assert!(!is_windows_capture_window("notepad.exe", WS_EX_TOPMOST.0));
    }

    #[test]
    fn capture_ext_pill_lays_out_cleanly() -> Result<()> {
        use glaze_app::glaze_ui::{Scheme, el::Runtime};
        let size = (1280u32, 720u32);
        let snap_dir = std::env::var_os("GLAZE_SNAPS").map(std::path::PathBuf::from);
        if let Some(dir) = &snap_dir {
            std::fs::create_dir_all(dir)?;
        }
        for (name, scheme) in [("dark", Scheme::Dark), ("light", Scheme::Light)] {
            let mut rt = Runtime::new(
                CaptureExtFixture::default(),
                |m| m.view().w_full().h_full(),
                glaze_app::look::load(Some(scheme)),
                size,
                1.0,
            )?;
            rt.frame(Duration::ZERO);
            for key in ["capture-ext-pill", "capture-ext-draw", "capture-ext-close"] {
                let rect = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
                assert!(
                    rect.left >= 0.0 && rect.right <= size.0 as f32 + 0.5,
                    "{key} overflowed: {rect:?}"
                );
            }
            if let Some(dir) = &snap_dir {
                std::fs::write(
                    dir.join(format!("capture-ext-{name}.png")),
                    el::png(&rt.snap()?),
                )?;
            }
        }
        Ok(())
    }
}
