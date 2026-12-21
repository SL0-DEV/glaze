//! Native flyuts (docs/bars.md, "Flyouts"): calendar, quick settings, Wi-Fi, mixer,
//! notification center, launcher, power, tray overflow and language, each a panel drawn with
//! `glaze-ui` in one reused popup window, with engine glass under it (crate::glass).
//!
//! - **The seam.** The bars call [`open`] for every panel-opening click; the request is queued
//!   and [`Flyouts::process`] opens it in the same loop pass (content on screen in ms; data
//!   follows from provider lanes). Win, Win+N and Win+A come through `glaze_bars::flyouts::
//!   winkey` and open the launcher, notifications and quick settings.
//! - **One at a time, never overlapping.** Opening another replaces it; the same one again
//!   closes it. It closes on Escape, on a click elsewhere (deactivation), and when an action
//!   hands over to Windows.
//! - **Motion** uses the configured reveal on a shared ticker armed only while it moves.
//!   Once settled nothing redraws until its data changes.
//! - **Providers** run on lanes (`glaze_bars::flyouts::Lane`) started on first use and
//!   dropped a few seconds after the flyout closes; nothing polls while closed.

mod calc;
pub(crate) mod calendar;
mod controls;
mod dismiss;
mod filter;
pub(crate) mod kit;
mod language;
mod launcher;
pub mod look;
mod menu_hold;
mod mixer;
pub(crate) mod notifications;
mod plugin_panel;
mod power;
mod quick;
mod settings_pages;
mod slider;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod glass_live;
mod toggles;
mod tray;
mod wifi;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use anyhow::Result;
use glaze_bars::actions::Topic;
use glaze_bars::audio::Audio;
use glaze_bars::flyouts::index::Builder;
use glaze_bars::flyouts::mixer::MixerLane;
use glaze_bars::flyouts::quick::QuickLane;
use glaze_bars::flyouts::wifi::WifiLane;
use glaze_bars::flyouts::winkey::{self, WinKey};
use glaze_bars::flyouts::{self as providers, Done, Lane, Watched};
use glaze_bars::wake::{Msg, Waker};
use glaze_desktop::Monitor;
use glaze_ui::{
    Button, Event, Glass, HitId, Image, Kind as SurfaceKind, Rect, Role, Surface, SurfaceId,
    TextField, Ticker, Ui, focus,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_NEXT, VK_PRIOR,
    VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetForegroundWindow, GetWindowRect};

use self::kit::Kit;
use self::look::Look;
use crate::bars::Bars;

/// What a bar click (or a Windows key shortcut) opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Integration(glaze_integrations::Provider),
    AppActions,
    Calendar,
    Quick,
    Wifi,
    Mixer,
    Notifications,
    Launcher,
    Power,
    TrayOverflow,
    Language,
    /// A component plugin's panel, by its `bars::plugin_modules::panel_number`.
    Plugin(u16),
}

/// A request from the bars, handled by [`Flyouts::process`] in the same loop pass.
struct Request {
    kind: Kind,
    anchor: Rect,
    monitor: Monitor,
    /// When it was asked for.
    at: Instant,
}

thread_local! {
    static REQUESTS: RefCell<Vec<Request>> = const { RefCell::new(Vec::new()) };
}

/// Opens flyout `kind` for `anchor_rect` (the clicked module, in physical **screen** pixels) on
/// `monitor`, or closes it when it is the one open. The bars' only entry point.
pub fn open(kind: Kind, anchor_rect: Rect, monitor: &Monitor) {
    // SAFETY: plain queries of this thread's last message time and the tick count.
    let since_input = unsafe {
        windows::Win32::System::SystemInformation::GetTickCount()
            .wrapping_sub(windows::Win32::UI::WindowsAndMessaging::GetMessageTime() as u32)
    };
    log::debug!("flyouts: {kind:?} asked for {since_input} ms after its input");
    REQUESTS.with_borrow_mut(|r| {
        r.push(Request {
            kind,
            anchor: anchor_rect,
            monitor: monitor.clone(),
            at: Instant::now(),
        })
    });
}

/// What a panel's input came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    None,
    /// Its state changed: draw it again.
    Redraw,
    /// It is done (an action handed over, or a choice was made).
    Close,
    /// Another flyout replaces it (quick settings' chevrons).
    Switch(Kind),
    Menu,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanelCommand {
    PinLauncher(glaze_bars::config::Pinned),
    UnpinLauncher(String),
    PinDock(glaze_bars::config::Pinned),
    OpenItem(Box<glaze_bars::flyouts::index::App>),
    RunAsAdmin(String),
    OpenLocation(String),
    CopyText(String),
    SelectAudioOutput(String),
    OpenSoundSettings,
    WifiDisconnect,
    WifiConnect(String),
    WifiPrompt,
    WifiSettings,
    MuteNotificationApp(String),
    UnmuteNotificationApp(String),
}

/// A provider's answer, from a lane.
pub enum Reply {
    Quick(u64, glaze_bars::flyouts::quick::Quick),
    QuickControl(controls::State, Option<String>),
    /// Do not disturb as Windows reports it, and why a change failed (`toggles::dnd`).
    Dnd(Option<bool>, Option<String>),
    Mixer(u64, glaze_bars::flyouts::mixer::MixerState),
    Outputs(Vec<glaze_bars::flyouts::mixer::Device>),
    Wifi(glaze_bars::flyouts::wifi::WifiState),
    NotificationIcons(Vec<(String, Option<String>)>),
    NotificationAccess(Result<(), String>),
    Apps(Vec<glaze_bars::flyouts::index::App>),
    Files(Vec<glaze_bars::flyouts::index::RecentFile>),
    IndexedFiles {
        query: String,
        hits: Option<Vec<glaze_index::Hit>>,
    },
    Clipboard(glaze_bars::flyouts::clipboard::History),
    /// An action failed; the panel shows why.
    Failed(String),
    /// An action finished; the panel reads its state again.
    Done,
}

/// One panel's behaviour; the controller owns the window, motion and input routing.
pub trait Panel {
    fn swipe(&mut self, _id: HitId, _dx: f32, _cx: &mut Cx) -> Effect {
        Effect::None
    }
    fn menu(&mut self) -> Vec<glaze_ui::Entry<PanelCommand>> {
        vec![]
    }
    fn command(&mut self, _command: PanelCommand, _cx: &mut Cx) -> Effect {
        Effect::None
    }
    fn middle(&mut self, _id: HitId, _cx: &mut Cx) -> Effect {
        Effect::None
    }
    fn double(&mut self, _id: HitId, _cx: &mut Cx) -> Effect {
        Effect::None
    }
    /// Width in design pixels.
    fn width(&self) -> f32;
    /// Lays out the content into `kit` (its body is added by the controller).
    fn view(&self, kit: &mut Kit);
    /// A click on (or Enter/Space at) hit `id`.
    fn activate(&mut self, id: HitId, cx: &mut Cx) -> Effect;
    /// A right click on hit `id`.
    fn context(&mut self, _id: HitId, _cx: &mut Cx) -> Effect {
        Effect::None
    }
    /// The callback process, before a tray context click is sent asynchronously.
    fn context_owner(&self, _id: HitId) -> Option<u32> {
        None
    }
    /// The window is on screen: slow set-up that can follow a frame later (a COM endpoint, a
    /// registry walk, icons) goes here instead of in its constructor. Whether it changed.
    fn opened(&mut self, _cx: &mut Cx) -> bool {
        false
    }
    /// Follows state the shell already holds (the bars' tray), on every loop pass while open;
    /// whether it changed.
    fn refresh(&mut self, _cx: &mut Cx) -> bool {
        false
    }
    /// Current model value for relative input, including changes since the last draw.
    fn slider_current(&self, _id: HitId) -> Option<f32> {
        None
    }
    /// Slider `id` at `value` (0..=1); `done` when the drag ends.
    fn slide(&mut self, _id: HitId, _value: f32, _done: bool, _cx: &mut Cx) -> Effect {
        Effect::None
    }
    /// The wheel over hit `id` (or the body): lists scroll.
    fn wheel(&mut self, _id: Option<HitId>, _delta: i16, _cx: &mut Cx) -> Effect {
        Effect::None
    }
    /// A provider answered; whether the panel changed.
    fn reply(&mut self, _reply: &Reply, _cx: &mut Cx) -> bool {
        false
    }
    /// A worker said something changed (the mixer's sessions, Wi-Fi scan results, the volume).
    fn changed(&mut self, _msg: &Msg, _cx: &mut Cx) -> bool {
        false
    }
    /// A key the panel wants before the controller's own (the launcher's).
    fn key(&mut self, _key: u16, _cx: &mut Cx) -> Option<Effect> {
        None
    }
    /// Time passed: whether it changed, and when to call again.
    fn tick(&mut self, _now: Instant, _cx: &mut Cx) -> (bool, Option<Instant>) {
        (false, None)
    }
    /// The panel's text field, which the surface feeds IME and keys.
    fn field(&self) -> Option<&TextField> {
        None
    }
    fn text_changed(&mut self, _cx: &mut Cx) -> Effect {
        Effect::None
    }
    fn submit(&mut self, _cx: &mut Cx) -> Effect {
        Effect::None
    }
    /// The selected result whose actions Ctrl+Enter should open.
    fn action_target(&self) -> Option<HitId> {
        None
    }
}

