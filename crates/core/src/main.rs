//! glaze-core supervises the wallpaper engine and native shell, restores the taskbar after
//! shell exit, and owns the tray, styling journal and panic hotkey.
//!
//! ```text
//! glaze-core [THEME]
//! glaze-core --restore            stop Glaze, undo every system change (docs/restore.md)
//! glaze-core --autostart on|off|status
//! ```
//!
//! Core starts or stops the wallpaper independently of the shell. While running,
//! the engine follows theme and pause changes itself.
//! Core owns the tray icon (pause, themes, studio, restart, quit).
//!
//! **Panic hotkey: Ctrl+Alt+Shift+Backspace** stops everything and restores
//! the stock desktop, whatever state Glaze is in.

// No console window in release builds; logs go to a file (see init_logging).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autostart;
mod bars;
mod child;
mod clean_env;
mod companions;
mod desktop_extras;
mod media;
mod restart;
mod restore;
mod rotation;
mod styling;
mod system;
mod taskbar_guard;
mod tray;
mod usage;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use glaze_config::Config;
use glaze_desktop::{DesktopHost, startup};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CreateMutexW, INFINITE};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey, VK_BACK,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT,
    TranslateMessage, WM_HOTKEY, WM_QUIT,
};
use windows::core::w;

use crate::child::{Outcome, Supervised};
use crate::styling::{Styling, WM_STYLE_CONFIG, WM_STYLE_PALETTE};
use crate::tray::{Tray, WM_RESTART_WALLPAPER};

/// Pause before relaunching after "Restart wallpaper".
const MANUAL_RESTART_DELAY: Duration = Duration::from_millis(250);

const PANIC_HOTKEY: i32 = 1;
const BOARD_HOTKEY: i32 = 2;

fn main() -> ExitCode {
    // `--autostart on|off|status` configures "Start with Windows" and exits (see autostart.rs).
    if let Some(code) = autostart::cli(std::env::args().skip(1)) {
        return code;
    }
    // `--restore` stops a running Glaze and undoes every system change, with no UI (restore.rs).
    if let Some(code) = restore::cli(std::env::args().skip(1)) {
        return code;
    }
    // Before any thread: everything Glaze launches inherits this environment (clean_env.rs).
    clean_env::reset();
    glaze_desktop::init_logging();
    glaze_telemetry::init(glaze_telemetry::Process::Core);
    glaze_desktop::health::watch();
    glaze_desktop::quit_on_ctrl_c();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log::error!("{e:#}");
            ExitCode::FAILURE
        }
    }
}

fn updater() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let helper = exe.with_file_name("GlazeUpdate.exe");
    (exe.with_file_name("glaze-install.json").is_file() && helper.is_file()).then_some(helper)
}

fn check_for_updates(background: bool) {
    if let Some(path) = updater() {
        let mut cmd = std::process::Command::new(&path);
        if background {
            cmd.arg("--background");
        }
        glaze_desktop::start(cmd);
    }
}

