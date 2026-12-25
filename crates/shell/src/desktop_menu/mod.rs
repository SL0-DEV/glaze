//! Glaze's own right-click menu for the bare desktop (on by default, `desktop_menu.enabled`;
//! docs/desktop-extras.md).
//!
//! The hook swallows likely bare clicks and posts them to the shell inbox. Separate STA
//! workers refresh the icon map and confirm presses, so a slow scan cannot delay a menu.
//! After release the UI shows the confirmed menu or replays the click to Windows.
//! - The **shell menu's helper** ([`shell_menu`]), a process of its own, holds the desktop folder's own
//!   context menu (New, the shell extensions), built ahead of time so the menu opens without waiting for it.
//!
//! The hook is not installed at all while a fullscreen app is in front, the session is locked or
//! the display is off (`Shift`+right-click is always native).

mod hook;
pub mod items;
pub mod shell_menu;

use glaze_desktop::desktop_wallpaper::Apartment;
use std::process::Command as Process;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use glaze_config::DesktopMenu as MenuConfig;
use glaze_desktop::clipboard_file;
use glaze_desktop::desktop_hit::IconMap;
use glaze_desktop::desktop_view::{self, DesktopView, SortKey};
use glaze_desktop::hold::Fact;
use glaze_desktop::{ControlWindow, WM_FACT, fullscreen_app_in_front};
use glaze_ui::{Event, Image, Menu, Outcome, SurfaceId, Tokens, Ui, screen_at};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, HWINEVENTHOOK, IUIAutomation, SetWinEventHook, UIA_ListItemControlTypeId,
    UnhookWinEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, KillTimer, SetTimer,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP, WM_TIMER,
};
use windows::core::w;

use self::hook::{HookThread, ICONS, ICONS_DIRTY_QUEUED, MENU_OPEN, replay_right_click, unpack};
use self::items::{Command, Sources, ViewState};
use self::shell_menu::ShellMenu;
use crate::apps;
use crate::inbox::{self, Msg};

// Inbox messages of the desktop menu.
const WM_RECHECK: u32 = WM_APP + 40;
const WM_REQUEST: u32 = WM_APP + 41;
const WM_RELEASE: u32 = WM_APP + 42;
const WM_OUTSIDE: u32 = WM_APP + 43;
const WM_ICONS_DIRTY: u32 = WM_APP + 44;

/// A refresh of the icon rectangles this long after the last click on the desktop (long enough
/// for Explorer to have moved the icon).
const ICONS_SETTLE_MS: u32 = 300;
const ICONS_TIMER: usize = 1;
const CLICK_TIMER: usize = 2;
const WM_ANSWER: u32 = WM_APP + 46;
const WM_ICONS: u32 = WM_APP + 47;
const CONFIRM_MS: u32 = 180;

/// A foreground change is already queued for a hook recheck.
static RECHECK_QUEUED: AtomicBool = AtomicBool::new(false);

/// Everything the menu takes from the config and the theme. Replaced as a whole by
/// [`DesktopMenu::update`]; read each time the menu opens.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub menu: MenuConfig,
    pub tokens: Tokens,
}

type Answer = Option<(ViewState, Option<items::Item>)>;

struct Pending {
    at: (i32, i32),
    answer: mpsc::Receiver<(Instant, Answer)>,
    deadline: Option<Instant>,
}

impl Pending {
    /// No decision before release. Compare completion time too, since WM_TIMER can be delayed.
    fn decision(&self, now: Instant) -> Option<Answer> {
        let deadline = self.deadline?;
        match self.answer.try_recv() {
            Ok((finished, answer)) if finished <= deadline => Some(answer),
            Err(mpsc::TryRecvError::Empty) if now < deadline => None,
            _ => Some(None),
        }
    }
}

struct Check {
    at: (i32, i32),
    reply: mpsc::Sender<(Instant, Answer)>,
}