/// What panels reach while handling input: providers, the bars' tray, images, the look.
pub struct Cx<'a> {
    pub lanes: &'a mut Lanes,
    pub bars: &'a mut Bars,
    pub images: &'a mut Images,
    pub ui: &'a Ui,
    pub look: &'a Look,
    /// The hit being activated, in screen px (where tray clicks anchor their menus).
    pub hit: Rect,
    /// Device pixels per design pixel on the flyout's monitor.
    pub scale: f32,
}

impl Cx<'_> {
    /// A cached app/notification icon, decoded on first use.
    pub fn image(&mut self, path: Option<&str>) -> Option<Arc<Image>> {
        self.images.get(self.ui, path?)
    }
}

/// Decoded icons of the open flyout, dropped when it closes.
#[derive(Default)]
pub struct Images(HashMap<String, Option<Arc<Image>>>);

impl Images {
    fn get(&mut self, ui: &Ui, path: &str) -> Option<Arc<Image>> {
        if self.0.len() > 256 {
            self.0.clear();
        }
        self.0
            .entry(path.to_owned())
            .or_insert_with(|| {
                Image::load(ui, std::path::Path::new(path))
                    .inspect_err(|e| log::debug!("flyouts: icon {path}: {e:#}"))
                    .ok()
                    .map(Arc::new)
            })
            .clone()
    }
}

/// The providers' lanes, started on first use, and the endpoint volume while it is shown.
pub struct Lanes {
    pub waker: Waker,
    replies: Sender<Reply>,
    icons: PathBuf,
    quick: Option<Lane<QuickLane>>,
    mixer: Option<Lane<MixerLane>>,
    wifi: Option<Lane<WifiLane>>,
    apps: Option<Lane<Builder>>,
    clipboard: Option<Lane<glaze_bars::flyouts::clipboard::ClipboardLane>>,
    /// The default output's volume (quick settings and the mixer), with change notifications.
    pub audio: Option<Audio>,
}

/// Wakes the UI loop after a lane queued a reply (the message itself is ignored).
const POKE: Msg = Msg::Flyout(Done::Changed(Watched::Core(Topic::Apps)));

impl Lanes {
    fn run<S: 'static>(
        slot: &mut Option<Lane<S>>,
        name: &str,
        init: impl FnOnce() -> S + Send + 'static,
        tx: &Sender<Reply>,
        waker: &Waker,
        job: impl FnOnce(&mut S) -> Reply + Send + 'static,
    ) {
        let (tx, waker) = (tx.clone(), waker.clone());
        providers::on_lane(slot, name, init, move |state| {
            if tx.send(job(state)).is_ok() {
                waker.send(POKE);
            }
        });
    }

    pub fn quick(&mut self, job: impl FnOnce(&mut QuickLane) -> Reply + Send + 'static) {
        Self::run(
            &mut self.quick,
            "quick",
            QuickLane::new,
            &self.replies,
            &self.waker,
            job,
        );
    }

    pub fn mixer(&mut self, job: impl FnOnce(&mut MixerLane) -> Reply + Send + 'static) {
        let (waker, icons) = (self.waker.clone(), self.icons.clone());
        let init = move || MixerLane::new(waker, icons);
        Self::run(
            &mut self.mixer,
            "mixer",
            init,
            &self.replies,
            &self.waker,
            job,
        );
    }

    pub fn wifi(&mut self, job: impl FnOnce(&mut WifiLane) -> Reply + Send + 'static) {
        let waker = self.waker.clone();
        let init = move || WifiLane::new(waker);
        Self::run(
            &mut self.wifi,
            "wifi",
            init,
            &self.replies,
            &self.waker,
            job,
        );
    }

    pub fn apps(&mut self, job: impl FnOnce(&mut Builder) -> Reply + Send + 'static) {
        let icons = self.icons.clone();
        let init = move || Builder::new(icons);
        Self::run(
            &mut self.apps,
            "apps",
            init,
            &self.replies,
            &self.waker,
            job,
        );
    }

    /// Resolve toast logos on the existing STA icon lane, without another toast subscription.
    pub fn notification_icons(&mut self, ids: Vec<String>) {
        let dir = self.icons.clone();
        self.apps(move |_| {
            let resolver = glaze_bars::icons::AppIconResolver::new();
            Reply::NotificationIcons(
                ids.into_iter()
                    .map(|id| {
                        let path = resolver.icon(&id, &dir);
                        (id, path)
                    })
                    .collect(),
            )
        });
    }

    /// The default output's volume, watched while a flyout shows it.
    pub fn clipboard(
        &mut self,
        job: impl FnOnce(&mut glaze_bars::flyouts::clipboard::ClipboardLane) -> Reply + Send + 'static,
    ) {
        Self::run(
            &mut self.clipboard,
            "clipboard",
            glaze_bars::flyouts::clipboard::ClipboardLane::new,
            &self.replies,
            &self.waker,
            job,
        );
    }

    pub fn audio(&mut self) -> Option<&Audio> {
        if self.audio.is_none() {
            self.audio = Audio::new(self.waker.clone());
        }
        self.audio.as_ref()
    }

    /// Ends every lane and the volume watch (a few seconds after the flyout closed).
    fn release(&mut self) {
        self.quick = None;
        self.mixer = None;
        self.wifi = None;
        self.apps = None;
        self.clipboard = None;
        self.audio = None;
    }
}

/// How long lanes outlive their flyout (reopening within it reuses their state).
const LINGER: Duration = Duration::from_secs(5);
/// Only the asynchronous wallpaper overlay needs time for a first glass frame.
const GLASS_DELAY: Duration = Duration::from_millis(90);
/// Snappy spring used when the launcher opens under the default motion settings.
const LAUNCHER_OPEN_SPRING: glaze_ui::Spring = glaze_ui::Spring::apple(0.24, 0.14);
/// Initial scale of the launcher as it pops into view.
const LAUNCHER_START_SCALE: f32 = 0.93;
/// Vertical lift distance (design px) of the launcher as it rises into place.
const LAUNCHER_LIFT: f32 = 22.0;
/// Fast fade-in for the launcher so icons and text are sharp well before the spring settles.
const LAUNCHER_FADE_IN_MS: f32 = 110.0;
/// Short exit transition when dismissing the launcher.
const LAUNCHER_CLOSE_MS: f32 = 115.0;
const LAUNCHER_CLOSE_SCALE: f32 = 0.94;
const LAUNCHER_CLOSE_DROP: f32 = 12.0;

#[derive(Clone, Copy)]
struct Opening {
    progress: glaze_ui::transition::Transition,
    /// Separate fast fade-in for the launcher so opacity finishes ahead of the spring settle.
    fade: Option<glaze_ui::transition::Transition>,
    overlay: bool,
    launcher_pop: bool,
}

impl Opening {
    fn new(
        timing: glaze_ui::transition::Timing,
        glass: bool,
        synchronous: bool,
        now: Instant,
    ) -> Option<Self> {
        let overlay = glass && !synchronous;
        let delay = if overlay { GLASS_DELAY } else { Duration::ZERO };
        timing.enabled.then(|| Self {
            progress: timing.start(0.0, 1.0, now + delay),
            fade: None,
            overlay,
            launcher_pop: false,
        })
    }

    /// Resolves the opening transition for `kind`: the launcher gets a snappy spring pop + rise
    /// + fast fade under the default Slide style when native/opaque rendering is active.
    fn for_kind(
        kind: Kind,
        timing: glaze_ui::transition::Timing,
        style: glaze_bars::style::MotionStyle,
        glass: bool,
        synchronous: bool,
        now: Instant,
    ) -> Option<Self> {
        let overlay = glass && !synchronous;
        if kind == Kind::Launcher
            && timing.enabled
            && !overlay
            && style == glaze_bars::style::MotionStyle::Slide
        {
            let motion = if timing.easing == glaze_ui::transition::Easing::Spring(glaze_ui::Spring::DEFAULT) {
                glaze_ui::transition::Timing::new(
                    true,
                    240.0,
                    glaze_ui::transition::Easing::Spring(LAUNCHER_OPEN_SPRING),
                )
            } else {
                timing
            };
            let fade = glaze_ui::transition::Timing::new(
                true,
                LAUNCHER_FADE_IN_MS,
                glaze_ui::transition::Easing::Bezier([0.0, 0.0, 0.2, 1.0]),
            )
            .start(0.0, 1.0, now);
            return Some(Self {
                progress: motion.start(0.0, 1.0, now),
                fade: Some(fade),
                overlay: false,
                launcher_pop: true,
            });
        }
        Self::new(timing, glass, synchronous, now)
    }

    fn offset(self, now: Instant, scale: f32, below: bool) -> i32 {
        // A native frost moves with the HWND. Moving the asynchronous overlay
        // would restart its capture on every frame and make the glass blink.
        if self.overlay {
            return 0;
        }
        if self.launcher_pop {
            let distance = (1.0 - self.progress.value(now)) * LAUNCHER_LIFT * scale;
            return distance.round() as i32;
        }
        let distance = (1.0 - self.progress.value(now)) * 12.0 * scale;
        (if below { -distance } else { distance }).round() as i32
    }

    fn scale(self, now: Instant) -> f32 {
        if !self.launcher_pop {
            return 1.0;
        }
        let p = self.progress.value(now).clamp(0.0, 1.0);
        LAUNCHER_START_SCALE + (1.0 - LAUNCHER_START_SCALE) * p
    }

