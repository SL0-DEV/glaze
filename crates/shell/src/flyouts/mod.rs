//! Native flyouts (docs/bars.md, "Flyouts"): calendar, quick settings, Wi-Fi, mixer,
//! notification center, launcher, power, tray overflow and language, each a panel drawn with
//! `glaze-ui` in one reused popup window, with engine glass under it (crate::glass).
//!
//! - **The seam.** The bars call [`open`] for every panel-opening click; the request is queued
//!   and [`Flyouts::process`] opens it in the same loop pass (content on screen in ms; data
//!   follows from provider lanes). Win, Win+N and Win+A come through `glaze_bars::flyouts::
//!   winkey` and open the launcher, notifications and quick settings.
//! - **One at a time, never overlapping.** Opening another replaces it; the same one again
//!   closes it. Quick settings' pages ([`Effect::Turn`]) take over the open panel in place, with
//!   the way back in their header ([`BACK`]) and on Escape. It closes on Escape, on a click elsewhere (deactivation), and when an action
//!   hands over to Windows.
//! - **Motion** uses the configured reveal on a shared ticker armed only while it moves.
//!   Once settled nothing redraws until its data changes.
//! - **Providers** run on lanes (`glaze_bars::flyouts::Lane`) started on first use and
//!   dropped a few seconds after the flyout closes; nothing polls while closed.

mod arranging;
mod ask;
mod batteries;
mod bluetooth;
pub(crate) mod calendar;
mod dismiss;
mod energy;
mod filter;
mod home;
#[cfg(test)]
mod glass_live;
mod keyboards;
pub(crate) mod kit;
mod language;
pub(crate) mod launcher;
pub(crate) mod limits;
mod level;
pub mod look;
mod menu_hold;
mod mixer;
pub(crate) mod notifications;
mod plans;
mod player;
mod plugin_panel;
mod power;
mod quick;
pub(crate) use launcher::actions::copy_secret;
pub(crate) use quick::data_image;
mod settings_pages;
pub mod folder;
pub mod shelf;
mod slider;
#[cfg(test)]
mod tests;
pub(crate) mod toasts;
mod tray;
mod turn;
mod weather;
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
use glaze_bars::flyouts::controls;
use glaze_bars::flyouts::index::Builder;
use glaze_bars::flyouts::mixer::MixerLane;
use glaze_bars::flyouts::quick::QuickLane;
use glaze_bars::flyouts::wifi::WifiLane;
use glaze_bars::flyouts::winkey::{self, Wants, WinKey};
use glaze_bars::flyouts::{self as providers, Done, Lane, Watched};
use glaze_bars::flyouts::notifications::Notification;
use glaze_bars::wake::{Msg, Waker};
use glaze_desktop::Monitor;
use glaze_ui::{
    Button, Event, Glass, HitId, Image, Kind as SurfaceKind, Rect, Role, Surface, SurfaceId,
    TextField, Theme, Ticker, Ui, focus,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_APPS, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_NEXT,
    VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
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
    /// The day at a glance, out of the live pill.
    Home,
    Quick,
    Wifi,
    Bluetooth,
    Mixer,
    /// The battery, the power mode and keeping the PC awake.
    Energy,
    Notifications,
    Launcher,
    /// Lock, sleep, sign out, restart and shut down.
    Power,
    TrayOverflow,
    Language,
    Weather,
    /// What is used up of the AI subscriptions.
    Limits,
    /// The files put aside to be dragged out again.
    Shelf,
    /// A folder's newest things, by [`folder::kind`].
    Folder(u16),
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
    /// A launcher command to run, in the launcher only when it has to show or ask something.
    command: Option<launcher::Command>,
}

thread_local! {
    static REQUESTS: RefCell<Vec<Request>> = const { RefCell::new(Vec::new()) };
    static SOUNDS: RefCell<Vec<(Option<Who>, winkey::Sound)>> = const { RefCell::new(Vec::new()) };
    static ANSWERS: RefCell<Vec<Notification>> = const { RefCell::new(Vec::new()) };
}

/// Opens flyout `kind` for `anchor_rect` (the clicked module, in physical **screen** pixels) on
/// `monitor`, or closes it when it is the one open. The bars' only entry point.
pub fn open(kind: Kind, anchor_rect: Rect, monitor: &Monitor) {
    ask_for(kind, anchor_rect, monitor, None);
}

/// Runs the launcher's command called `id` for a click on a bar. `false`: there is none.
pub fn run(id: &str, anchor: Rect, monitor: &Monitor) -> bool {
    let command = launcher::command(id);
    if command.is_some() {
        ask_for(Kind::Launcher, anchor, monitor, command);
    }
    command.is_some()
}

/// A program made louder, quieter or silent from a bar; `None`: the one in front.
pub fn program_sound(who: Option<Who>, key: winkey::Sound) {
    SOUNDS.with_borrow_mut(|sounds| sounds.push((who, key)));
}

/// Shows a notification as a card with its buttons, and its field open where it has one.
pub fn answer(note: Notification) {
    ANSWERS.with_borrow_mut(|answers| answers.push(note));
}

/// A program whose volume is asked for.
pub use level::Who;
/// Light or dark, for Glaze and the apps.
pub use launcher::set_dark;
/// The launcher's commands by id, with what each is called and its icon.
pub use launcher::commands;

