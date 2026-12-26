//! The window host: one surface, one runtime, the person's look, and nothing running while
//! nothing happens. Headless flags drive the same view without a window (see the crate docs).
use crate::{glass::{self, Glass, Rest}, look, native};
use anyhow::{Context, Result, bail};
use glaze_ui::{
    AnimationFrames, Chrome, Cursor, Event, FileWatch, Kind, Rect, Rgba, Role,
    Scheme, Surface, Theme,
    el::{self, El, Popups, Runtime, Script},
    instance::Instance,
    next_event,
    platform::windows::host as system,
};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::HWND,
    System::Ole::{OleInitialize, OleUninitialize},
    UI::{
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
        WindowsAndMessaging::{GetCursorPos, IsIconic, SetForegroundWindow, SetWindowTextW, ShowWindow, SW_RESTORE, SW_SHOW},
    },
};

/// An app's window. Sizes are design pixels.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// Stable app id for forwarding later launches to [`Model::opened`]. Headless runs are independent.
    pub single: Option<&'static str>,
    /// The window's title until the app sets another ([`Window::set_title`]).
    pub title: &'static str,
    /// The first size, cut to the display it opens on.
    pub size: (f32, f32),
    /// The smallest size.
    pub min: (u32, u32),
}

/// An app: its state, how that looks, and what its background work reports.
pub trait Model: Sized + 'static {
    /// What workers send back.
    type Message: Send + 'static;
    /// The whole client area, title bar included.
    fn view(&self) -> El<Self>;
    /// The window as the app sees it.
    fn window(&mut self) -> &mut Window;
    /// The window has another size or scale: rebuild what was laid out for the old one.
    fn resized(&mut self) {}
    /// The initially visible window was hidden or minimized, or has returned.
    fn shown(&mut self, _visible: bool) {}
    /// Optional shortcuts that need key releases or must precede scrolling.
    /// Return true to consume this event and refresh the view.
    fn shortcut(&mut self, _event: &Event, _mods: el::Modifiers) -> bool { false }
    /// A scroll view whose position drives another control, such as a sticky heading.
    fn watched_scroll(&self) -> Option<&'static str> { None }
    /// Offset in design pixels. Return true only when the control needs rebuilding.
    fn scrolled(&mut self, _offset: f32) -> bool { false }
    /// Another launch of this app, with the same argument convention as the first.
    fn opened(&mut self, _args: &[String]) {}
    /// Called once when a real window is created (never in headless mode).
    fn attached(&mut self, _hwnd: HWND) {}
    /// Called whenever an [`el::native`](glaze_ui::el::native) underlay appears, resizes, or hides.
    fn underlay(&mut self, _layer: Option<crate::Underlay>) {}
    /// The width over the height the client area keeps while the window is dragged to another
    /// size, such as a video's.
    fn shape(&self) -> Option<f32> { None }
    /// Takes one worker result; the view runs afterwards.
    fn message(&mut self, message: Self::Message);
    /// Whether the window may close now. Say no to ask about unsaved work first, then call
    /// [`Window::close`].
    fn may_close(&mut self) -> bool {
        true
    }
}

type Modal = Box<dyn FnOnce(HWND)>;
enum Request {
    Minimize,
    Maximize,
    Fullscreen,
    Topmost(bool),
    Place((i32, i32, i32, i32)),
    Close,
    Title(String),
    Modal(Modal),
}