    fn alpha(self, now: Instant) -> f32 {
        if self.launcher_pop {
            return self
                .fade
                .map_or_else(|| self.progress.value(now), |f| f.value(now))
                .clamp(0.0, 1.0);
        }
        let p = self.progress.value(now);
        if self.overlay {
            p.clamp(0.0, 1.0)
        } else {
            (0.16 + p * 0.84).clamp(0.0, 1.0)
        }
    }

    fn done(self, now: Instant) -> bool {
        self.progress.done(now) && self.fade.is_none_or(|f| f.done(now))
    }
}

/// Short click-through exit transition played after the launcher closes and hands focus back.
struct Closing {
    origin: (i32, i32),
    size: (u32, u32),
    progress: glaze_ui::transition::Transition,
    snapshot: glaze_ui::reveal::Snapshot,
    from_scale: f32,
    from_dy: f32,
    from_alpha: f32,
    target_dy: f32,
    glass: Option<glaze_ui::GlassMaterial>,
    radius: f32,
}

/// Scales `full` around a slightly lower center and snaps every edge to whole pixels so the
/// layered content bitmap and the DWM frost backdrop share exact pixel bounds on every frame.
fn scaled_body(full: Rect, scale: f32) -> Rect {
    let s = scale.clamp(0.1, 1.0);
    if (s - 1.0).abs() < 1e-4 {
        return full;
    }
    let w = (full.width() * s).round().max(1.0);
    let h = (full.height() * s).round().max(1.0);
    let x = (full.left + (full.width() - w) * 0.5).round();
    let y = (full.top + (full.height() - h) * 0.54)
        .round()
        .clamp(full.top, full.bottom - h);
    Rect::new(x, y, w, h)
}

/// Snaps a reveal body rectangle to whole pixels inside its surface bounds.
fn snap_rect(rect: Rect) -> Rect {
    let left = rect.left.round();
    let top = rect.top.round();
    let right = rect.right.round().max(left + 1.0);
    let bottom = rect.bottom.round().max(top + 1.0);
    Rect::new(left, top, right - left, bottom - top)
}

/// The open flyout.
struct Open {
    kind: Kind,
    panel: Box<dyn Panel>,
    anchor: Rect,
    monitor: Monitor,
    /// Device pixels per design pixel.
    scale: f32,
    /// Where it rests, and its size.
    origin: (i32, i32),
    size: (u32, u32),
    /// Whether it sits below its anchor (slides down into place) or above (slides up).
    below: bool,
    /// Open progress, 0 to 1, while it moves.
    motion: Option<Opening>,
    motion_style: glaze_bars::style::MotionStyle,
    snapshot: Option<glaze_ui::reveal::Snapshot>,
    interaction: glaze_ui::interact::motion::InteractionMotion,
    hover: Option<HitId>,
    pressed: Option<HitId>,
    focus: Option<HitId>,
    /// The slider being dragged.
    drag: Option<slider::Drag>,
    swipe: Option<(HitId, glaze_ui::Point)>,
    /// The hit being activated, in screen px (for `Cx::hit`).
    hit: Rect,
    /// Shown yet, and how often it was drawn: in all, and once its motion had settled.
    shown: bool,
    draws: u32,
    settled_draws: u32,
    /// When the panel asked to be ticked.
    due: Option<Instant>,
    dirty: bool,
    return_to: isize,
    /// A tray context menu borrows focus; observe dismissal and outside input until it ends.
    held: Option<menu_hold::Hold>,
    /// Observation-only outside-click and unfocused-Escape watcher active while this flyout is open.
    dismiss: dismiss::DismissWatch,
}

/// The flyouts: one reused popup window and the panel shown in it.
pub struct Flyouts {
    surface: Surface,
    open: Option<Open>,
    closing: Option<Closing>,
    look: Look,
    /// `bars::plugin_style::generation` when `look` was read: a newer one reads it again.
    style_generation: u64,
    lanes: Lanes,
    images: Images,
    ticker: Ticker,
    rx: Receiver<Msg>,
    replies: Receiver<Reply>,
    release_due: Option<Instant>,
    winkey: Option<WinKey>,
    /// The foreground window last seen, to follow fullscreen apps for the Windows key.
    foreground: HWND,
    menu: Option<glaze_ui::Menu<PanelCommand>>,
    index_due: Option<Instant>,
    _index_watch: Vec<glaze_fswatch::Watch>,
    toggle: Toggle,
}

/// What a request does to the flyouts: show one, close the open one, or nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Show,
    Close,
    Nothing,
}

/// Tells a click's close from a new open. A click on the open flyout's own bar module
/// deactivates it at the button press (the bar takes the foreground), which closes it; that
/// click's request arrives at the release and must not open it again. The mark lasts only as
/// long as that click: the next request takes it, and a pass that ends with no mouse button
/// down drops it, so it never swallows a later click.
#[derive(Debug, Default)]
struct Toggle {
    dismissed: Option<Kind>,
}

impl Toggle {
    /// Flyout `kind` just closed because the person went elsewhere (`Flyouts::dismiss`).
    fn deactivated(&mut self, kind: Kind) {
        self.dismissed = Some(kind);
    }

    /// What a request for `kind` does while `open` is shown.
    fn request(&mut self, open: Option<Kind>, kind: Kind) -> Step {
        let dismissed = self.dismissed.take();
        if open == Some(kind) {
            Step::Close
        } else if open.is_none() && dismissed == Some(kind) {
            Step::Nothing
        } else {
            Step::Show
        }
    }

    /// The end of a loop pass, after its requests: with no button down (`buttons_down` is
    /// asked only while a mark exists) the click that deactivated is over.
    fn settle(&mut self, buttons_down: impl FnOnce() -> bool) {
        if self.dismissed.is_some() && !buttons_down() {
            self.dismissed = None;
        }
    }
}

/// Whether a mouse button is down, as of the input this thread has read (`GetKeyState` follows
/// the message queue, so a release still queued counts as down).
fn buttons_down() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_LBUTTON, VK_RBUTTON};
    // SAFETY: read-only queries of this thread's input state.
    [VK_LBUTTON, VK_RBUTTON]
        .into_iter()
        .any(|key| unsafe { GetKeyState(i32::from(key.0)) } < 0)
}

impl Flyouts {
    /// Creates the (hidden) popup window now: making a layered window costs ~20 ms, which must
    /// not land on a click.
    pub fn new(ui: &Ui, main: HWND) -> Result<Self> {
        glaze_bars::wake::make_queue();
        let (tx, rx) = mpsc::channel();
        // SAFETY: no preconditions; the waker posts to this (the UI) thread.
        let thread = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
        let waker = Waker::new(tx, thread);
        let (replies_tx, replies) = mpsc::channel();
        let look = Look::load(&ui.text);
        look.install();
        let mut flyouts = Self {
            surface: Surface::new_deferred_accessibility(
                SurfaceKind::Popup { activate: true },
                "Flyout",
                Role::Dialog,
            )?,
            open: None,
            closing: None,
            lanes: Lanes {
                waker: waker.clone(),
                replies: replies_tx,
                icons: glaze_bars::files::local("icons")?,
                quick: None,
                mixer: None,
                wifi: None,
                apps: None,
                clipboard: None,
                audio: None,
            },
            look,
            style_generation: crate::bars::plugin_style::generation(),
            images: Images::default(),
            ticker: Ticker::new()?,
            rx,
            replies,
            release_due: None,
            winkey: None,
            foreground: HWND::default(),
            menu: Some(glaze_ui::Menu::new("App commands")?),
            index_due: Some(Instant::now() + Duration::from_secs(8)),
            _index_watch: Vec::new(),
            toggle: Toggle::default(),
        };
        flyouts.follow_win_key(main);
        for dir in providers::index::start_menu_dirs() {
            let waker = flyouts.lanes.waker.clone();
            if let Ok(watcher) = glaze_fswatch::Watch::directory(&dir, true, move |_| {
                waker.send(Msg::Flyout(Done::Changed(Watched::Apps)));
            }) {
                flyouts._index_watch.push(watcher);
            }
        }
        Ok(flyouts)
    }

    /// The ticker's handle, for the loop's wait.
    pub fn handle(&self) -> windows::Win32::Foundation::HANDLE {
        self.ticker.handle()
    }

