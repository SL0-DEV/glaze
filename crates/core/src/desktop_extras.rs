//! Desktop extras (docs/desktop-extras.md) that stay in core: the opt-in Win11 "classic context
//! menu" switch, following `config.json` live, signing in without Explorer (docs/no-explorer.md),
//! and the desktop view helpers the tray uses.
//!
//! Glaze's own right-click menu lives in the shell (`glaze-shell`, which core supervises),
//! so core loads no Direct2D and installs no mouse hook.

use std::sync::mpsc;
use std::time::Duration;

use glaze_config::Config;
use glaze_config::programs::Program;
use glaze_desktop::desktop_view::{DesktopView, IconSize};
use glaze_tweaks::classic_menu::{Change, ClassicMenu};
use glaze_tweaks::sign_in::{self, SignIn};
use windows::Win32::UI::WindowsAndMessaging::{
    MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW,
};
use windows::core::{HSTRING, w};

/// How long the tray waits for Explorer to describe the desktop before showing its
/// menu without that part (a hung Explorer must not hang the supervisor).
const VIEW_TIMEOUT: Duration = Duration::from_millis(400);

pub struct DesktopExtras {
    classic: Option<ClassicMenu>,
    sign_in: Option<SignIn>,
}

impl DesktopExtras {
    /// The settings worker owns this controller and its undo journal.
    pub fn new() -> Self {
        let classic = ClassicMenu::new()
            .inspect_err(|e| log::warn!("classic menu switch unavailable: {e:#}"))
            .ok();
        let sign_in = SignIn::new()
            .inspect_err(|e| log::warn!("signing in without Explorer unavailable: {e:#}"))
            .ok();
        Self { classic, sign_in }
    }

    pub fn apply(&mut self, config: &Config) {
        self.apply_classic(config.classic_context_menu);
        self.apply_sign_in(config.experimental.without_explorer);
        apply_routing(config);
    }

    /// Puts Glaze or Explorer in charge of the next sign-in, to match the config. When the last
    /// ones without Explorer didn't last, the switch goes off and the person is told.
    fn apply_sign_in(&mut self, wanted: bool) {
        let Some(sign_in) = &mut self.sign_in else {
            return;
        };
        let went_back = sign_in::state() == sign_in::State::WentBack;
        if went_back {
            sign_in::note(sign_in::State::FINE);
            let off = Config::load().and_then(|mut config| {
                config.experimental.without_explorer = false;
                config.save()
            });
            if let Err(error) = off {
                log::warn!("Explorer is back, but the switch stays on: {error:#}");
            }
            if wanted {
                notify(
                    "Windows runs with Explorer again: without it, the desktop ended twice in a row.\n\n\
                     To try again, turn on Sign in without Explorer in Studio, Settings, In place of Windows."
                        .into(),
                );
            }
        }
        let on = wanted && !went_back;
        let set = std::env::current_exe()
            .map_err(Into::into)
            .and_then(|exe| sign_in.set(on, exe.parent().unwrap_or(&exe)));
        match set {
            Ok(true) => log::info!("the next sign-in goes {} Explorer", if on { "without" } else { "with" }),
            Ok(false) => {}
            Err(error) => log::warn!("signing in is unchanged: {error:#}"),
        }
    }

    /// Turns the classic context menu on or off to match the config. Explorer reads the
    /// setting when it starts, so a real change gets a notice (never an automatic restart).
    fn apply_classic(&mut self, wanted: bool) {
        let Some(classic) = &mut self.classic else {
            return;
        };
        match classic.set(wanted) {
            Ok(Change::Applied) => {
                log::info!("classic context menu {}", if wanted { "on" } else { "off" });
                notify_restart_explorer(wanted);
            }
            Ok(Change::Unchanged) => {}
            Err(e) => log::warn!("classic context menu not changed: {e:#}"),
        }
    }
}

