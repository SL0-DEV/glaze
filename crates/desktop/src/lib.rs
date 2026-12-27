//! Win32 plumbing shared by Glaze processes. Everything is event-driven,
//! with no polling threads, so an idle Glaze costs ~0% CPU.

pub mod boot_session;
pub mod clipboard_file;
mod config_watch;
mod control;
mod cover;
pub mod data_object;
pub mod desktop_hit;
pub mod desktop_view;
pub mod desktop_wallpaper;
pub mod display_gpu;
pub mod drag;
pub mod dropping;
mod explorer;
pub mod file_dialogs;
pub mod file_work;
mod fullscreen;
pub mod health;
pub mod hold;
mod host;
mod monitors;
pub mod opening;
pub mod others;
mod power;
pub mod raw_input;
pub mod startup;
pub mod startup_apps;
pub mod startup_programs;
pub mod tiling_recovery;
pub mod typing;
pub mod usage_record;
pub mod win_events;

pub use config_watch::{ConfigWatcher, watch_config, watch_file};
pub use control::{ControlWindow, WM_FACT};
pub use cover::{WindowEvents, covered_monitors};
pub use explorer::DesktopEvents;
pub use fullscreen::{fullscreen_app_in_front, fullscreen_app_monitor};
pub use host::DesktopHost;
pub use monitors::{Display, Monitor, Rect, bars_before, display_paths, displays, monitor_infos, monitors};
pub use power::{has_battery, on_battery};

use std::sync::atomic::{AtomicU32, Ordering};

/// Process exit code meaning "the desktop changed under me (Explorer
/// restarted, monitors changed); start me again". The supervisor relaunches.
pub const EXIT_RESTART: u8 = 3;

/// Process exit code meaning "my configuration is broken (bad arguments,
/// missing or invalid theme)". Restarting cannot help, so the supervisor stops.
pub const EXIT_CONFIG: u8 = 2;

use windows::Win32::Foundation::{HANDLE, LPARAM, WPARAM};
use windows::Win32::System::Console::{STD_ERROR_HANDLE, SetConsoleCtrlHandler, SetStdHandle};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow, PostThreadMessageW, WM_QUIT};
use windows::core::BOOL;

/// Lets the program that is started next come to the front.
fn pass_the_front_on() {
    // SAFETY: a plain call; without the right it does nothing.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
}

/// Starts a program that may come to the front, on a thread of its own: Windows' virus check can
/// hold a file it hasn't seen yet for ten seconds, and nothing on screen may stand still for that.
pub fn start(mut command: std::process::Command) {
    // Now, not once it runs: the menu it was chosen from closes in the meantime, and the right to
    // pass this on goes with it.
    pass_the_front_on();
    let started = std::thread::Builder::new().name("start".into()).spawn(move || {
        if let Err(e) = command.spawn() {
            log::warn!("starting {}: {e}", command.get_program().display());
        }
    });
    if let Err(e) = started {
        log::warn!("no thread to start a program: {e}");
    }
}

/// As [`start`], and it has started when this returns: for a program that ends right after.
pub fn start_and_wait(mut command: std::process::Command) -> std::io::Result<()> {
    pass_the_front_on();
    command.spawn().map(drop)
}

/// Debug builds log to the console. Release builds have no console (they
/// use the Windows subsystem so double-clicking opens no terminal), so they
/// append to `%LOCALAPPDATA%\glaze\glaze.log`. Filter with `RUST_LOG`.
pub fn init_logging() {
    let mut builder = logging();
    if !cfg!(debug_assertions)
        && let Some(file) = log_file()
    {
        // std writes an allocation failure ("memory allocation of N bytes failed") to stderr
        // just before aborting, and stable Rust has no hook for it: stderr goes to the log too.
        if let Ok(stderr) = file.try_clone() {
            use std::os::windows::io::IntoRawHandle;
            // SAFETY: the duplicated handle is leaked on purpose; it stays valid for the process.
            let _ = unsafe {
                SetStdHandle(STD_ERROR_HANDLE, HANDLE(stderr.into_raw_handle()))
            };
        }
        builder.target(env_logger::Target::Pipe(Box::new(file)));
    }
    install(builder);
}

/// The same for a program whose stderr someone reads: its lines go there.
pub fn init_logging_to_stderr() {
    install(logging());
}

fn logging() -> env_logger::Builder {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
}

fn install(mut builder: env_logger::Builder) {
    let logger = builder.build();
    let most = logger.filter();
    if log::set_boxed_logger(Box::new(health::Logger(logger))).is_ok() {
        log::set_max_level(most);
    }
    install_panic_hook();
    health::start();
}

/// Release builds use `panic = "abort"` and have no console, so a panic used to end the process
/// (0xC0000409) without a word. The hook logs the message, its location and the calls that led
/// there ([`health::here`]), and flushes, before the abort.
fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let thread = std::thread::current();
        log::error!(
            target: health::TOLD, "PANIC on thread '{}': {info}\n  {}",
            thread.name().unwrap_or("<unnamed>"), health::here().join("\n  ")
        );
        log::logger().flush();
    }));
}

fn log_file() -> Option<std::fs::File> {
    const MAX_BYTES: u64 = 4 << 20;
    let dir = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("glaze");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join("glaze.log");
    let too_big = std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES);
    let mut options = std::fs::OpenOptions::new();
    options.create(true);
    if too_big {
        options.write(true).truncate(true);
    } else {
        options.append(true);
    }
    options.open(path).ok()
}

/// Physical-pixel coordinates everywhere. Call first thing in `main`.
pub fn enable_dpi_awareness() {
    let context = DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2;
    // SAFETY: no preconditions; fails harmlessly if already set.
    if let Err(e) = unsafe { SetProcessDpiAwarenessContext(context) } {
        log::debug!("DPI awareness already set: {e}");
    }
}

static QUIT_THREAD: AtomicU32 = AtomicU32::new(0);

/// Turns Ctrl+C / console close into `WM_QUIT` on the calling thread, so the
/// message loop exits and normal cleanup (restoring the desktop) runs.
pub fn quit_on_ctrl_c() {
    // SAFETY: plain Win32 calls; the handler only touches an atomic.
    unsafe {
        QUIT_THREAD.store(GetCurrentThreadId(), Ordering::Relaxed);
        if let Err(e) = SetConsoleCtrlHandler(Some(on_ctrl), true) {
            log::warn!("could not install Ctrl+C handler: {e}");
        }
    }
}

unsafe extern "system" fn on_ctrl(_event: u32) -> BOOL {
    let thread = QUIT_THREAD.load(Ordering::Relaxed);
    // SAFETY: posting to a thread id is always safe; failure means it is gone.
    let _ = unsafe { PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
    true.into()
}