fn confirm(at: (i32, i32)) -> Answer {
    let _sta = Apartment::enter().ok()?;
    let uia = create_uia().ok()?;
    // SAFETY: both interfaces are used and released in this apartment.
    let kind = unsafe {
        uia.ElementFromPoint(POINT { x: at.0, y: at.1 })
            .and_then(|element| element.CurrentControlType())
    }
    .ok()?;
    if kind == UIA_ListItemControlTypeId {
        return None;
    }
    let mut state = view_state();
    state.rotating = glaze_config::Config::load()
        .is_ok_and(|config| config.wallpaper_enabled && config.rotation.every > 0);
    Some((state, files_app_item()))
}

/// The running desktop menu; dropping it removes the hook and destroys the menu's windows.
pub struct DesktopMenu {
    settings: Settings,
    /// The menu's look: the top bar's theme (the kit's menu tokens), read on the first open after
    /// the settings change, so the desktop, dock and tray menus and the bar look alike.
    themed: Option<Tokens>,
    menu: Menu<Command>,
    /// The shell's own menu (New, extensions); `None` if its worker could not start.
    shell: Option<ShellMenu>,
    /// Glaze's mark, for its own items only where no icon font has their glyphs.
    icon: Option<Arc<Image>>,
    check: mpsc::SyncSender<Check>,
    refresh: mpsc::Sender<Option<Command>>,
    maps: mpsc::Receiver<IconMap>,
    hook: HookThread,
    pending: Option<Pending>,
    locked: bool,
    display_off: bool,
    hook_on: bool,
    /// Where the menu was opened: "Show more options" replays the click there.
    opened_at: (i32, i32),
    /// An icon refresh is scheduled (a timer on the inbox window).
    icons_timer: bool,
    inbox: HWND,
    _control: Option<ControlWindow>,
    foreground: Option<HWINEVENTHOOK>,
}

impl DesktopMenu {
    /// Starts the hook thread and makes the menu's windows; `inbox` is the shell's inbox window.
    pub fn start(settings: Settings, inbox: HWND) -> Result<Self> {
        let (check, checks) = mpsc::sync_channel::<Check>(1);
        std::thread::Builder::new()
            .name("desktop click".into())
            .spawn(move || {
                for request in checks {
                    let result = confirm(request.at);
                    if request.reply.send((Instant::now(), result)).is_ok() {
                        inbox::post(WM_ANSWER, 0);
                    }
                }
            })?;
        let (refresh, requests) = mpsc::channel::<Option<Command>>();
        let (send, maps) = mpsc::channel();
        std::thread::Builder::new()
            .name("desktop icons".into())
            .spawn(move || {
                while let Ok(first) = requests.recv() {
                    let Ok(_sta) = Apartment::enter() else { break };
                    // Keep commands in order, with one icon scan for the batch.
                    for command in std::iter::once(first).chain(requests.try_iter()).flatten() {
                        if let Err(error) = run_on_desktop(command) {
                            log::warn!("desktop menu: {error:#}");
                        }
                    }
                    if let Ok(rects) = DesktopView::open().and_then(|view| view.icon_rects()) {
                        if send.send(IconMap::new(rects)).is_err() {
                            break;
                        }
                        inbox::post(WM_ICONS, 0);
                    }
                }
            })?;
        let control = ControlWindow::new(w!("glaze.desktopmenu.control"))
            .inspect_err(|e| log::warn!("desktop menu: no lock/display notifications: {e:#}"))
            .ok();
        let icon_px = icon_pixels(&settings.tokens, screen_at(0, 0).dpi);
        let shell = ShellMenu::start(icon_px)
            .inspect_err(|e| log::warn!("desktop menu: no shell extensions: {e:#}"))
            .ok();
        let icon = mark(icon_px as u32);
        let mut menu = Self {
            settings,
            themed: None,
            menu: Menu::new("Glaze desktop menu")?,
            shell,
            icon,
            check,
            refresh,
            maps,
            hook: HookThread::spawn()?,
            pending: None,
            locked: false,
            display_off: false,
            hook_on: false,
            opened_at: (0, 0),
            icons_timer: false,
            inbox,
            _control: control,
            foreground: watch_foreground(),
        };
        menu.sync_hook();
        Ok(menu)
    }