    /// The next deadline (a panel's tick, the lanes' release), for the loop's wait.
    pub fn deadline(&self) -> Option<Instant> {
        [
            self.open.as_ref().and_then(|o| o.due),
            self.release_due,
            self.index_due,
            self.open
                .as_ref()
                .and_then(|o| o.held.as_ref().map(|h| h.deadline())),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// [`deadline`](Self::deadline) as the loop's wait timeout in ms.
    pub fn timeout_ms(&self) -> u32 {
        self.deadline().map_or(u32::MAX, |at| {
            at.saturating_duration_since(Instant::now())
                .as_nanos()
                .div_ceil(1_000_000)
                .min(u128::from(u32::MAX - 1)) as u32
        })
    }

    /// `bars.json` or the theme changed: the look is read again (and the Windows key).
    pub fn config_changed(&mut self, ui: &Ui, main: HWND) {
        self.look = Look::load(&ui.text);
        self.look.install();
        self.follow_win_key(main);
        if let Some(open) = &mut self.open {
            open.scale = open.monitor.dpi.max(96) as f32 / 96.0 * self.look.scale;
            // A changed scale or presentation invalidates the reveal bitmap.
            open.motion = None;
            open.snapshot = None;
            open.motion_style = self.look.opening_style;
            open.interaction = glaze_ui::interact::motion::InteractionMotion::new(
                self.look.hover_motion,
                self.look.press_motion,
            );
            open.dirty = true;
        }
    }

    fn follow_win_key(&mut self, main: HWND) {
        WinKey::set_files_enabled(files_shortcut_enabled());
        let hidden = glaze_bars::config::path()
            .and_then(|p| glaze_bars::BarsConfig::load(&p))
            .is_ok_and(|c| c.taskbar_mode() == glaze_bars::TaskbarMode::Hide);
        let wanted = self.look.win_key && hidden;
        if wanted != self.winkey.is_some() {
            self.winkey = wanted
                .then(|| WinKey::start(self.lanes.waker.clone(), main))
                .flatten();
        }
        // The hook lets every key through until it is enabled.
        WinKey::set_enabled(self.winkey.is_some());
    }

    /// Whether `id` is the flyout's window.
    pub fn owns(&self, id: SurfaceId) -> bool {
        self.surface.id() == id || self.menu.as_ref().is_some_and(|m| m.owns(id))
    }

    /// Opens queued requests, takes provider results and worker news, ticks the panel and
    /// moves it. Call after each pass over the input.
    pub fn process(&mut self, ui: &mut Ui, bars: &mut Bars) {
        let requests = REQUESTS.with_borrow_mut(std::mem::take);
        for request in requests {
            self.toggle(ui, bars, request);
        }
        self.toggle.settle(buttons_down);
        self.follow_fullscreen();
        self.follow_held(ui);
        if let Some(open) = &self.open {
            let paused =
                open.held.is_some() || self.menu.as_ref().is_some_and(glaze_ui::Menu::is_open);
            open.dismiss.set_paused(paused);
            if !paused && open.dismiss.take_triggered() {
                self.dismiss(ui);
            }
        }
        WinKey::set_enabled(self.winkey.is_some() && bars.can_open_flyouts());
        if !bars.can_open_flyouts() && (self.open.is_some() || self.closing.is_some()) {
            self.hide();
        }
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Flyout(Done::Changed(Watched::Apps)) => {
                    self.index_due = Some(Instant::now() + Duration::from_secs(3))
                }
                Msg::Flyout(Done::WinKey(at, target)) => {
                    if at.elapsed() <= Duration::from_millis(500) && bars.can_open_flyouts() {
                        self.win_key(ui, bars, target);
                    } else {
                        match target {
                            winkey::Target::Files => open_files_shortcut(),
                            winkey::Target::Launcher => glaze_bars::system::start_menu(),
                            winkey::Target::Quick => glaze_bars::system::action_center(
                                glaze_bars::actions::Panel::Quick,
                            ),
                            winkey::Target::Notifications => glaze_bars::system::action_center(
                                glaze_bars::actions::Panel::Notifications,
                            ),
                        }
                    }
                }
                Msg::Flyout(Done::Changed(Watched::Core(Topic::Apps))) => {}
                msg => self.with_panel(ui, bars, |panel, cx| {
                    if panel.changed(&msg, cx) {
                        Effect::Redraw
                    } else {
                        Effect::None
                    }
                }),
            }
        }
        while let Ok(reply) = self.replies.try_recv() {
            if let Reply::Apps(apps) = &reply {
                if let Ok(path) = glaze_bars::files::local("apps.json") {
                    let _ = glaze_bars::files::write_atomic(
                        &path,
                        providers::index::cache_json(apps).as_bytes(),
                    );
                }
                if self.open.is_none() {
                    self.release_due = Some(Instant::now() + LINGER);
                }
            }
            self.with_panel(ui, bars, |panel, cx| {
                if panel.reply(&reply, cx) {
                    Effect::Redraw
                } else {
                    Effect::None
                }
            });
        }
        self.with_panel(ui, bars, |panel, cx| {
            if panel.refresh(cx) {
                Effect::Redraw
            } else {
                Effect::None
            }
        });
        let now = Instant::now();
        if self.index_due.is_some_and(|at| at <= now) {
            self.index_due = None;
            self.lanes.apps(|builder| Reply::Apps(builder.build()));
        }
        if self
            .open
            .as_ref()
            .and_then(|o| o.due)
            .is_some_and(|d| d <= now)
        {
            self.schedule_tick(ui, bars, now);
        }
        if self.release_due.is_some_and(|d| d <= now) {
            self.release_due = None;
            if self.open.is_none() {
                self.lanes.release();
                log::debug!("flyouts: providers released");
            }
        }
        if let Some(open) = &mut self.open {
            let input = glaze_ui::Interaction {
                hover: open.hover,
                pressed: open.pressed,
                focus: open.focus,
                focus_visible: open.focus.is_some(),
            };
            open.dirty |= open.interaction.step(&input, now);
        }
        if self.open.as_ref().is_some_and(|o| o.dirty) {
            self.render(ui);
        }
        self.animate(ui, Instant::now());
    }

    /// Asks the open panel when it next wants a tick.
    fn schedule_tick(&mut self, ui: &mut Ui, bars: &mut Bars, now: Instant) {
        let Some(open) = &mut self.open else { return };
        let mut cx = Cx {
            lanes: &mut self.lanes,
            bars,
            images: &mut self.images,
            ui,
            look: &self.look,
            hit: open.anchor,
            scale: open.scale,
        };
        // A tick at `now` that changes nothing just reports the next deadline.
        let (changed, due) = open.panel.tick(now, &mut cx);
        open.dirty |= changed;
        open.due = due;
    }

    /// Runs `f` on the open panel and applies what it came to.
    fn with_panel(
        &mut self,
        ui: &mut Ui,
        bars: &mut Bars,
        f: impl FnOnce(&mut dyn Panel, &mut Cx) -> Effect,
    ) {
        let Some(open) = &mut self.open else { return };
        let mut cx = Cx {
            lanes: &mut self.lanes,
            bars,
            images: &mut self.images,
            ui,
            look: &self.look,
            hit: open.hit,
            scale: open.scale,
        };
        let effect = f(open.panel.as_mut(), &mut cx);
        self.apply(ui, bars, effect);
    }

    fn apply(&mut self, ui: &mut Ui, bars: &mut Bars, effect: Effect) {
        match effect {
            Effect::Menu => {
                if let Some(open) = &mut self.open {
                    let entries = open.panel.menu();
                    let point = (open.hit.left as i32, open.hit.bottom as i32);
                    if self.menu.is_none() {
                        self.menu = glaze_ui::Menu::new("App commands").ok();
                    }
                    if let Some(menu) = &mut self.menu {
                        open.dismiss.set_paused(true);
                        let tokens = self.look.menu_tokens();
                        menu.set_presentation(tokens.clone(), self.look.menu_motion());
                        // This is the panel's child menu. Attaching to the bar
                        // would pin it to the screen edge, far from its button.
                        if let Err(e) = menu.open(
                            ui,
                            entries,
                            point,
                            glaze_ui::screen_at(point.0, point.1),
                            &tokens,
                        ) {
                            log::warn!("flyout menu: {e:#}");
                        }
                    }
                }
            }
            Effect::None => {}
            Effect::Redraw => {
                if let Some(open) = &mut self.open {
                    open.dirty = true;
                    // A key or wheel event can start a glide after the panel
                    // returned no deadline. Ask once for its new deadline.
                    open.due = Some(Instant::now());
                }
            }
            Effect::Close => self.close(ui),
            Effect::Switch(kind) => {
                if let Some(open) = &self.open {
                    let request = Request {
                        kind,
                        anchor: open.anchor,
                        monitor: open.monitor.clone(),
                        at: Instant::now(),
                    };
                    self.show(ui, bars, request);
                }
            }
        }
    }

    /// Opens `request`'s flyout, or closes it when it is the one open (see [`Toggle`]).
    fn toggle(&mut self, ui: &mut Ui, bars: &mut Bars, request: Request) {
        let open = self.open.as_ref().map(|o| o.kind);
        match self.toggle.request(open, request.kind) {
            Step::Show => self.show(ui, bars, request),
            Step::Close => self.close(ui),
            Step::Nothing => {}
        }
    }

    /// Win, Win+N, Win+A: the launcher, notifications or quick settings, anchored where Windows
    /// puts them (the top bar's right end). The launcher opens on the monitor under the mouse;
    /// the others on the monitor of the app in front.
    fn win_key(&mut self, ui: &mut Ui, bars: &mut Bars, target: winkey::Target) {
        if target == winkey::Target::Files {
            open_files_shortcut();
            return;
        }
        let kind = match target {
            winkey::Target::Launcher => Kind::Launcher,
            winkey::Target::Notifications => Kind::Notifications,
            winkey::Target::Quick => Kind::Quick,
            winkey::Target::Files => return,
        };
        let (found, center) = if kind == Kind::Launcher {
            let mut cursor = windows::Win32::Foundation::POINT::default();
            // SAFETY: a read-only query into a local.
            let found = unsafe { GetCursorPos(&mut cursor) }.is_ok();
            (found, (cursor.x, cursor.y))
        } else {
            let mut front = windows::Win32::Foundation::RECT::default();
            // SAFETY: read-only queries; `front` outlives the call.
            let found = unsafe { GetWindowRect(GetForegroundWindow(), &mut front) }.is_ok();
            let center = (
                (front.left + front.right) / 2,
                (front.top + front.bottom) / 2,
            );
            (found, center)
        };
        let monitors = glaze_desktop::monitor_infos();
        let monitor = monitors
            .iter()
            .find(|m| found && m.rect.contains_point(center.0, center.1))
            .or_else(|| monitors.iter().find(|m| m.primary))
            .or_else(|| monitors.first())
            .cloned();
        let Some(monitor) = monitor else { return };
        let work = monitor.work;
        let anchor = Rect::new(
            (work.x + work.width) as f32 - 1.0,
            work.y as f32 - 1.0,
            1.0,
            1.0,
        );
        self.toggle(
            ui,
            bars,
            Request {
                kind,
                anchor,
                monitor,
                at: Instant::now(),
            },
        );
    }