/// The window, as an app's handlers see it: what it looks like now, and requests the host
/// carries out once the handler is done.
#[derive(Default)]
pub struct Window {
    size: (f32, f32),
    scale: f32,
    maximized: bool,
    fullscreen: bool,
    topmost: bool,
    headless: bool,
    placed: Option<(i32, i32, i32, i32)>,
    focus: Option<String>,
    blur: bool,
    reveal: Option<String>,
    requests: Vec<Request>,
}
impl Window {
    /// The client area in design pixels, for views that change shape with it. The view runs
    /// again whenever it changes.
    pub fn size(&self) -> (f32, f32) {
        self.size
    }
    /// Device pixels per design pixel.
    pub fn scale(&self) -> f32 {
        self.scale
    }
    /// Whether it fills its display's work area.
    pub fn is_maximized(&self) -> bool {
        self.maximized
    }
    /// Whether it covers its whole display.
    pub fn is_fullscreen(&self) -> bool {
        self.fullscreen
    }
    /// Whether it stays above normal windows (e.g. picture-in-picture).
    pub fn is_topmost(&self) -> bool {
        self.topmost
    }
    /// Whether this run is headless (`--snap`, `--tree`, `--script`) with no live window.
    pub fn is_headless(&self) -> bool {
        self.headless
    }
    /// The window's outer frame on screen in device pixels `(x, y, w, h)`, when live.
    pub fn placed(&self) -> Option<(i32, i32, i32, i32)> {
        self.placed
    }
    /// Minimize it.
    pub fn minimize(&mut self) {
        self.requests.push(Request::Minimize);
    }
    /// Maximize or restore it.
    pub fn toggle_maximize(&mut self) {
        self.requests.push(Request::Maximize);
    }
    /// Cover the display, or go back.
    pub fn toggle_fullscreen(&mut self) {
        self.requests.push(Request::Fullscreen);
    }
    /// Keep above normal windows, or return to the normal z-order.
    pub fn set_topmost(&mut self, on: bool) {
        self.topmost = on;
        self.requests.push(Request::Topmost(on));
    }
    /// Move and resize the outer window frame in screen pixels `(x, y, w, h)`.
    pub fn place(&mut self, bounds: (i32, i32, i32, i32)) {
        self.requests.push(Request::Place(bounds));
    }
    /// Close it without asking [`Model::may_close`] again.
    pub fn close(&mut self) {
        self.requests.push(Request::Close);
    }
    /// Focus a keyed control on the next frame, e.g. when a global shortcut opens search.
    pub fn focus(&mut self, key: impl Into<String>) {
        self.focus = Some(key.into());
    }
    /// The keys went to a window of the app's own over the view: nothing in the view has them.
    pub fn blur(&mut self) {
        self.blur = true;
    }
    /// Scroll a keyed element into sight on the next frame, e.g. a tab chosen by its shortcut.
    pub fn reveal(&mut self, key: impl Into<String>) {
        self.reveal = Some(key.into());
    }
    /// What the taskbar and Alt+Tab call it.
    pub fn set_title(&mut self, title: impl Into<String>) {
        self.requests.push(Request::Title(title.into()));
    }
    /// Runs something modal with this window as its owner, such as a file dialog (Glaze's own
    /// shows in place of Windows'). It
    /// runs after the handler, outside any borrow of the app: report back through a [`Handle`].
    pub fn modal(&mut self, run: impl FnOnce(HWND) + 'static) {
        self.requests.push(Request::Modal(Box::new(run)));
    }
}

/// Reaches the app from any thread.
pub struct Handle<T> {
    sender: Sender<T>,
    waker: glaze_ui::Waker,
    busy: Arc<AtomicUsize>,
}
impl<T> Clone for Handle<T> {
    fn clone(&self) -> Self {
        Self {
            sender: self.sender.clone(),
            waker: self.waker.clone(),
            busy: self.busy.clone(),
        }
    }
}
impl<T: Send + 'static> Handle<T> {
    /// Hands `message` to [`Model::message`] and wakes the window.
    pub fn send(&self, message: T) {
        // A closed window has nobody left to tell.
        if self.sender.send(message).is_ok() {
            self.waker.wake();
        }
    }
    /// Says work is under way until the guard drops: headless runs wait for it before they
    /// draw. [`spawn`](Self::spawn) does this itself; a longer-lived worker's queued jobs carry one.
    pub fn working(&self) -> Working {
        self.busy.fetch_add(1, Ordering::AcqRel);
        Working(self.busy.clone())
    }
    /// Runs `work` on its own named thread.
    pub fn spawn(&self, name: &str, work: impl FnOnce(&Self) + Send + 'static) {
        let handle = self.clone();
        let working = self.working();
        let started = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let _working = working;
                work(&handle);
            });
        if let Err(error) = started {
            log::error!("starting {name}: {error}");
        }
    }
}

/// See [`Handle::working`].
pub struct Working(Arc<AtomicUsize>);
impl Drop for Working {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Default)]
struct Flags {
    scheme: Option<Scheme>,
    snap: Option<PathBuf>,
    tree: Option<PathBuf>,
    script: Option<PathBuf>,
    size: Option<(f32, f32)>,
    scale: Option<f32>,
    at: Duration,
    inactive: bool,
    reduced: bool,
}
impl Flags {
    /// Takes the shared flags; everything else is the app's own.
    fn parse(args: impl Iterator<Item = String>) -> Result<(Self, Vec<String>)> {
        let (mut flags, mut rest) = (Self::default(), Vec::new());
        let mut args = args.peekable();
        while let Some(arg) = args.next() {
            let mut value = || args.next().with_context(|| format!("{arg} needs a value"));
            match arg.as_str() {
                "--light" => flags.scheme = Some(Scheme::Light),
                "--dark" => flags.scheme = Some(Scheme::Dark),
                "--inactive" => flags.inactive = true,
                "--reduced" => flags.reduced = true,
                "--snap" => flags.snap = Some(value()?.into()),
                "--tree" => flags.tree = Some(value()?.into()),
                "--script" => flags.script = Some(value()?.into()),
                "--scale" => flags.scale = Some(value()?.parse()?),
                "--at" => flags.at = Duration::from_secs_f64(value()?.parse()?),
                "--size" => {
                    let value = value()?;
                    let Some((w, h)) = value.split_once('x') else {
                        bail!("--size takes WIDTHxHEIGHT, not {value}");
                    };
                    flags.size = Some((w.parse()?, h.parse()?));
                }
                "--" => {
                    rest.extend(args);
                    break;
                }
                _ => rest.push(arg),
            }
        }
        Ok((flags, rest))
    }
    fn headless(&self) -> bool {
        self.snap.is_some() || self.tree.is_some() || self.script.is_some()
    }
}