    /// New items or look, used from the next time the menu opens.
    pub fn update(&mut self, settings: Settings) {
        self.settings = settings;
        self.themed = None;
    }

    /// An inbox message for the menu (or a `WM_FACT` from the control window).
    pub fn handle(&mut self, ui: &mut Ui, msg: Msg) {
        match msg.message {
            WM_REQUEST => {
                let at = unpack(msg.lparam);
                self.cancel_click();
                let (reply, answer) = mpsc::channel();
                // A full or disconnected queue drops the sender, selecting native replay.
                let _ = self.check.try_send(Check { at, reply });
                self.pending = Some(Pending {
                    at,
                    answer,
                    deadline: None,
                });
            }
            WM_RELEASE => {
                if let Some(pending) = &mut self.pending {
                    // SAFETY: one timer on our inbox, cancelled on completion or replacement.
                    let armed =
                        unsafe { SetTimer(Some(self.inbox), CLICK_TIMER, CONFIRM_MS, None) };
                    let ms = if armed == 0 { 0 } else { CONFIRM_MS };
                    MENU_OPEN.store(true, Ordering::Relaxed);
                    pending.deadline = Some(Instant::now() + Duration::from_millis(ms.into()));
                    self.finish_click(ui);
                }
            }
            WM_ANSWER => self.finish_click(ui),
            WM_TIMER if msg.wparam == CLICK_TIMER => self.finish_click(ui),
            WM_ICONS => {
                if let Some(map) = self.maps.try_iter().last()
                    && let Ok(mut icons) = ICONS.write()
                {
                    *icons = map;
                }
            }
            WM_OUTSIDE => {
                self.cancel_click();
                let (x, y) = unpack(msg.lparam);
                if !self.menu.contains(x, y) {
                    self.menu.close();
                    MENU_OPEN.store(false, Ordering::Relaxed);
                }
            }
            WM_RECHECK => {
                RECHECK_QUEUED.store(false, Ordering::Relaxed);
                self.sync_hook();
            }
            WM_FACT => match Fact::from_wparam(msg.wparam) {
                Some(Fact::SessionLocked) => {
                    self.locked = msg.lparam != 0;
                    self.sync_hook();
                }
                Some(Fact::DisplayOff) => {
                    self.display_off = msg.lparam != 0;
                    self.sync_hook();
                }
                _ => {}
            },
            WM_ICONS_DIRTY => {
                // Debounce: the refresh runs once the clicking has stopped.
                // SAFETY: a timer on the inbox window; replacing it restarts the wait.
                self.icons_timer =
                    unsafe { SetTimer(Some(self.inbox), ICONS_TIMER, ICONS_SETTLE_MS, None) } != 0;
            }
            WM_TIMER if msg.wparam == ICONS_TIMER && self.icons_timer => {
                // SAFETY: kills the timer set above.
                let _ = unsafe { KillTimer(Some(self.inbox), ICONS_TIMER) };
                self.icons_timer = false;
                ICONS_DIRTY_QUEUED.store(false, Ordering::Relaxed);
                self.refresh_icons();
            }
            _ => {}
        }
    }

    /// Input for one of the menu's windows. Returns whether it was the menu's.
    pub fn on_event(&mut self, ui: &mut Ui, id: SurfaceId, event: &Event) -> bool {
        if !self.menu.owns(id) {
            return false;
        }
        match self.menu.handle(ui, id, event) {
            Some(Outcome::Chosen(command)) => self.run(command),
            Some(Outcome::Closed) => MENU_OPEN.store(false, Ordering::Relaxed),
            None => {}
        }
        true
    }

    /// Installs the hook unless a fullscreen app is in front, the session is locked or the
    /// display is off.
    fn sync_hook(&mut self) {
        let wanted = !self.locked && !self.display_off && !fullscreen_app_in_front();
        if wanted != self.hook_on {
            if !wanted {
                self.cancel_click();
            }
            self.hook_on = wanted;
            self.hook.set(wanted);
            log::debug!("desktop menu: hook {}", if wanted { "on" } else { "off" });
            if wanted {
                self.refresh_icons();
            }
        }
    }

