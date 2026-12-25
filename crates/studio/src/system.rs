//! Desktop processes, their resource usage, lifecycle, Start with Windows and graphics
//! cards, diagnostics and opening files. Live numbers are polled only while someone looks.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use glaze_desktop::hold::{WALLPAPER_STATUS_HEADER, WALLPAPER_STATUS_NAME, WallpaperStatus};
use glaze_desktop::others::{self, Other, processes};
use serde::Deserialize;
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, LPARAM, WPARAM};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    PROCESS_NAME_FORMAT, PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

/// Glaze's parts: what Troubleshoot lists.
pub const PARTS: [(&str, &str); 3] = [
    ("core", "glaze-core.exe"),
    ("engine", "glaze-wallpaper.exe"),
    ("shell", "glaze-shell.exe"),
];

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Part {
    pub running: bool,
    pub pid: u32,
    /// Private working set in MiB.
    pub memory: f32,
    /// Percent of total machine CPU since the last poll.
    pub cpu: f32,
    /// Process CPU time at the last poll, 100 ns units.
    cpu_time: u64,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Autostart {
    pub enabled: bool,
    pub method: Option<String>,
    pub command: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub enum Restore {
    #[default]
    Idle,
    Running,
    Finished(std::result::Result<RestoreResult, String>),
}

/// The headless restore contract in docs/restore.md, plus its process exit code.
#[derive(Debug, Clone)]
pub struct RestoreResult {
    pub code: u8,
    pub report: RestoreReport,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RestoreReport {
    pub stopped: bool,
    pub restored: Vec<String>,
    pub failed: Vec<RestoreFailure>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RestoreFailure {
    pub step: String,
    pub error: String,
}

impl RestoreResult {
    pub fn summary(&self) -> &'static str {
        match self.code {
            0 if !self.report.stopped && self.report.restored.is_empty() => "Windows desktop is already restored.",
            0 => "Windows desktop restored.",
            1 => "Some Windows settings couldn't be restored.",
            _ => "Glaze couldn't be stopped. Nothing was changed.",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct System {
    pub parts: [Part; 3],
    // The extra processes contribute to the total but are optional for desktop health.
    helpers: Vec<(String, Part)>,
    /// Programs that draw a wallpaper, bars or widgets as well.
    pub others: Vec<&'static Other>,
    polled: Option<Instant>,
    pub autostart: Option<Autostart>,
    /// Graphics cards: (name, integrated?), read on first use.
    pub gpus: Option<Vec<(String, bool)>>,
    /// The card that drives the screens (where `auto` renders), read with `gpus`.
    pub display_gpu: Option<String>,
    pub core_path: Option<PathBuf>,
    pub restore: Restore,
    pub changing: bool,
    pub setting_autostart: bool,
    /// Authoritative playback status published by the running `glaze-wallpaper.exe`.
    pub wallpaper: Option<WallpaperStatus>,
}

/// How often live numbers refresh while visible.
const POLL: Duration = Duration::from_secs(3);

impl System {
    pub fn probe() -> Self {
        let mut s = Self {
            core_path: find_exe("glaze-core.exe"),
            ..Self::default()
        };
        s.refresh();
        s
    }

    /// Fixed state for goldens: everything running.
    #[cfg(test)]
    pub fn fixture() -> Self {
        let part = |memory| Part {
            running: true,
            pid: 1,
            memory,
            cpu: 0.0,
            cpu_time: 0,
        };
        Self {
            parts: [part(2.0), part(448.0), part(22.0)],
            helpers: Vec::new(),
            others: Vec::new(),
            polled: None,
            autostart: Some(Autostart {
                enabled: true,
                method: Some("task".into()),
                command: None,
            }),
            gpus: Some(vec![
                ("Intel Iris Xe Graphics".into(), true),
                ("NVIDIA GeForce RTX 4060 Laptop GPU".into(), false),
            ]),
            display_gpu: Some("Intel Iris Xe Graphics".into()),
            core_path: Some(PathBuf::from("C:\\Program Files\\glaze\\glaze-core.exe")),
            restore: Restore::Idle,
            changing: false,
            setting_autostart: false,
            wallpaper: None,
        }
    }

    pub fn running(&self) -> bool {
        self.parts[0].running
    }

    /// Total machine CPU and private working set of the desktop and open Glaze apps.
    pub fn total(&self) -> (f32, f32) {
        self.parts.iter()
            .chain(self.helpers.iter().map(|(_, part)| part))
            .fold((0.0, 0.0), |(c, m), p| (c + p.cpu, m + p.memory))
    }

    pub fn next_poll(&self, watching: bool) -> Option<Instant> {
        watching.then(|| self.polled.map_or_else(Instant::now, |at| at + POLL))
    }

    pub fn poll_due(&self, now: Instant) -> bool {
        self.polled.is_none_or(|at| at + POLL <= now)
    }

    /// Reads the processes again (a snapshot, then per part its memory and CPU time).
    pub fn refresh(&mut self) {
        let now = Instant::now();
        let elapsed = self.polled.map(|at| now.duration_since(at).as_secs_f32());
        let processes = processes();
        let cores = std::thread::available_parallelism().map_or(1, usize::from) as f32;
        let sample = |pid, before: Part, folder| {
            let (memory, cpu_time) = usage(pid, folder)?;
            let cpu = match elapsed {
                Some(secs) if before.pid == pid && secs > 0.0 => {
                    cpu_time.saturating_sub(before.cpu_time) as f32 / 1.0e7 / secs / cores * 100.0
                }
                _ => 0.0,
            };
            Some(Part { running: true, pid, memory, cpu, cpu_time })
        };
        for (i, (_, exe)) in PARTS.iter().enumerate() {
            self.parts[i] = processes.iter()
                .find(|(_, name)| name.eq_ignore_ascii_case(exe))
                .map(|&(pid, _)| sample(pid, self.parts[i], None)
                    .unwrap_or(Part { running: true, pid, ..Part::default() }))
                .unwrap_or_default();
        }
        self.others = others::among(processes.iter().map(|(_, name)| name.as_str()));
        let previous = std::mem::take(&mut self.helpers);
        if let Some(root) = self.core_path.as_deref().and_then(Path::parent) {
            for (pid, name) in processes {
                let lower = name.to_ascii_lowercase();
                if !(lower.starts_with("glaze-") || matches!(lower.as_str(), "weather.exe" | "rss.exe"))
                    || self.parts.iter().any(|part| part.pid == pid)
                {
                    continue;
                }
                let prior = previous.iter().find(|(_, p)| p.pid == pid).map(|(_, p)| *p).unwrap_or_default();
                if let Some(part) = sample(pid, prior, Some(root)) {
                    self.helpers.push((name, part));
                }
            }
        }
        self.wallpaper = if self.parts[1].running {
            read_wallpaper_status(self.parts[1].pid)
        } else {
            None
        };
        self.polled = Some(now);
    }

    /// The graphics cards, read once (adapter enumeration creates no device).
    pub fn gpus(&mut self) -> &[(String, bool)] {
        if self.gpus.is_none() {
            self.display_gpu = glaze_desktop::display_gpu::display_adapter().map(|a| a.name);
        }
        self.gpus.get_or_insert_with(adapters)
    }
}

/// Reads the wallpaper engine's authoritative shared-memory status for `expected_pid`.
/// Returns `None` if the mapping is absent, invalid, or belongs to a different PID (stale).
/// Immediately closes the handle so Studio never pins a section across engine restarts.
fn read_wallpaper_status(expected_pid: u32) -> Option<WallpaperStatus> {
    read_wallpaper_status_from(WALLPAPER_STATUS_NAME, expected_pid)
}

fn read_wallpaper_status_from(name: &str, expected_pid: u32) -> Option<WallpaperStatus> {
    use windows::Win32::System::Memory::{
        FILE_MAP_READ, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
    };
    #[repr(C)]
    struct Shared {
        header: AtomicU64,
        payload: AtomicU64,
    }
    if expected_pid == 0 {
        return None;
    }
    let wide = windows::core::HSTRING::from(name);
    // SAFETY: read-only mapping of a fixed 16-byte atomic header+payload published by
    // `glaze-wallpaper`; unmapped and closed before returning.
    unsafe {
        let mapping = OpenFileMappingW(FILE_MAP_READ.0, false, &wide).ok()?;
        let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, size_of::<Shared>());
        let status = if view.Value.is_null() {
            None
        } else {
            let shared = &*view.Value.cast::<Shared>();
            let valid = shared.header.load(Ordering::Acquire) == WALLPAPER_STATUS_HEADER;
            let raw = shared.payload.load(Ordering::Acquire);
            valid
                .then(|| WallpaperStatus::decode(raw))
                .flatten()
                .filter(|status| status.pid == expected_pid)
        };
        if !view.Value.is_null() {
            let _ = UnmapViewOfFile(view);
        }
        let _ = CloseHandle(mapping);
        status
    }
}

/// Private working set and total CPU time (100 ns). Only include optional apps from
/// this install, so another program named weather.exe never counts toward Glaze.
fn usage(pid: u32, root: Option<&Path>) -> Option<(f32, u64)> {
    // SAFETY: a limited query handle, closed on each exit path. All buffers are sized below.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        if let Some(root) = root {
            let mut path = [0u16; 1024];
            let mut len = path.len() as u32;
            if QueryFullProcessImageNameW(process, PROCESS_NAME_FORMAT(0), windows::core::PWSTR(path.as_mut_ptr()), &mut len).is_err()
                || !Path::new(&String::from_utf16_lossy(&path[..len as usize])).starts_with(root)
            {
                let _ = CloseHandle(process);
                return None;
            }
        }
        let mut counters = PROCESS_MEMORY_COUNTERS_EX2 {
            cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
            ..Default::default()
        };
        let memory = GetProcessMemoryInfo(process, (&raw mut counters).cast(), counters.cb)
            .ok()
            .map(|()| counters.PrivateWorkingSetSize as f32 / (1024.0 * 1024.0));
        let (mut created, mut exited, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let times = GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user).ok();
        let _ = CloseHandle(process);
        let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        Some((memory?, times.map_or(0, |()| ticks(kernel) + ticks(user))))
    }
}

fn adapters() -> Vec<(String, bool)> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1};
    let mut out = Vec::new();
    // SAFETY: a factory and adapter descriptions only; no device is created, so no vendor
    // driver loads (plan Rule 1).
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return out;
        };
        let mut i = 0;
        while let Ok(adapter) = factory.EnumAdapters1(i) {
            i += 1;
            let Ok(desc) = adapter.GetDesc1() else { continue };
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
            let name = String::from_utf16_lossy(&desc.Description[..len]);
            // Integrated graphics share system memory and have little of their own.
            let integrated = desc.DedicatedVideoMemory < 1 << 30;
            if !out.iter().any(|(n, _)| *n == name) {
                out.push((name, integrated));
            }
        }
    }
    out
}