/// Startup order (docs/performance.md, "Startup"): the children start first, so they work
/// while core sets up its own tray and styling. Before the spawn, core only checks it's the one
/// instance, takes the panic hotkey and waits for Explorer if it is not up yet. The shell is
/// spawned immediately afterward and owns the early taskbar hide.
fn run() -> Result<()> {
    startup::ready("core", "main_ms");
    // SAFETY: named mutex we hold for the lifetime of the process.
    let _instance = unsafe { CreateMutexW(None, true, w!("Local\\glaze-core"))? };
    // SAFETY: reads the calling thread's last error.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        // At a sign-in without Explorer, `glaze-logon` and Windows' own start both ask for it.
        log::info!("Glaze is already running");
        return Ok(());
    }
    // SAFETY: thread-level hotkey; WM_HOTKEY arrives in our message queue.
    unsafe {
        RegisterHotKey(
            None,
            PANIC_HOTKEY,
            MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT,
            VK_BACK.0.into(),
        )
        .context("panic hotkey Ctrl+Alt+Shift+Backspace is taken by another app")?;
        if let Err(e) = RegisterHotKey(
            None,
            BOARD_HOTKEY,
            MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT,
            u32::from(b'B'),
        ) {
            log::warn!("transparency board hotkey Ctrl+Alt+Shift+B unavailable: {e}");
        }
    }
    let exe = std::env::current_exe()?;
    let wallpaper_exe = exe.with_file_name("glaze-wallpaper.exe");
    // Watched before it is read: what changes while everything starts, which can take a minute
    // on a busy sign-in, waits as a message for the loop below.
    let _config_watch = styling::follow_config();
    let config = Config::load()
        .inspect_err(|e| log::warn!("config.json: {e:#}"))
        .unwrap_or_default();
    let mut wallpaper_enabled = config.wallpaper_enabled;
    bars::wait_for_shell();
    bars::stop_leftover()?;
    glaze_desktop::tiling_recovery::restore_pending();
    if let Err(e) = glaze_desktop::boot_session::purge_stale() {
        log::warn!("purging stale board session: {e:#}");
    }
    // The shell paints before acquiring the taskbar journal and hiding Explorer. Start it
    // before the wallpaper and all of core's optional work.
    startup::ready("core", "shell_spawn_begin_ms");
    let mut shell = start_optional("shell", exe.with_file_name("glaze-shell.exe"));
    startup::ready("core", "shell_spawn_ms");

    // A missing or broken wallpaper must not take down the desktop tools.
    // `--parent` makes it exit with core however core ends (a crash or a kill too), so no
    // orphaned engine keeps drawing on the desktop; the shell watches its parent on its own.
    let theme_override = std::env::args().nth(1);
    let mut wallpaper_args = vec![
        PathBuf::from("--parent"),
        PathBuf::from(std::process::id().to_string()),
    ];
    if let Some(name) = &theme_override {
        wallpaper_args.push(glaze_theme::locate(Some(name)).context("theme to start with")?);
    }
    let mut wallpaper = Supervised::new("wallpaper", wallpaper_exe, wallpaper_args);
    if wallpaper_enabled {
        if let Err(error) = wallpaper.start() {
            log::warn!("{error:#}; keeping the shell running");
        }
    } else {
        restore_background();
    }
    startup::ready("core", "spawn_ms");
    usage::start();
    glaze_telemetry::start_core();
    // Detached guard outside core's live process tree: restores Explorer's taskbar from Glaze's
    // journal if both core and shell are killed together (docs/restore.md).
    let mut taskbar_guard = shell.as_ref().and_then(|_| {
        taskbar_guard::Guard::start(&exe)
            .inspect_err(|e| log::warn!("taskbar recovery guard unavailable: {e:#}"))
            .ok()
    });
    log::info!("running; panic hotkey: Ctrl+Alt+Shift+Backspace");
    if glaze_tweaks::sign_in::running() {
        let core = exe.clone();
        std::thread::spawn(move || glaze_tweaks::sign_in::keep(&core));
        desktop_extras::tell_without_store_apps();
    }

    // Failing to show a tray icon must not stop the wallpaper.
    let _tray = Tray::new()
        .inspect_err(|e| log::warn!("no tray icon: {e:#}"))
        .ok();

    // Native Windows styling of the active theme. Created after the single-instance check: it
    // undoes a crashed run's leftovers, which a second instance must never do to a live one.
    // Dropping it (any exit path) restores everything.
    let theme = theme_override.as_deref().unwrap_or(&config.theme);
    log::info!("theme: {theme}");
    let mut styling = Styling::new(&config.theme)
        .inspect_err(|e| log::warn!("no window styling: {e:#}"))
        .ok();
    if let Some(styling) = &mut styling {
        styling.set_theme(theme);
    }

    let mut system = system::SystemSettings::new(&config);
    let index_exe = exe.with_file_name("glaze-index.exe");
    let mut file_index = config
        .experimental
        .file_index
        .then(|| start_optional("index", index_exe.clone()))
        .flatten();
    // The app styler (experimental; docs/windows-styling.md, "App styler") runs only while its
    // flag is on. Stopping it, by any path, is what puts Explorer and Settings back.
    let styler_exe = exe.with_file_name("glaze-styler.exe");
    let mut app_styler = config
        .experimental
        .app_styler
        .then(|| start_optional("styler", styler_exe.clone()))
        .flatten();

    // Installed releases only. Keep HTTP and all update UI out of the desktop loop.
    let rotation = rotation::Schedule::new(&config);
    let media = media::Fetcher::new(&config);
    let mut update_due = updater().map(|_| Instant::now() + Duration::from_secs(90));
    let ended = loop {
        if update_due.is_some_and(|at| Instant::now() >= at) {
            check_for_updates(true);
            update_due = Some(Instant::now() + Duration::from_secs(3600));
        }
        let children = [
            Some(&wallpaper),
            shell.as_ref(),
            file_index.as_ref(),
            app_styler.as_ref(),
        ];
        let handles: Vec<HANDLE> = children
            .iter()
            .flatten()
            .filter_map(|c| c.handle())
            .collect();
        let owners: Vec<&'static str> = children
            .iter()
            .flatten()
            .filter(|c| c.handle().is_some())
            .map(|c| c.name)
            .collect();
        let next_restart = children
            .iter()
            .flatten()
            .filter_map(|c| c.restart_at())
            .chain(update_due)
            .min();
        let timeout = next_restart.map_or(INFINITE, |t| {
            t.saturating_duration_since(Instant::now())
                .as_millis()
                .min(u128::from(INFINITE - 1)) as u32
        });
        let wait_on = (!handles.is_empty()).then_some(handles.as_slice());
        // SAFETY: each handle stays valid while its child is alive (owned by `Supervised`).
        let woke = glaze_desktop::health::wait(|| unsafe { MsgWaitForMultipleObjects(wait_on, false, timeout, QS_ALLINPUT) });

        let exited = (woke.0.wrapping_sub(WAIT_OBJECT_0.0) as usize) < handles.len();
        if exited {
            let index = woke.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
            match owners[index] {
                name if name == wallpaper.name => {
                    if wallpaper.on_exit()? == Outcome::Stopped {
                        log::warn!("wallpaper stopped; keeping desktop tools available");
                        restore_background();
                    }
                }
                name if shell.as_ref().is_some_and(|s| s.name == name) => {
                    bars::recover_after_exit();
                    glaze_desktop::tiling_recovery::restore_pending();
                    if let Some(child) = &mut shell {
                        if child.on_exit()? == Outcome::Stopped {
                            shell = None;
                        } else if let Err(e) = child.restart_if_due() {
                            log::warn!("{e:#}; continuing without the shell");
                            shell = None;
                        }
                    }
                }
                "index" => {
                    if let Some(child) = &mut file_index
                        && child.on_exit()? == Outcome::Stopped
                    {
                        file_index = None;
                    }
                }
                "styler" => {
                    if let Some(child) = &mut app_styler
                        && child.on_exit()? == Outcome::Stopped
                    {
                        app_styler = None;
                    }
                }
                _ => {}
            }
        }
        if let Err(e) = wallpaper.restart_if_due() {
            log::warn!("{e:#}; continuing without the wallpaper");
            restore_background();
        }
        if let Some(child) = &mut shell
            && let Err(e) = child.restart_if_due()
        {
            log::warn!("{e:#}; continuing without the shell");
            shell = None;
        }
        let pumped = pump();
        if let Some(child) = &mut file_index
            && let Err(error) = child.restart_if_due()
        {
            log::warn!("{error:#}; continuing without file search");
            file_index = None;
        }
        if let Some(child) = &mut app_styler
            && let Err(error) = child.restart_if_due()
        {
            log::warn!("{error:#}; continuing without the app styler");
            app_styler = None;
        }
        for _ in 0..pumped.next_wallpaper { rotation.next(); }
        if pumped.toggle_board {
            toggle_transparency_board(&exe);
        }
        match pumped.signal {
            Some(Signal::Panic) => {
                log::warn!("panic hotkey: stopping everything");
                break Signal::Panic;
            }
            Some(Signal::Restore) => {
                log::info!("--restore: stopping everything");
                break Signal::Restore;
            }
            Some(Signal::Quit) => break Signal::Quit,
            Some(Signal::Restart) if wallpaper_enabled => {
                log::info!("restarting the wallpaper");
                wallpaper.restart_after(MANUAL_RESTART_DELAY);
                // A killed wallpaper cannot clean up after itself.
                if let Ok(host) = DesktopHost::find() {
                    host.restore();
                }
            }
            Some(Signal::Restart) | None => {}
        }
        if let Some(styling) = &mut styling {
            if pumped.config_changed {
                styling.follow_config();
            }
            if pumped.palette_changed {
                styling.palette_changed();
            }
        }
        if pumped.config_changed {
            if let Ok(config) = Config::load()
                .inspect_err(|error| log::warn!("system preferences unchanged: {error:#}"))
            {
                system.apply(&config);
                rotation.follow(&config);
                media.follow(&config);
                if wallpaper_enabled != config.wallpaper_enabled {
                    wallpaper_enabled = config.wallpaper_enabled;
                    if wallpaper_enabled {
                        if let Err(error) = wallpaper.start() {
                            log::warn!("{error:#}; keeping the shell running");
                        }
                    } else {
                        wallpaper.stop();
                        if let Ok(host) = DesktopHost::find() {
                            host.restore();
                        }
                        restore_background();
                    }
                }
                if config.experimental.file_index && file_index.is_none() {
                    file_index = start_optional("index", index_exe.clone());
                } else if !config.experimental.file_index {
                    if let Some(child) = &mut file_index {
                        child.stop();
                    }
                    file_index = None;
                }
                if config.experimental.app_styler && app_styler.is_none() {
                    app_styler = start_optional("styler", styler_exe.clone());
                } else if !config.experimental.app_styler {
                    if let Some(child) = &mut app_styler {
                        child.stop();
                    }
                    app_styler = None;
                }
            }
        }
    };

    // On-demand apps are not supervised/restarted, but belong to this desktop's lifetime.
    // Close them while the shell and wallpaper still serve their final saves/cleanup.
    drop(_tray);
    let core = exe.clone();
    finish_worker(std::thread::spawn(move || companions::close(&core)), Duration::from_millis(4250));
    drop(rotation);
    drop(media);
    // The detached guard remains armed if a stuck Explorer prevents cleanup.
    finish_worker(std::thread::spawn(move || {
        if let Some(child) = &mut shell {
            child.stop_gracefully(bars::ask_to_close, bars::GRACE);
            glaze_desktop::tiling_recovery::restore_pending();
        }
        if let Ok(_lease) = glaze_bars::taskbar::JournalLease::acquire() {
            if bars::replay_journal() && let Some(guard) = taskbar_guard.take() {
                guard.disarm();
            }
        }
    }), bars::GRACE + Duration::from_secs(2));
    wallpaper.stop();
    if let Some(child) = &mut file_index {
        child.stop();
    }
    if let Some(child) = &mut app_styler {
        child.stop();
    }
    if let Some(styling) = &mut styling {
        styling.stop();
    }
    system.stop();
    if wallpaper_enabled && let Ok(host) = DesktopHost::find() {
        host.restore();
    }
    // The stock desktop includes the user's own Windows wallpaper (a quit keeps the theme's
    // still, which is what Windows shows until Glaze starts again).
    if ended != Signal::Quit && let Err(e) = glaze_desktop::desktop_wallpaper::restore() {
        log::error!("putting the Windows wallpaper back: {e:#}");
    }
    // SAFETY: unregisters the hotkeys this thread registered.
    let _ = unsafe { UnregisterHotKey(None, PANIC_HOTKEY) };
    let _ = unsafe { UnregisterHotKey(None, BOARD_HOTKEY) };
    log::info!("desktop restored");
    // A session without Explorer has no taskbar once ours is gone. `--restore` sees to it itself:
    // it knows whether Glaze comes back in a moment.
    if ended != Signal::Restore {
        glaze_tweaks::sign_in::bring_explorer_back()?;
    }
    Ok(())
}