    fn refresh_icons(&self) {
        let _ = self.refresh.send(None);
    }

    fn cancel_click(&mut self) {
        if self.pending.take().is_some() {
            MENU_OPEN.store(false, Ordering::Relaxed);
            // SAFETY: only cancels this menu's timer.
            let _ = unsafe { KillTimer(Some(self.inbox), CLICK_TIMER) };
        }
    }

    fn finish_click(&mut self, ui: &mut Ui) {
        let Some(pending) = &self.pending else { return };
        let Some(verdict) = pending.decision(Instant::now()) else {
            return;
        };
        let at = pending.at;
        self.cancel_click();
        // A delayed reply must never replay a click onto a newly arrived app window.
        use glaze_desktop::desktop_hit::{Under, under};
        if under(POINT { x: at.0, y: at.1 }) != Under::Desktop {
            return;
        }
        if let Some((state, files)) = verdict {
            self.show(ui, at, state, files);
        } else {
            replay_right_click(at);
            self.refresh_icons();
        }
    }

    fn show(&mut self, ui: &mut Ui, at: (i32, i32), state: ViewState, files: Option<items::Item>) {
        let started = std::time::Instant::now();
        self.opened_at = at;
        let screen = screen_at(at.0, at.1);
        let snapshot = self.shell.as_mut().and_then(|shell| shell.open(icon_pixels(&self.settings.tokens, screen.dpi)));
        let plugins = crate::widgets::plugin_events::menu_items();
        let sources = Sources {
            plugins: &plugins,
            shell: snapshot.as_deref(),
            // Glyphs first; Glaze's mark only where neither icon font is installed.
            glaze: self.icon.as_ref().filter(|_| {
                !ui.text.has_family(glaze_ui::icons::SYSTEM_FAMILY)
                    && !ui.text.has_family("Segoe MDL2 Assets")
            }),
        };
        let mut items = items::build_with(&self.settings.menu, state, sources);
        if let Some(files) = files {
            if !items.is_empty() {
                items.push(glaze_ui::Entry::Separator);
            }
            items.push(files);
        }
        if items.is_empty() {
            replay_right_click(at);
            return;
        }
        MENU_OPEN.store(true, Ordering::Relaxed);
        let scale = self.settings.tokens.scale;
        let base = self
            .themed
            .get_or_insert_with(|| Tokens {
                scale,
                ..crate::bars::look::menu_tokens(&ui.text)
            })
            .clone();
        // No outlines on glass: the engine draws its one edge and its shadow.
        let glass = base.glass.is_some() || glaze_ui::glass::style().is_some();
        let tokens = Tokens {
            border: base.border && !glass,
            shadow: base.shadow && !glass,
            ..base
        };
        if let Err(e) = self.menu.open(ui, items, at, screen, &tokens) {
            log::warn!("desktop menu: {e:#}");
            MENU_OPEN.store(false, Ordering::Relaxed);
        }
        log::info!(
            "desktop menu: open in {:.1?} ({})",
            started.elapsed(),
            if snapshot.is_some() {
                "with the shell's items"
            } else {
                "built-ins only: the shell's items are not ready"
            }
        );
    }

    /// Runs a chosen command (the menu is already closed).
    fn run(&mut self, command: Command) {
        MENU_OPEN.store(false, Ordering::Relaxed);
        if let Err(e) = self.try_run(command) {
            log::warn!("desktop menu: {e:#}");
        }
    }

    fn try_run(&mut self, command: Command) -> Result<()> {
        match command {
            Command::Shell { generation, id } => {
                if let Some(shell) = &mut self.shell {
                    shell.invoke(generation, id, self.opened_at);
                }
            }
            Command::AddWidget => crate::widgets::request_add_at(self.opened_at),
            Command::OpenStudio => apps::open_studio(),
            // It reads every wallpaper's manifest, which the menu's thread shouldn't wait for.
            Command::NextWallpaper => drop(std::thread::spawn(|| {
                if let Err(e) = glaze_theme::rotation::change() {
                    log::warn!("next wallpaper: {e:#}");
                }
            })),
            Command::EditWidgets => apps::toggle_widget_edit_mode(),
            Command::Display => glaze_bars::system::open("ms-settings:display".into()),
            Command::Personalize => glaze_bars::system::open("ms-settings:personalization".into()),
            Command::MoreOptions => replay_right_click(self.opened_at),
            Command::Plugin { plugin, id } => crate::widgets::plugin_events::invoke(&plugin, &id),
            command => {
                self.refresh
                    .send(Some(command))
                    .map_err(|_| anyhow::anyhow!("desktop worker stopped"))?;
                return Ok(());
            }
        }
        // The view changed (or may have): the icons may have moved.
        self.refresh_icons();
        Ok(())
    }
}