/// `name` beside Studio (installed), else the newest build in a parent's `target` folder.
pub fn find_exe(name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let beside = exe.with_file_name(name);
    if beside.is_file() {
        return Some(beside);
    }
    exe.ancestors()
        .skip(1)
        .flat_map(|dir| ["release", "debug"].map(|p| dir.join("target").join(p).join(name)))
        .filter(|p| p.is_file())
        .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
}

/// Process enumeration and shutdown can take seconds even when the shell is healthy.
pub fn run(app: &mut crate::app::App, message: String, job: impl FnOnce() -> Result<()> + Send + 'static) {
    if app.system.changing { return; }
    app.system.changing = true;
    app.work(job, move |app, result| {
        app.system.changing = false;
        match result {
            Ok(()) => app.toast(message, None),
            Err(error) => app.alert(format!("{error:#}")),
        }
    });
}

/// Looks for a new version now: the updater's own window has the answer.
pub fn check_updates() -> Result<()> {
    let updater = find_exe("GlazeUpdate.exe").context("GlazeUpdate.exe isn't installed beside Studio")?;
    Command::new(updater).spawn().context("starting GlazeUpdate.exe")?;
    Ok(())
}

/// Starts core (it reads `config.json` itself); nothing if it's running.
pub fn start() -> Result<()> {
    if processes().iter().any(|(_, n)| n.eq_ignore_ascii_case("glaze-core.exe")) {
        return Ok(());
    }
    let exe = find_exe("glaze-core.exe").context("glaze-core.exe isn't installed beside Studio")?;
    let mut child = Command::new(&exe)
        .current_dir(exe.parent().unwrap_or(Path::new(".")))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP)
        .spawn()
        .with_context(|| format!("starting {}", exe.display()))?;
    // Core exits at once on a bad config or a second instance: say so.
    use std::os::windows::io::AsRawHandle;
    // SAFETY: child owns the process handle through this bounded wait.
    unsafe { let _ = WaitForSingleObject(HANDLE(child.as_raw_handle()), 400); }
    if let Some(exit) = child.try_wait()? {
        bail!("Glaze stopped right away ({exit}); Open logs in Troubleshoot says why");
    }
    Ok(())
}