/// An app's whole `main`: logging, opt-in reports, then its window until that closes. `start`
/// makes the state from the app's own arguments.
pub fn main<M: Model>(
    process: glaze_telemetry::Process,
    options: Options,
    start: impl FnOnce(&[String], Handle<M::Message>) -> Result<M>,
) -> std::process::ExitCode {
    exit(process, || run(options, start))
}

/// [`main`] for a process that isn't one ordinary window: it makes its own
/// [`Overlay`](crate::Overlay)s and waits for their events until it is done.
pub fn overlays<T: Send + 'static>(
    process: glaze_telemetry::Process,
    body: impl FnOnce(Handle<T>, Receiver<T>) -> Result<()>,
) -> std::process::ExitCode {
    exit(process, || {
        glaze_desktop::health::watch();
        prepared(body)
    })
}

/// One quiet window of a process that has no other ([`crate::ask`]).
pub(crate) fn ask<M: Model>(options: Options, start: impl FnOnce(Handle<M::Message>) -> M) -> Result<()> {
    let flags = Flags { inactive: true, ..Flags::default() };
    prepared(|handle, inbox| window(options, &flags, start(handle), inbox, None))
}

/// A model on its first frame without a window, for tests.
#[cfg(test)]
pub(crate) fn still<M: Model>(mut model: M, scheme: Scheme, size: (f32, f32)) -> Result<Runtime<M>> {
    let theme = look::resolve(&Default::default(), &Default::default(), Some(scheme));
    let size = device(size, 1.0);
    fit(&mut model, size, 1.0);
    let mut rt = runtime(model, theme.clone(), size, 1.0, Rc::default())?;
    rt.set_background(Some(crate::parts::ground(theme.dark(), theme.color.surface)));
    rt.frame(Duration::ZERO);
    Ok(rt)
}

fn exit(process: glaze_telemetry::Process, body: impl FnOnce() -> Result<()>) -> std::process::ExitCode {
    glaze_desktop::init_logging();
    glaze_telemetry::init(process);
    match body() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            log::error!("{error:#}");
            eprintln!("{error:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run<M: Model>(
    options: Options,
    start: impl FnOnce(&[String], Handle<M::Message>) -> Result<M>,
) -> Result<()> {
    let (flags, args) = Flags::parse(std::env::args().skip(1))?;
    prepared(|handle: Handle<M::Message>, inbox| {
        let instance = if let Some(id) = options.single.filter(|_| !flags.headless()) {
            let Some(owner) = Instance::claim(id, args.iter().map(Into::into).collect())? else {
                return Ok(());
            };
            Some(owner)
        } else {
            None
        };
        if !flags.headless() {
            glaze_desktop::health::watch();
        }
        let model = start(&args, handle.clone())?;
        if flags.headless() {
            headless(options, &flags, model, &handle, &inbox)
        } else {
            window(options, &flags, model, inbox, instance)
        }
    })
}

/// Runs `body` with this thread ready for windows, and a way back to it for workers.
fn prepared<T: Send + 'static>(body: impl FnOnce(Handle<T>, Receiver<T>) -> Result<()>) -> Result<()> {
    // Glaze's own window names, as the shell, Studio and Files set them.
    let _ = glaze_ui::set_identity(glaze_ui::Identity {
        prefix: "glaze.ui",
        desktop_classes: &["glaze.wallpaper.glass"],
    });
    // SAFETY: before this thread makes a window; OLE is balanced below, after they are gone.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        OleInitialize(None)?;
    }
    let (sender, inbox) = channel();
    let handle = Handle {
        sender,
        waker: glaze_ui::waker(),
        busy: Arc::default(),
    };
    crate::when::follow();
    system::on_wait(Some(glaze_desktop::health::waiting));
    let result = body(handle, inbox);
    // SAFETY: balances the successful OleInitialize above.
    unsafe { OleUninitialize() };
    result
}

/// The app's own view over the window's surface: opaque, or thin enough to let the frost through.
fn runtime<M: Model>(
    model: M,
    theme: Theme,
    size: (u32, u32),
    scale: f32,
    frosted: Rc<Cell<bool>>,
) -> Result<Runtime<M>> {
    let view = move |model: &M| {
        let base = if frosted.get() {
            el::Paint::Theme(frost)
        } else {
            el::Paint::Theme(|t| crate::parts::ground(t.dark(), t.color.surface))
        };
        model.view().w_full().h_full().fill(base)
    };
    Runtime::new(model, view, theme, size, scale)
}

/// The surface over live frost.
fn frost(theme: &Theme) -> Rgba {
    let Some(glass) = theme.glass else {
        return crate::parts::ground(theme.dark(), theme.color.surface);
    };
    glass::wash(theme.dark(), glass.tint)
}