/// Reconcile routing on startup and config changes. Disabling also recovers interrupted writes.
fn apply_routing(config: &Config) {
    if let Err(error) = route_folders(config.experimental.files_default) {
        log::warn!("folder routing unchanged: {error:#}");
    }
    for app in glaze_tweaks::app_routing::APPS {
        if let Err(error) = route_app(app, config.replace.offers(app)) {
            log::warn!("{app:?} is not offered to Windows: {error:#}");
        }
    }
}

pub fn route_folders(enabled: bool) -> anyhow::Result<bool> {
    let executable = std::env::current_exe()?.with_file_name(Program::Files.exe());
    glaze_tweaks::folder_routing::FolderRouting::new()?.set(enabled, &executable)
}

pub fn route_app(app: Program, offered: bool) -> anyhow::Result<bool> {
    let executable = std::env::current_exe()?.with_file_name(app.exe());
    glaze_tweaks::app_routing::set(app, offered, &executable)
}

/// Tells the user the classic menu change needs an Explorer restart.
/// Says so when this session started without the part of Windows that Store apps need, instead of
/// leaving the person to find out from a Settings that doesn't open.
pub fn tell_without_store_apps() {
    let sign_in::State::Tried { ends: 2.., marks } = sign_in::state() else { return };
    notify(if marks < sign_in::SURE {
        "Settings and other Store apps can't open this time.\n\n\
         The last sign-in was cut off soon after it began, so Glaze started without the part of \
         Windows they need. The next sign-in has it again."
            .into()
    } else {
        "Settings and other Store apps can't open: the part of Windows they need keeps ending on \
         this PC when Explorer isn't there.\n\n\
         To have them back, turn off Sign in without Explorer in Studio, Settings, In place of \
         Windows. The next version of Glaze tries again."
            .into()
    });
}

fn notify_restart_explorer(classic: bool) {
    let state = if classic { "on" } else { "off" };
    notify(format!(
        "The classic Windows context menu is now {state}.\n\n\
         Explorer reads this setting when it starts: restart Explorer (Task Manager, \
         Windows Explorer, Restart) or sign out and back in to see it.\n\n\
         Glaze never restarts Explorer for you."
    ));
}

/// Shown on its own thread so core's supervisor loop is not held up by the dialog.
fn notify(text: String) {
    let spawned = std::thread::Builder::new()
        .name("notice".into())
        .spawn(move || {
            let flags = MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND | MB_TOPMOST;
            // SAFETY: both strings outlive the call, which blocks this thread until dismissed.
            unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Glaze"), flags) };
        });
    if let Err(e) = spawned {
        log::warn!("could not show a notice: {e}");
    }
}

/// The desktop's icon size and whether its icons are shown, for the tray's check marks.
/// `None` when Explorer does not answer in time.
pub fn desktop_state() -> Option<(IconSize, bool)> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("desktop-state".into())
        .spawn(move || {
            let state = DesktopView::open()
                .and_then(|view| Ok((view.icon_size()?, view.icons_visible()?)))
                .inspect_err(|e| log::debug!("desktop state: {e:#}"))
                .ok();
            let _ = tx.send(state);
        })
        .ok()?;
    rx.recv_timeout(VIEW_TIMEOUT).ok().flatten()
}

/// Sets the desktop's icon size (on a thread of its own: Explorer answers over COM).
pub fn set_icon_size(size: IconSize) {
    on_desktop_view("icon size", move |view| view.set_icon_size(size));
}

/// Shows or hides the desktop icons.
pub fn toggle_icons() {
    on_desktop_view("desktop icons", |view| {
        view.set_icons_visible(!view.icons_visible()?)
    });
}

fn on_desktop_view(
    what: &'static str,
    action: impl FnOnce(&DesktopView) -> anyhow::Result<()> + Send + 'static,
) {
    let spawned = std::thread::Builder::new()
        .name("desktop-view".into())
        .spawn(move || {
            if let Err(e) = DesktopView::open().and_then(|view| action(&view)) {
                log::warn!("could not change the {what}: {e:#}");
            }
        });
    if let Err(e) = spawned {
        log::warn!("could not change the {what}: {e}");
    }
}