    /// Follow native menu mode and our own tray menu, including asynchronous menu startup/end.
    fn follow_held(&mut self, ui: &mut Ui) {
        let Some(hold) = self.open.as_mut().and_then(|o| o.held.as_mut()) else {
            return;
        };
        match hold.follow() {
            menu_hold::Decision::Wait => {}
            menu_hold::Decision::Close => self.dismiss(ui),
            menu_hold::Decision::Resume => {
                self.surface.take_focus();
            }
            menu_hold::Decision::Release => self.open.as_mut().unwrap().held = None,
        }
    }

    /// The Windows key goes to Windows while a fullscreen app (a game) is in front.
    fn follow_fullscreen(&mut self) {
        if self.winkey.is_none() {
            return;
        }
        // SAFETY: a read-only query.
        let front = unsafe { GetForegroundWindow() };
        if front != self.foreground {
            self.foreground = front;
            WinKey::set_fullscreen(glaze_desktop::fullscreen_app_in_front());
        }
    }

    /// Opens `request`'s panel: drawn, placed and shown at once; its data follows.
    fn show(&mut self, ui: &mut Ui, bars: &mut Bars, request: Request) {
        let started = Instant::now();
        // A plugin restyled the `panel` surface since the look was read.
        let generation = crate::bars::plugin_style::generation();
        if std::mem::replace(&mut self.style_generation, generation) != generation {
            self.look = Look::load(&ui.text);
            self.look.install();
        }
        let return_to = bars.external_foreground();
        self.hide();
        self.release_due = None;
        let scale = request.monitor.dpi.max(96) as f32 / 96.0 * self.look.scale;
        let mut cx = Cx {
            lanes: &mut self.lanes,
            bars,
            images: &mut self.images,
            ui,
            look: &self.look,
            hit: request.anchor,
            scale,
        };
        let panel: Box<dyn Panel> = match request.kind {
            Kind::Integration(provider) => crate::integrations::panel(provider),
            Kind::AppActions => crate::integrations::app_panel(),
            Kind::Calendar => Box::new(calendar::Calendar::new(&mut cx)),
            Kind::Quick => Box::new(quick::Quick::new(&mut cx)),
            Kind::Wifi => Box::new(wifi::Wifi::new(&mut cx)),
            Kind::Mixer => Box::new(mixer::Mixer::new(&mut cx)),
            Kind::Notifications => crate::integrations::notification_center(&mut cx),
            Kind::Power => Box::new(power::Power::new(&mut cx)),
            Kind::TrayOverflow => Box::new(tray::Overflow::new(&mut cx)),
            Kind::Language => Box::new(language::Language::new(&mut cx)),
            Kind::Launcher => Box::new(launcher::Launcher::new(&mut cx, self.surface.hwnd())),
            Kind::Plugin(number) => match crate::bars::plugin_modules::panel_name(number) {
                Some(id) => Box::new(plugin_panel::PluginPanel::new(id)),
                None => return,
            },
        };
        let center_y = request.anchor.top + request.anchor.height() / 2.0;
        let monitor_mid = request.monitor.rect.y as f32 + request.monitor.rect.height as f32 / 2.0;
        self.open = Some(Open {
            kind: request.kind,
            panel,
            anchor: request.anchor,
            monitor: request.monitor,
            scale,
            origin: (0, 0),
            size: (0, 0),
            below: center_y < monitor_mid,
            motion: None,
            motion_style: self.look.opening_style,
            snapshot: None,
            interaction: glaze_ui::interact::motion::InteractionMotion::new(
                self.look.hover_motion,
                self.look.press_motion,
            ),
            hover: None,
            pressed: None,
            focus: None,
            drag: None,
            swipe: None,
            hit: request.anchor,
            shown: false,
            draws: 0,
            settled_draws: 0,
            due: None,
            dirty: true,
            return_to,
            held: None,
            dismiss: dismiss::DismissWatch::new(self.surface.hwnd(), self.lanes.waker.clone()),
        });
        // For the launcher, populate cached icons, user label and the RichEdit field before the
        // first frame so the opening pop-in never flashes placeholder icons or restarts mid-flight.
        let preloaded = request.kind == Kind::Launcher;
        if preloaded {
            self.with_panel(ui, bars, |panel, cx| {
                let _ = panel.opened(cx);
                Effect::None
            });
        }
        if let Some(field) = self.open.as_ref().and_then(|o| o.panel.field()) {
            self.surface.set_text_field(Some(field.clone()));
        }
        let made = started.elapsed();
        self.render(ui);
        let drawn = started.elapsed();
        let Some(open) = &mut self.open else { return };
        let glass = glaze_ui::glass::style().is_some();
        let synchronous = glaze_ui::glass::synchronous();
        let launcher_pop = open.kind == Kind::Launcher
            && self.look.opening.enabled
            && !(glass && !synchronous)
            && open.motion_style == glaze_bars::style::MotionStyle::Slide;
        if self.look.opening.enabled
            && (launcher_pop || crate::bars::motion::reveal(open.motion_style).scales())
        {
            open.snapshot =
                glaze_ui::reveal::Snapshot::new(ui, self.surface.shown().clone(), open.size).ok();
        }
        // Start the clock after snapshot creation so frame 0 begins cleanly at rest before show.
        let first = Instant::now();
        open.motion = Opening::for_kind(
            open.kind,
            self.look.opening,
            open.motion_style,
            glass,
            synchronous,
            first,
        );
        self.animate(ui, first);
        self.surface.show();
        let shown = started.elapsed();
        if let Some(open) = &mut self.open {
            open.shown = true;
        }
        let how = self.surface.take_focus();
        if let Some(field) = self.open.as_ref().and_then(|o| o.panel.field()) {
            field.focus();
        }
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        log::info!(
            "flyout {:?}: on screen in {:.1} ms (made {:.1}, drawn {:.1}), focused at {:.1} \
             ({how}); asked for {:.1} ms before",
            request.kind,
            ms(shown),
            ms(made),
            ms(drawn),
            ms(started.elapsed()),
            ms(started.duration_since(request.at)),
        );
        // What can wait a frame (the volume endpoint, keyboard layouts, icons) comes now.
        if !preloaded {
            self.with_panel(ui, bars, |panel, cx| {
                if panel.opened(cx) {
                    Effect::Redraw
                } else {
                    Effect::None
                }
            });
            if let Some(field) = self.open.as_ref().and_then(|o| o.panel.field()) {
                self.surface.set_text_field(Some(field.clone()));
                field.focus();
            }
        }
        self.schedule_tick(ui, bars, Instant::now());
        // Cold RichEdit and audio initialization can outlast a short reveal.
        // Start the native transition clock when the loop can service frames.
        if !preloaded
            && let Some(motion) = self.open.as_mut().and_then(|o| o.motion.as_mut())
            && !motion.overlay
        {
            motion.progress = self.look.opening.start(0.0, 1.0, Instant::now());
        }
    }

    /// Dismisses the open flyout when a pointer press lands on another shell surface (bar or
    /// widget) whose non-activating window will not fire `WM_ACTIVATE(WA_INACTIVE)`.
    pub fn outside_press(&mut self, ui: &mut Ui) {
        if self.open.as_ref().is_some_and(|o| o.held.is_none())
            && !self.menu.as_ref().is_some_and(glaze_ui::Menu::is_open)
        {
            self.dismiss(ui);
        }
    }

    /// Closes the open flyout because the person went elsewhere (a click outside, another
    /// window in front): if that click was on its own module, the request it makes is this
    /// close (see [`Toggle`]).
    fn dismiss(&mut self, ui: &mut Ui) {
        if let Some(open) = &self.open {
            self.toggle.deactivated(open.kind);
        }
        self.close(ui);
    }

    /// Closes the open flyout; its providers linger a few seconds for a quick reopen.
    pub fn close(&mut self, ui: &mut Ui) {
        let Some(open) = self.open.take() else { return };
        // Hand focus back immediately when we still own it; outside clicks keep their own target.
        // SAFETY: read-only foreground query.
        let restore = (unsafe { GetForegroundWindow() } == self.surface.hwnd())
            .then_some(open.return_to)
            .filter(|w| *w != 0 && on_screen(*w));
        let animate_close = open.kind == Kind::Launcher
            && open.shown
            && self.look.opening.enabled
            && !(glaze_ui::glass::style().is_some() && !glaze_ui::glass::synchronous())
            && open.size.0 > 0
            && open.size.1 > 0;
        let started_close = animate_close && self.start_close(ui, open);
        if !started_close {
            self.finish_hide();
        }
        if let Some(window) = restore {
            glaze_bars::system::activate(glaze_bars::system::hwnd(window));
        }
        self.release_due = Some(Instant::now() + LINGER);
    }