fn device((w, h): (f32, f32), scale: f32) -> (u32, u32) {
    ((w * scale).round() as u32, (h * scale).round() as u32)
}

/// Tells the app its window's size. Returns whether it is another one.
pub(crate) fn fit<M: Model>(model: &mut M, (w, h): (u32, u32), scale: f32) -> bool {
    let window = model.window();
    let now = ((w as f32 / scale, h as f32 / scale), scale);
    if now == (window.size, window.scale) {
        return false;
    }
    (window.size, window.scale) = now;
    model.resized();
    true
}

fn headless<M: Model>(
    options: Options,
    flags: &Flags,
    mut model: M,
    handle: &Handle<M::Message>,
    inbox: &Receiver<M::Message>,
) -> Result<()> {
    let scale = flags.scale.unwrap_or(1.0);
    let theme = look::load(flags.scheme);
    let size = device(flags.size.unwrap_or(options.size), scale);
    model.window().headless = true;
    fit(&mut model, size, scale);
    let mut rt = runtime(model, theme.clone(), size, scale, Rc::default())?;
    rt.set_background(Some(crate::parts::ground(theme.dark(), theme.color.surface)));
    rt.set_reduced_motion(flags.reduced);
    // Work a step starts lands before the next step, as it would for a patient person.
    let settle = |rt: &mut Runtime<M>| {
        let started = Instant::now();
        loop {
            // Read before draining: a worker sends first and only then stops being busy.
            let mut busy = handle.busy.load(Ordering::Acquire) > 0;
            while let Ok(message) = inbox.try_recv() {
                // A message may start another worker that replies during this frame.
                busy = true;
                rt.update_instant(|model| model.message(message));
            }
            sync_scroll(rt);
            apply_focus(rt);
            rt.frame(Duration::ZERO);
            // The frame itself may have asked for more: pictures coming into view, say.
            if !busy && handle.busy.load(Ordering::Acquire) == 0 {
                return;
            }
            if started.elapsed() > Duration::from_secs(20) {
                log::warn!("headless: background work still running after 20 s");
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    settle(&mut rt);
    if let Some(path) = &flags.script {
        let text = std::fs::read_to_string(path).with_context(|| path.display().to_string())?;
        for (at, input) in Script::parse(&text)?.0 {
            rt.frame(at.saturating_sub(rt.now()));
            rt.play(&Script(vec![(Duration::ZERO, input)]), None);
            settle(&mut rt);
        }
    }
    rt.frame(flags.at.saturating_sub(rt.now()));
    rt.frame(Duration::ZERO);
    if let Some(path) = &flags.snap {
        write_png(path, &rt.snap()?)?;
    }
    if let Some(path) = &flags.tree {
        std::fs::write(path, rt.tree_json()).with_context(|| path.display().to_string())?;
    }
    Ok(())
}

fn sync_scroll<M: Model>(rt: &mut Runtime<M>) {
    if let Some(key) = rt.state().watched_scroll()
        && let Some(offset) = rt.scroll_offset(key)
    {
        let offset = offset / rt.scale();
        if rt.touch(|model| model.scrolled(offset)) {
            rt.update_instant(|_| {});
        }
    }
}

fn apply_focus<M: Model>(rt: &mut Runtime<M>) {
    if rt.touch(|model| std::mem::take(&mut model.window().blur)) {
        rt.blur();
    }
    if let Some(key) = rt.touch(|model| model.window().focus.take()) {
        rt.focus(&key);
    }
    if let Some(key) = rt.touch(|model| model.window().reveal.take()) {
        rt.scroll_into_view(&key);
    }
}

#[test]
fn window_focus_routes_typing_to_a_new_field() -> Result<()> {
    #[derive(Default)]
    struct Search(Window, String);
    impl Model for Search {
        type Message = ();
        fn window(&mut self) -> &mut Window { &mut self.0 }
        fn message(&mut self, (): ()) {}
        fn view(&self) -> El<Self> {
            el::text_input("search").value(self.1.clone())
                .on_input(|m: &mut Self, value| m.1 = value.into())
        }
    }
    let mut rt = runtime(Search::default(), look::load(Some(Scheme::Light)), (200, 60), 1.0, Rc::default())?;
    rt.update_instant(|model| model.window().focus("search"));
    apply_focus(&mut rt);
    rt.frame(Duration::ZERO);
    rt.type_text("notes");
    rt.frame(Duration::ZERO);
    assert_eq!(rt.state().1, "notes");
    Ok(())
}

fn write_png(path: &std::path::Path, image: &glaze_ui::Image) -> Result<()> {
    std::fs::write(path, el::png(image)).with_context(|| path.display().to_string())
}

struct Host<M: Model> {
    surface: Surface,
    rt: Runtime<M>,
    glass: Glass,
    underlay: crate::underlay::Layer,
    frosted: Rc<Cell<bool>>,
    popups: Popups,
    inbox: Receiver<M::Message>,
    flags: Flags,
    started: Instant,
    frames: Option<(AnimationFrames, Instant)>,
    cursor: Cursor,
    around: Option<((i32, i32), (u32, u32))>,
    stale_look: Arc<AtomicBool>,
    /// The window moved, was shown or changed its look: the frost has to follow.
    moved: bool,
    rest: Rest,
    closed: bool,
}

/// How long one frame producer runs before it is renewed, if anything still moves.
const FRAMES: Duration = Duration::from_secs(10);

impl<M: Model> Host<M> {
    fn input(&mut self) {
        while let Some((id, event)) = next_event() {
            if id != self.surface.id() {
                if let Some(event) = self.popups.input(id, event) {
                    self.rt.handle(&event);
                }
                continue;
            }
            if let Event::Move(_)
            | Event::Press(..)
            | Event::Release(..)
            | Event::DoubleClick(..)
            | Event::Wheel(..) = event
            {
                self.rt.set_modifiers(system::modifiers());
            }
            if matches!(event, Event::Key(_) | Event::KeyUp(_) | Event::Wheel(..) | Event::Deactivated)
                && self.rt.touch(|model| model.shortcut(&event, system::modifiers()))
            {
                self.rt.update_instant(|_| {});
                continue;
            }
            match event {
                Event::Close => {
                    self.rt.update(|model| {
                        if model.may_close() {
                            model.window().close();
                        }
                    });
                }
                Event::Frame => {}
                Event::Resized(..) => self.moved = true,
                Event::DpiChanged(dpi) => {
                    self.rt.set_scale(dpi as f32 / 96.0);
                    self.moved = true;
                }
                Event::Key(vk) => self.rt.key_with(vk, system::modifiers()),
                Event::SettingChanged => self.stale_look.store(true, Ordering::Release),
                Event::VisibilityChanged => self.moved = true,
                Event::Invoke(hit) => match self.surface.take_accessibility_action(hit) {
                    Some(action) => {
                        self.rt.accessibility_action(hit, &action);
                    }
                    None => self.rt.handle(&event),
                },
                event => {
                    // Activation can put other windows between ours and its frost.
                    self.moved |= matches!(event, Event::Activated);
                    self.rt.handle(&event);
                }
            }
        }
        // A minimize sends a zero-size WM_SIZE, which doesn't generate a Resized event.
        // SAFETY: a query of our own live window.
        let visible = self.surface.is_visible() && !unsafe { IsIconic(self.surface.hwnd()) }.as_bool();
        self.moved |= visibility(&mut self.rt, visible);
        while let Ok(message) = self.inbox.try_recv() {
            self.rt.update(|model| model.message(message));
        }
    }

    fn reload_look(&mut self) {
        if self.stale_look.swap(false, Ordering::AcqRel) {
            crate::when::follow();
            let theme = look::load(self.flags.scheme);
            let reduced = self.flags.reduced || el::reduced_motion();
            self.rt.set_reduced_motion(reduced);
            self.dress(&theme);
            self.rt.set_theme(theme);
            self.moved = true;
        }
    }

    fn dress(&self, theme: &Theme) {
        self.surface.set_background(crate::parts::ground(theme.dark(), theme.color.surface));
        self.surface.set_frame(theme.dark(), theme.color.surface);
    }

    /// Lays out and shows one frame. Returns modal work to run once nothing is borrowed.
    fn frame(&mut self) -> Result<Vec<Modal>> {
        self.reload_look();
        if std::mem::take(&mut self.moved) {
            let theme = self.rt.theme().clone();
            let keep_layered = !self.rt.natives().is_empty();
            let frosted = self.glass.prepare(&mut self.surface, theme.glass, self.underlay.hwnd(), keep_layered);
            self.underlay.restack(self.surface.hwnd());
            let size = self.surface.client_size();
            if size.0 > 0 && size.1 > 0 {
                self.rt.resize(size);
            }
            if self.frosted.replace(frosted) != frosted {
                self.rt.update_instant(|_| {});
            }
            self.rt
                .set_background((!frosted && !self.glass.on()).then_some(crate::parts::ground(theme.dark(), theme.color.surface)));
            let (maximized, fullscreen) =
                (self.surface.is_maximized(), self.surface.is_fullscreen());
            let placed = self.surface.placed();
            let (size, scale) = (self.rt.size(), self.rt.scale());
            let changed = self.rt.touch(|model| {
                let resized = fit(model, size, scale);
                let window = model.window();
                let covers = (maximized, fullscreen) != (window.maximized, window.fullscreen);
                (window.maximized, window.fullscreen, window.placed) = (maximized, fullscreen, placed);
                resized || covers
            });
            if changed {
                self.rt.update_instant(|_| {});
            }
            // Even an unchanged list goes out again: the canvas may be new or have moved.
            self.show()?;
        }
        let corner = native::origin(self.surface.hwnd());
        if self.around != Some((corner, self.rt.size())) {
            self.around = Some((corner, self.rt.size()));
            self.rt
                .set_screen(Some(el::screen_around(corner, self.rt.size())));
        }
        sync_scroll(&mut self.rt);
        apply_focus(&mut self.rt);
        // The focused field's native editor follows focus, and takes back a refused value after.
        self.rt.sync_text_input(&self.surface);
        if self
            .rt
            .frame(self.started.elapsed().saturating_sub(self.rt.now()))
        {
            self.show()?;
            self.popups.sync(&mut self.rt, corner)?;
        }
        native::keep_shape(self.rt.touch(|model| model.shape()));
        self.rt.sync_text_input(&self.surface);
        let cursor = self.rt.cursor();
        if cursor != self.cursor {
            self.surface.set_cursor(cursor);
            self.cursor = cursor;
        }
        if !self.rt.animating() {
            self.frames = None;
        } else if self
            .frames
            .as_ref()
            .is_none_or(|(_, since)| since.elapsed() >= FRAMES)
        {
            self.frames = Some((self.surface.animation_frames(FRAMES), Instant::now()));
        }
        if self.rest.due() {
            self.glass.rest(&mut self.surface);
        }
        let next = self.rt.wake_at().map(|at| self.started + at);
        system::wake_at(next.into_iter().chain(self.rest.at()).min());
        Ok(self.requests())
    }

    /// Puts the frame on the screen, and what lies under its hole with it. The window is drawn
    /// first, which takes a while, and only then does the other one move: right after each other,
    /// both reach the screen at once. One that wasn't there yet comes first, so nothing shines
    /// through the hole.
    fn show(&mut self) -> Result<()> {
        self.sync_canvas()?;
        if self.underlay.hwnd().is_none() {
            self.sync_underlay()?;
            return self.present();
        }
        self.present()?;
        self.sync_underlay()
    }

    /// Switches the alpha canvas on while an `el::native` hole is visible, so that `Op::Hole`
    /// punches cleanly through.
    fn sync_canvas(&mut self) -> Result<()> {
        let hwnd = self.surface.hwnd();
        // SAFETY: read-only visibility query on our own live window.
        let shown = self.surface.is_visible() && !unsafe { IsIconic(hwnd) }.as_bool();
        let hole = self.rt.natives().into_iter().next().map(|(_, rect)| rect);
        let want_layered = self.frosted.get() || (hole.is_some() && shown);
        // As in `Glass::prepare`: a window that is away keeps its canvas.
        if shown && want_layered != self.glass.on() {
            self.glass.set(&mut self.surface, want_layered);
            let theme = self.rt.theme().clone();
            self.rt
                .set_background((!want_layered).then_some(crate::parts::ground(theme.dark(), theme.color.surface)));
            let size = self.surface.client_size();
            if size.0 > 0 && size.1 > 0 {
                self.rt.resize(size);
                let scale = self.rt.scale();
                if self.rt.touch(|model| fit(model, size, scale)) {
                    self.rt.update_instant(|_| {});
                }
                self.rt.frame(Duration::ZERO);
            }
        }
        Ok(())
    }

    /// Places the native window under the hole, if there is one.
    fn sync_underlay(&mut self) -> Result<()> {
        let hwnd = self.surface.hwnd();
        // SAFETY: read-only visibility query on our own live window.
        let shown = self.surface.is_visible() && !unsafe { IsIconic(hwnd) }.as_bool();
        let hole = self.rt.natives().into_iter().next().map(|(_, rect)| rect);
        let origin = native::origin(hwnd);
        let window = self.surface.client_size();
        let radius = glaze_ui::app_window::corner_radius(hwnd);
        if let Some(next) = self.underlay.sync(hwnd, origin, window, radius, shown, hole)? {
            self.rt.touch(|model| model.underlay(next));
        }
        Ok(())
    }

    fn present(&mut self) -> Result<()> {
        self.rest.drawn();
        self.surface.set_chrome(&chrome(&self.rt));
        if self.rt.size() != self.surface.client_size() && self.surface.client_size() == (0, 0) {
            return Ok(()); // minimized
        }
        if !self.glass.on() {
            let origin = self.surface.origin();
            self.rt.present(&mut self.surface, origin)?;
            return Ok(());
        }
        let size = self.rt.size();
        let glass = &mut self.glass;
        self.rt
            .present_with(&mut self.surface, |surface, ui, list| {
                glass.present(surface, ui, list, size)
            })?;
        Ok(())
    }

    fn requests(&mut self) -> Vec<Modal> {
        let requests = self
            .rt
            .touch(|model| std::mem::take(&mut model.window().requests));
        let mut modal = Vec::new();
        for request in requests {
            match request {
                Request::Minimize => self.surface.minimize(),
                Request::Maximize => self.surface.toggle_maximize(),
                Request::Fullscreen => self.surface.toggle_fullscreen(),
                Request::Topmost(on) => {
                    self.underlay.set_topmost(self.surface.hwnd(), on);
                    self.moved = true;
                }
                Request::Place(bounds) => {
                    self.surface.place(bounds);
                    self.moved = true;
                }
                Request::Close => self.closed = true,
                Request::Title(title) => {
                    let title = windows::core::HSTRING::from(title);
                    // SAFETY: our own window and a string alive through the call.
                    let _ = unsafe { SetWindowTextW(self.surface.hwnd(), &title) };
                }
                Request::Modal(run) => modal.push(run),
            }
        }
        modal
    }
}

/// Where Windows drags, minimizes, maximizes (with its snap layouts) and closes the window.
fn chrome<M: Model>(rt: &Runtime<M>) -> Vec<(Rect, Chrome)> {
    [
        (crate::parts::CAPTION, Chrome::Caption),
        (crate::parts::MINIMIZE, Chrome::Minimize),
        (crate::parts::MAXIMIZE, Chrome::Maximize),
        (crate::parts::CLOSE, Chrome::Close),
    ]
    .into_iter()
    .filter_map(|(key, part)| rt.find(key).map(|rect| (rect, part)))
    .collect()
}

fn visibility<M: Model>(rt: &mut Runtime<M>, visible: bool) -> bool {
    if visible == rt.visible() {
        return false;
    }
    rt.set_visible(visible);
    rt.update_instant(|m| m.shown(visible));
    true
}

/// Every app is dragged by its title band, whatever fills it and whatever its page takes.
#[test]
fn a_title_band_drags_the_window_between_its_controls() -> Result<()> {
    use crate::parts::{self, TitleBar};
    use glaze_ui::{Point, el::Axis};
    #[derive(Default)]
    struct Probe(Window, usize);
    impl Model for Probe {
        type Message = ();
        fn window(&mut self) -> &mut Window { &mut self.0 }
        fn view(&self) -> El<Self> {
            let tabs = (0..self.1).map(|i| el::row().key(format!("tab/{i}")).w(160.0).h(32.0).on_press(|_: &mut Self| {}));
            let strip = el::row().w_full().h(40.0).scroll(Axis::Horizontal).children(tabs);
            let title = TitleBar::new("").strip(strip).trailing(parts::tool(crate::icons::SIDEBAR, "Side", |_: &mut Self| {}));
            parts::page(&self.0, title, el::el()).on_drop_files(|_: &mut Self, _| {})
        }
        fn message(&mut self, (): ()) {}
    }
    for tabs in [1, 20] {
        let rt = still(Probe(Window::default(), tabs), Scheme::Dark, (800.0, 500.0))?;
        let (band, _) = chrome(&rt)[0];
        let dragged = |x: f32| {
            let p = Point::new(x, band.top + band.height() / 2.0);
            !rt.list().hits.iter().any(|h| h.grabs && h.contains(p))
        };
        assert!(!dragged(60.0), "a tab takes its own presses");
        let free = (0..band.width() as usize).filter(|x| dragged(*x as f32)).count();
        assert!(free > if tabs == 1 { 300 } else { 30 }, "{tabs} tabs leave {free} px to drag by");
    }
    // Floating over a video or a picture that takes the pointer everywhere.
    #[derive(Default)]
    struct Floating(Window);
    impl Model for Floating {
        type Message = ();
        fn window(&mut self) -> &mut Window { &mut self.0 }
        fn view(&self) -> El<Self> {
            let title = TitleBar::new("Film").leading(parts::tool(crate::icons::SIDEBAR, "Side", |_: &mut Self| {}));
            let title = title.build(false).absolute(0.0, 0.0).w(800.0).on_pointer(|_: &mut Self, _, _| false);
            el::el().on_pointer(|_: &mut Self, _, _| false).child(title)
        }
        fn message(&mut self, (): ()) {}
    }
    let rt = still(Floating::default(), Scheme::Dark, (800.0, 500.0))?;
    let (band, _) = chrome(&rt)[0];
    let taken = |x: f32| rt.list().hits.iter().any(|h| h.grabs && h.contains(Point::new(x, band.top + band.height() / 2.0)));
    assert!(taken(25.0) && !taken(400.0));
    Ok(())
}

#[test]
fn visibility_only_notifies_on_transitions() -> Result<()> {
    #[derive(Default)]
    struct Probe(Window, Vec<bool>);
    impl Model for Probe {
        type Message = ();
        fn window(&mut self) -> &mut Window { &mut self.0 }
        fn view(&self) -> El<Self> { el::el() }
        fn message(&mut self, (): ()) {}
        fn shown(&mut self, visible: bool) { self.1.push(visible); }
    }
    let mut rt = runtime(Probe::default(), look::load(Some(Scheme::Light)), (100, 100), 1.0, Rc::default())?;
    for visible in [true, false, false, true, true] {
        visibility(&mut rt, visible);
    }
    assert_eq!(rt.state().1, [false, true]);
    Ok(())
}

fn window<M: Model>(
    options: Options,
    flags: &Flags,
    mut model: M,
    inbox: Receiver<M::Message>,
    mut instance: Option<Instance>,
) -> Result<()> {
    let surface = Surface::new(Kind::App { min: options.min }, options.title, Role::Window)?;
    let hwnd = surface.hwnd();
    let theme = look::load(flags.scheme);
    // The display the pointer is on is the one the person is looking at.
    let mut pointer = windows::Win32::Foundation::POINT::default();
    // SAFETY: a query into a local.
    let _ = unsafe { GetCursorPos(&mut pointer) };
    let work = glaze_ui::screen_at(pointer.x, pointer.y).work;
    surface.place((work.0, work.1, 100, 100));
    let scale = flags.scale.unwrap_or_else(|| surface.scale());
    let (w, h) = device(flags.size.unwrap_or(options.size), scale);
    let (room_w, room_h) = (work.2 - work.0, work.3 - work.1);
    let (w, h) = ((w as i32).min(room_w), (h as i32).min(room_h));
    surface.place((
        work.0 + (room_w - w) / 2,
        work.1 + (room_h - h) / 2,
        w,
        h,
    ));
    native::set_icon(hwnd, scale);
    let frosted: Rc<Cell<bool>> = Rc::default();
    model.window().placed = surface.placed();
    fit(&mut model, surface.client_size(), scale);
    model.attached(hwnd);
    let mut rt = runtime(model, theme.clone(), surface.client_size(), scale, frosted.clone())?;
    rt.set_background(Some(crate::parts::ground(theme.dark(), theme.color.surface)));
    rt.set_clipboard(el::SystemClipboard);
    let glass = Glass::new(&surface)?;
    let stale_look = Arc::new(AtomicBool::new(false));
    let waker = glaze_ui::waker();
    let _watches = look::files()
        .filter_map(|path| {
            let (stale, waker) = (stale_look.clone(), waker.clone());
            FileWatch::new(&path, move || {
                stale.store(true, Ordering::Release);
                waker.wake();
            })
            .inspect_err(|error| log::warn!("watching {}: {error:#}", path.display()))
            .ok()
        })
        .collect::<Vec<_>>();
    surface.set_glass(None);
    let mut host = Host {
        surface,
        rt,
        glass,
        underlay: crate::underlay::Layer::default(),
        frosted,
        popups: Popups::default(),
        inbox,
        flags: Flags {
            scheme: flags.scheme,
            reduced: flags.reduced,
            ..Flags::default()
        },
        started: Instant::now(),
        frames: None,
        cursor: Cursor::Arrow,
        around: None,
        stale_look,
        moved: true,
        rest: Rest::default(),
        closed: false,
    };
    host.dress(&theme);
    host.rt
        .set_reduced_motion(flags.reduced || el::reduced_motion());
    // The first frame is drawn while hidden, so the window appears finished.
    let mut modal = host.frame()?;
    if flags.inactive {
        host.surface.set_no_activate(true);
        host.surface.show();
    } else {
        host.surface.show_active(false);
    }
    host.moved = true;
    let host = Rc::new(RefCell::new(host));
    let weak = Rc::downgrade(&host);
    native::on_moved(
        hwnd,
        Some(Box::new(move || {
            // Our own calls move the window too, while the host is borrowed: the frame that made
            // them finishes the work.
            let Some(host) = weak.upgrade() else { return };
            let Ok(mut host) = host.try_borrow_mut() else {
                return;
            };
            let below = host.underlay.hwnd();
            let host = &mut *host;
            if host.glass.follow_move(&host.surface, below) {
                host.underlay.follow_move(hwnd, native::origin(hwnd));
                return;
            }
            host.underlay.follow_move(hwnd, native::origin(hwnd));
            host.moved = true;
            host.input();
            if let Err(error) = host.frame() {
                log::warn!("drawing while resizing: {error:#}");
            }
        })),
    );
    loop {
        for run in modal.drain(..) {
            glaze_desktop::file_dialogs::own(|| run(hwnd));
        }
        {
            let mut host = host.borrow_mut();
            host.input();
            while let Some(args) = instance.as_mut().and_then(Instance::next_args) {
                let args: Vec<_> = args.into_iter().map(|s| s.to_string_lossy().into_owned()).collect();
                host.rt.update(|m| m.opened(&args));
                // SAFETY: restore only if minimized, preserving an already maximized window.
                unsafe {
                    if IsIconic(hwnd).as_bool() {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                    } else if !host.surface.is_visible() {
                        let _ = ShowWindow(hwnd, SW_SHOW);
                    }
                    let _ = SetForegroundWindow(hwnd);
                }
                host.moved = true;
            }
            modal = host.frame()?;
            if host.closed {
                break;
            }
        }
        if modal.is_empty() {
            system::wait();
        }
    }
    native::on_moved(hwnd, None);
    Ok(())
}