/// Stops core (which restores the desktop and stops its children), then what's left.
pub fn stop() -> Result<()> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows::Win32::System::Threading::CreateEventW;
    // Core's companion shutdown would otherwise close its own restart requester.
    let name = windows::core::HSTRING::from(format!(r"Local\glaze.studio.stopping.{}", std::process::id()));
    // SAFETY: CreateEvent returns a fresh handle, owned until this operation ends.
    let _marker = unsafe { OwnedHandle::from_raw_handle(CreateEventW(None, true, false, &name)?.0) };
    let parts: Vec<_> = processes().into_iter()
        .filter(|(_, n)| PARTS.iter().any(|(_, exe)| n.eq_ignore_ascii_case(exe)))
        .collect();
    for (pid, name) in &parts {
        if name.eq_ignore_ascii_case("glaze-core.exe") { post_quit(*pid); }
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    for (pid, _) in parts {
        // SAFETY: the retained process handle refers to the same process for the
        // entire wait and any forced shutdown.
        unsafe {
            let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, false, pid) else { continue };
            let _owned = OwnedHandle::from_raw_handle(process.0);
            let wait = deadline.saturating_duration_since(Instant::now()).as_millis() as u32;
            if WaitForSingleObject(process, wait) == windows::Win32::Foundation::WAIT_TIMEOUT {
                TerminateProcess(process, 1).with_context(|| format!("stopping process {pid}"))?;
                let _ = WaitForSingleObject(process, 2000);
            }
        }
    }
    Ok(())
}