    /// Starts a fast, click-through scale/fade exit transition for the launcher. Returns whether
    /// the animation started (if snapshot creation fails, caller falls back to immediate hide).
    fn start_close(&mut self, ui: &mut Ui, open: Open) -> bool {
        if let Some(menu) = &mut self.menu {
            menu.close();
        }
        log::info!(
            "flyout {:?} closed: drawn {} times, {} after its motion settled",
            open.kind,
            open.draws,
            open.settled_draws
        );
        if open.drag.is_some() || open.swipe.is_some() {
            // SAFETY: releasing our own capture.
            let _ = unsafe { ReleaseCapture() };
        }
        self.surface.set_text_field(None);
        self.surface.discard_events();
        self.images = Images::default();
        let now = Instant::now();
        let (from_scale, from_dy, from_alpha) = match open.motion {
            Some(opening) => (
                opening.scale(now),
                opening.offset(now, open.scale, open.below) as f32,
                opening.alpha(now),
            ),
            None => (1.0, 0.0, 1.0),
        };
        let snapshot = open
            .snapshot
            .or_else(|| glaze_ui::reveal::Snapshot::new(ui, self.surface.shown().clone(), open.size).ok());
        let Some(snapshot) = snapshot else {
            return false;
        };
        let timing = glaze_ui::transition::Timing::new(
            true,
            LAUNCHER_CLOSE_MS,
            glaze_ui::transition::Easing::Bezier([0.25, 0.0, 0.4, 1.0]),
        );
        let glass = self.look.glass.map(|material| glaze_ui::GlassMaterial {
            blur: material.blur * open.scale,
            ..material
        });
        self.surface.set_click_through(true);
        self.closing = Some(Closing {
            origin: open.origin,
            size: open.size,
            progress: timing.start(0.0, 1.0, now),
            snapshot,
            from_scale,
            from_dy,
            from_alpha,
            target_dy: LAUNCHER_CLOSE_DROP * open.scale,
            glass,
            radius: self.look.radius_px(open.scale),
        });
        self.ticker.schedule(true);
        true
    }

    fn hide(&mut self) {
        if let Some(menu) = &mut self.menu {
            menu.close();
        }
        if let Some(open) = self.open.take() {
            log::info!(
                "flyout {:?} closed: drawn {} times, {} after its motion settled",
                open.kind,
                open.draws,
                open.settled_draws
            );
            if open.drag.is_some() || open.swipe.is_some() {
                // SAFETY: releasing our own capture.
                let _ = unsafe { ReleaseCapture() };
            }
        } else if self.closing.is_none() {
            return;
        }
        self.finish_hide();
    }

    fn finish_hide(&mut self) {
        self.closing = None;
        self.surface.set_click_through(false);
        self.surface.set_text_field(None);
        self.surface.hide();
        self.surface.set_glass(None);
        self.surface.release();
        self.surface.discard_events();
        self.images = Images::default();
        self.ticker.schedule(false);
    }

    /// Draws the open panel again (only what changed reaches the screen).
    fn render(&mut self, ui: &mut Ui) {
        let Some(open) = &mut self.open else { return };
        open.dirty = false;
        let s = open.scale;
        let max_height = (open.monitor.work.height as f32 - 2.0 * GAP * s).max(120.0 * s);
        let glass = glaze_ui::glass::style();
        let state = (open.hover, open.pressed, open.focus);
        let keep = retained_height(open.kind, glass.is_some(), open.size.1);
        let (list, size) = build_animated(
            open.panel.as_ref(),
            &mut ui.text,
            &self.look,
            s,
            max_height,
            state,
            glass.is_some(),
            keep,
            Some(&open.interaction),
        );
        let (width, height) = (size.0 as f32, size.1 as f32);
        // The body's radius (`Look::theme`): the glass has exactly the body's shape.
        let radius = self.look.radius_px(s);
        open.size = size;
        open.origin = place(
            open.kind,
            (size.0 as i32, size.1 as i32),
            open.anchor,
            &open.monitor,
            s,
            open.below,
        );
        // Data and typing can change during a scale reveal. Replace the source
        // bitmap and let animate() present it once at its current size, without
        // flashing the full-sized panel (and full glass) between frames.
        if open.snapshot.is_some() {
            open.snapshot = glaze_ui::reveal::Snapshot::new(ui, list.clone(), size).ok();
            if open.snapshot.is_some() {
                return;
            }
        }
        // The look's blur is in DIPs; the engine takes physical px, as the bars' and widgets'.
        self.surface.set_glass_style(self.look.glass_style);
        self.surface.set_glass(glass.map(|material| Glass {
            body: Rect::new(0.0, 0.0, width, height),
            radius,
            material: glaze_ui::GlassMaterial {
                blur: material.blur * s,
                ..material
            },
        }));
        let at = position(open, Instant::now());
        match self.surface.present(ui, at, size, list) {
            Ok(drew) => {
                open.draws += u32::from(drew);
                open.settled_draws += u32::from(drew && open.shown && open.motion.is_none());
            }
            Err(e) => log::warn!("flyout: drawing: {e:#}"),
        }
    }

    /// One frame of the configured reveal (or exit transition), or nothing at rest.
    fn animate(&mut self, ui: &mut Ui, now: Instant) {
        if self.closing.is_some() {
            self.animate_close(ui, now);
            return;
        }
        let Some(open) = &mut self.open else {
            self.ticker.schedule(false);
            return;
        };
        let Some(opening) = open.motion else {
            let _ = self.surface.set_alpha(255);
            let _ = self.surface.move_to(open.origin);
            self.ticker.schedule(open.interaction.moving());
            return;
        };
        let done = opening.done(now);
        let alpha = if done { 1.0 } else { opening.alpha(now) };
        let at = if done {
            open.origin
        } else {
            position(open, now)
        };
        let _ = self.surface.set_alpha((alpha * 255.0).round() as u8);
        if let Some(snapshot) = &open.snapshot {
            let full = Rect::new(0.0, 0.0, open.size.0 as f32, open.size.1 as f32);
            let body = if done {
                full
            } else if opening.launcher_pop {
                scaled_body(full, opening.scale(now))
            } else {
                let anchor = open
                    .anchor
                    .offset(-open.origin.0 as f32, -open.origin.1 as f32);
                snap_rect(
                    crate::bars::motion::reveal(open.motion_style).body(
                        full,
                        anchor,
                        opening.progress.value(now),
                    ),
                )
            };
            let list = if done {
                snapshot.original.clone()
            } else {
                snapshot.frame(full, body)
            };
            self.surface.set_glass(
                self.look
                    .glass
                    .filter(|_| glaze_ui::glass::available())
                    .map(|material| Glass {
                        body,
                        radius: (self.look.radius_px(open.scale) * body.width() / full.width())
                            .round(),
                        material: glaze_ui::GlassMaterial {
                            blur: material.blur * open.scale,
                            ..material
                        },
                    }),
            );
            let _ = self.surface.present(ui, at, open.size, list);
        } else {
            let _ = self.surface.move_to(at);
        }
        if done {
            open.motion = None;
            open.snapshot = None;
        }
        self.ticker
            .schedule(open.motion.is_some() || open.interaction.moving());
    }

    fn animate_close(&mut self, ui: &mut Ui, now: Instant) {
        let Some(closing) = &self.closing else { return };
        if closing.progress.done(now) {
            self.finish_hide();
            return;
        }
        let p = closing.progress.value(now).clamp(0.0, 1.0);
        let scale = closing.from_scale + (LAUNCHER_CLOSE_SCALE - closing.from_scale) * p;
        let dy = (closing.from_dy + (closing.target_dy - closing.from_dy) * p).round() as i32;
        let alpha = (closing.from_alpha * (1.0 - p)).clamp(0.0, 1.0);
        let at = (closing.origin.0, closing.origin.1 + dy);
        let full = Rect::new(0.0, 0.0, closing.size.0 as f32, closing.size.1 as f32);
        let body = scaled_body(full, scale);
        let list = closing.snapshot.frame(full, body);
        let radius = (closing.radius * body.width() / full.width()).round();
        let glass = closing
            .glass
            .filter(|_| glaze_ui::glass::available())
            .map(|material| Glass {
                body,
                radius,
                material,
            });
        let size = closing.size;
        let _ = self.surface.set_alpha((alpha * 255.0).round() as u8);
        self.surface.set_glass(glass);
        let _ = self.surface.present(ui, at, size, list);
        self.ticker.schedule(true);
    }

    /// Handle only the launcher's own shortcuts before RichEdit translates them into text.
    pub fn accelerator(&mut self, ui: &mut Ui, bars: &mut Bars, msg: &windows::Win32::UI::WindowsAndMessaging::MSG) -> bool {
        use windows::Win32::UI::Input::KeyboardAndMouse::{VK_K, VK_MENU};
        use windows::Win32::UI::WindowsAndMessaging::WM_KEYDOWN;
        if msg.message != WM_KEYDOWN || msg.hwnd != self.surface.hwnd()
            || !self.open.as_ref().is_some_and(|o| o.kind == Kind::Launcher)
            || self.menu.as_ref().is_some_and(glaze_ui::Menu::is_open)
        {
            return false;
        }
        // SAFETY: read the input thread's key state. Leave AltGr and text selection to RichEdit.
        let down = |key: u16| (unsafe { GetKeyState(i32::from(key)) }) < 0;
        let key = msg.wParam.0 as u16;
        if !down(VK_CONTROL.0) || down(VK_MENU.0) || down(VK_SHIFT.0)
            || (key != VK_K.0 && key != VK_TAB.0)
        {
            return false;
        }
        if msg.lParam.0 & (1 << 30) == 0 {
            self.sync_field(ui, bars);
            if key == VK_K.0 {
                if let Some(hit) = self.open.as_ref().and_then(|o| o.panel.action_target()) {
                    self.target(hit);
                    self.with_panel(ui, bars, |panel, cx| panel.context(hit, cx));
                }
            } else {
                self.with_panel(ui, bars, |panel, cx| panel.activate(launcher::SCOPE, cx));
            }
        }
        true
    }