// The journal only claims stills that Glaze applied. If another wallpaper
// provider has since taken over, its images must remain untouched.
fn restore_background() {
    if let Err(e) = glaze_desktop::desktop_wallpaper::restore() {
        log::error!("restoring the Windows wallpaper: {e:#}");
    }
}

/// Starts an optional child when its executable is there. `None` when it's missing or didn't
/// start. The index and the app styler get `--parent <core's pid>` and exit with core, however
/// core ends (the styler's exit is what puts Explorer and Settings back).
fn start_optional(name: &'static str, exe: PathBuf) -> Option<Supervised> {
    if !exe.exists() {
        return None;
    }
    let args = if matches!(name, "index" | "styler") {
        vec![
            PathBuf::from("--parent"),
            PathBuf::from(std::process::id().to_string()),
        ]
    } else {
        Vec::new()
    };
    let mut child = Supervised::new(name, exe, args);
    match child.start() {
        Ok(()) => Some(child),
        Err(e) => {
            log::warn!("{e:#}; continuing without the {name}");
            None
        }
    }
}

/// Keep servicing Windows during shutdown. A timed-out worker is left to process exit.
fn finish_worker(worker: std::thread::JoinHandle<()>, grace: Duration) {
    use std::os::windows::io::AsRawHandle;
    let handles = [HANDLE(worker.as_raw_handle())];
    let end = Instant::now() + grace;
    loop {
        let left = end.saturating_duration_since(Instant::now()).as_millis() as u32;
        // SAFETY: worker owns the thread handle until this function returns.
        let woke = glaze_desktop::health::wait(|| unsafe {
            MsgWaitForMultipleObjects(Some(&handles), false, left, QS_ALLINPUT)
        });
        if woke == WAIT_OBJECT_0 { return; }
        if woke.0 != WAIT_OBJECT_0.0 + 1 || Instant::now() >= end {
            log::warn!("shutdown worker exceeded {grace:?}");
            return;
        }
        pump();
    }
}