/// Restarts the engine or the shell: core's supervisor starts a part again when it exits.
pub fn restart(part: &str) -> Result<()> {
    let exe = PARTS
        .iter()
        .find(|(p, _)| *p == part)
        .map(|(_, exe)| *exe)
        .context("no such part")?;
    if part == "core" {
        stop()?;
        return start();
    }
    let Some((pid, _)) = processes().into_iter().find(|(_, n)| n.eq_ignore_ascii_case(exe)) else {
        bail!("the {part} isn't running; Start Glaze starts it");
    };
    terminate(pid)
}

fn post_quit(pid: u32) {
    // SAFETY: a thread snapshot, closed below; posting to a thread id is always safe.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else { return };
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut more = Thread32First(snapshot, &mut entry).is_ok();
        while more {
            if entry.th32OwnerProcessID == pid {
                let _ = PostThreadMessageW(entry.th32ThreadID, WM_QUIT, WPARAM(0), LPARAM(0));
            }
            more = Thread32Next(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
}

fn terminate(pid: u32) -> Result<()> {
    // SAFETY: a handle we open and close here.
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid) else {
            return Ok(()); // already gone
        };
        let result = TerminateProcess(process, 1).with_context(|| format!("stopping process {pid}"));
        WaitForSingleObject(process, 2000);
        let _ = CloseHandle(process);
        result
    }
}

