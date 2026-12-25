//! Moves and resizes any window with the pointer: with the Windows key held from anywhere in it,
//! and into a zone of one's own where it is dragged by its title bar with Shift held.
//!
//! A mouse hook exists only while the Windows key is held, on the thread of the keyboard hook
//! (`flyouts::winkey`), which calls [`listen`] and [`leave`]. It keeps the button's press and
//! release from the app under the pointer and answers at once. The moving is done by a thread
//! that lives as long as the drag: once a frame it puts the window where the pointer is, and it
//! waits for the window, so a slow app is never asked for more than it can do.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use glaze_desktop::win_events::Subscription;
use glaze_desktop::{Monitor, Rect};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VIRTUAL_KEY, VK_LWIN, VK_RWIN, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::arrange::{self, Landing, Place, Shape};
use crate::flyouts::{Done, winkey};
use crate::layouts::Kept;
use crate::wake::{Msg, Waker};
use crate::{apps, system};

/// What the screen shows while a window is moved.
#[derive(Debug, Clone, PartialEq)]
pub struct Aim {
    pub display: Monitor,
    /// What of the screen the window gets.
    pub area: Rect,
    /// The other zones it could have.
    pub zones: Vec<Rect>,
    /// The window, which stays above all that.
    pub window: isize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grab {
    Move,
    Resize,
}

/// How a drag ends: 0 while it goes on.
#[derive(Default)]
struct End(AtomicU8);

impl End {
    const LET_GO: u8 = 1;
    /// Escape: everything is as it was.
    const TAKEN_BACK: u8 = 2;

    fn set(&self, how: u8) {
        let _ = self.0.compare_exchange(0, how, Ordering::Relaxed, Ordering::Relaxed);
    }
}

struct Listening {
    hook: HHOOK,
    waker: Waker,
    drag: Option<(Grab, Arc<End>)>,
    /// The Windows key came up during a drag: the hook goes with it.
    over: bool,
}

impl Drop for Listening {
    fn drop(&mut self) {
        // SAFETY: a hook of this thread, removed once.
        let _ = unsafe { UnhookWindowsHookEx(self.hook) };
        if let Some((_, end)) = &self.drag {
            end.set(End::LET_GO);
        }
    }
}

thread_local! {
    static MOUSE: RefCell<Option<Listening>> = const { RefCell::new(None) };
}

/// The Windows key is held: the next press on a window takes hold of it.
pub fn listen(waker: &Waker) {
    MOUSE.with_borrow_mut(|mouse| {
        if let Some(mouse) = mouse {
            mouse.over = false;
            return;
        }
        // SAFETY: a low-level hook with a 'static procedure on this thread, removed on drop.
        let hook = unsafe {
            let module = GetModuleHandleW(None).ok();
            SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), module.map(Into::into), 0)
        };
        match hook {
            Ok(hook) => *mouse = Some(Listening { hook, waker: waker.clone(), drag: None, over: false }),
            Err(e) => log::warn!("couldn't follow the mouse: {e}"),
        }
    });
}

/// The Windows key is up again. A drag goes on until its button is.
pub fn leave() {
    MOUSE.with_borrow_mut(|mouse| match mouse {
        Some(listening) if listening.drag.is_some() => listening.over = true,
        mouse => *mouse = None,
    });
}

/// Escape was pressed: whether a drag was there to be taken back.
pub fn take_back() -> bool {
    MOUSE.with_borrow(|mouse| match mouse.as_ref().and_then(|m| m.drag.as_ref()) {
        Some((_, end)) => {
            end.set(End::TAKEN_BACK);
            true
        }
        None => false,
    })
}

unsafe extern "system" fn on_mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for WH_MOUSE_LL with HC_ACTION, lParam is an MSLLHOOKSTRUCT.
        let at = unsafe { (*(lparam.0 as *const MSLLHOOKSTRUCT)).pt };
        let ours = match wparam.0 as u32 {
            WM_LBUTTONDOWN => press(Grab::Move, at),
            WM_RBUTTONDOWN => press(Grab::Resize, at),
            WM_LBUTTONUP => release(Grab::Move),
            WM_RBUTTONUP => release(Grab::Resize),
            _ => false,
        };
        if ours {
            return LRESULT(1);
        }
    }
    // SAFETY: passes the event on, as every hook must.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// A button went down with the Windows key held. Whether that is ours.