fn run_on_desktop(command: Command) -> Result<()> {
    match command {
        Command::IconSize(size) => DesktopView::open()?.set_icon_size(size)?,
        Command::ToggleIcons => {
            let view = DesktopView::open()?;
            view.set_icons_visible(!view.icons_visible()?)?;
        }
        Command::AutoArrange(on) => DesktopView::open()?.set_arrangement(false, on)?,
        Command::AlignToGrid(on) => DesktopView::open()?.set_arrangement(true, on)?,
        Command::SortBy(key) => {
            let view = DesktopView::open()?;
            let ascending = view.sort()?.is_none_or(|(_, up)| up);
            view.set_sort(key, ascending)?;
        }
        Command::SortOrder { ascending } => {
            let view = DesktopView::open()?;
            let key = view.sort()?.map_or(SortKey::Name, |(key, _)| key);
            view.set_sort(key, ascending)?;
        }
        Command::Refresh => DesktopView::open()?.refresh()?,
        Command::New(item) => DesktopView::open()?.create(item)?,
        Command::Paste => match clipboard_file::kind() {
            Some(clipboard_file::Kind::Files) => DesktopView::open()?.paste()?,
            Some(_) => DesktopView::open()?.paste_as_file()?,
            None => {}
        },
        Command::Terminal => open_terminal()?,
        Command::Custom { command, args } => run_custom(&command, &args)?,
        _ => unreachable!("handled on the menu thread"),
    }
    Ok(())
}

impl Drop for DesktopMenu {
    fn drop(&mut self) {
        self.cancel_click();
        MENU_OPEN.store(false, Ordering::Relaxed);
        ICONS_DIRTY_QUEUED.store(false, Ordering::Relaxed);
        if self.icons_timer {
            // SAFETY: kills our own timer.
            let _ = unsafe { KillTimer(Some(self.inbox), ICONS_TIMER) };
        }
        if let Some(foreground) = self.foreground.take() {
            // SAFETY: a hook we installed.
            let _ = unsafe { UnhookWinEvent(foreground) };
        }
    }
}

/// Foreground changes re-decide whether the hook should be on (fullscreen apps).
fn watch_foreground() -> Option<HWINEVENTHOOK> {
    let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
    // SAFETY: out-of-context hook with a 'static callback; events arrive through this thread's loop.
    let hook = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_MINIMIZEEND,
            None,
            Some(on_foreground),
            0,
            0,
            flags,
        )
    };
    (!hook.is_invalid()).then_some(hook)
}

unsafe extern "system" fn on_foreground(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    // Only whole windows count; carets and cursors fire constantly.
    if object == 0 && child == 0 && !RECHECK_QUEUED.swap(true, Ordering::Relaxed) {
        inbox::post(WM_RECHECK, 0);
    }
}

fn view_state() -> ViewState {
    let paste = clipboard_file::kind();
    match DesktopView::open() {
        Ok(view) => {
            let (auto_arrange, align_to_grid) = view.arrangement().unwrap_or_default();
            ViewState {
                icon_size: view.icon_size().ok(),
                icons_visible: view.icons_visible().unwrap_or(true),
                auto_arrange,
                align_to_grid,
                sort: view.sort().ok().flatten(),
                paste,
                rotating: false,
            }
        }
        Err(e) => {
            log::debug!("desktop menu: view state unavailable: {e:#}");
            ViewState {
                icons_visible: true,
                paste,
                ..ViewState::default()
            }
        }
    }
}