    /// Input for the flyout's window.
    pub fn event(&mut self, ui: &mut Ui, bars: &mut Bars, id: SurfaceId, event: &Event) {
        if let Some(menu) = &mut self.menu
            && menu.owns(id)
        {
            if let Some(outcome) = menu.handle(ui, id, event) {
                // A click elsewhere ended the menu: it ends the flyout too, as it would have
                // without the menu, instead of taking the foreground back from what was clicked.
                // SAFETY: read-only foreground query.
                let elsewhere = matches!(event, Event::Deactivated)
                    && unsafe { GetForegroundWindow() } != self.surface.hwnd();
                if let glaze_ui::Outcome::Chosen(command) = outcome {
                    self.with_panel(ui, bars, |panel, cx| panel.command(command, cx));
                }
                if elsewhere {
                    self.dismiss(ui);
                } else if self.open.is_some() {
                    self.surface.take_focus();
                    if let Some(field) = self.open.as_ref().and_then(|o| o.panel.field()) {
                        field.focus();
                    }
                }
            }
            return;
        }
        if !self.owns(id) || self.open.is_none() {
            return;
        }
        // Windows reports a quick second press as a double click, with no press before it.
        // Only the tray overflow wants double clicks (an icon's own); elsewhere it is a press,
        // so a second quick click on a button works as the first did.
        let event = &match *event {
            Event::DoubleClick(p, Button::Left)
                if self.open.as_ref().is_some_and(|o| o.kind != Kind::TrayOverflow) =>
            {
                Event::Press(p, Button::Left)
            }
            event => event,
        };
        match *event {
            Event::Move(p) => {
                let hit = self.surface.shown().hit_at(p.at).filter(|h| h.enabled);
                let id = hit.map(|h| h.id);
                if let Some(drag) = self.open.as_mut().and_then(|o| o.drag.as_mut()) {
                    let previous = drag.value;
                    drag.update(p.at.x);
                    let drag = *drag;
                    if previous != drag.value {
                        self.with_panel(ui, bars, |panel, cx| panel.slide(drag.id, drag.value, false, cx));
                    }
                } else if let Some(open) = &mut self.open
                    && open.hover != id
                {
                    open.hover = id;
                    open.dirty = true;
                }
            }
            Event::Leave => {
                if let Some(open) = &mut self.open
                    && open.drag.is_none()
                    && (open.hover.is_some() || open.pressed.is_some())
                {
                    open.hover = None;
                    open.pressed = None;
                    open.dirty = true;
                }
            }
            Event::Press(p, Button::Left) => {
                let hit = self
                    .surface
                    .shown()
                    .hit_at(p.at)
                    .filter(|h| h.enabled)
                    .cloned();
                let Some(hit) = hit else { return };
                if let Some(open) = &mut self.open {
                    open.pressed = Some(hit.id);
                    open.swipe = (open.kind == Kind::Notifications && hit.role == Role::Button)
                        .then_some((hit.id, p.at));
                    open.focus = None;
                    open.dirty = true;
                }
                if hit.role == Role::Slider {
                    // SAFETY: our own window, released on release or capture loss.
                    unsafe { SetCapture(self.surface.hwnd()) };
                    if let Some(open) = &mut self.open {
                        let drag = slider::Drag::start(hit.id, hit.rect, open.scale, p.at.x);
                        open.drag = Some(drag);
                        self.with_panel(ui, bars, |panel, cx| {
                            panel.slide(hit.id, drag.value, false, cx)
                        });
                    }
                } else if self.open.as_ref().is_some_and(|o| o.swipe.is_some()) {
                    // RichEdit consumes mouse messages while its HWND has
                    // capture. Only notification swipes need button capture.
                    // SAFETY: keeps a horizontal swipe's release even beyond the card/window.
                    unsafe { SetCapture(self.surface.hwnd()) };
                }
            }
            Event::Release(p, Button::Left) => {
                let Some(open) = &mut self.open else { return };
                let pressed = open.pressed.take();
                let swipe = open.swipe.take();
                if swipe.is_some() || open.drag.is_some() {
                    // SAFETY: this thread owns the capture started by a card or slider.
                    let _ = unsafe { ReleaseCapture() };
                }
                open.dirty = true;
                if let Some(mut drag) = open.drag.take() {
                    drag.update(p.at.x);
                    self.with_panel(ui, bars, |panel, cx| panel.slide(drag.id, drag.value, true, cx));
                    return;
                }
                if let Some((id, start)) = swipe.filter(|(_, start)| {
                    (p.at.x - start.x).abs() > 70.0 * open.scale
                        && (p.at.y - start.y).abs() < 50.0 * open.scale
                }) {
                    let dx = p.at.x - start.x;
                    self.with_panel(ui, bars, |panel, cx| panel.swipe(id, dx, cx));
                    return;
                }
                let hit = self
                    .surface
                    .shown()
                    .hit_at(p.at)
                    .filter(|h| h.enabled)
                    .map(|h| h.id);
                if let Some(id) = hit.filter(|&h| Some(h) == pressed) {
                    self.target(id);
                    self.with_panel(ui, bars, |panel, cx| panel.activate(id, cx));
                }
            }
            Event::Release(p, Button::Right) => {
                let hit = self
                    .surface
                    .shown()
                    .hit_at(p.at)
                    .filter(|h| h.enabled)
                    .map(|h| h.id);
                if let Some(id) = hit {
                    self.target(id);
                    if let Some(open) = &mut self.open
                        && open.kind == Kind::TrayOverflow
                    {
                        open.dismiss.set_paused(true);
                        open.held = None;
                        open.held = Some(menu_hold::Hold::new(
                            self.surface.hwnd(),
                            open.panel.context_owner(id),
                            open.return_to,
                        ));
                    }
                    self.with_panel(ui, bars, |panel, cx| panel.context(id, cx));
                }
            }
            Event::Release(p, Button::Middle) | Event::DoubleClick(p, Button::Left) => {
                if matches!(event, Event::DoubleClick(..))
                    && let Some(open) = &mut self.open
                {
                    open.pressed = None;
                }
                if let Some(hit) = self
                    .surface
                    .shown()
                    .hit_at(p.at)
                    .filter(|h| h.enabled)
                    .map(|h| h.id)
                {
                    self.target(hit);
                    self.with_panel(ui, bars, |panel, cx| {
                        if matches!(event, Event::DoubleClick(..)) {
                            panel.double(hit, cx)
                        } else {
                            panel.middle(hit, cx)
                        }
                    });
                }
            }
            Event::CaptureLost | Event::Cancelled => {
                if let Some(open) = &mut self.open {
                    open.pressed = None;
                    open.swipe = None;
                    open.dirty = true;
                    if let Some(drag) = open.drag.take() {
                        self.with_panel(ui, bars, |panel, cx| panel.slide(drag.id, drag.value, true, cx));
                    }
                }
            }
            Event::Wheel(p, delta) => {
                let hit = self
                    .surface
                    .shown()
                    .hit_at(p.at)
                    .map(|h| (h.id, h.role, h.rect));
                if let Some((id, Role::Slider, _)) = hit {
                    let step = if delta > 0 { 0.04 } else { -0.04 };
                    if let Some(value) = self.slider_current(id).map(|v| v + step) {
                        self.with_panel(ui, bars, |panel, cx| {
                            panel.slide(id, value.clamp(0.0, 1.0), true, cx)
                        });
                    }
                } else {
                    self.with_panel(ui, bars, |panel, cx| {
                        panel.wheel(hit.map(|h| h.0), delta, cx)
                    });
                }
            }
            Event::Key(key) => self.key(ui, bars, key),
            Event::Invoke(hit) => {
                self.target(hit);
                self.with_panel(ui, bars, |panel, cx| panel.activate(hit, cx));
            }
            Event::Focus(hit) => {
                if let Some(open) = &mut self.open {
                    open.focus = Some(hit);
                    open.dirty = true;
                }
            }
            Event::TextChanged => {
                self.sync_field(ui, bars);
                if let Some(open) = &mut self.open {
                    // Caret blinks invalidate RichEdit without changing the
                    // query. Keep Tab focus when only the caret needs paint.
                    open.dirty = true;
                }
            }
            Event::TextSubmit => {
                // A fast Enter may precede RichEdit's posted invalidation.
                self.sync_field(ui, bars);
                let Some(open) = &self.open else { return };
                // SAFETY: a read-only keyboard state query on the input thread.
                if unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0 {
                    if let Some(hit) = open.focus.or_else(|| open.panel.action_target()) {
                        self.target(hit);
                        self.with_panel(ui, bars, |panel, cx| panel.context(hit, cx));
                    }
                } else if let Some(hit) = open.focus {
                    self.target(hit);
                    self.with_panel(ui, bars, |panel, cx| panel.activate(hit, cx));
                } else {
                    self.with_panel(ui, bars, |panel, cx| panel.submit(cx));
                }
            }
            // A tray menu borrows focus; `follow_held` decides when to resume or dismiss.
            Event::Deactivated if self.open.as_ref().is_some_and(|o| o.held.is_some()) => {}
            // Input is queued: a menu can return focus before its old deactivation is drained.
            // SAFETY: read-only foreground query for our own surface.
            Event::Deactivated if unsafe { GetForegroundWindow() } == self.surface.hwnd() => {}
            Event::Deactivated if !self.menu.as_ref().is_some_and(glaze_ui::Menu::is_open) => {
                self.dismiss(ui)
            }
            Event::DpiChanged(_) => self.hide(),
            _ => {}
        }
    }