fn press(grab: Grab, at: POINT) -> bool {
    if MOUSE.with_borrow(|m| m.as_ref().is_some_and(|m| m.drag.is_some())) {
        // The other button during a drag.
        return true;
    }
    if !held(VK_LWIN) && !held(VK_RWIN) {
        // Its release was never seen here: the session was locked, say.
        leave();
        return false;
    }
    let Some(window) = window_at(at, grab) else { return false };
    // Neither Start nor the launcher opens when the key comes up.
    if !winkey::used() {
        return false;
    }
    MOUSE.with_borrow_mut(|mouse| {
        let Some(mouse) = mouse else { return false };
        let end = Arc::new(End::default());
        let (waker, ends, window) = (mouse.waker.clone(), end.clone(), window.0 as isize);
        let started = std::thread::Builder::new().name("window-drag".into()).spawn(move || {
            let drag = Drag { window: system::hwnd(window), from: (at.x, at.y), end: &ends, waker: &waker };
            let done = match grab {
                Grab::Move => drag.move_it(),
                Grab::Resize => drag.resize(),
            };
            if let Err(e) = done {
                log::info!("a window could not be dragged: {e:#}");
            }
        });
        if started.is_ok() {
            mouse.drag = Some((grab, end));
        }
        started.is_ok()
    })
}

/// A button came up. Whether its press was ours.
fn release(grab: Grab) -> bool {
    MOUSE.with_borrow_mut(|mouse| {
        let Some(listening) = mouse else { return false };
        let Some((held, end)) = &listening.drag else { return false };
        if *held == grab {
            end.set(End::LET_GO);
            listening.drag = None;
            if listening.over {
                *mouse = None;
            }
        }
        true
    })
}

fn held(key: VIRTUAL_KEY) -> bool {
    // SAFETY: a read-only query of the keyboard's state.
    unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 }
}

/// The window at `at` that can be moved, or resized.
fn window_at(at: POINT, grab: Grab) -> Option<HWND> {
    // SAFETY: read-only queries of whatever window is there.
    let (window, style) = unsafe {
        let window = GetAncestor(WindowFromPoint(at), GA_ROOT);
        (window, GetWindowLongPtrW(window, GWL_STYLE) as u32)
    };
    let sizes = style & WS_THICKFRAME.0 != 0;
    if window.is_invalid() || !apps::is_movable(window) || grab == Grab::Resize && !sizes {
        return None;
    }
    // One that fills the screen without a title bar is a game or a film.
    let outer = outer_of(window).ok()?;
    let fills = |m: &Monitor| {
        outer.x <= m.rect.x
            && outer.y <= m.rect.y
            && outer.x + outer.width >= m.rect.x + m.rect.width
            && outer.y + outer.height >= m.rect.y + m.rect.height
    };
    let titled = style & WS_CAPTION.0 == WS_CAPTION.0;
    (titled || !glaze_desktop::monitor_infos().iter().any(fills)).then_some(window)
}

fn outer_of(window: HWND) -> Result<Rect> {
    let mut outer = RECT::default();
    // SAFETY: a read-only query into a local; a stale handle fails it.
    unsafe { GetWindowRect(window, &mut outer)? };
    Ok(outer.into())
}

fn pointer() -> (i32, i32) {
    let mut at = POINT::default();
    // SAFETY: a read-only query into a local.
    let _ = unsafe { GetCursorPos(&mut at) };
    (at.x, at.y)
}

