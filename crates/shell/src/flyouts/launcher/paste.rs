//! Pastes several clips one after the other: the first at once, the next with each Ctrl+V.
//!
//! Ctrl+V is ours only while clips are left. Each press puts the next clip on the clipboard and
//! then lets the paste through, so the program always finds the right one, however slowly it
//! reads. It ends by itself: after the last clip, when something else is copied, when the card
//! that counts along is closed, or when nobody pastes for a while.

use std::sync::Mutex;
use std::time::Duration;

use glaze_bars::flyouts::clipboard::{Clip, ClipboardLane};
use glaze_bars::flyouts::{Done, Pasting};
use glaze_bars::system;
use glaze_bars::wake::{Msg, Waker};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_CONTROL, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMessageW, KillTimer, MSG, PostThreadMessageW, SetTimer, WM_HOTKEY, WM_QUIT, WM_TIMER,
};

use super::actions;

const HOTKEY: i32 = 1;
/// Nobody pasted for this long: Ctrl+V is an ordinary one again.
const FORGOTTEN: Duration = Duration::from_secs(5 * 60);
/// How long a key of ours takes to pass the hotkeys.
const PASSES: Duration = Duration::from_millis(60);

/// The thread of the one that runs.
static RUNNING: Mutex<Option<u32>> = Mutex::new(None);

fn running() -> std::sync::MutexGuard<'static, Option<u32>> {
    RUNNING.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Pastes the clips at `which` places of the history, the first into `window`, or, without one,
/// all of them with Ctrl+V.
pub fn start(which: Vec<usize>, window: Option<isize>, waker: Waker) {
    stop();
    let started = std::thread::Builder::new().name("paste-in-order".into()).spawn(move || {
        // SAFETY: no arguments; names this thread.
        let me = unsafe { GetCurrentThreadId() };
        *running() = Some(me);
        let clips = ClipboardLane::new().take(&which);
        if let Err(why) = clips.and_then(|clips| run(&clips, window, &waker)) {
            log::warn!("paste in order: {why}");
        }
        let mut running = running();
        // A newer one says for itself how far it is.
        if *running == Some(me) {
            *running = None;
            waker.send(Msg::Flyout(Done::Pasting(None)));
        }
    });
    if let Err(error) = started {
        log::warn!("paste in order: {error}");
    }
}

/// Gives Ctrl+V back.
pub fn stop() {
    if let Some(thread) = running().take() {
        // SAFETY: a thread that has ended since only makes this fail.
        let _ = unsafe { PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
    }
}

/// Ctrl+V as a hotkey of this thread.
struct Hotkey;

impl Hotkey {
    fn take() -> Result<Self, String> {
        // SAFETY: a hotkey of this thread, given back on drop.
        unsafe { RegisterHotKey(None, HOTKEY, MOD_CONTROL | MOD_NOREPEAT, u32::from(VK_V.0)) }
            .map(|()| Self)
            .map_err(|e| format!("Ctrl+V is taken: {e}"))
    }
}

impl Drop for Hotkey {
    fn drop(&mut self) {
        // SAFETY: registered by `take` on this thread.
        let _ = unsafe { UnregisterHotKey(None, HOTKEY) };
    }
}

fn run(clips: &[Clip], window: Option<isize>, waker: &Waker) -> Result<(), String> {
    let mut left = clips.iter().enumerate();
    // SAFETY: a number that counts the clipboard's changes.
    let changes = || unsafe { GetClipboardSequenceNumber() };
    if let Some(window) = window
        && let Some((_, first)) = left.next()
    {
        first.put()?;
        actions::press_paste(window, 0);
        std::thread::sleep(PASSES);
    }
    let mut ours = changes();
    let mut next = left.next();
    // SAFETY: a timer of this thread's queue, ended below.
    let timer = unsafe { SetTimer(None, 0, FORGOTTEN.as_millis() as u32, None) };
    let mut hotkey = None;
    while let Some((at, clip)) = next {
        if hotkey.is_none() {
            hotkey = Some(Hotkey::take()?);
        }
        waker.send(Msg::Flyout(Done::Pasting(Some(Pasting { at: at + 1, of: clips.len(), next: clip.name() }))));
        let mut msg = MSG::default();
        // SAFETY: this thread's own queue; 0 and -1 end it.
        if unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 <= 0 || msg.message == WM_TIMER {
            break;
        }
        if msg.message != WM_HOTKEY {
            continue;
        }
        // Something else was copied since: that is what Ctrl+V means now.
        let copied = changes() != ours;
        if !copied {
            clip.put()?;
            next = left.next();
        }
        hotkey = None;
        press();
        std::thread::sleep(PASSES);
        if copied {
            break;
        }
        ours = changes();
        // SAFETY: the same timer from the start again.
        unsafe { SetTimer(None, timer, FORGOTTEN.as_millis() as u32, None) };
    }
    // SAFETY: this thread's own timer.
    let _ = unsafe { KillTimer(None, timer) };
    Ok(())
}

/// Lets the paste through that the hotkey held back. Ctrl is mostly still down: releasing it for
/// the person would turn their next Ctrl+V into a "v".
fn press() {
    // SAFETY: a read-only keyboard query.
    let held = unsafe { GetAsyncKeyState(i32::from(VK_CONTROL.0)) } < 0;
    system::keys(if held { &[VK_V] } else { &[VK_CONTROL, VK_V] });
}