/// Glaze's mark (`assets/logo/mark-small.svg`, drawn for 16-24 px) `px` square, premultiplied
/// BGRA.
fn mark(px: u32) -> Option<Arc<Image>> {
    let svg = include_bytes!("../../../../assets/logo/mark-small.svg");
    let tree = resvg::usvg::Tree::from_data(svg, &resvg::usvg::Options::default()).ok()?;
    let scale = px as f32 / tree.size().width().max(tree.size().height());
    let mut pixmap = resvg::tiny_skia::Pixmap::new(px, px)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    // tiny-skia is premultiplied RGBA; the kit's images are premultiplied BGRA.
    let mut pixels = pixmap.take();
    for p in pixels.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    Some(Arc::new(Image {
        width: px,
        height: px,
        pixels,
    }))
}

/// The menu's icon size in device pixels on a monitor of `dpi`: 16 px, scaled.
fn icon_pixels(tokens: &Tokens, dpi: u32) -> i32 {
    (glaze_ui::menu::ICON_SIZE * dpi.max(96) as f32 / 96.0 * tokens.scale.clamp(0.5, 2.0)).round()
        as i32
}

/// An on-demand Files launch is offered only while the same folder-routing experiment is on.
fn files_app_item() -> Option<glaze_ui::Entry<Command>> {
    if !glaze_config::Config::load()
        .ok()?
        .experimental
        .files_default
    {
        return None;
    }
    let executable = std::env::current_exe()
        .ok()?
        .with_file_name("glaze-files.exe");
    if !executable.is_file() {
        return None;
    }
    Some(
        glaze_ui::Entry::action(
            "Open Desktop in Files",
            Command::Custom {
                command: executable.to_string_lossy().into_owned(),
                args: vec!["--".into(), "shell:Desktop".into()],
            },
        )
        .with_icon(glaze_ui::MenuIcon::Glyph(items::glyph::FOLDER)),
    )
}

fn create_uia() -> Result<IUIAutomation> {
    // SAFETY: documented COM activation, in the apartment this thread set up.
    Ok(unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }?)
}

/// Documents, addresses like `ms-settings:`, programs.
fn shell_open(file: &str, params: Option<&str>) -> Result<()> {
    glaze_desktop::opening::open("open", file, params, None).with_context(|| format!("could not open {file}"))
}

/// Windows Terminal in the Desktop folder, or a console where it is not installed.
fn open_terminal() -> Result<()> {
    let desktop = desktop_view::desktop_folder()?;
    let quoted = format!("\"{}\"", desktop.display());
    shell_open("wt.exe", Some(&format!("-d {quoted}")))
        .or_else(|_| shell_open("cmd.exe", Some(&format!("/K cd /d {quoted}"))))
}

/// Runs a custom command. A program that cannot be started directly (a document, a URI) goes to
/// the shell.
fn run_custom(command: &str, args: &[String]) -> Result<()> {
    match Process::new(command).args(args).spawn() {
        Ok(_) => Ok(()),
        Err(direct) => {
            let joined = args
                .iter()
                .map(|a| format!("\"{a}\""))
                .collect::<Vec<_>>()
                .join(" ");
            shell_open(command, (!joined.is_empty()).then_some(joined.as_str()))
                .with_context(|| format!("starting {command}: {direct}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_timely_confirmations_open_a_released_click() {
        let now = Instant::now();
        let (send, answer) = mpsc::channel();
        let mut press = Pending {
            at: (2, 3),
            answer,
            deadline: None,
        };
        send.send((now, Some((ViewState::default(), None))))
            .unwrap();
        assert!(press.decision(now).is_none());
        press.deadline = Some(now);
        assert!(matches!(press.decision(now), Some(Some(_))));

        let (send, answer) = mpsc::channel();
        press.answer = answer;
        let later = now + Duration::from_millis(5);
        send.send((later, Some((ViewState::default(), None))))
            .unwrap();
        assert!(matches!(press.decision(later), Some(None)));
        assert!(matches!(press.decision(now), Some(None)));
    }
}