/// Waits for the next picture of the screen.
fn frame() {
    let start = Instant::now();
    // SAFETY: no arguments; returns with the compositor's next frame.
    let _ = unsafe { DwmFlush() };
    // At once while the screen is off.
    if start.elapsed() < Duration::from_millis(1) {
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn place(window: HWND, to: Rect, more: SET_WINDOW_POS_FLAGS) -> Result<()> {
    // SAFETY: reads only our copy; waits for the other window, on this drag's own thread.
    unsafe {
        ensure!(!IsHungAppWindow(window).as_bool(), "it doesn't answer");
        let flags = SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE | more;
        SetWindowPos(window, None, to.x, to.y, to.width, to.height, flags)?;
    }
    Ok(())
}

/// Where a window at `at` goes when it is let go; none leaves it there.
fn landing(at: (i32, i32), zones: &[[f32; 4]], displays: &[Monitor]) -> Option<(Landing, Monitor)> {
    let display = displays.iter().find(|m| m.rect.contains_point(at.0, at.1))?;
    let to = if held(VK_SHIFT) && !zones.is_empty() {
        Landing::zone(at, display, zones)
    } else {
        Some(Landing::at(at, (0.0, 0.0), (0, 0), display)).filter(|to| !matches!(to, Landing::Here(_)))
    };
    Some((to?, display.clone()))
}

fn aim(window: HWND, least: (i32, i32), to: &Option<(Landing, Monitor)>, chosen: &glaze_config::ArrangeConfig) -> Done {
    Done::Aim(to.as_ref().map(|(landing, display)| {
        let all: &[_] = if matches!(landing, Landing::Zone(_)) { &chosen.zones } else { &[] };
        let of_zone = landing.area(display, chosen.gap, (0, 0));
        Aim {
            area: landing.area(display, chosen.gap, least),
            zones: all.iter().map(|z| Landing::Zone(*z).area(display, chosen.gap, (0, 0))).filter(|z| *z != of_zone).collect(),
            display: display.clone(),
            window: window.0 as isize,
        }
    }))
}

struct Drag<'a> {
    window: HWND,
    /// Where the button went down.
    from: (i32, i32),
    end: &'a End,
    waker: &'a Waker,
}

impl Drag<'_> {
    fn ended(&self) -> u8 {
        self.end.0.load(Ordering::Relaxed)
    }

    /// Until the pointer went far enough to mean it. False if the button came up before.
    fn begins(&self) -> bool {
        // SAFETY: a read-only query.
        let far = 4 * unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(self.window) }.max(96) as i32 / 96;
        while self.ended() == 0 {
            let at = pointer();
            if (at.0 - self.from.0).abs().max((at.1 - self.from.1).abs()) >= far {
                return true;
            }
            frame();
        }
        false
    }

    fn move_it(&self) -> Result<()> {
        let window = self.window;
        let (before, shape) = (Kept::of(window.0 as isize), Shape::of(window).context("it is gone")?);
        if !self.begins() {
            return Ok(());
        }
        system::activate(window);
        let (chosen, displays) = (arrange::chosen(), glaze_desktop::monitor_infos());
        let mut outer = outer_of(window)?;
        let share = |at: i32, start: i32, size: i32| ((at - start) as f32 / size.max(1) as f32).clamp(0.0, 1.0);
        let grip = (share(self.from.0, outer.x, outer.width), share(self.from.1, outer.y, outer.height));
        // SAFETY: a read-only query of a window; a stale one isn't maximized.
        let zoomed = || unsafe { IsZoomed(window) }.as_bool();
        let was_zoomed = zoomed();
        if was_zoomed {
            // It takes its normal size under the pointer, as with its title bar.
            let on = arrange::display_of(window).context("it is on no display")?;
            let (width, height) = shape.size_on(&on);
            let at = |at: i32, grip: f32, size: i32| at - (grip * size as f32).round() as i32;
            let to = Rect { x: at(self.from.0, grip.0, width), y: at(self.from.1, grip.1, height), width, height };
            ensure!(shape.go(window, to), "Windows refused");
            let wait = Instant::now();
            while zoomed() && wait.elapsed() < Duration::from_millis(500) {
                frame();
            }
        }
        let least = match arrange::display_of(window) {
            Some(on) => shape.least(window, &on),
            None => (0, 0),
        };
        let mut last = None;
        let mut to = None;
        let done = loop {
            let ended = self.ended();
            let now = (pointer(), held(VK_SHIFT));
            if last.replace(now) != Some(now) {
                // Its size can change between displays.
                outer = outer_of(window)?;
                let at = |at: i32, grip: f32, size: i32| at - (grip * size as f32).round() as i32;
                outer.x = at(now.0.0, grip.0, outer.width);
                outer.y = at(now.0.1, grip.1, outer.height);
                if let Err(e) = place(window, outer, SWP_NOSIZE) {
                    break Err(e);
                }
                let next = landing(now.0, &chosen.zones, &displays);
                if next != to {
                    to = next;
                    self.waker.send(Msg::Flyout(aim(window, least, &to, &chosen)));
                }
            }
            if ended != 0 {
                break Ok(ended);
            }
            frame();
        };
        self.waker.send(Msg::Flyout(Done::Aim(None)));
        if done? == End::TAKEN_BACK {
            shape.go(window, shape.seen());
            if was_zoomed {
                Place::Full.put(window);
            }
            return Ok(());
        }
        if let Some(before) = before {
            before.remember();
        }
        if let Some((landing, display)) = to {
            landing.put(window, &display);
        }
        Ok(())
    }

    /// Moves the sides nearest to where it was taken hold of.
    fn resize(&self) -> Result<()> {
        let window = self.window;
        let (before, shape) = (Kept::of(window.0 as isize), Shape::of(window).context("it is gone")?);
        if !self.begins() {
            return Ok(());
        }
        system::activate(window);
        // SAFETY: a read-only query of a window; a stale one isn't maximized.
        let zoomed = || unsafe { IsZoomed(window) }.as_bool();
        let was_zoomed = zoomed();
        if was_zoomed {
            let on = arrange::display_of(window).context("it is on no display")?;
            ensure!(shape.go(window, on.work), "Windows refused");
            let wait = Instant::now();
            while zoomed() && wait.elapsed() < Duration::from_millis(500) {
                frame();
            }
        }
        let start = outer_of(window)?;
        let sides = Sides::at(self.from, start);
        let mut least = (0, 0);
        let mut last = None;
        let done = loop {
            let ended = self.ended();
            let at = pointer();
            if last.replace(at) != Some(at) {
                let to = sides.moved(start, (at.0 - self.from.0, at.1 - self.from.1), least);
                if let Err(e) = place(window, to, Default::default()) {
                    break Err(e);
                }
                // An app has its own least size. The side that isn't moved stays where it is.
                let now = outer_of(window)?;
                if now.width > to.width || now.height > to.height {
                    least = (
                        if now.width > to.width { now.width } else { least.0 },
                        if now.height > to.height { now.height } else { least.1 },
                    );
                    last = None;
                }
            }
            if ended != 0 {
                break Ok(ended);
            }
            frame();
        }?;
        if done == End::TAKEN_BACK {
            shape.go(window, shape.seen());
            if was_zoomed {
                Place::Full.put(window);
            }
        } else if let Some(before) = before {
            before.remember();
        }
        Ok(())
    }
}