/// Run only on a worker: restore can wait for core to stop, and also works without a core.
/// Resolve beside Studio itself, never through PATH or a development checkout.
pub fn restore_desktop() -> Result<RestoreResult> {
    let core = std::env::current_exe()?.with_file_name("glaze-core.exe");
    let output = Command::new(&core)
        .arg("--restore")
        .current_dir(core.parent().context("Studio has no installation folder")?)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .output()
        .context("starting glaze-core.exe beside Studio")?;
    restore_result(output.status.code(), &output.stdout)
}

fn restore_result(code: Option<i32>, stdout: &[u8]) -> Result<RestoreResult> {
    let code = match code {
        Some(code @ 0..=2) => code as u8,
        Some(code) => bail!("Restore command exited unexpectedly ({code})"),
        None => bail!("Restore command ended without an exit code"),
    };
    let report: RestoreReport = serde_json::from_slice(stdout).context("reading the restore result")?;
    anyhow::ensure!(code != 0 || report.failed.is_empty(), "Restore reported failed steps despite a successful exit");
    Ok(RestoreResult { code, report })
}

/// Start with Windows, from core's `--autostart` (the source of truth).
pub fn autostart(command: &str) -> Result<Autostart> {
    let core = find_exe("glaze-core.exe").context("glaze-core.exe isn't installed beside Studio")?;
    let child = Command::new(&core)
        .args(["--autostart", command])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("running {}", core.display()))?;
    // Drain both pipes while waiting, including if a helper inherits a pipe.
    let (tx, rx) = std::sync::mpsc::channel();
    use std::os::windows::io::{AsHandle, AsRawHandle};
    let process = child.as_handle().try_clone_to_owned()?;
    std::thread::spawn(move || { let _ = tx.send(child.wait_with_output()); });
    let answer = rx.recv_timeout(Duration::from_secs(10));
    if answer.is_err() {
        // SAFETY: our duplicate of the child handle remains valid even if the child exited.
        unsafe { let _ = TerminateProcess(HANDLE(process.as_raw_handle()), 1); }
    }
    let output = answer.context("Start with Windows took too long")??;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    serde_json::from_slice(&output.stdout).context("reading core's answer")
}

/// Versions, parts, graphics and the settings files' validity; no personal paths.
pub fn diagnostics(app: &crate::app::App) -> String {
    let mut out = format!("Glaze Studio {}\n", env!("CARGO_PKG_VERSION"));
    for (name, part) in PARTS.iter().map(|(name, _)| *name).zip(app.system.parts)
        .chain(app.system.helpers.iter().map(|(name, part)| (name.as_str(), *part)))
    {
        out += &format!(
            "{name}: {} {:.0} MB {:.1}% CPU\n",
            if part.running { "running" } else { "stopped" },
            part.memory,
            part.cpu
        );
    }
    if let Some(status) = app.system.wallpaper {
        let state = if status.is_stopped() {
            "stopped".into()
        } else if status.is_recovering_gpu() {
            "recovering GPU".into()
        } else if status.is_waiting_desktop() {
            "waiting for desktop".into()
        } else if status.is_display_unavailable() {
            "no active display".into()
        } else if let Some(reason) = status.pause_reason_text() {
            format!("paused ({reason})")
        } else {
            format!("playing ({}/{} screens visible)", status.screens_visible, status.screens_total)
        };
        out += &format!("wallpaper status: {state}\n");
    }
    for (gpu, integrated) in app.system.gpus.clone().unwrap_or_default() {
        out += &format!("GPU: {gpu}{}\n", if integrated { " (integrated)" } else { "" });
    }
    for id in crate::docs::DocId::ALL {
        out += &format!(
            "{:?}: {}\n",
            id,
            app.docs.error(id).map_or("valid".into(), |e| format!("can't be read ({})", e.lines().next().unwrap_or("")))
        );
    }
    out += &format!("wallpapers: {}\n", app.library.items.len());
    for other in &app.system.others {
        out += &format!("also running: {} ({:?})\n", other.name, other.part);
    }
    out
}

