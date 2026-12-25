//! The shelf (`glaze_config::shelf`) as the shell keeps it, and dragging things off it into
//! another program.

use std::cell::Cell;
use std::path::PathBuf;

use anyhow::{Context, Result};
use glaze_config::shelf::Shelf;
use glaze_desktop::drag::{self, Picture};
use glaze_ui::{Button, Event};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Ole::{
    DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, OleInitialize, OleUninitialize,
};
use windows::Win32::System::SystemServices::MK_LBUTTON;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE};

use crate::inbox;
use crate::kept::Kept;

thread_local! {
    static KEPT: Kept<Shelf> = const { Kept::new("the shelf", Shelf::load) };
    /// The thread of the drag that is going on; 0 without one.
    static CARRYING: Cell<u32> = const { Cell::new(0) };
}

/// Goes up with every change.
pub fn revision() -> u64 {
    KEPT.with(Kept::revision)
}

pub fn with<T>(read: impl FnOnce(&Shelf) -> T) -> T {
    KEPT.with(|kept| kept.with(read))
}

/// Its file changed, or (`over`) the drag out of it ended.
pub fn reload(over: bool) {
    KEPT.with(Kept::reload);
    if over {
        CARRYING.set(0);
    }
}

pub fn change<T>(change: impl FnOnce(&mut Shelf) -> Result<T>) -> Result<T, String> {
    KEPT.with(|kept| kept.change(change, |change| Shelf::change(change)))
}

/// What is being dragged off the shelf, or (without `ids`) out of a folder.
#[derive(Debug, Clone, PartialEq)]
pub struct Carry {
    pub ids: Vec<u64>,
    pub files: Vec<PathBuf>,
}

/// Drags files out of a panel until they are dropped. What some program took leaves the shelf,
/// unless it is to keep everything.
///
/// A drag holds up its thread, and with it whatever the other program does with a drop, so it
/// has one of its own. That shares the input of this one, on which the button is down.
pub fn carry(what: Carry, picture: Option<Picture>) {
    let ours = !what.ids.is_empty();
    let keep = ours && with(|shelf| shelf.keep);
    // SAFETY: no preconditions.
    let ui = unsafe { GetCurrentThreadId() };
    let (tell, told) = std::sync::mpsc::channel();
    let started = std::thread::Builder::new().name("shelf-drag".into()).spawn(move || {
        // SAFETY: joins OLE and this process's UI input for the length of the drag, and leaves both.
        unsafe {
            let joined = OleInitialize(None).is_ok();
            let me = GetCurrentThreadId();
            let _ = windows::Win32::UI::WindowsAndMessaging::IsGUIThread(true);
            let attached = AttachThreadInput(me, ui, true).as_bool();
            let _ = tell.send(me);
            // A move would take a kept file away from under the shelf.
            let allowed = if keep { DROPEFFECT_COPY | DROPEFFECT_LINK } else { DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK };
            let taken = drag::files(&what.files, picture, allowed, None);
            if attached {
                let _ = AttachThreadInput(me, ui, false);
            }
            if joined {
                OleUninitialize();
            }
            match taken {
                Ok(true) if ours && !keep => {
                    let off = Shelf::change(|shelf| {
                        shelf.remove(&what.ids);
                        Ok(())
                    });
                    if let Err(e) = off {
                        log::warn!("the shelf: {e:#}");
                    }
                }
                Ok(_) => {}
                Err(e) => log::warn!("dragging off the shelf: {e:#}"),
            }
        }
        inbox::post(inbox::WM_SHELF, 1);
    });
    match started.context("starting a drag") {
        Ok(_) => CARRYING.set(told.recv().unwrap_or(0)),
        Err(e) => log::warn!("{e:#}"),
    }
}

/// Hands input that still reached one of our windows to the drag that is going on, which would
/// miss it. Whether there is a drag.
pub fn follow(event: &Event) -> bool {
    let thread = CARRYING.get();
    if thread == 0 {
        return false;
    }
    let place = |at: (i32, i32)| LPARAM(((at.1 as u16 as isize) << 16) | at.0 as u16 as isize);
    let message = match event {
        Event::Move(p) => (WM_MOUSEMOVE, WPARAM(MK_LBUTTON.0 as usize), place(p.screen)),
        Event::Release(p, Button::Left) => (WM_LBUTTONUP, WPARAM(0), place(p.screen)),
        Event::Key(key) if *key == VK_ESCAPE.0 => (WM_KEYDOWN, WPARAM(usize::from(*key)), LPARAM(1)),
        _ => return false,
    };
    // SAFETY: a post to a thread of ours; one that just ended makes it fail.
    let _ = unsafe { PostThreadMessageW(thread, message.0, message.1, message.2) };
    true
}

/// Deletes what was kept for the shelf and left it long ago, aside.
pub fn tidy() {
    let _ = std::thread::Builder::new().name("shelf-tidy".into()).spawn(|| {
        if let Err(e) = glaze_config::shelf::tidy() {
            log::warn!("tidying the shelf: {e:#}");
        }
    });
}