/// The sides of a window that move: -1 the left or upper one, 1 the other, 0 neither.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sides(i32, i32);

impl Sides {
    /// Those of the third of the window that `at` is in. In the middle it is the lower right corner.
    fn at(at: (i32, i32), window: Rect) -> Self {
        let third = |at: i32, start: i32, size: i32| ((at - start) * 3 / size.max(1)).clamp(0, 2) - 1;
        match (third(at.0, window.x, window.width), third(at.1, window.y, window.height)) {
            (0, 0) => Self(1, 1),
            (across, down) => Self(across, down),
        }
    }

    /// `window` with these sides moved `by`, no smaller than `least`.
    fn moved(self, window: Rect, by: (i32, i32), least: (i32, i32)) -> Rect {
        let along = |side: i32, start: i32, size: i32, by: i32, least: i32| {
            let new = (size + side * by).max(least).max(80);
            (if side < 0 { start + size - new } else { start }, if side == 0 { size } else { new })
        };
        let (x, width) = along(self.0, window.x, window.width, by.0, least.0);
        let (y, height) = along(self.1, window.y, window.height, by.1, least.1);
        Rect { x, y, width, height }
    }
}

/// Shows the zones while a window is dragged by its title bar with Shift held, and puts it in
/// the one under the pointer. Costs nothing between drags: Windows tells when one begins.
pub struct Zones {
    _events: Subscription,
}