pub fn copy_text(text: &str) {
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    // SAFETY: the clipboard owns the global memory after SetClipboardData succeeds.
    unsafe {
        if OpenClipboard(None).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) {
            let ptr = GlobalLock(mem) as *mut u16;
            if !ptr.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
                let _ = GlobalUnlock(mem);
                let _ = SetClipboardData(13, Some(HANDLE(mem.0))); // CF_UNICODETEXT
            }
        }
        let _ = CloseClipboard();
    }
}

/// Opens a URL or file with its default app.
pub fn open(target: &str) {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    // SAFETY: plain strings that outlive the call.
    unsafe {
        ShellExecuteW(
            None,
            windows::core::w!("open"),
            &windows::core::HSTRING::from(target),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

/// Glaze's own Settings at the page that shows what Windows' apps take, and turns them off.
pub fn open_windows_apps() {
    let Some(exe) = find_exe("glaze-settings.exe") else { return };
    if let Err(e) = Command::new(exe).arg("windows-apps").spawn() {
        log::warn!("opening Glaze's Settings: {e}");
    }
}

/// Shows a file or folder selected in its folder.
pub fn reveal(path: &Path) {
    let path = path.to_owned();
    std::thread::spawn(move || {
        if let Err(error) = glaze_desktop::opening::show_in_folder(&path) {
            log::warn!("showing something in its folder: {error}");
        }
    });
}

pub fn open_logs() {
    if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
        let log = PathBuf::from(dir).join("glaze").join("glaze.log");
        if log.exists() {
            reveal(&log);
        } else if let Some(parent) = log.parent() {
            open(&parent.display().to_string());
        }
    }
}

#[cfg(test)]
mod restore_tests {
    use super::*;

    #[test]
    fn restore_accepts_success_with_and_without_a_running_core() {
        let idle = restore_result(Some(0), br#"{"stopped":false,"restored":[],"failed":[]}"#).unwrap();
        assert_eq!(idle.summary(), "Windows desktop is already restored.");
        let restored = restore_result(Some(0), br#"{"stopped":true,"restored":["taskbar","styling"],"failed":[]}"#).unwrap();
        assert_eq!(restored.summary(), "Windows desktop restored.");
        assert_eq!(restored.report.restored, ["taskbar", "styling"]);
    }

    #[test]
    fn restore_keeps_partial_failures_and_stop_failures_distinct() {
        let partial = restore_result(Some(1), br#"{"stopped":true,"restored":["styling"],"failed":[{"step":"wallpaper","error":"Original picture is unavailable"}]}"#).unwrap();
        assert_eq!(partial.summary(), "Some Windows settings couldn't be restored.");
        assert_eq!(partial.report.failed[0].step, "wallpaper");
        assert_eq!(partial.report.failed[0].error, "Original picture is unavailable");
        let stop = restore_result(Some(2), br#"{"stopped":false,"restored":[],"failed":[{"step":"stop","error":"Access denied"}]}"#).unwrap();
        assert_eq!(stop.summary(), "Glaze couldn't be stopped. Nothing was changed.");
    }

    #[test]
    fn malformed_or_unsuccessful_command_results_never_report_success() {
        let ok = br#"{"stopped":false,"restored":[],"failed":[]}"#;
        assert!(restore_result(None, ok).is_err());
        assert!(restore_result(Some(3), ok).is_err());
        assert!(restore_result(Some(0), b"{}").is_err());
        assert!(restore_result(Some(0), b"not JSON").is_err());
        assert!(restore_result(Some(0), br#"{"stopped":false,"restored":[],"failed":[{"step":"stop","error":"Denied"}]}"#).is_err());
    }

    #[test]
    fn restore_feedback_releases_busy_state_and_stays_available_in_recovery() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::window_app(true, &ui, (1280, 800));
        app.run(crate::actions::Action::Panel(crate::panel::Command::Open(crate::panel::Page::Troubleshoot)));
        app.system.restore = Restore::Running;
        // A second request is ignored even without an inbox: it cannot start another worker.
        app.run(crate::actions::Action::RestoreDesktop);
        assert!(matches!(app.system.restore, Restore::Running));
        for (name, code, json) in [
            ("restore-complete", 0, r#"{"stopped":true,"restored":["taskbar","styling"],"failed":[]}"#),
            ("restore-partial", 1, r#"{"stopped":true,"restored":["styling"],"failed":[{"step":"wallpaper","error":"Original picture is unavailable"}]}"#),
            ("restore-stop-failed", 2, r#"{"stopped":false,"restored":[],"failed":[{"step":"stop","error":"Access denied"}]}"#),
        ] {
            let result = restore_result(Some(code), json.as_bytes()).unwrap();
            let summary = result.summary();
            app.message(crate::app::Msg::DesktopRestored(Ok(result)));
            assert!(matches!(app.system.restore, Restore::Finished(Ok(_))));
            assert_eq!(app.toast.as_ref().unwrap().text, summary);
            let shot = crate::goldens::shot(&mut app, &mut ui);
            if let Some(out) = std::env::var_os("GLAZE_STUDIO_WINDOW_SHOTS") {
                glaze_ui::golden::write(&shot, &PathBuf::from(out).join(format!("{name}.png"))).unwrap();
            }
        }
        app.message(crate::app::Msg::DesktopRestored(Err("Core is missing".into())));
        assert!(matches!(app.system.restore, Restore::Finished(Err(_))));
    }

    #[test]
    fn wallpaper_status_reader_validates_header_and_rejects_stale_pids() {
        use glaze_desktop::hold::{HoldReasons, Reason, StatusFlags};
        use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows::Win32::System::Memory::{
            CreateFileMappingW, FILE_MAP_ALL_ACCESS, MapViewOfFile, PAGE_READWRITE, UnmapViewOfFile,
        };

        let name = format!("Local\\glaze.studio.status.test.{}", std::process::id());
        assert_eq!(read_wallpaper_status_from(&name, 1234), None);

        let wide = windows::core::HSTRING::from(name.as_str());
        // SAFETY: test-owned temporary pagefile-backed section cleaned up before returning.
        unsafe {
            let mapping = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                16,
                &wide,
            )
            .unwrap();
            let view = MapViewOfFile(mapping, FILE_MAP_ALL_ACCESS, 0, 0, 16);
            assert!(!view.Value.is_null());
            let words = std::slice::from_raw_parts(view.Value.cast::<AtomicU64>(), 2);

            let status = WallpaperStatus {
                pid: 4321,
                reasons: HoldReasons::default().with(Reason::Battery, true),
                flags: StatusFlags::default(),
                screens_total: 2,
                screens_visible: 2,
            };
            // Wrong header is rejected.
            words[0].store(0xDEAD_BEEF, Ordering::Release);
            words[1].store(status.encode(), Ordering::Release);
            assert_eq!(read_wallpaper_status_from(&name, 4321), None);

            // Matching header + matching PID returns the status; stale PID returns None.
            words[0].store(WALLPAPER_STATUS_HEADER, Ordering::Release);
            assert_eq!(read_wallpaper_status_from(&name, 4321), Some(status));
            assert_eq!(read_wallpaper_status_from(&name, 9999), None);
            assert_eq!(read_wallpaper_status_from(&name, 0), None);

            let _ = UnmapViewOfFile(view);
            let _ = CloseHandle(mapping);
        }
        // Once the publisher closes its handle, the section vanishes immediately.
        assert_eq!(read_wallpaper_status_from(&name, 4321), None);
    }
}
