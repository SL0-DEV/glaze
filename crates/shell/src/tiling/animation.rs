//! Windows slide to their new places on a stage: live pictures of everything that is on a display,
//! over the windows themselves, which are at their new places from the beginning. So a program that
//! takes its time to draw itself anew holds up nothing. The stage and its thread are there only
//! while something moves.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use glaze_config::tiling::{Rect, WindowId};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use super::glide::Glide;
use super::parking::area;
use super::picture::Picture;
use super::platform::{self, Placement, hwnd};

const CLASS: PCWSTR = w!("glaze.tiling.stage");
/// How long the stage waits at the end for windows that aren't at their places yet.
const PATIENCE: Duration = Duration::from_millis(300);

/// A window's picture on its way.
#[derive(Debug, Clone, Copy)]
pub struct Actor {
    pub window: WindowId,
    /// Where it comes from, if it isn't on its way already.
    pub from: Rect,
    /// Where it ends: beside the display, for a window that is parked.
    pub to: Rect,
}

#[derive(Debug, Default)]
pub struct Scene {
    pub actors: Vec<Actor>,
    pub places: Vec<Placement>,
}

#[derive(Default)]
struct State {
    next: Option<Scene>,
    stop: bool,
    /// There is a thread, and it will look at `next` again.
    running: bool,
}