    fn sync_field(&mut self, ui: &mut Ui, bars: &mut Bars) {
        let mut changed = false;
        self.with_panel(ui, bars, |panel, cx| {
            let effect = panel.text_changed(cx);
            changed = effect != Effect::None;
            effect
        });
        if changed && let Some(open) = &mut self.open {
            open.focus = None;
        }
    }

    fn key(&mut self, ui: &mut Ui, bars: &mut Bars, key: u16) {
        if self.open.as_ref().is_some_and(|o| o.panel.field().is_some()) {
            self.sync_field(ui, bars);
        }
        let mut handled = None;
        self.with_panel(ui, bars, |panel, cx| {
            handled = panel.key(key, cx);
            handled.unwrap_or(Effect::None)
        });
        if handled.is_some() {
            if let Some(open) = &mut self.open {
                open.focus = None;
            }
            return;
        }
        let Some(open) = &mut self.open else { return };
        let hits = &self.surface.shown().hits;
        let focused = open
            .focus
            .and_then(|id| hits.iter().find(|h| h.id == id))
            .map(|h| (h.id, h.role));
        match key {
            k if k == VK_ESCAPE.0 => self.close(ui),
            k if k == VK_TAB.0
                || k == VK_DOWN.0
                || k == VK_UP.0
                || k == VK_NEXT.0
                || k == VK_PRIOR.0 =>
            {
                // SAFETY: a read-only query of this thread's keyboard state.
                let shift = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
                let back = k == VK_UP.0 || k == VK_PRIOR.0 || (k == VK_TAB.0 && shift);
                open.focus = focus::step(hits, open.focus, if back { -1 } else { 1 });
                open.dirty = true;
            }
            k if (k == VK_LEFT.0 || k == VK_RIGHT.0)
                && matches!(focused, Some((_, Role::Slider))) =>
            {
                let id = focused.map(|f| f.0).unwrap_or_default();
                let step = if k == VK_RIGHT.0 { 0.05 } else { -0.05 };
                if let Some(value) = self.slider_current(id).map(|v| v + step) {
                    self.with_panel(ui, bars, |panel, cx| {
                        panel.slide(id, value.clamp(0.0, 1.0), true, cx)
                    });
                }
            }
            k if k == VK_RETURN.0 || k == VK_SPACE.0 => {
                if let Some((id, _)) = focused {
                    self.target(id);
                    self.with_panel(ui, bars, |panel, cx| panel.activate(id, cx));
                }
            }
            _ => {}
        }
    }

    fn slider_current(&self, id: HitId) -> Option<f32> {
        self.open.as_ref()?.panel.slider_current(id)
    }

    /// Records hit `id`'s screen rectangle for the panel call that follows (`Cx::hit`).
    fn target(&mut self, id: HitId) {
        let origin = self.surface.origin();
        let rect = self
            .surface
            .shown()
            .hits
            .iter()
            .find(|h| h.id == id)
            .map(|h| h.rect);
        if let Some(open) = &mut self.open {
            if let Some(rect) = rect {
                open.hit = rect.offset(origin.0 as f32, origin.1 as f32);
            } else if open.kind == Kind::Launcher {
                // Ctrl+Enter can beat the next layout or a scrolling result.
                // Keep its menu inside the launcher instead of at the bar.
                open.hit = Rect::new(
                    origin.0 as f32 + open.size.0 as f32 / 2.0,
                    origin.1 as f32 + open.size.1 as f32 / 2.0,
                    1.0,
                    1.0,
                );
            }
        }
    }
}

/// A panel's display list and window size at scale `s`, as the screen shows it: its content,
/// cut at `max_height`, over its body (glass under an invisible hit fill, or the style's fill).
/// `state` is the hovered, pressed and focused hits.
pub fn build(
    panel: &dyn Panel,
    text: &mut glaze_ui::Text,
    look: &Look,
    s: f32,
    max_height: f32,
    state: (Option<HitId>, Option<HitId>, Option<HitId>),
    glass: bool,
) -> (glaze_ui::DisplayList, (u32, u32)) {
    build_at_least(panel, text, look, s, max_height, state, glass, 0.0)
}

fn retained_height(kind: Kind, glass: bool, previous: u32) -> f32 {
    // A search, dismissed group or disappearing media card can shrink the body.
    // Other glass flyouts keep their footprint through transient data updates.
    if glass && !matches!(kind, Kind::Notifications | Kind::Launcher | Kind::Quick) {
        previous as f32
    } else {
        0.0
    }
}

/// [`build`], never shorter than `min_height` device pixels.
#[allow(clippy::too_many_arguments)]
pub fn build_at_least(
    panel: &dyn Panel,
    text: &mut glaze_ui::Text,
    look: &Look,
    s: f32,
    max_height: f32,
    state: (Option<HitId>, Option<HitId>, Option<HitId>),
    glass: bool,
    min_height: f32,
) -> (glaze_ui::DisplayList, (u32, u32)) {
    build_animated(
        panel, text, look, s, max_height, state, glass, min_height, None,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_animated(
    panel: &dyn Panel,
    text: &mut glaze_ui::Text,
    look: &Look,
    s: f32,
    max_height: f32,
    state: (Option<HitId>, Option<HitId>, Option<HitId>),
    glass: bool,
    min_height: f32,
    motion: Option<&glaze_ui::interact::motion::InteractionMotion>,
) -> (glaze_ui::DisplayList, (u32, u32)) {
    let width = (panel.width() * s).round();
    let mut kit = Kit::new(text, look, s, width);
    kit.motion = motion;
    let pad = kit.pad();
    kit.limit = max_height - pad;
    (kit.hover, kit.pressed, kit.focus) = state;
    panel.view(&mut kit);
    let height = (kit.y + pad).round().max(min_height).min(max_height);
    let radius = look.radius_px(s);
    let Kit {
        mut list, theme, ..
    } = kit;
    list.focus = state.2;
    Kit::body(&mut list, (width, height), radius, &theme, glass);
    glaze_ui::geom::continuous::surface(&mut list, Rect::new(0.0, 0.0, width, height), look.glass_style.smoothing);
    (list, (width as u32, height as u32))
}

/// The gap between a flyout and its bar, and its margin to the screen's edges (design px).
const GAP: f32 = 8.0;

/// Where a `size` flyout of `kind` rests for `anchor` on `monitor`: under (or over) the
/// clicked module, centred on it, kept inside the work area; the launcher centred high on the
/// screen. (Win+N and Win+A anchor at the work area's top right corner, so they open there.)
pub fn place(
    kind: Kind,
    size: (i32, i32),
    anchor: Rect,
    monitor: &Monitor,
    scale: f32,
    below: bool,
) -> (i32, i32) {
    let gap = (GAP * scale).round() as i32;
    let (w, h) = size;
    let work = monitor.work;
    // A margin from the sides; vertically the bar's own band (and the gap) already separate.
    let left = work.x + gap;
    let right = (work.x + work.width - gap - w).max(left);
    let top = work.y;
    let bottom = (work.y + work.height - h).max(top);
    let x = match kind {
        // Centred on the work area (a side bar shifts it), like Windows 11's Start.
        Kind::Launcher => work.x + (work.width - w) / 2,
        _ => (anchor.left + anchor.width() / 2.0).round() as i32 - w / 2,
    };
    let y = match kind {
        Kind::Launcher => work.y + work.height / 5,
        _ if below => anchor.bottom.round() as i32 + gap,
        _ => anchor.top.round() as i32 - gap - h,
    };
    (x.clamp(left, right), y.clamp(top, bottom))
}

/// Whether `window` is still shown: a closing flyout hands the focus back only to such a
/// window, never to a shell panel that was dismissed meanwhile (Search, Start: cloaked).
fn on_screen(window: isize) -> bool {
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;
    let hwnd = HWND(window as *mut _);
    let mut cloaked = 0u32;
    // SAFETY: read-only queries; a stale handle just fails them.
    unsafe {
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        );
        IsWindowVisible(hwnd).as_bool() && cloaked == 0
    }
}

fn position(open: &Open, now: Instant) -> (i32, i32) {
    if open.motion_style != glaze_bars::style::MotionStyle::Slide {
        return open.origin;
    }
    let dy = open.motion.map_or(0, |m| m.offset(now, open.scale, open.below));
    (open.origin.0, open.origin.1 + dy)
}

/// Hit ids: a panel's controls are small numbers; list items `LIST + index`.
pub const LIST: HitId = 1000;

/// Config reload supplies the hook's atomic gate; missing executables leave Win+E untouched.
fn files_shortcut_enabled() -> bool {
    glaze_config::Config::load().is_ok_and(|c| c.experimental.files_default)
        && std::env::current_exe().is_ok_and(|p| p.with_file_name("glaze-files.exe").is_file())
}

fn open_files_shortcut() {
    use std::os::windows::process::CommandExt;
    if files_shortcut_enabled()
        && let Ok(path) = std::env::current_exe()
        && std::process::Command::new(path.with_file_name("glaze-files.exe"))
            .creation_flags(0x08000000)
            .spawn()
            .is_ok()
    {
        return;
    }
    glaze_bars::system::open("shell:profile".into());
}