/// What the message queue asked of the supervisor, least urgent first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Signal {
    Restart,
    Quit,
    /// The panic hotkey as `--restore` posts it (restore.rs).
    Restore,
    Panic,
}

/// Toggles the live Transparency Board inside `glaze-capture.exe`.
fn toggle_transparency_board(core_exe: &std::path::Path) {
    let capture = core_exe.with_file_name("glaze-capture.exe");
    if !capture.is_file() {
        log::warn!("glaze-capture.exe not found beside glaze-core.exe");
        return;
    }
    let mut cmd = std::process::Command::new(capture);
    cmd.args(["--board", "--toggle"]);
    glaze_desktop::start(cmd);
}

/// What one drain of the message queue found.
#[derive(Debug, Default)]
struct Pumped {
    /// The most urgent request in the queue.
    signal: Option<Signal>,
    next_wallpaper: usize,
    /// Transparency Board hotkey pressed (`Ctrl+Alt+Shift+B`).
    toggle_board: bool,
    /// `config.json` changed: the theme (and its styling) may have too.
    config_changed: bool,
    /// The wallpaper wrote a new `palette.json`.
    palette_changed: bool,
}

/// Drains the message queue (running the tray's window procedure and any
/// window-event callbacks of the styling).
fn pump() -> Pumped {
    let mut msg = MSG::default();
    let mut pumped = Pumped::default();
    // SAFETY: standard message pump on the thread that owns the tray window.
    unsafe {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let requested = match msg.message {
                // The real key comes with its modifiers and letter.
                WM_HOTKEY if msg.wParam.0 == PANIC_HOTKEY as usize && msg.lParam.0 == 0 => Signal::Restore,
                WM_HOTKEY if msg.wParam.0 == PANIC_HOTKEY as usize => Signal::Panic,
                WM_HOTKEY if msg.wParam.0 == BOARD_HOTKEY as usize => {
                    pumped.toggle_board = true;
                    continue;
                }
                WM_QUIT => Signal::Quit,
                WM_RESTART_WALLPAPER => Signal::Restart,
                tray::WM_NEXT_WALLPAPER => {
                    pumped.next_wallpaper += 1;
                    continue;
                }
                WM_STYLE_CONFIG => {
                    pumped.config_changed = true;
                    continue;
                }
                WM_STYLE_PALETTE => {
                    pumped.palette_changed = true;
                    continue;
                }
                _ => {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                    continue;
                }
            };
            pumped.signal = pumped.signal.max(Some(requested));
        }
    }
    pumped
}