impl Zones {
    pub fn follow(waker: Waker) -> Self {
        let _events = Subscription::new(move |event| {
            if event.event != EVENT_SYSTEM_MOVESIZESTART {
                return;
            }
            let (window, waker) = (event.window, waker.clone());
            let started = std::thread::Builder::new()
                .name("window-zones".into())
                .spawn(move || into_zone(system::hwnd(window), &waker));
            if let Err(e) = started {
                log::warn!("zones: {e}");
            }
        });
        Self { _events }
    }
}

/// Follows a window that Windows moves until it is let go.
fn into_zone(window: HWND, waker: &Waker) {
    let (chosen, displays) = (arrange::chosen(), glaze_desktop::monitor_infos());
    let Some(before) = Kept::of(window.0 as isize).filter(|_| !by_its_side(window, pointer())) else { return };
    let shape = Shape::of(window).zip(arrange::display_of(window));
    let least = shape.map_or((0, 0), |(shape, on)| shape.least(window, &on));
    let mut to = None;
    while in_move(window) {
        let next = held(VK_SHIFT)
            .then(|| landing(pointer(), &chosen.zones, &displays))
            .flatten()
            .filter(|(landing, _)| matches!(landing, Landing::Zone(_)));
        if next != to {
            to = next;
            waker.send(Msg::Flyout(aim(window, least, &to, &chosen)));
        }
        frame();
    }
    let Some((landing, display)) = to else { return };
    waker.send(Msg::Flyout(Done::Aim(None)));
    before.remember();
    landing.put(window, &display);
}

/// Whether the pointer has hold of a side of `window`, which resizes it.
fn by_its_side(window: HWND, at: (i32, i32)) -> bool {
    let at = LPARAM(((at.1 as u32) << 16 | at.0 as u32 & 0xFFFF) as i32 as isize);
    let mut side = 0;
    // SAFETY: asks another window with a time limit; the answer goes into a local.
    unsafe { SendMessageTimeoutW(window, WM_NCHITTEST, WPARAM(0), at, SMTO_ABORTIFHUNG, 200, Some(&mut side)) };
    (HTLEFT as usize..=HTBOTTOMRIGHT as usize).contains(&side)
}

/// Whether Windows is moving `window` with the pointer.
fn in_move(window: HWND) -> bool {
    let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    // SAFETY: read-only queries into a local whose size is set; a stale window has no thread.
    unsafe {
        let thread = GetWindowThreadProcessId(window, None);
        thread != 0 && GetGUIThreadInfo(thread, &mut info).is_ok() && info.flags.contains(GUI_INMOVESIZE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sides_near_the_pointer_move_and_the_others_stay() {
        let window = Rect { x: 100, y: 100, width: 600, height: 300 };
        let near = |x, y| Sides::at((x, y), window);
        assert_eq!((near(110, 110), near(690, 390)), (Sides(-1, -1), Sides(1, 1)));
        assert_eq!((near(110, 250), near(400, 390), near(400, 250)), (Sides(-1, 0), Sides(0, 1), Sides(1, 1)));
        let moved = |sides: Sides, by| sides.moved(window, by, (200, 0));
        assert_eq!(moved(Sides(-1, 0), (50, 90)), Rect { x: 150, y: 100, width: 550, height: 300 });
        assert_eq!(moved(Sides(1, 1), (-50, 30)), Rect { x: 100, y: 100, width: 550, height: 330 });
        // At its least size the right side still doesn't move.
        assert_eq!(moved(Sides(-1, 0), (900, 0)), Rect { x: 500, y: 100, width: 200, height: 300 });
    }
}