#[derive(Default)]
pub struct Animator {
    state: Arc<Mutex<State>>,
    worker: Option<JoinHandle<()>>,
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Animator {
    /// What is on its way already goes on from where it is.
    pub fn play(&mut self, scene: Scene) {
        let mut state = lock(&self.state);
        match &mut state.next {
            Some(next) => {
                next.actors.retain(|a| !scene.actors.iter().any(|b| a.window == b.window));
                next.places.retain(|a| !scene.places.iter().any(|b| a.window == b.window));
                next.actors.extend(scene.actors);
                next.places.extend(scene.places);
            }
            None => state.next = Some(scene),
        }
        if state.running {
            return;
        }
        (state.running, state.stop) = (true, false);
        drop(state);
        let shared = self.state.clone();
        match std::thread::Builder::new().name("tiling-stage".into()).stack_size(512 * 1024).spawn(move || work(&shared)) {
            Ok(worker) => self.worker = Some(worker),
            Err(e) => {
                log::warn!("windows don't slide: {e}");
                let mut state = lock(&self.state);
                state.running = false;
                state.next.take().into_iter().flat_map(|s| s.places).for_each(|p| p.apply());
            }
        }
    }

    /// Ends what moves. Every window has been told its place then.
    pub fn stop(&mut self) {
        lock(&self.state).stop = true;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for Animator {
    fn drop(&mut self) {
        self.stop();
    }
}

fn work(state: &Mutex<State>) {
    let mut moving: Vec<Moving> = Vec::new();
    let mut stages: Vec<Stage> = Vec::new();
    loop {
        let (next, stop) = {
            let mut state = lock(state);
            let next = state.next.take();
            let over = next.is_none() && moving.iter().all(Moving::is_over);
            if state.stop || over {
                state.running = false;
            }
            (next, state.stop || over)
        };
        if let Some(scene) = next {
            let now = Instant::now();
            for actor in &scene.actors {
                let old = moving.iter().position(|m| m.window == actor.window).map(|i| moving.swap_remove(i));
                moving.push(Moving::new(actor, old, now));
            }
            let new = if stop { Ok(Vec::new()) } else { Stage::all(&moving) };
            // On the screen before a window behind it moves.
            flush();
            scene.places.iter().for_each(Placement::apply);
            stages = new.unwrap_or_else(|e| {
                log::warn!("windows don't slide: {e:#}");
                moving.clear();
                Vec::new()
            });
        }
        if stop {
            return;
        }
        let now = Instant::now();
        stages.iter().for_each(|s| s.draw(&moving, now));
        let mut msg = MSG::default();
        // SAFETY: messages of this thread's own windows.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
        }
        flush();
    }
}

/// Waits for the next picture of the screen.
pub fn flush() {
    // SAFETY: no preconditions.
    if unsafe { DwmFlush() }.is_err() {
        std::thread::sleep(Duration::from_millis(16));
    }
}

struct Moving {
    window: WindowId,
    glide: Glide,
}

impl Moving {
    fn new(actor: &Actor, old: Option<Self>, now: Instant) -> Self {
        let from = old.map_or(Glide::at(actor.from, now), |old| old.glide);
        Self { window: actor.window, glide: from.on_to(actor.to, now) }
    }

    fn is_over(&self) -> bool {
        let now = Instant::now();
        let to = self.glide.goal();
        // One that is parked has nothing to wait for.
        let shown = platform::frame(hwnd(self.window)).is_none_or(|f| (f.x - to.x).abs() < 2.0 && (f.y - to.y).abs() < 2.0);
        let parked = !glaze_desktop::monitors().iter().any(|m| area(*m).meets(to));
        let waited = now.saturating_duration_since(self.glide.left);
        self.glide.is_there(now) && (shown || parked || waited > PATIENCE * 2)
    }
}

/// What a stage shows of one window.
struct Shown {
    picture: Picture,
    window: HWND,
    /// If it moves.
    actor: Option<WindowId>,
    border: [f64; 4],
}

/// One display's.
struct Stage {
    window: HWND,
    display: Rect,
    pictures: Vec<Shown>,
}

impl Drop for Stage {
    fn drop(&mut self) {
        self.pictures.clear();
        // SAFETY: made on this thread, let go once.
        let _ = unsafe { DestroyWindow(self.window) };
    }
}

impl Stage {
    /// One for each display on which something moves, and shown.
    fn all(moving: &[Moving]) -> Result<Vec<Self>> {
        let windows: Vec<HWND> = platform::all()
            .into_iter()
            .filter(|&h| platform::is_shown(h) && !platform::is_minimized(h) && platform::cloaked(h) == 0)
            .filter(|&h| glaze_bars::apps::class_name(h) != "glaze.tiling.stage")
            .collect();
        let displays = glaze_desktop::monitors().into_iter().map(area);
        let used = displays.filter(|d| moving.iter().any(|m| m.glide.path().meets(*d)));
        used.map(|display| Self::new(display, &windows, moving)).collect()
    }

    /// `windows`: the topmost first. The stage is over all that aren't pinned over the others, and
    /// shows them all: one that comes to the front meanwhile doesn't show through.
    fn new(display: Rect, windows: &[HWND], moving: &[Moving]) -> Result<Self> {
        let actor = |h: HWND| moving.iter().find(|m| m.window == platform::id(h));
        let here = |h: HWND| actor(h).is_some_and(|m| m.glide.path().meets(display));
        let pinned = windows.iter().take_while(|h| platform::is_pinned(**h)).count();
        let [x, y, w, h] = [display.x, display.y, display.w, display.h].map(|v| v.round() as i32);
        let through = WS_EX_TRANSPARENT | WS_EX_LAYERED | WS_EX_NOREDIRECTIONBITMAP;
        let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | through;
        // SAFETY: a class with a static procedure, and a window of it that takes no input.
        let window = unsafe {
            let instance = GetModuleHandleW(None)?;
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(stage_proc),
                hInstance: instance.into(),
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassExW(&class);
            CreateWindowExW(ex, CLASS, w!("Moving windows"), WS_POPUP, x, y, w, h, None, None, Some(instance.into()), None)?
        };
        let mut stage = Self { window, display, pictures: Vec::new() };
        // From the lowest up: a later one is drawn over the ones before.
        for &source in windows[pinned..].iter().rev() {
            let shown = platform::outer(source).is_some_and(|r| r.meets(display));
            if !(here(source) || shown && actor(source).is_none()) {
                continue;
            }
            let Some(border) = platform::border(source) else { continue };
            if let Some(picture) = Picture::of(source, window) {
                let actor = actor(source).map(|m| m.window);
                stage.pictures.push(Shown { picture, window: source, actor, border });
            }
        }
        ensure!(stage.pictures.iter().any(|p| p.actor.is_some()), "no pictures of what moves");
        stage.draw(moving, Instant::now());
        // SAFETY: our own window, under the bars and all else that is pinned; if the last of those is gone
        // it stays over them.
        unsafe {
            let how = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            if let Some(last) = pinned.checked_sub(1).map(|i| windows[i]) {
                let _ = SetWindowPos(window, Some(last), 0, 0, 0, 0, how);
            }
            let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
        }
        Ok(stage)
    }

    fn draw(&self, moving: &[Moving], now: Instant) {
        for p in &self.pictures {
            let Some(outer) = platform::outer(p.window) else { continue };
            let [x, y, w, h] = p.border;
            // What is seen of the window, in it.
            let seen = Rect { x: -x, y: -y, w: outer.w - w, h: outer.h - h };
            let (at, from) = match p.actor.and_then(|a| moving.iter().find(|m| m.window == a)) {
                // Never larger or smaller than it is, so its text stays sharp: one that grows is
                // uncovered.
                Some(m) => {
                    let at = m.glide.rect(now);
                    let (w, h) = (at.w.min(seen.w), at.h.min(seen.h));
                    (Rect { w, h, ..at }, Rect { w, h, ..seen })
                }
                None => (outer, Rect { x: 0.0, y: 0.0, ..outer }),
            };
            p.picture.show(at, from, self.display, 255);
        }
    }
}

unsafe extern "system" fn stage_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_ERASEBKGND => LRESULT(1),
        // SAFETY: the message as it came.
        _ => unsafe { DefWindowProcW(h, msg, w, l) },
    }
}