fn ask_for(kind: Kind, anchor_rect: Rect, monitor: &Monitor, command: Option<launcher::Command>) {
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
            command,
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
    /// Another flyout replaces it.
    Switch(Kind),
    /// One of its pages takes its place, in the same panel and with a way back.
    Turn(Kind),
    Menu,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanelCommand {
    WifiDisconnect,
    WifiConnect(String),
    WifiForget(String),
    WifiSettings,
    MuteNotificationApp(String),
    UnmuteNotificationApp(String),
    /// A button of a notification of the center: its id, and which.
    PressNotification(u32, usize),
    /// Shows one as a card, to reply in its field.
    AnswerNotification(Box<Notification>),
    /// A plan or a to-do of the shared list.
    Forget(u64),
    /// Something with one thing on the shelf.
    Shelf(shelf::Act, u64),
    /// Something with one thing in the folder that is shown.
    Folder(folder::Act, PathBuf),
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
    /// The paired devices, or why they can't be listed.
    Bluetooth(Result<Vec<glaze_bars::flyouts::bluetooth::Device>, String>),
    Vpn(Vec<glaze_bars::flyouts::vpn::Profile>),
    Limits(Vec<glaze_config::limits::Account>),
    /// Whether a thing on the shelf is still where it was, and its picture.
    Shelf {
        id: u64,
        there: bool,
        picture: Option<Arc<Image>>,
    },
    /// What is in a folder; `None`: the same as before.
    Folder(PathBuf, Result<Option<folder::Found>, String>),
    /// A file as Windows shows it: what is in it, or its icon.
    FilePicture(PathBuf, Option<Arc<Image>>),
    /// Batteries that run low, each said once.
    Low(Vec<batteries::Low>),
    NotificationIcons(Vec<(String, Option<String>)>),
    /// What notifications can do beyond a click that opens their app.
    NotificationOffers(Vec<(u32, glaze_bars::flyouts::toast::Offer)>),
    NotificationAccess(Result<(), String>),
    Apps(Vec<glaze_bars::flyouts::index::App>),
    Files(Vec<glaze_bars::flyouts::index::RecentFile>),
    TypedPath {
        query: String,
        generation: u64,
        path: String,
        directory: Option<bool>,
    },
    IndexedFiles {
        query: String,
        hits: Option<Vec<glaze_index::Hit>>,
        progress: Option<glaze_index::Progress>,
    },
    /// Pictures and PDFs with the words of this query in them.
    WordsMet(String, Vec<glaze_index::words::Met>),
    Clipboard(glaze_bars::flyouts::clipboard::History),
    /// A window layout was kept, or why not.
    Layout(Result<glaze_bars::layouts::Layout, String>),
    /// What the launcher shows beside the result with this id.
    Details(String, launcher::Details),
    /// A row of the launcher's emoji, drawn at this size.
    Emoji(f32, Vec<(&'static str, Option<Arc<Image>>)>),
    /// Today's exchange rates, or `None` when they could not be had.
    Rates(Option<launcher::Rates>),
    /// The assistant's words, or why there are none.
    Answer {
        question: String,
        answer: Result<String, String>,
    },
    /// An action failed; the panel shows why.
    Failed(String),
    /// An action finished; the panel reads its state again.
    Done,
}

/// One panel's behaviour; the controller owns the window, motion and input routing.
pub trait Panel {
    fn search_palette(&self) -> bool {
        false
    }
    fn point_at(&mut self, _id: HitId) {}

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
    /// The files hit `id` stands for, which a drag of it takes to another program, and a picture
    /// for the pointer.
    fn carry(&self, _id: HitId) -> Option<(crate::shelf::Carry, Option<Arc<Image>>)> {
        None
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
    /// How wide slider `id`'s fill is at zero, in design pixels: the bar is as thick.
    fn slider_cap(&self, _id: HitId) -> f32 {
        28.0
    }
    /// Current model value for relative input, including changes since the last draw.
    fn slider_current(&self, _id: HitId) -> Option<f32> {
        None
    }
    /// Slider `id` at `value` (0..=1); `done` when the drag ends.
    fn slide(&mut self, _id: HitId, _value: f32, _done: bool, _cx: &mut Cx) -> Effect {
        Effect::None
    }
    /// The panel's scroll view, whose bar the pointer can hold.
    fn scrolls(&mut self) -> Option<&mut glaze_ui::Scroll> {
        None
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
    /// A key before the text field sees it: with Ctrl held, or Backspace. `None` leaves it to
    /// the field.
    fn chord(&mut self, _key: u16, _ctrl: bool, _shift: bool, _cx: &mut Cx) -> Option<Effect> {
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
    /// What Enter means while nothing has the keyboard's focus: the first thing typing found.
    fn first(&self) -> Option<HitId> {
        None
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
    /// The flyouts' window, for a text field of the panel's.
    pub window: HWND,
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
    devices: Option<Lane<()>>,
    pictures: Option<Lane<()>>,
    apps: Option<Lane<Builder>>,
    clipboard: Option<Lane<glaze_bars::flyouts::clipboard::ClipboardLane>>,
    emoji: launcher::EmojiPictures,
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

    /// Bluetooth devices and VPN connections: each answer takes Windows a moment.
    pub fn devices(&mut self, job: impl FnOnce() -> Reply + Send + 'static) {
        Self::run(&mut self.devices, "devices", || (), &self.replies, &self.waker, |()| job());
    }

    /// Files' pictures as Windows shows them.
    pub fn pictures(&mut self, job: impl FnOnce() -> Reply + Send + 'static) {
        let start = launcher::start_pictures;
        Self::run(&mut self.pictures, "pictures", start, &self.replies, &self.waker, |()| job());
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

    /// Ends every lane and the volume watch (a few seconds after the flyout closed). Whether
    /// any ran.
    fn release(&mut self) -> bool {
        let ran = self.quick.is_some()
            || self.mixer.is_some()
            || self.wifi.is_some()
            || self.devices.is_some()
            || self.pictures.is_some()
            || self.apps.is_some()
            || self.clipboard.is_some()
            || self.audio.is_some();
        self.quick = None;
        self.mixer = None;
        self.wifi = None;
        self.devices = None;
        self.pictures = None;
        self.apps = None;
        self.clipboard = None;
        self.emoji.rest();
        self.audio = None;
        ran
    }
}

/// A panel that changed and wants its next tick within this shows something moving.
const MOVING: Duration = Duration::from_millis(25);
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
            let motion = if timing.easing
                == glaze_ui::transition::Easing::Spring(glaze_ui::Spring::DEFAULT)
            {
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
    /// The panels this is a page of, the nearest last, and the width the page keeps (design px).
    from: Vec<(Kind, f32)>,
    /// The page before, while it gives way to this one.
    turn: Option<turn::Turn>,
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
    // Only deliberate pointer motion should supersede keyboard selection.
    pointer_anchor: Option<glaze_ui::Point>,
    /// Where the pointer rests over the panel.
    pointer: Option<glaze_ui::Point>,
    pressed: Option<HitId>,
    focus: Option<HitId>,
    /// The slider being dragged.
    drag: Option<slider::Drag>,
    swipe: Option<(HitId, glaze_ui::Point)>,
    /// Where the button went down on something that can be dragged out ([`Panel::carry`]).
    lift: Option<(HitId, glaze_ui::Point)>,
    /// The hit being activated, in screen px (for `Cx::hit`).
    hit: Rect,
    /// Shown yet, and how often it was drawn: in all, and once its motion had settled.
    shown: bool,
    draws: u32,
    settled_draws: u32,
    /// When the panel asked to be ticked.
    due: Option<Instant>,
    /// Something in it moves (a list that scrolls): it is ticked with the display's refresh.
    ticking: bool,
    dirty: bool,
    return_to: isize,
    /// A tray context menu borrows focus; observe dismissal and outside input until it ends.
    held: Option<menu_hold::Hold>,
    /// Observation-only outside-click and unfocused-Escape watcher active while this flyout is open.
    dismiss: dismiss::DismissWatch,
}

impl Open {
    /// The flyout a click on the bar opened, which another click closes.
    fn root(&self) -> Kind {
        self.from.first().map_or(self.kind, |from| from.0)
    }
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
    /// The loop's window, which the key hook asks whether the loop still answers.
    main: HWND,
    /// What the volume and media keys show.
    level: level::Level,
    arranging: arranging::Arranging,
    /// The launcher's, for those that unfold while typing.
    snippets: Vec<glaze_bars::config::Snippet>,
    /// Since when Ctrl and the Windows key are held to speak.
    speaking: Option<Instant>,
    /// New notifications, where Windows shows none.
    toasts: toasts::Toasts,
    /// Without Explorer, nobody else shows them.
    alone: bool,
    batteries: batteries::Batteries,
    plans: crate::agenda::Follow,
    /// The plan last told of, and whether that was at its time.
    told: Option<(u64, bool)>,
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
                devices: None,
                pictures: None,
                apps: None,
                clipboard: None,
                emoji: Default::default(),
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
            main,
            level: level::Level::new(waker),
            arranging: Default::default(),
            snippets: Vec::new(),
            speaking: None,
            toasts: toasts::Toasts::default(),
            alone: false,
            batteries: batteries::Batteries::new(),
            plans: Default::default(),
            told: None,
            foreground: HWND::default(),
            menu: Some(glaze_ui::Menu::new("App commands")?),
            index_due: Some(Instant::now() + Duration::from_secs(8)),
            _index_watch: Vec::new(),
            toggle: Toggle::default(),
        };
        flyouts.follow_session();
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
            self.open.as_ref().filter(|o| !o.ticking).and_then(|o| o.due),
            self.release_due,
            self.index_due,
            self.level.due(),
            self.arranging.due(),
            self.toasts.due(),
            self.plans.due(),
            Some(self.batteries.due()),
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
    pub fn config_changed(&mut self, ui: &Ui, bars: &Bars) {
        self.look = Look::load(&ui.text);
        self.look.install();
        self.follow_session();
        if let Some(open) = &mut self.open {
            open.scale = scale(open.kind, &open.monitor, &self.look, bars);
            // A changed scale or presentation invalidates the reveal bitmap.
            open.motion = None;
            open.snapshot = None;
            open.turn = None;
            open.motion_style = self.look.opening_style;
            open.interaction = glaze_ui::interact::motion::InteractionMotion::new(
                self.look.hover_motion,
                self.look.press_motion,
            );
            open.dirty = true;
        }
    }

    /// Takes the keys that are ours, and shows new notifications where nobody else does.
    fn follow_session(&mut self) {
        let alone = glaze_tweaks::sign_in::running();
        self.alone = alone;
        let config = glaze_bars::config::path().and_then(|p| glaze_bars::BarsConfig::load(&p)).ok();
        let live = config.as_ref().is_some_and(|c| {
            use glaze_bars::config::{Messages, Module, ModuleRef};
            let options = c.modules.get(&ModuleRef::Builtin(Module::Live));
            glaze_bars::actions::shows(c, Module::Live) && options.and_then(|o| o.messages) != Some(Messages::Off)
        });
        self.toasts.follow(alone || live, &self.lanes.waker, &self.lanes.icons);
        let hidden = config.as_ref().is_some_and(|c| c.taskbar_mode() == glaze_bars::TaskbarMode::Hide);
        let ours = self.look.win_key && hidden;
        let (arrange, mut tiling) = glaze_config::Config::load().map(|c| (c.arrange, c.tiling)).unwrap_or_default();
        // Windows that arrange themselves take the place of all that moves one by hand.
        let tiles = tiling.style != glaze_config::tiling::Style::Off;
        tiling.gaps = f64::from(arrange.gap);
        WinKey::set_tiling(if tiles { tiling.keybindings.clone() } else { Vec::new() });
        self.arranging.tile(tiling);
        self.arranging.follow(!tiles && !arrange.zones.is_empty(), &self.lanes.waker);
        self.snippets = config.as_ref().map(|c| c.launcher.snippets.clone()).unwrap_or_default();
        // One without a text yet has nothing to turn into.
        providers::unfold::set(self.snippets.iter().map(|s| if s.text.is_empty() { String::new() } else { s.short.clone() }));
        let wants = wanted_keys(alone)
            .with(Wants::TYPING, self.snippets.iter().any(|s| !s.short.is_empty()))
            .with(Wants::ARROWS, arrange.keys && !tiles)
            .with(Wants::DRAG, arrange.drag && !tiles)
            .with(Wants::TILING, tiles)
            .with(Wants::PANELS, ours)
            .with(Wants::DOCK, (ours || alone) && config.is_some_and(|c| c.dock.enabled));
        WinKey::set_wants(wants);
        if wants.any() != self.winkey.is_some() {
            self.winkey = wants
                .any()
                .then(|| WinKey::start(self.lanes.waker.clone(), self.main))
                .flatten();
        }
    }

    /// While a game is played no window is arranged.
    pub fn set_game_activity(&mut self, active: bool) {
        self.arranging.pause(active);
    }

    /// Windows that arranged themselves go back to where they were.
    pub fn stop_arranging(&mut self) {
        self.arranging = Default::default();
    }

    /// Whether `id` is one of the flyouts' windows.
    pub fn owns(&self, id: SurfaceId) -> bool {
        self.surface.id() == id
            || self.menu.as_ref().is_some_and(|m| m.owns(id))
            || self.level.owns(id)
            || self.toasts.owns(id)
            || self.arranging.owns(id)
    }

    /// Opens queued requests, takes provider results and worker news, ticks the panel and
    /// moves it. Call after each pass over the input.
    pub fn process(&mut self, ui: &mut Ui, bars: &mut Bars) {
        let requests = REQUESTS.with_borrow_mut(std::mem::take);
        for mut request in requests {
            if let Some(kind) = request.command.and_then(launcher::Command::panel) {
                (request.kind, request.command) = (kind, None);
            }
            if let Some(command) = request.command
                && self.run(ui, bars, &request, command)
            {
                continue;
            }
            self.toggle(ui, bars, request);
        }
        for (who, key) in SOUNDS.with_borrow_mut(std::mem::take) {
            self.program_sound(ui, bars, who, key);
        }
        self.toggle.settle(buttons_down);
        if bars.take_explorer_change() {
            self.follow_session();
        }
        if bars.take_display_change() {
            self.arranging.displays_changed();
        }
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
                Msg::Flyout(Done::Arrived(notes)) => self.arrived(ui, bars, notes),
                Msg::Flyout(Done::Pasting(pasting)) => {
                    if let Some(monitor) = monitor_at(None) {
                        self.toasts.pasting(ui, &self.look, pasting, &monitor);
                    }
                }
                Msg::Flyout(Done::Aim(aim)) => self.arranging.aim(ui, &self.look, aim),
                Msg::Flyout(Done::Unfold(hit)) => {
                    if let Some(snippet) = self.snippets.get(hit.at) {
                        launcher::unfold(&snippet.text, &hit);
                    }
                }
                Msg::Flyout(Done::WinKey(_, target)) if self.windows_key(ui, bars, target) => {}
                Msg::Flyout(Done::WinKey(at, target)) => {
                    if at.elapsed() <= Duration::from_millis(500) && bars.can_open_flyouts() {
                        self.win_key(ui, bars, target);
                    } else {
                        match target {
                            winkey::Target::Launcher | winkey::Target::Clipboard | winkey::Target::Emoji => {
                                glaze_bars::system::start_menu()
                            }
                            winkey::Target::Quick => {
                                glaze_bars::system::action_center(glaze_bars::actions::Panel::Quick)
                            }
                            winkey::Target::Notifications => glaze_bars::system::action_center(
                                glaze_bars::actions::Panel::Notifications,
                            ),
                            _ => self.win_key(ui, bars, target),
                        }
                    }
                }
                Msg::Flyout(Done::Changed(Watched::Core(Topic::Apps))) => {}
                msg => {
                    self.level.changed(ui, &self.look, &msg, || level_place(bars));
                    self.with_panel(ui, bars, |panel, cx| {
                        if panel.changed(&msg, cx) {
                            Effect::Redraw
                        } else {
                            Effect::None
                        }
                    })
                }
            }
        }
        for note in ANSWERS.take() {
            if let Some(monitor) = monitor_at(None) {
                self.toasts.answer(ui, &self.look, note, &monitor);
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
            if let Reply::Low(low) = reply {
                for low in low {
                    self.tell(ui, bars, toasts::low(low));
                }
                continue;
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
        self.level.tick(ui, &self.look, now);
        self.arranging.tick(ui, &self.look, now);
        self.toasts.tick(&self.look, now);
        self.remind(ui, bars, now);
        self.warn(ui, bars);
        self.batteries.tick(now, self.alone, &self.lanes.replies, &self.lanes.waker);
        if self.index_due.is_some_and(|at| at <= now) {
            self.index_due = None;
            self.lanes.apps(|builder| Reply::Apps(builder.build()));
        }
        if self
            .open
            .as_ref()
            .is_some_and(|o| o.ticking || o.due.is_some_and(|d| d <= now))
        {
            self.schedule_tick(ui, bars, now);
        }
        if self.release_due.is_some_and(|d| d <= now) {
            self.release_due = None;
            if self.open.is_none() {
                if self.lanes.release() {
                    log::debug!("flyouts: providers released");
                    // Their threads end first, then what all of it used goes back to Windows.
                    self.release_due = Some(now + Duration::from_secs(1));
                } else {
                    crate::widgets::release_heap();
                }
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
            self.follow_content(ui);
        }
        self.follow_field();
        self.animate(ui, Instant::now());
    }

    /// A live pill only says the PC's own volume, so a program's always shows by itself.
    fn program_sound(&mut self, ui: &mut Ui, bars: &Bars, who: Option<Who>, key: winkey::Sound) {
        if let Some(who) = who.or_else(Who::in_front) {
            self.level.program(ui, &self.look, who, key, panel_place(bars));
        }
    }

    /// What scrolling or a change brings under a resting pointer is what it points at. The
    /// launcher keeps its own choice until the pointer moves.
    fn follow_content(&mut self, ui: &mut Ui) {
        let Some(open) = self.open.as_mut().filter(|o| o.drag.is_none() && o.kind != Kind::Launcher) else { return };
        let Some(at) = open.pointer else { return };
        let id = self.surface.shown().hit_at(at).filter(|h| h.enabled).map(|h| h.id);
        if open.hover != id {
            open.hover = id;
            self.render(ui);
        }
    }

    /// Typing goes to the panel's text field, which can come and go while it is open.
    fn follow_field(&mut self) {
        let Some(open) = &self.open else { return };
        let field = open.panel.field();
        if field != self.surface.text_field().as_ref() {
            self.surface.set_text_field(field.cloned());
            if let Some(field) = field {
                field.focus();
            }
        }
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
            window: self.surface.hwnd(),
        };
        // A tick at `now` that changes nothing just reports the next deadline.
        let (changed, due) = open.panel.tick(now, &mut cx);
        open.dirty |= changed;
        open.due = due;
        open.ticking = changed && due.is_some_and(|due| due.saturating_duration_since(now) < MOVING);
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
            window: self.surface.hwnd(),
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
                        command: None,
                    };
                    self.show(ui, bars, request);
                }
            }
            Effect::Turn(kind) => self.turn(ui, bars, kind, false),
        }
    }

    /// A click, or the keyboard's, on hit `id` of the open panel.
    fn activate(&mut self, ui: &mut Ui, bars: &mut Bars, id: HitId) {
        if id == BACK {
            self.back(ui, bars);
        } else {
            self.with_panel(ui, bars, |panel, cx| panel.activate(id, cx));
        }
    }

    /// From a page back to its panel; whether there was a way back.
    fn back(&mut self, ui: &mut Ui, bars: &mut Bars) -> bool {
        let from = self.open.as_ref().and_then(|o| o.from.last().copied());
        if let Some((kind, _)) = from {
            self.turn(ui, bars, kind, true);
        }
        from.is_some()
    }

    /// Whether `command` needed nothing from the launcher and has been carried out.
    fn run(&mut self, ui: &mut Ui, bars: &mut Bars, request: &Request, command: launcher::Command) -> bool {
        let window = bars.external_foreground();
        let mut cx = Cx {
            lanes: &mut self.lanes,
            bars,
            images: &mut self.images,
            ui,
            look: &self.look,
            hit: request.anchor,
            scale: 1.0,
            window: self.surface.hwnd(),
        };
        command.runs_alone(window, &mut cx)
    }

    /// Opens `request`'s flyout, or closes it when it is the one open (see [`Toggle`]).
    fn toggle(&mut self, ui: &mut Ui, bars: &mut Bars, request: Request) {
        let open = self.open.as_ref().map(Open::root);
        match self.toggle.request(open, request.kind) {
            Step::Show => self.show(ui, bars, request),
            Step::Close => self.close(ui),
            Step::Nothing => {}
        }
    }

    /// Ctrl and the Windows key, held: it listens until one of them comes up. With Space it
    /// listens without them, until the keys are pressed again or nothing more is said.
    fn dictate(&mut self, key: winkey::Talk) {
        use glaze_desktop::typing::{Told, tell_listener};
        use winkey::Talk;
        /// Another key this soon after them was for one of Windows' own shortcuts.
        const SLOW: Duration = Duration::from_millis(1000);
        let press = || {
            if !tell_listener(Told::Again) {
                glaze_bars::system::open_app(glaze_config::programs::Program::Capture, &["--dictate"]);
            }
        };
        // A PC under load may still be starting it.
        let tell = |told| {
            let _ = std::thread::Builder::new().name("dictated".into()).spawn(move || {
                for _ in 0..100 {
                    if tell_listener(told) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            });
        };
        match key {
            Talk::Held => {
                press();
                self.speaking = Some(Instant::now());
            }
            Talk::Free if self.speaking.take().is_none() => press(),
            Talk::Free => {}
            Talk::Up if self.speaking.take().is_some() => tell(Told::Up),
            Talk::Up => {}
            Talk::Other => {
                if self.speaking.take_if(|since| since.elapsed() < SLOW).is_some() {
                    tell(Told::Forget);
                }
            }
        }
    }

    /// A key that opens no flyout and no app: it moves windows, or has a small panel of its own.
    /// Whether it is one.
    fn windows_key(&mut self, ui: &mut Ui, bars: &mut Bars, target: winkey::Target) -> bool {
        use glaze_bars::flyouts::language;
        use winkey::Target;
        match target {
            Target::Switch(key) => {
                self.close(ui);
                bars.switch(ui, key);
            }
            Target::Sound(key) => {
                self.level.sound(ui, &self.look, key, level_place(bars));
                bars.hear();
            }
            Target::ProgramSound(key) => self.program_sound(ui, bars, None, key),
            Target::Media(action) => self.level.media(action),
            Target::Arrange(step) => self.arranging.step(ui, &self.look, step),
            Target::Tile(command) => self.arranging.command(command),
            Target::App(place) => bars.dock_app(place.into()),
            Target::Desk(what) => glaze_bars::system::desk(what),
            Target::Dictate(key) => self.dictate(key),
            Target::Layout(side) => {
                // SAFETY: no preconditions.
                let front = unsafe { GetForegroundWindow() }.0 as isize;
                let step = language::step(front, side, self.level.layout_now());
                if let (Some(step), Some(place)) = (step, panel_place(bars)) {
                    self.level.layout(ui, &self.look, &step, place);
                }
            }
            _ => return false,
        }
        true
    }

    /// A shortcut of the Windows key. An app opens as itself; the launcher, notifications and
    /// quick settings are anchored where Windows puts them (the top bar's right end). The launcher
    /// opens on the monitor under the mouse; the others on the monitor of the app in front.
    fn win_key(&mut self, ui: &mut Ui, bars: &mut Bars, target: winkey::Target) {
        let (kind, command) = match target {
            winkey::Target::Launcher => (Kind::Launcher, None),
            winkey::Target::Clipboard => (Kind::Launcher, launcher::command("clipboard")),
            winkey::Target::Emoji => (Kind::Launcher, launcher::command("emoji")),
            winkey::Target::Notifications => (Kind::Notifications, None),
            winkey::Target::Quick => (Kind::Quick, None),
            winkey::Target::Tray => (Kind::TrayOverflow, None),
            winkey::Target::Files => return open_files(),
            winkey::Target::Settings => return glaze_bars::system::open("ms-settings:".into()),
            winkey::Target::Tasks => return glaze_bars::system::open("taskmgr.exe".into()),
            winkey::Target::Capture => return open_capture(),
            winkey::Target::WindowsCapture => return open_capture_extension(),
            winkey::Target::About => return glaze_bars::system::open("ms-settings:about".into()),
            winkey::Target::Power => (Kind::Power, None),
            // `windows_key` has the others.
            _ => return,
        };
        let at = if kind == Kind::Launcher {
            pointer()
        } else {
            let mut front = windows::Win32::Foundation::RECT::default();
            // SAFETY: read-only queries; `front` outlives the call.
            let found = unsafe { GetWindowRect(GetForegroundWindow(), &mut front) }.is_ok();
            found.then_some(((front.left + front.right) / 2, (front.top + front.bottom) / 2))
        };
        let Some(monitor) = monitor_at(at) else { return };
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
                command,
            },
        );
    }

    /// New notifications: shown unless their list is open or a fullscreen app is in front. The
    /// live pill says them where there is one, a card otherwise.
    fn arrived(&mut self, ui: &mut Ui, bars: &mut Bars, notes: Vec<Notification>) {
        if self.open.as_ref().is_some_and(|o| o.kind == Kind::Notifications)
            || glaze_desktop::fullscreen_app_in_front()
        {
            return;
        }
        let Some(monitor) = monitor_at(None) else { return };
        let muted = notifications::load_muted_apps();
        let pill = bars.has_live(&monitor);
        let (said, shown): (Vec<_>, Vec<_>) = notes
            .into_iter()
            .filter(|n| !muted.contains(&notifications::app_key(n)))
            .partition(|n| pill && bars.says(n, self.alone));
        for note in said {
            let icon = note.icon.as_deref().and_then(|path| Image::load(ui, std::path::Path::new(path)).ok()).map(Arc::new);
            bars.tell(note, icon);
        }
        if self.alone && !shown.is_empty() {
            self.toasts.arrived(ui, &self.look, shown, &monitor);
        }
    }

    /// A plan came near or starts: a sound at its time, and a card where no live pill says it.
    fn remind(&mut self, ui: &mut Ui, bars: &Bars, now: Instant) {
        if !self.plans.tick(now) {
            return;
        }
        let Some((event, minutes)) = &self.plans.near else { return };
        let told = (event.id, *minutes == 0);
        if self.told.replace(told) == Some(told) {
            return;
        }
        if told.1 {
            crate::bars::ring();
        }
        if let Some(monitor) = monitor_at(None).filter(|m| !bars.has_live(m)) {
            self.toasts.plan(ui, &self.look, event, *minutes, &monitor);
        }
    }

    /// An AI subscription got short: said once, in the live pill or as a card.
    fn warn(&mut self, ui: &mut Ui, bars: &mut Bars) {
        if let Some((name, what)) = bars.take_short() {
            self.tell(ui, bars, toasts::short(&name, what));
        }
    }

    /// One of Glaze's own notes, in the live pill or as a card.
    fn tell(&mut self, ui: &mut Ui, bars: &mut Bars, note: Notification) {
        let Some(monitor) = monitor_at(None) else { return };
        if bars.has_live(&monitor) {
            bars.tell(note, None);
        } else {
            self.toasts.say(ui, &self.look, note, &monitor);
        }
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

    /// The panel `request` asks for, or `None` when its plugin is gone.
    fn panel(&mut self, ui: &mut Ui, bars: &mut Bars, request: &Request, scale: f32) -> Option<Box<dyn Panel>> {
        let mut cx = Cx {
            lanes: &mut self.lanes,
            bars,
            images: &mut self.images,
            ui,
            look: &self.look,
            hit: request.anchor,
            scale,
            window: self.surface.hwnd(),
        };
        let cx = &mut cx;
        Some(match request.kind {
            Kind::Integration(provider) => crate::integrations::panel(provider),
            Kind::AppActions => crate::integrations::app_panel(),
            Kind::Calendar => Box::new(calendar::Calendar::new(cx)),
            Kind::Home => Box::new(home::Home::new(cx)),
            Kind::Quick => Box::new(quick::Quick::new(cx)),
            Kind::Wifi => Box::new(wifi::Wifi::new(cx)),
            Kind::Bluetooth => Box::new(bluetooth::Bluetooth::new(cx)),
            Kind::Mixer => Box::new(mixer::Mixer::new(cx)),
            Kind::Energy => Box::new(energy::Energy::new(cx)),
            Kind::Notifications => crate::integrations::notification_center(cx),
            Kind::Power => Box::new(power::Power::new(cx)),
            Kind::TrayOverflow => Box::new(tray::Overflow::new(cx)),
            Kind::Language => Box::new(language::Language::new(cx)),
            Kind::Weather => Box::new(weather::Weather::new(cx)),
            Kind::Limits => Box::new(limits::Limits::new(cx)),
            Kind::Shelf => Box::new(shelf::Shelf::new(cx)),
            Kind::Folder(number) => Box::new(folder::Folder::new(number, cx)?),
            Kind::Launcher => {
                let room = request.monitor.work.width as f32 / scale - 2.0 * GAP;
                let mut launcher = launcher::Launcher::new(cx, cx.window, room);
                if let Some(command) = request.command {
                    launcher.start_with(command, cx);
                }
                Box::new(launcher)
            }
            Kind::Plugin(number) => {
                Box::new(plugin_panel::PluginPanel::new(crate::bars::plugin_modules::panel_name(number)?))
            }
        })
    }

    /// Opens `request`'s panel: drawn, placed and shown at once; its data follows.
    fn show(&mut self, ui: &mut Ui, bars: &mut Bars, request: Request) {
        let started = Instant::now();
        if request.kind == Kind::Launcher {
            glaze_telemetry::used(glaze_telemetry::Feature::Launcher);
        }
        // A plugin restyled the `panel` surface since the look was read.
        let generation = crate::bars::plugin_style::generation();
        if std::mem::replace(&mut self.style_generation, generation) != generation {
            self.look = Look::load(&ui.text);
            self.look.install();
        }
        let return_to = bars.external_foreground();
        self.hide();
        self.release_due = None;
        let scale = scale(request.kind, &request.monitor, &self.look, bars);
        let Some(panel) = self.panel(ui, bars, &request, scale) else { return };
        let center_y = request.anchor.top + request.anchor.height() / 2.0;
        let monitor_mid = request.monitor.rect.y as f32 + request.monitor.rect.height as f32 / 2.0;
        self.open = Some(Open {
            kind: request.kind,
            panel,
            from: Vec::new(),
            turn: None,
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
            pointer_anchor: None,
            pointer: None,
            pressed: None,
            focus: None,
            drag: None,
            swipe: None,
            lift: None,
            hit: request.anchor,
            shown: false,
            draws: 0,
            settled_draws: 0,
            due: None,
            ticking: false,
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
            self.toggle.deactivated(open.root());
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
        let snapshot = open.snapshot.or_else(|| {
            glaze_ui::reveal::Snapshot::new(ui, self.surface.shown().clone(), open.size).ok()
        });
        let Some(snapshot) = snapshot else {
            return false;
        };
        let timing = glaze_ui::transition::Timing::new(
            true,
            LAUNCHER_CLOSE_MS,
            glaze_ui::transition::Easing::Bezier([0.25, 0.0, 0.4, 1.0]),
        );
        let glass = self.look.glass.map(|material| self.look.panel_material(material, open.scale));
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
        let keep = retained_height(open.kind, glass.is_some(), open.size.1);
        let (content, size, theme) = content(
            open.panel.as_ref(),
            &mut ui.text,
            &self.look,
            &View {
                scale: s,
                max_height,
                min_height: keep,
                state: (open.hover, open.pressed, open.focus),
                motion: Some(&open.interaction),
                from: open.from.first().map(|from| from.1),
            },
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
        // A page still turning in shows what it has now; it is presented whole at its end.
        if let Some(turn) = &mut open.turn
            && turn.replace(ui, &content, size)
        {
            return;
        }
        open.turn = None;
        let glassy = glass.is_some() && !open.panel.search_palette();
        let theme = self.look.body_theme(theme, glass.is_some());
        let list = on_body(content, size, &self.look, &theme, s, glassy);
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
            material: self.look.panel_material(material, s),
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
        if open.turn.is_some() {
            self.animate_turn(ui, now);
            return;
        }
        let Some(opening) = open.motion else {
            let _ = self.surface.set_alpha(255);
            let _ = self.surface.move_to(open.origin);
            self.ticker.schedule(open.ticking || open.interaction.moving());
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
                snap_rect(crate::bars::motion::reveal(open.motion_style).body(
                    full,
                    anchor,
                    opening.progress.value(now),
                ))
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
                        material: self.look.panel_material(material, open.scale),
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
            .schedule(open.motion.is_some() || open.ticking || open.interaction.moving());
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

    /// The launcher's own shortcuts, before RichEdit translates them into text.
    pub fn accelerator(
        &mut self,
        ui: &mut Ui,
        bars: &mut Bars,
        msg: &windows::Win32::UI::WindowsAndMessaging::MSG,
    ) -> bool {
        use windows::Win32::UI::Input::KeyboardAndMouse::{VK_BACK, VK_K, VK_MENU};
        use windows::Win32::UI::WindowsAndMessaging::WM_KEYDOWN;
        if msg.message != WM_KEYDOWN
            || msg.hwnd != self.surface.hwnd()
            || !self.open.as_ref().is_some_and(|o| o.kind == Kind::Launcher)
            || self.menu.as_ref().is_some_and(glaze_ui::Menu::is_open)
        {
            return false;
        }
        // SAFETY: read the input thread's key state. Leave AltGr and text selection to RichEdit.
        let down = |key: u16| (unsafe { GetKeyState(i32::from(key)) }) < 0;
        let key = msg.wParam.0 as u16;
        let (ctrl, shift) = (down(VK_CONTROL.0), down(VK_SHIFT.0));
        let held = msg.lParam.0 & (1 << 30) != 0;
        if down(VK_MENU.0) || !(ctrl || [VK_BACK.0, VK_SPACE.0].contains(&key)) {
            return false;
        }
        if held {
            return ctrl && [VK_K.0, VK_TAB.0].contains(&key);
        }
        self.sync_field(ui, bars);
        let mut taken = false;
        self.with_panel(ui, bars, |panel, cx| {
            let effect = panel.chord(key, ctrl, shift, cx);
            taken = effect.is_some();
            effect.unwrap_or(Effect::None)
        });
        taken
    }

    /// Input for the flyout's window.
    pub fn event(&mut self, ui: &mut Ui, bars: &mut Bars, id: SurfaceId, event: &Event) {
        if self.level.owns(id) {
            return self.level.event(ui, &self.look, event);
        }
        if self.arranging.owns(id) {
            return self.arranging.event(ui, event);
        }
        if self.toasts.owns(id) {
            if let Some(monitor) = monitor_at(None) {
                self.toasts.event(ui, &self.look, id, event, &monitor);
            }
            return;
        }
        if let Some(menu) = &mut self.menu
            && menu.owns(id)
        {
            if let Some(outcome) = menu.handle(ui, id, event) {
                // A click elsewhere ended the menu: it ends the flyout too, as it would have
                // without the menu, instead of taking the foreground back from what was clicked.
                // SAFETY: read-only foreground query.
                let elsewhere = matches!(event, Event::Deactivated)
                    && unsafe { GetForegroundWindow() } != self.surface.hwnd();
                if let glaze_ui::Outcome::Chosen(PanelCommand::AnswerNotification(note)) = outcome {
                    self.close(ui);
                    return answer(*note);
                }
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
        // Only the tray overflow wants double clicks (an icon's own), and the shelf, which opens
        // things with them; elsewhere it is a press, so a second quick click on a button works as
        // the first did.
        let event = &match *event {
            Event::DoubleClick(p, Button::Left)
                if self
                    .open
                    .as_ref()
                    .is_some_and(|o| !matches!(o.kind, Kind::TrayOverflow | Kind::Shelf)) =>
            {
                Event::Press(p, Button::Left)
            }
            event => event,
        };
        if let Some(open) = &mut self.open
            && open.drag.is_none()
            && let Some(scroll) = open.panel.scrolls()
        {
            let touch = scroll.pointer(event, Instant::now());
            open.dirty |= touch != glaze_ui::Touch::None;
            if touch == glaze_ui::Touch::Taken {
                match *event {
                    // The bar goes on following beyond the panel.
                    // SAFETY: our own window; the release below or a lost capture ends it.
                    Event::Press(..) => drop(unsafe { SetCapture(self.surface.hwnd()) }),
                    // SAFETY: this thread's capture, taken by the press.
                    Event::Release(..) => drop(unsafe { ReleaseCapture() }),
                    _ => {}
                }
                return;
            }
        }
        match *event {
            Event::Move(p) => {
                if self.lift(ui, Some(p.at)) {
                    return;
                }
                let hit = self.surface.shown().hit_at(p.at).filter(|h| h.enabled);
                let id = hit.map(|h| h.id);
                if let Some(open) = &mut self.open {
                    open.pointer = Some(p.at);
                }
                if let Some(drag) = self.open.as_mut().and_then(|o| o.drag.as_mut()) {
                    let previous = drag.value;
                    drag.update(p.at.x);
                    let drag = *drag;
                    if previous != drag.value {
                        self.with_panel(ui, bars, |panel, cx| {
                            panel.slide(drag.id, drag.value, false, cx)
                        });
                    }
                } else if let Some(open) = &mut self.open {
                    if open.kind == Kind::Launcher {
                        let anchor = open.pointer_anchor.get_or_insert(p.at);
                        if (p.at.x - anchor.x).hypot(p.at.y - anchor.y) <= 3.0 * open.scale {
                            return;
                        }
                        *anchor = p.at;
                        if open.hover == id {
                            return;
                        }
                        if let Some(id) = id {
                            open.panel.point_at(id);
                            open.focus = None;
                        }
                    } else if open.hover == id {
                        return;
                    }
                    open.hover = id;
                    open.dirty = true;
                }
            }
            Event::Leave => {
                self.lift(ui, None);
                if let Some(open) = &mut self.open {
                    open.pointer = None;
                }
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
                    open.lift = open.panel.carry(hit.id).map(|_| (hit.id, p.at));
                    open.focus = None;
                    open.dirty = true;
                }
                if hit.role == Role::Slider {
                    // SAFETY: our own window, released on release or capture loss.
                    unsafe { SetCapture(self.surface.hwnd()) };
                    if let Some(open) = &mut self.open {
                        let cap = open.panel.slider_cap(hit.id);
                        let drag = slider::Drag::start(hit.id, hit.rect, cap, open.scale, p.at.x);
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
                open.lift = None;
                if swipe.is_some() || open.drag.is_some() {
                    // SAFETY: this thread owns the capture started by a card or slider.
                    let _ = unsafe { ReleaseCapture() };
                }
                open.dirty = true;
                if let Some(mut drag) = open.drag.take() {
                    drag.update(p.at.x);
                    self.with_panel(ui, bars, |panel, cx| {
                        panel.slide(drag.id, drag.value, true, cx)
                    });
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
                    self.activate(ui, bars, id);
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
                    self.context(ui, bars, id);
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
                    open.lift = None;
                    open.dirty = true;
                    if let Some(drag) = open.drag.take() {
                        self.with_panel(ui, bars, |panel, cx| {
                            panel.slide(drag.id, drag.value, true, cx)
                        });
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
                self.activate(ui, bars, hit);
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
                    self.activate(ui, bars, hit);
                } else {
                    self.with_panel(ui, bars, |panel, cx| panel.submit(cx));
                }
            }
            // A tray menu borrows focus; `follow_held` decides when to resume or dismiss.
            // Alt+F4.
            Event::Close => self.close(ui),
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

    /// Starts dragging what the button went down on once the pointer is a few pixels from there,
    /// or left the panel (`None`). Whether it did.
    fn lift(&mut self, ui: &mut Ui, at: Option<glaze_ui::Point>) -> bool {
        let Some(open) = &mut self.open else { return false };
        let Some((id, from)) = open.lift else { return false };
        if at.is_some_and(|at| (at.x - from.x).hypot(at.y - from.y) <= 5.0 * open.scale) {
            return false;
        }
        (open.lift, open.pressed, open.hover, open.dirty) = (None, None, None, true);
        let Some((what, image)) = open.panel.carry(id) else { return false };
        let picture = shelf::picture(ui, &self.look.theme(), open.scale, image, what.files.len());
        crate::shelf::carry(what, picture);
        true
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
            if open.kind == Kind::Launcher {
                open.hover = None;
                open.pointer_anchor = None;
            }
        }
    }

    fn key(&mut self, ui: &mut Ui, bars: &mut Bars, key: u16) {
        if self
            .open
            .as_ref()
            .is_some_and(|o| o.panel.field().is_some())
        {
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
                if open.kind == Kind::Launcher {
                    open.hover = None;
                    open.pointer_anchor = None;
                }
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
            k if k == VK_ESCAPE.0 => {
                if !self.back(ui, bars) {
                    self.close(ui);
                }
            }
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
                let first = || (k == VK_RETURN.0).then(|| open.panel.first()).flatten();
                if let Some(id) = focused.map(|f| f.0).or_else(first) {
                    self.target(id);
                    self.activate(ui, bars, id);
                }
            }
            k if k == VK_APPS.0 => {
                if let Some(id) = focused.map(|f| f.0).or_else(|| open.panel.first()) {
                    self.context(ui, bars, id);
                }
            }
            _ => {}
        }
    }

    /// A right click on `id`, or the keyboard's menu key. A tray icon's menu is its program's: the
    /// panel stays open behind it.
    fn context(&mut self, ui: &mut Ui, bars: &mut Bars, id: HitId) {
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

/// Shows a small panel of its own, `list` without a body, at `origin`: on the flyouts' body, with
/// their glass under it.
fn present_on_glass(
    ui: &mut Ui,
    look: &Look,
    surface: &mut Surface,
    origin: (i32, i32),
    size: (u32, u32),
    s: f32,
    list: glaze_ui::DisplayList,
) -> Result<()> {
    let glass = glaze_ui::glass::style();
    let theme = look.body_theme(look.theme(), glass.is_some());
    let list = on_body(list, size, look, &theme, s, glass.is_some());
    surface.set_glass_style(look.glass_style);
    surface.set_glass(glass.map(|material| Glass {
        body: Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32),
        radius: look.radius_px(s),
        material: look.panel_material(material, s),
    }));
    surface.present(ui, origin, size, list).map(|_| ())
}

/// `list` on a body of its own, as [`build`] gives a panel.
fn on_body(
    mut list: glaze_ui::DisplayList,
    size: (u32, u32),
    look: &Look,
    theme: &Theme,
    s: f32,
    glass: bool,
) -> glaze_ui::DisplayList {
    let (width, height) = (size.0 as f32, size.1 as f32);
    Kit::body(&mut list, (width, height), look.radius_px(s), theme, glass);
    glaze_ui::geom::continuous::surface(&mut list, Rect::new(0.0, 0.0, width, height), look.glass_style.smoothing);
    list
}

/// The pointer, on the screen.
fn pointer() -> Option<(i32, i32)> {
    let mut cursor = windows::Win32::Foundation::POINT::default();
    // SAFETY: a read-only query into a local.
    unsafe { GetCursorPos(&mut cursor) }.ok()?;
    Some((cursor.x, cursor.y))
}

/// The monitor at a point, else the primary one.
fn monitor_at(point: Option<(i32, i32)>) -> Option<Monitor> {
    let monitors = glaze_desktop::monitor_infos();
    let at = |m: &&Monitor| point.is_some_and(|(x, y)| m.rect.contains_point(x, y));
    monitors
        .iter()
        .find(at)
        .or_else(|| monitors.iter().find(|m| m.primary))
        .or_else(|| monitors.first())
        .cloned()
}

/// Where the volume or a song shows: as [`panel_place`], and nowhere where a bar's live pill
/// says it.
fn level_place(bars: &Bars) -> Option<level::Place> {
    monitor_at(pointer()).filter(|monitor| !bars.has_live(monitor)).and_then(|_| panel_place(bars))
}

/// Where a key's small panel shows: on the pointer's monitor, over its dock. Nowhere over a
/// fullscreen app.
fn panel_place(bars: &Bars) -> Option<level::Place> {
    if glaze_desktop::fullscreen_app_in_front() {
        return None;
    }
    let monitor = monitor_at(pointer())?;
    let work = monitor.work;
    let bottom = work.y + work.height;
    let bottom = bars.dock_top(&monitor).map_or(bottom, |dock| dock.min(bottom));
    Some(level::Place { bottom: (work.x + work.width / 2, bottom), scale: monitor.dpi.max(96) as f32 / 96.0 })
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
    // So do the pages that unfold a list or ask for a password, and the home panel's day.
    let steady = !matches!(
        kind,
        Kind::Notifications | Kind::Launcher | Kind::Quick | Kind::Wifi | Kind::Bluetooth | Kind::Mixer | Kind::Energy | Kind::Home
    );
    if glass && steady {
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
    let view = View { scale: s, max_height, min_height, state, motion: None, from: None };
    let (list, size, theme) = content(panel, text, look, &view);
    // The launcher needs a legible base even when the compositor hasn't supplied glass.
    (on_body(list, size, look, &theme, s, glass && !panel.search_palette()), size)
}

/// How a panel is looked at while it is drawn.
struct View<'a> {
    /// Device px per design px.
    scale: f32,
    /// Its height is kept between these, in device px.
    max_height: f32,
    min_height: f32,
    /// The hovered, pressed and focused hits.
    state: (Option<HitId>, Option<HitId>, Option<HitId>),
    motion: Option<&'a glaze_ui::interact::motion::InteractionMotion>,
    /// For a page: the width of the panel it belongs to. Its header then has the way back.
    from: Option<f32>,
}

/// A panel's content without its body, the size of both, and the theme the panel is drawn in
/// (the launcher makes its own of the look's).
fn content(
    panel: &dyn Panel,
    text: &mut glaze_ui::Text,
    look: &Look,
    view: &View,
) -> (glaze_ui::DisplayList, (u32, u32), Theme) {
    let width = (view.from.unwrap_or_else(|| panel.width()) * view.scale).round();
    let mut kit = Kit::new(text, look, view.scale, width);
    kit.motion = view.motion;
    kit.back = view.from.is_some();
    let pad = kit.pad();
    kit.limit = view.max_height - pad;
    (kit.hover, kit.pressed, kit.focus) = view.state;
    panel.view(&mut kit);
    let height = (kit.y + pad).round().max(view.min_height).min(view.max_height);
    let (mut list, theme) = (kit.list, kit.theme);
    list.focus = view.state.2;
    (list, (width as u32, height as u32), theme)
}

/// Device px per design px of a flyout on `monitor`: the launcher has a size of its own.
fn scale(kind: Kind, monitor: &Monitor, look: &Look, bars: &Bars) -> f32 {
    let own = if kind == Kind::Launcher { bars.config().launcher.size.scale() } else { 1.0 };
    monitor.dpi.max(96) as f32 / 96.0 * look.scale * own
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
    let dy = open
        .motion
        .map_or(0, |m| m.offset(now, open.scale, open.below));
    (open.origin.0, open.origin.1 + dy)
}

/// Hit ids: a panel's controls are small numbers; list items `LIST + index`.
pub const LIST: HitId = 1000;
/// The way back from a page to its panel (`kit::header`), which the controller takes itself.
pub const BACK: HitId = HitId::MAX;

/// The shortcuts of Windows' own tools that Glaze has (`config.json`). An app that isn't
/// installed leaves its shortcut to Windows. `alone`: Explorer doesn't run, so what it showed for
/// a key is ours in any case.
fn wanted_keys(alone: bool) -> Wants {
    use glaze_config::programs::Program;
    let Ok(config) = glaze_config::Config::load() else {
        return Wants::default();
    };
    let has = |app: Program| app.path().is_some();
    Wants::default()
        .with(Wants::FILES, config.experimental.files_default && has(Program::Files))
        .with(Wants::CAPTURE, config.capture.shortcuts && has(Program::Capture))
        .with(Wants::BOARD_EXT, !config.capture.shortcuts && has(Program::Capture))
        .with(Wants::TASKS, config.replace.tasks && has(Program::Tasks))
        .with(Wants::SETTINGS, config.replace.settings && has(Program::Settings))
        .with(Wants::SEARCH, config.replace.search)
        .with(Wants::SWITCHER, config.replace.switcher || alone)
        .with(Wants::SOUND, config.replace.volume || alone)
        .with(Wants::SPEECH, config.dictation.shortcut && has(Program::Capture))
        .with(Wants::ALONE, alone)
}

fn open_files() {
    use glaze_config::programs::Program;
    if !glaze_bars::system::open_app(Program::Files, &[]) {
        glaze_bars::system::open("shell:profile".into());
    }
}

/// Capture gets the keyboard as well as the screen: our injected key was the last input, so the
/// right to come to the front is ours to pass on.
fn open_capture() {
    use glaze_config::programs::Program;
    if !glaze_bars::system::open_app(Program::Capture, &[]) {
        glaze_bars::system::open("ms-screenclip:".into());
    }
}

/// Companion extension alongside Windows' own capture engine (`Win+Shift+S` / `Print Screen` when
/// Glaze is not replacing Windows Snipping Tool). Never opens `ms-screenclip:` because Windows
/// received the key itself.
fn open_capture_extension() {
    use glaze_config::programs::Program;
    let _ = glaze_bars::system::open_app(Program::Capture, &["--capture-ext"]);
}

/// Glaze Capture's color picker.
fn pick_color() {
    use glaze_config::programs::Program;
    glaze_bars::system::open_app(Program::Capture, &["--color"]);
}

/// Files' map of what fills `drive`, or the drive in Explorer where Files isn't installed.
pub(crate) fn open_storage(drive: char) {
    use glaze_config::programs::Program;
    if !glaze_bars::system::open_app(Program::Files, &["--", &format!("storage:{drive}:\\")]) {
        glaze_bars::system::open(format!("{drive}:\\"));
    }
}
