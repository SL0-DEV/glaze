//! Lightweight, observation-only dismissal hooks active *only* while a flyout is open.
//!
//! Windows' normal `WM_ACTIVATE(WA_INACTIVE)` and `WM_KEYDOWN(VK_ESCAPE)` do not fire when:
//! - Windows refuses foreground activation (for example when an elevated app holds focus and the
//!   launcher opens via the Windows key), or
//! - the user clicks a non-activating surface (empty top-bar / dock space, widgets, wallpaper).
//!
//! These hooks never consume input (`CallNextHookEx` always runs); they simply flag dismissal and
//! wake the shell loop so the flyout closes cleanly.

use std::cell::RefCell;

use glaze_bars::wake::Waker;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GA_ROOT, GetAncestor, GetForegroundWindow, HHOOK, KBDLLHOOKSTRUCT,
    MSLLHOOKSTRUCT, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_RBUTTONDOWN, WM_SYSKEYDOWN, WM_XBUTTONDOWN,
    WindowFromPoint,
};

use super::POKE;

#[derive(Default)]
struct State {
    flyout: isize,
    paused: bool,
    triggered: bool,
    waker: Option<Waker>,
}

thread_local! {
    static WATCH: RefCell<State> = RefCell::new(State::default());
}

/// Active while a flyout is open; automatically removes both hooks when dropped.
pub(super) struct DismissWatch {
    mouse: Option<HHOOK>,
    keyboard: Option<HHOOK>,
}

impl DismissWatch {
    /// Installs observation-only mouse and Escape hooks for `flyout` on this UI thread.
    pub fn new(flyout: HWND, waker: Waker) -> Self {
        WATCH.with_borrow_mut(|state| {
            *state = State {
                flyout: flyout.0 as isize,
                paused: false,
                triggered: false,
                waker: Some(waker),
            };
        });
        // SAFETY: low-level hooks owned by this UI thread and released in `Drop`.
        let (mouse, keyboard) = unsafe {
            (
                SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), None, 0).ok(),
                SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), None, 0).ok(),
            )
        };
        Self { mouse, keyboard }
    }

    /// Pauses observation while a child menu or tray-icon context menu owns dismissal.
    pub fn set_paused(&self, paused: bool) {
        WATCH.with_borrow_mut(|state| {
            state.paused = paused;
            if paused {
                state.triggered = false;
            }
        });
    }

    /// Returns whether an outside click or unfocused Escape asked to dismiss the flyout.
    pub fn take_triggered(&self) -> bool {
        WATCH.with_borrow_mut(|state| std::mem::replace(&mut state.triggered, false))
    }
}

impl Drop for DismissWatch {
    fn drop(&mut self) {
        for hook in [self.mouse.take(), self.keyboard.take()]
            .into_iter()
            .flatten()
        {
            // SAFETY: each hook belongs to this guard and was installed on this thread.
            let _ = unsafe { UnhookWindowsHookEx(hook) };
        }
        WATCH.with_borrow_mut(|state| *state = State::default());
    }
}

/// Pure decision helper: whether an observed Escape keydown should trigger fallback dismissal.
/// When the flyout itself owns the foreground, Escape flows through `Event::Key` so the launcher
/// can clear search text or sub-views before closing.
fn escape_triggers(paused: bool, flyout: isize, foreground: isize) -> bool {
    !paused && flyout != 0 && foreground != flyout
}

/// Pure decision helper: whether an observed mouse press landed outside the flyout.
fn click_triggers(paused: bool, flyout: isize, clicked_root: isize) -> bool {
    !paused && flyout != 0 && clicked_root != flyout
}

unsafe extern "system" fn mouse_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0
        && matches!(
            wp.0 as u32,
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
        )
    {
        // SAFETY: nonnegative `WH_MOUSE_LL` callback carries a live `MSLLHOOKSTRUCT`.
        let point = unsafe { (*(lp.0 as *const MSLLHOOKSTRUCT)).pt };
        // SAFETY: read-only hit query at `point`.
        let root = unsafe { GetAncestor(WindowFromPoint(point), GA_ROOT) }.0 as isize;
        let wake = WATCH.with_borrow_mut(|state| {
            if click_triggers(state.paused, state.flyout, root) {
                state.triggered = true;
                state.waker.clone()
            } else {
                None
            }
        });
        if let Some(waker) = wake {
            waker.send(POKE);
        }
    }
    // SAFETY: observation only; preserve the hook chain and every mouse click.
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

unsafe extern "system" fn keyboard_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 && matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) {
        // SAFETY: nonnegative `WH_KEYBOARD_LL` callback carries a live `KBDLLHOOKSTRUCT`.
        let vk = unsafe { (*(lp.0 as *const KBDLLHOOKSTRUCT)).vkCode };
        if vk == u32::from(VK_ESCAPE.0) {
            // SAFETY: read-only foreground query.
            let front = unsafe { GetForegroundWindow() }.0 as isize;
            let wake = WATCH.with_borrow_mut(|state| {
                if escape_triggers(state.paused, state.flyout, front) {
                    state.triggered = true;
                    state.waker.clone()
                } else {
                    None
                }
            });
            if let Some(waker) = wake {
                waker.send(POKE);
            }
        }
    }
    // SAFETY: observation only; Escape continues to the active window when focused.
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outside_click_and_unfocused_escape_trigger_unless_paused() {
        assert!(click_triggers(false, 100, 200));
        assert!(!click_triggers(false, 100, 100));
        assert!(!click_triggers(true, 100, 200));

        assert!(escape_triggers(false, 100, 200));
        assert!(!escape_triggers(false, 100, 100));
        assert!(!escape_triggers(true, 100, 200));
    }
}
