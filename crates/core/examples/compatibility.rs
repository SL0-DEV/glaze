//! Phase 3 compatibility harness for Glaze (docs/compatibility.md).
//!
//! Two modes:
//! - `synthetic`: acquires `%LOCALAPPDATA%\Temp\glaze-tools\desktop.lock`, opens one harmless
//!   owned native window (ordinary windowed -> foreground borderless fullscreen -> ordinary
//!   windowed -> exit), restores prior foreground focus, and evaluates Glaze's public local
//!   status channels (`game-activity.json`, `Local\glaze.wallpaper.status.v1`, and
//!   `glaze-shell.exe` bar window visibility) with timings and an explicit
//!   `pass` / `fail` / `inconclusive` JSON report.
//! - `observe`: strictly read-only mode (no windows, no focus changes, no `desktop.lock`) for
//!   gathering real-world compatibility evidence while the user runs a game or ordinary app.
//!
//! Safety contract:
//! - Zero simulated input (`mouse_event` / `SendInput` / `SetCursorPos` are never used).
//! - Zero modification to Windows settings, Glaze config, services, security, or other apps.
//! - Never opens handles to, hooks, injects into, or reads titles/paths from third-party or
//!   anti-cheat protected processes.
//! - Emits no private machine details (no window titles, third-party process names, usernames,
//!   or monitor device paths).
//!
//! Exit codes:
//! - `0`: pass
//! - `1`: fail
//! - `2`: inconclusive
//! - `3`: usage or runtime setup error

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};
use glaze_config::{Config, DuringGames};
use glaze_desktop::hold::{
    HoldReasons, Reason as HoldReason, StatusFlags, WALLPAPER_STATUS_HEADER, WALLPAPER_STATUS_NAME,
    WallpaperStatus,
};
use glaze_desktop::{Monitor, Rect, enable_dpi_awareness, monitor_infos};
use glaze_tweaks::game_activity::{self, Reason as GameActivityReason};
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{CloseHandle, HMODULE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BLACK_BRUSH, BeginPaint, DT_CENTER, DT_SINGLELINE, DT_VCENTER, DrawTextW, EndPaint,
    GetStockObject, HBRUSH, PAINTSTRUCT, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::Console::SetConsoleCtrlHandler;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{
    FILE_MAP_READ, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    EnumWindows, GWL_STYLE, GetClassNameW, GetClientRect, GetForegroundWindow, GetWindowRect,
    GetWindowTextW, GetWindowThreadProcessId, HWND_NOTOPMOST, HWND_TOP, IsIconic, IsWindow,
    IsWindowVisible, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT,
    RegisterClassW, SW_SHOWNORMAL, SWP_FRAMECHANGED, SWP_SHOWWINDOW, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, UnregisterClassW,
    WINDOW_EX_STYLE, WM_CLOSE, WM_KEYDOWN, WM_PAINT, WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_POPUP,
    WS_VISIBLE,
};
use windows::core::{BOOL, HSTRING, PCWSTR, w};

const SCHEMA_VERSION: u32 = 1;
const FIXTURE_CLASS: PCWSTR = w!("glaze.compat.fixture");
const FIXTURE_TITLE: PCWSTR = w!("Glaze Compatibility Test Fixture");
const POLL_STEP_MS: u32 = 25;
const PROCESS_POLL_INTERVAL: Duration = Duration::from_millis(250);
const FOREGROUND_ACQUIRE_TIMEOUT: Duration = Duration::from_millis(1000);
const WINDOWED_SETTLE_TIMEOUT: Duration = Duration::from_millis(2500);
const FULLSCREEN_ENGAGE_TIMEOUT: Duration = Duration::from_millis(3500);
const WINDOWED_RESUME_TIMEOUT: Duration = Duration::from_millis(3500);
const EXIT_SETTLE_TIMEOUT: Duration = Duration::from_millis(2000);
const PHASE_SETTLE_HOLD: Duration = Duration::from_millis(300);

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

fn main() -> ExitCode {
    match run_cli(std::env::args().skip(1)) {
        Ok(Some(code)) => code,
        Ok(None) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("compatibility error: {error:#}");
            ExitCode::from(3)
        }
    }
}

fn run_cli<I>(args: I) -> Result<Option<ExitCode>>
where
    I: IntoIterator<Item = String>,
{
    let Some(command) = parse_cli(args)? else {
        print_usage();
        return Ok(None);
    };
    install_ctrl_c_handler();
    enable_dpi_awareness();

    let report = match command {
        Command::Synthetic(opts) => run_synthetic(&opts)?,
        Command::Observe(opts) => run_observe(&opts)?,
    };
    let json = serde_json::to_string_pretty(&report).context("serializing compatibility report")?;
    if let Some(path) = report_output_path(&report) {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating output directory {}", parent.display()))?;
        }
        std::fs::write(&path, format!("{json}\n"))
            .with_context(|| format!("writing report to {}", path.display()))?;
    }
    println!("{json}");
    Ok(Some(report.verdict.exit_code()))
}

fn report_output_path(report: &CompatibilityReport) -> Option<PathBuf> {
    report.output_path.as_ref().map(PathBuf::from)
}

fn print_usage() {
    println!(
        "Glaze Phase 3 compatibility harness\n\
         \n\
         Usage:\n\
           compatibility synthetic [--monitor <index>] [--hold-secs <0..=12>] [--lock-held]\n\
                                   [--lock-timeout-secs <secs>] [--label <tag>] [--output <path>]\n\
           compatibility observe   [--scenario game-fullscreen|ordinary-app|snapshot]\n\
                                   [--duration-secs <secs>] [--interval-ms <ms>]\n\
                                   [--label <tag>] [--output <path>]\n\
         \n\
         Exit codes: 0=pass, 1=fail, 2=inconclusive, 3=error"
    );
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Command {
    Synthetic(SyntheticOptions),
    Observe(ObserveOptions),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SyntheticOptions {
    monitor: Option<usize>,
    hold_secs: u64,
    lock_held: bool,
    lock_timeout_secs: u64,
    label: Option<String>,
    output: Option<PathBuf>,
}

impl Default for SyntheticOptions {
    fn default() -> Self {
        Self {
            monitor: None,
            hold_secs: 0,
            lock_held: false,
            lock_timeout_secs: 30,
            label: None,
            output: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum ObserveScenario {
    GameFullscreen,
    OrdinaryApp,
    Snapshot,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ObserveOptions {
    scenario: ObserveScenario,
    duration_secs: u64,
    interval_ms: u64,
    label: Option<String>,
    output: Option<PathBuf>,
}

impl Default for ObserveOptions {
    fn default() -> Self {
        Self {
            scenario: ObserveScenario::GameFullscreen,
            duration_secs: 30,
            interval_ms: 250,
            label: None,
            output: None,
        }
    }
}

fn parse_cli<I>(args: I) -> Result<Option<Command>>
where
    I: IntoIterator<Item = String>,
{
    let mut iter = args.into_iter();
    let Some(mode) = iter.next() else {
        return Ok(None);
    };
    if matches!(mode.as_str(), "-h" | "--help" | "help") {
        return Ok(None);
    }
    match mode.as_str() {
        "synthetic" => {
            let mut opts = SyntheticOptions::default();
            while let Some(flag) = iter.next() {
                match flag.as_str() {
                    "-h" | "--help" => return Ok(None),
                    "--monitor" => {
                        let raw = iter.next().context("--monitor requires an index")?;
                        opts.monitor = Some(raw.parse().context("invalid --monitor index")?);
                    }
                    "--hold-secs" => {
                        let raw = iter.next().context("--hold-secs requires seconds")?;
                        let secs: u64 = raw.parse().context("invalid --hold-secs value")?;
                        ensure!(secs <= 12, "--hold-secs must be <= 12 to keep test brief");
                        opts.hold_secs = secs;
                    }
                    "--lock-held" => opts.lock_held = true,
                    "--lock-timeout-secs" => {
                        let raw = iter
                            .next()
                            .context("--lock-timeout-secs requires seconds")?;
                        opts.lock_timeout_secs =
                            raw.parse().context("invalid --lock-timeout-secs value")?;
                    }
                    "--label" => {
                        let raw = iter.next().context("--label requires a value")?;
                        opts.label = Some(validate_label(&raw)?);
                    }
                    "--output" => {
                        let raw = iter.next().context("--output requires a path")?;
                        opts.output = Some(PathBuf::from(raw));
                    }
                    other => bail!("unknown synthetic argument: {other}"),
                }
            }
            Ok(Some(Command::Synthetic(opts)))
        }
        "observe" => {
            let mut opts = ObserveOptions::default();
            while let Some(flag) = iter.next() {
                match flag.as_str() {
                    "-h" | "--help" => return Ok(None),
                    "--scenario" => {
                        let raw = iter.next().context("--scenario requires a value")?;
                        opts.scenario = match raw.as_str() {
                            "game-fullscreen" => ObserveScenario::GameFullscreen,
                            "ordinary-app" => ObserveScenario::OrdinaryApp,
                            "snapshot" => ObserveScenario::Snapshot,
                            other => bail!(
                                "unknown --scenario '{other}' (expected game-fullscreen, ordinary-app, or snapshot)"
                            ),
                        };
                    }
                    "--duration-secs" => {
                        let raw = iter.next().context("--duration-secs requires seconds")?;
                        let secs: u64 = raw.parse().context("invalid --duration-secs value")?;
                        ensure!(secs <= 600, "--duration-secs must be <= 600");
                        opts.duration_secs = secs;
                    }
                    "--interval-ms" => {
                        let raw = iter.next().context("--interval-ms requires milliseconds")?;
                        let ms: u64 = raw.parse().context("invalid --interval-ms value")?;
                        ensure!(
                            (100..=2000).contains(&ms),
                            "--interval-ms must be between 100 and 2000"
                        );
                        opts.interval_ms = ms;
                    }
                    "--label" => {
                        let raw = iter.next().context("--label requires a value")?;
                        opts.label = Some(validate_label(&raw)?);
                    }
                    "--output" => {
                        let raw = iter.next().context("--output requires a path")?;
                        opts.output = Some(PathBuf::from(raw));
                    }
                    other => bail!("unknown observe argument: {other}"),
                }
            }
            if opts.scenario == ObserveScenario::Snapshot {
                opts.duration_secs = 0;
            }
            Ok(Some(Command::Observe(opts)))
        }
        other => bail!("unknown mode '{other}' (expected 'synthetic' or 'observe')"),
    }
}

/// Keeps user-supplied labels short and free of filesystem paths or private text.
fn validate_label(label: &str) -> Result<String> {
    ensure!(
        !label.is_empty() && label.len() <= 64,
        "--label must be 1..=64 characters"
    );
    ensure!(
        label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')),
        "--label may only contain ASCII letters, digits, '-', '_', '.'"
    );
    Ok(label.to_string())
}

// ============================================================================
// Serializable report types (strictly free of private machine details)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Verdict {
    Pass,
    Fail,
    Inconclusive,
}

impl Verdict {
    fn exit_code(self) -> ExitCode {
        match self {
            Self::Pass => ExitCode::SUCCESS,
            Self::Fail => ExitCode::from(1),
            Self::Inconclusive => ExitCode::from(2),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum CheckStatus {
    Pass,
    Fail,
    Inconclusive,
    NotApplicable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct CheckResult {
    id: String,
    status: CheckStatus,
    detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    latency_ms: Option<u64>,
}

/// Sanitized display geometry: never includes GDI device paths, EDIDs, or serials.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SanitizedMonitor {
    index: usize,
    primary: bool,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    dpi: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct PolicySnapshot {
    config_loaded: bool,
    game_activity_enabled: bool,
    during_games: String,
    pause_on_fullscreen: bool,
    pause_on_battery: bool,
    user_paused: bool,
}

impl PolicySnapshot {
    fn load() -> Self {
        match Config::load() {
            Ok(config) => Self::from_config(&config, true),
            Err(_) => Self::from_config(&Config::default(), false),
        }
    }

    fn from_config(config: &Config, config_loaded: bool) -> Self {
        Self {
            config_loaded,
            game_activity_enabled: config.system.game_activity.unwrap_or(true),
            during_games: match config.engine.during_games {
                DuringGames::Pause => "pause".into(),
                DuringGames::Keep => "keep".into(),
            },
            pause_on_fullscreen: config.pause_on_fullscreen,
            pause_on_battery: config.pause_on_battery,
            user_paused: config.paused,
        }
    }

    fn expects_wallpaper_game_hold(&self) -> bool {
        self.during_games == "pause"
    }

    fn expects_wallpaper_fullscreen_hold(&self) -> bool {
        self.pause_on_fullscreen
    }

    fn expects_any_wallpaper_hold(&self) -> bool {
        self.expects_wallpaper_game_hold() || self.expects_wallpaper_fullscreen_hold()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct GlazePids {
    core: Option<u32>,
    wallpaper: Option<u32>,
    shell: Option<u32>,
    plugins: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct GlazePresence {
    core: bool,
    wallpaper: bool,
    shell: bool,
    plugins: bool,
}

impl From<GlazePids> for GlazePresence {
    fn from(pids: GlazePids) -> Self {
        Self {
            core: pids.core.is_some(),
            wallpaper: pids.wallpaper.is_some(),
            shell: pids.shell.is_some(),
            plugins: pids.plugins.is_some(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ForegroundSource {
    None,
    Fixture,
    Glaze,
    External,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct GameActivityView {
    publisher_alive: bool,
    publisher_matches_core: bool,
    pause_background: bool,
    reason: GameActivityReason,
    foreground_source: ForegroundSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct WallpaperStatusView {
    is_playing: bool,
    is_paused: bool,
    hold_reasons: Vec<String>,
    flags: Vec<String>,
    screens_total: u8,
    screens_visible: u8,
}

impl WallpaperStatusView {
    fn from_status(status: WallpaperStatus) -> Self {
        Self {
            is_playing: status.is_playing(),
            is_paused: status.is_paused(),
            hold_reasons: reason_names(status.reasons),
            flags: flag_names(status.flags),
            screens_total: status.screens_total,
            screens_visible: status.screens_visible,
        }
    }

    fn has_reason(&self, name: &str) -> bool {
        self.hold_reasons.iter().any(|r| r == name)
    }

    fn has_flag(&self, name: &str) -> bool {
        self.flags.iter().any(|f| f == name)
    }

    fn has_error_flag(&self) -> bool {
        self.has_flag("stopped") || self.has_flag("gpu_lost") || self.has_flag("desktop_lost")
    }
}

fn reason_names(reasons: HoldReasons) -> Vec<String> {
    let all = [
        (HoldReason::User, "user"),
        (HoldReason::Battery, "battery"),
        (HoldReason::DisplayOff, "display_off"),
        (HoldReason::Locked, "locked"),
        (HoldReason::Fullscreen, "fullscreen"),
        (HoldReason::Game, "game"),
    ];
    all.into_iter()
        .filter(|(r, _)| reasons.contains(*r))
        .map(|(_, name)| name.to_string())
        .collect()
}

fn flag_names(flags: StatusFlags) -> Vec<String> {
    let all = [
        (StatusFlags::COVERED, "covered"),
        (StatusFlags::GPU_LOST, "gpu_lost"),
        (StatusFlags::DESKTOP_LOST, "desktop_lost"),
        (StatusFlags::STOPPED, "stopped"),
        (StatusFlags::RELEASED, "released"),
        (StatusFlags::DISPLAY_UNAVAILABLE, "display_unavailable"),
    ];
    all.into_iter()
        .filter(|(f, _)| flags.contains(*f))
        .map(|(_, name)| name.to_string())
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct MonitorBarsView {
    monitor_index: usize,
    primary: bool,
    top_bar_visible: bool,
    dock_visible: bool,
    visible_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct BarsVisibilityView {
    total_visible: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    target_monitor_visible: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    other_monitors_visible: Option<usize>,
    by_monitor: Vec<MonitorBarsView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct DiagnosticSample {
    elapsed_ms: u64,
    glaze_running: GlazePresence,
    game_activity: Option<GameActivityView>,
    wallpaper: Option<WallpaperStatusView>,
    bars: Option<BarsVisibilityView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct PhaseRecord {
    phase: String,
    elapsed_ms: u64,
    sample: DiagnosticSample,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct SyntheticTimings {
    total_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    windowed_initial_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    game_activity_engaged_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wallpaper_game_hold_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wallpaper_fullscreen_hold_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wallpaper_paused_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bars_hidden_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    game_activity_resumed_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wallpaper_resumed_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bars_restored_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    exit_settled_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ObserveSummary {
    scenario: ObserveScenario,
    sample_count: usize,
    duration_ms: u64,
    pause_transitions: usize,
    resume_transitions: usize,
    total_paused_ms: u64,
    wallpaper_game_hold_seen: bool,
    wallpaper_fullscreen_hold_seen: bool,
    wallpaper_released_seen: bool,
    bars_hide_seen: bool,
    bars_restore_seen: bool,
    interrupted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct CompatibilityReport {
    schema_version: u32,
    mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    timestamp_unix_secs: u64,
    verdict: Verdict,
    summary: String,
    policy: PolicySnapshot,
    monitors: Vec<SanitizedMonitor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target_monitor_index: Option<usize>,
    checks: Vec<CheckResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timings: Option<SyntheticTimings>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    phases: Vec<PhaseRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    observe: Option<ObserveSummary>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    transitions: Vec<DiagnosticSample>,
    #[serde(skip)]
    output_path: Option<String>,
}

// ============================================================================
// Pure, deterministic evaluation logic (covered by unit tests below)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
struct EvaluationSummary {
    verdict: Verdict,
    summary: String,
    checks: Vec<CheckResult>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SyntheticEvalInput {
    policy: PolicySnapshot,
    preflight_pids: GlazePids,
    end_pids: GlazePids,
    preflight_game_activity_present: bool,
    aborted: bool,
    windowed_foreground_acquired: bool,
    windowed_initial_idle_reached: bool,
    windowed_baseline_target_bars: usize,
    fullscreen_geometry_verified: bool,
    fullscreen_foreground_maintained: bool,
    fullscreen_end_game_active: bool,
    fullscreen_end_wallpaper_expected_hold: bool,
    fullscreen_end_target_bars: usize,
    windowed_restored_foreground_maintained: bool,
    windowed_restored_game_active: bool,
    windowed_restored_wallpaper_cleared: bool,
    windowed_restored_target_bars: usize,
    after_exit_game_active: bool,
    after_exit_foreground_is_fixture: bool,
    after_exit_wallpaper_cleared: bool,
    wallpaper_status_available: bool,
    wallpaper_had_error_flag: bool,
    timings: SyntheticTimings,
}

fn process_stability_changes(start: GlazePids, end: GlazePids) -> Vec<&'static str> {
    let mut changed = Vec::new();
    let pairs = [
        ("glaze-core", start.core, end.core),
        ("glaze-wallpaper", start.wallpaper, end.wallpaper),
        ("glaze-shell", start.shell, end.shell),
        ("glaze-plugins", start.plugins, end.plugins),
    ];
    for (name, before, after) in pairs {
        if let Some(pid) = before
            && after != Some(pid)
        {
            changed.push(name);
        }
    }
    changed
}

fn aggregate_verdict(checks: &[CheckResult]) -> Verdict {
    if checks.iter().any(|c| c.status == CheckStatus::Fail) {
        Verdict::Fail
    } else if checks.iter().any(|c| c.status == CheckStatus::Inconclusive) {
        Verdict::Inconclusive
    } else if checks.iter().any(|c| c.status == CheckStatus::Pass) {
        Verdict::Pass
    } else {
        Verdict::Inconclusive
    }
}

fn summarize_checks(verdict: Verdict, checks: &[CheckResult]) -> String {
    let passed = checks
        .iter()
        .filter(|c| c.status == CheckStatus::Pass)
        .count();
    let failed: Vec<&str> = checks
        .iter()
        .filter(|c| c.status == CheckStatus::Fail)
        .map(|c| c.id.as_str())
        .collect();
    let inconclusive: Vec<&str> = checks
        .iter()
        .filter(|c| c.status == CheckStatus::Inconclusive)
        .map(|c| c.id.as_str())
        .collect();
    match verdict {
        Verdict::Pass => format!("{passed} compatibility checks passed"),
        Verdict::Fail => format!("failed checks: {} ({passed} passed)", failed.join(", ")),
        Verdict::Inconclusive => format!(
            "inconclusive checks: {} ({passed} passed)",
            inconclusive.join(", ")
        ),
    }
}

fn evaluate_synthetic(input: &SyntheticEvalInput) -> EvaluationSummary {
    let mut checks = Vec::new();
    let instability = process_stability_changes(input.preflight_pids, input.end_pids);

    // 1. Glaze supervisor & process stability.
    let glaze_check = if input.preflight_pids.core.is_none() {
        CheckResult {
            id: "glaze_running_and_stable".into(),
            status: CheckStatus::Inconclusive,
            detail:
                "glaze-core.exe is not running; start Glaze before running compatibility checks"
                    .into(),
            latency_ms: None,
        }
    } else if !input.policy.game_activity_enabled || !input.preflight_game_activity_present {
        CheckResult {
            id: "glaze_running_and_stable".into(),
            status: CheckStatus::Inconclusive,
            detail:
                "game-activity.json is absent or system.game_activity is disabled in config.json"
                    .into(),
            latency_ms: None,
        }
    } else if !instability.is_empty() {
        CheckResult {
            id: "glaze_running_and_stable".into(),
            status: CheckStatus::Fail,
            detail: format!(
                "Glaze process exited or restarted during test: {}",
                instability.join(", ")
            ),
            latency_ms: None,
        }
    } else {
        CheckResult {
            id: "glaze_running_and_stable".into(),
            status: CheckStatus::Pass,
            detail: "Glaze processes stayed alive with unchanged PIDs throughout run".into(),
            latency_ms: None,
        }
    };
    let prereqs_missing = glaze_check.status == CheckStatus::Inconclusive;
    checks.push(glaze_check);

    if prereqs_missing {
        let verdict = aggregate_verdict(&checks);
        let summary = summarize_checks(verdict, &checks);
        return EvaluationSummary {
            verdict,
            summary,
            checks,
        };
    }

    if input.aborted {
        checks.push(CheckResult {
            id: "run_completed".into(),
            status: CheckStatus::Inconclusive,
            detail: "synthetic test was interrupted before all phases completed".into(),
            latency_ms: None,
        });
        let verdict = aggregate_verdict(&checks);
        let summary = summarize_checks(verdict, &checks);
        return EvaluationSummary {
            verdict,
            summary,
            checks,
        };
    }

    // 2. Ordinary windowed baseline.
    let windowed_check = if !input.windowed_foreground_acquired {
        CheckResult {
            id: "fixture_foreground_windowed".into(),
            status: CheckStatus::Inconclusive,
            detail: "owned fixture window was not granted foreground focus by Windows (no simulated input is used); run from an interactive foreground session without switching away"
                .into(),
            latency_ms: None,
        }
    } else if !input.windowed_initial_idle_reached {
        CheckResult {
            id: "fixture_foreground_windowed".into(),
            status: CheckStatus::Fail,
            detail: "game-activity.json remained paused while owned ordinary window was foreground"
                .into(),
            latency_ms: input.timings.windowed_initial_ms,
        }
    } else {
        CheckResult {
            id: "fixture_foreground_windowed".into(),
            status: CheckStatus::Pass,
            detail: "owned ordinary window took foreground and game-activity reported idle".into(),
            latency_ms: input.timings.windowed_initial_ms,
        }
    };
    let foreground_blocked = windowed_check.status == CheckStatus::Inconclusive;
    checks.push(windowed_check);

    if foreground_blocked {
        let verdict = aggregate_verdict(&checks);
        let summary = summarize_checks(verdict, &checks);
        return EvaluationSummary {
            verdict,
            summary,
            checks,
        };
    }

    // 3. Game detection on foreground borderless fullscreen.
    let fs_game_check = if !input.fullscreen_geometry_verified {
        CheckResult {
            id: "game_activity_fullscreen_engage".into(),
            status: CheckStatus::Inconclusive,
            detail: "owned fixture window did not cover target monitor bounds in fullscreen phase"
                .into(),
            latency_ms: None,
        }
    } else if !input.fullscreen_foreground_maintained {
        CheckResult {
            id: "game_activity_fullscreen_engage".into(),
            status: CheckStatus::Inconclusive,
            detail: "another window took foreground focus during the borderless fullscreen phase"
                .into(),
            latency_ms: None,
        }
    } else if input.timings.game_activity_engaged_ms.is_some() && input.fullscreen_end_game_active {
        CheckResult {
            id: "game_activity_fullscreen_engage".into(),
            status: CheckStatus::Pass,
            detail:
                "game-activity.json engaged pause_background for owned borderless fullscreen window"
                    .into(),
            latency_ms: input.timings.game_activity_engaged_ms,
        }
    } else {
        CheckResult {
            id: "game_activity_fullscreen_engage".into(),
            status: CheckStatus::Fail,
            detail: "game-activity.json did not engage or hold pause_background during borderless fullscreen"
                .into(),
            latency_ms: input.timings.game_activity_engaged_ms,
        }
    };
    checks.push(fs_game_check);

    // 4. Wallpaper pause / quiet on fullscreen.
    let wp_pause_check = if input.preflight_pids.wallpaper.is_none()
        || !input.wallpaper_status_available
    {
        CheckResult {
            id: "wallpaper_fullscreen_pause".into(),
            status: CheckStatus::Inconclusive,
            detail: "glaze-wallpaper status shared memory was unavailable".into(),
            latency_ms: None,
        }
    } else if input.wallpaper_had_error_flag {
        CheckResult {
            id: "wallpaper_fullscreen_pause".into(),
            status: CheckStatus::Fail,
            detail: "glaze-wallpaper reported stopped, gpu_lost, or desktop_lost during test"
                .into(),
            latency_ms: None,
        }
    } else if !input.policy.expects_any_wallpaper_hold() {
        CheckResult {
            id: "wallpaper_fullscreen_pause".into(),
            status: CheckStatus::NotApplicable,
            detail: "config sets engine.during_games=keep and pause_on_fullscreen=false".into(),
            latency_ms: None,
        }
    } else if !input.fullscreen_foreground_maintained || !input.fullscreen_geometry_verified {
        CheckResult {
            id: "wallpaper_fullscreen_pause".into(),
            status: CheckStatus::Inconclusive,
            detail: "fullscreen preconditions were not maintained".into(),
            latency_ms: None,
        }
    } else if input.timings.wallpaper_paused_ms.is_some()
        && input.fullscreen_end_wallpaper_expected_hold
    {
        CheckResult {
            id: "wallpaper_fullscreen_pause".into(),
            status: CheckStatus::Pass,
            detail: "glaze-wallpaper engaged expected game/fullscreen hold reasons".into(),
            latency_ms: input.timings.wallpaper_paused_ms,
        }
    } else {
        CheckResult {
            id: "wallpaper_fullscreen_pause".into(),
            status: CheckStatus::Fail,
            detail: "glaze-wallpaper did not engage expected game/fullscreen hold reasons".into(),
            latency_ms: input.timings.wallpaper_paused_ms,
        }
    };
    checks.push(wp_pause_check);

    // 5. Shell bar hide on target monitor during fullscreen.
    let bars_hide_check = if input.preflight_pids.shell.is_none() {
        CheckResult {
            id: "bars_fullscreen_hide".into(),
            status: CheckStatus::NotApplicable,
            detail: "glaze-shell.exe is not running".into(),
            latency_ms: None,
        }
    } else if input.windowed_baseline_target_bars == 0 {
        CheckResult {
            id: "bars_fullscreen_hide".into(),
            status: CheckStatus::NotApplicable,
            detail: "no visible Glaze bar windows on target monitor during windowed baseline"
                .into(),
            latency_ms: None,
        }
    } else if !input.fullscreen_foreground_maintained || !input.fullscreen_geometry_verified {
        CheckResult {
            id: "bars_fullscreen_hide".into(),
            status: CheckStatus::Inconclusive,
            detail: "fullscreen preconditions were not maintained".into(),
            latency_ms: None,
        }
    } else if input.timings.bars_hidden_ms.is_some() && input.fullscreen_end_target_bars == 0 {
        CheckResult {
            id: "bars_fullscreen_hide".into(),
            status: CheckStatus::Pass,
            detail: format!(
                "all {} visible Glaze bar(s) on target monitor hid during borderless fullscreen",
                input.windowed_baseline_target_bars
            ),
            latency_ms: input.timings.bars_hidden_ms,
        }
    } else {
        CheckResult {
            id: "bars_fullscreen_hide".into(),
            status: CheckStatus::Fail,
            detail: format!(
                "{} Glaze bar(s) remained visible on target monitor during fullscreen (baseline {})",
                input.fullscreen_end_target_bars, input.windowed_baseline_target_bars
            ),
            latency_ms: input.timings.bars_hidden_ms,
        }
    };
    checks.push(bars_hide_check);

    // 6. Game activity resume on returning to ordinary windowed.
    let resume_game_check = if !input.windowed_restored_foreground_maintained {
        CheckResult {
            id: "game_activity_resume".into(),
            status: CheckStatus::Inconclusive,
            detail: "fixture lost foreground focus while verifying return-to-windowed resume"
                .into(),
            latency_ms: None,
        }
    } else if input.timings.game_activity_resumed_ms.is_some()
        && !input.windowed_restored_game_active
    {
        CheckResult {
            id: "game_activity_resume".into(),
            status: CheckStatus::Pass,
            detail: "game-activity.json returned to idle after exiting borderless fullscreen"
                .into(),
            latency_ms: input.timings.game_activity_resumed_ms,
        }
    } else {
        CheckResult {
            id: "game_activity_resume".into(),
            status: CheckStatus::Fail,
            detail: "game-activity.json stayed paused after returning to ordinary windowed mode"
                .into(),
            latency_ms: input.timings.game_activity_resumed_ms,
        }
    };
    checks.push(resume_game_check);

    // 7. Wallpaper resume on returning to ordinary windowed.
    let wp_resume_check = if input.preflight_pids.wallpaper.is_none()
        || !input.wallpaper_status_available
    {
        CheckResult {
            id: "wallpaper_resume".into(),
            status: CheckStatus::Inconclusive,
            detail: "glaze-wallpaper status shared memory was unavailable".into(),
            latency_ms: None,
        }
    } else if input.wallpaper_had_error_flag {
        CheckResult {
            id: "wallpaper_resume".into(),
            status: CheckStatus::Fail,
            detail: "glaze-wallpaper reported an error state during resume".into(),
            latency_ms: None,
        }
    } else if !input.policy.expects_any_wallpaper_hold() {
        CheckResult {
            id: "wallpaper_resume".into(),
            status: CheckStatus::NotApplicable,
            detail: "config disables game and fullscreen wallpaper holds".into(),
            latency_ms: None,
        }
    } else if !input.windowed_restored_foreground_maintained {
        CheckResult {
            id: "wallpaper_resume".into(),
            status: CheckStatus::Inconclusive,
            detail: "fixture lost foreground focus while verifying wallpaper resume".into(),
            latency_ms: None,
        }
    } else if input.timings.wallpaper_resumed_ms.is_some()
        && input.windowed_restored_wallpaper_cleared
    {
        CheckResult {
            id: "wallpaper_resume".into(),
            status: CheckStatus::Pass,
            detail: "glaze-wallpaper cleared game/fullscreen holds on return to windowed".into(),
            latency_ms: input.timings.wallpaper_resumed_ms,
        }
    } else {
        CheckResult {
            id: "wallpaper_resume".into(),
            status: CheckStatus::Fail,
            detail: "glaze-wallpaper kept game/fullscreen hold after returning to windowed".into(),
            latency_ms: input.timings.wallpaper_resumed_ms,
        }
    };
    checks.push(wp_resume_check);

    // 8. Shell bar restore on target monitor.
    let bars_restore_check =
        if input.preflight_pids.shell.is_none() || input.windowed_baseline_target_bars == 0 {
            CheckResult {
                id: "bars_restore".into(),
                status: CheckStatus::NotApplicable,
                detail: "no baseline target-monitor Glaze bars to verify restore".into(),
                latency_ms: None,
            }
        } else if !input.windowed_restored_foreground_maintained {
            CheckResult {
                id: "bars_restore".into(),
                status: CheckStatus::Inconclusive,
                detail: "fixture lost foreground focus while verifying bar restore".into(),
                latency_ms: None,
            }
        } else if input.timings.bars_restored_ms.is_some()
            && input.windowed_restored_target_bars >= input.windowed_baseline_target_bars
        {
            CheckResult {
                id: "bars_restore".into(),
                status: CheckStatus::Pass,
                detail: format!(
                    "target-monitor Glaze bars restored ({} visible, baseline {})",
                    input.windowed_restored_target_bars, input.windowed_baseline_target_bars
                ),
                latency_ms: input.timings.bars_restored_ms,
            }
        } else {
            CheckResult {
                id: "bars_restore".into(),
                status: CheckStatus::Fail,
                detail: format!(
                    "target-monitor Glaze bars did not fully restore ({} visible, baseline {})",
                    input.windowed_restored_target_bars, input.windowed_baseline_target_bars
                ),
                latency_ms: input.timings.bars_restored_ms,
            }
        };
    checks.push(bars_restore_check);

    // 9. Clean exit & no stale pause left behind.
    let exit_check = if input.after_exit_game_active && input.after_exit_foreground_is_fixture {
        CheckResult {
            id: "clean_exit_no_stale_pause".into(),
            status: CheckStatus::Fail,
            detail: "game-activity.json remained paused citing the exited fixture PID".into(),
            latency_ms: input.timings.exit_settled_ms,
        }
    } else if !input.after_exit_game_active
        && input.wallpaper_status_available
        && input.policy.expects_any_wallpaper_hold()
        && !input.after_exit_wallpaper_cleared
    {
        CheckResult {
            id: "clean_exit_no_stale_pause".into(),
            status: CheckStatus::Fail,
            detail: "glaze-wallpaper kept game/fullscreen hold after fixture exited".into(),
            latency_ms: input.timings.exit_settled_ms,
        }
    } else {
        let detail = if input.after_exit_game_active {
            "fixture exited cleanly; restored foreground belongs to another fullscreen app".into()
        } else {
            "fixture exited cleanly and Glaze remained idle with focus restored".into()
        };
        CheckResult {
            id: "clean_exit_no_stale_pause".into(),
            status: CheckStatus::Pass,
            detail,
            latency_ms: input.timings.exit_settled_ms,
        }
    };
    checks.push(exit_check);

    let verdict = aggregate_verdict(&checks);
    let summary = summarize_checks(verdict, &checks);
    EvaluationSummary {
        verdict,
        summary,
        checks,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ObserveEvalInput {
    scenario: ObserveScenario,
    policy: PolicySnapshot,
    start_pids: GlazePids,
    end_pids: GlazePids,
    sample_count: usize,
    game_activity_seen: bool,
    wallpaper_status_seen: bool,
    wallpaper_had_error_flag: bool,
    pause_transitions: usize,
    resume_transitions: usize,
    ended_while_paused: bool,
    longest_pause_ms: u64,
    longest_idle_after_resume_ms: u64,
    wallpaper_paused_during_game: bool,
    wallpaper_stuck_after_resume: bool,
    any_false_pause_in_ordinary: bool,
    bars_hide_seen: bool,
    bars_restore_seen: bool,
    baseline_bars_visible: bool,
}

fn evaluate_observe(input: &ObserveEvalInput) -> EvaluationSummary {
    let mut checks = Vec::new();
    let instability = process_stability_changes(input.start_pids, input.end_pids);

    let glaze_check = if input.start_pids.core.is_none() {
        CheckResult {
            id: "glaze_running_and_stable".into(),
            status: CheckStatus::Inconclusive,
            detail: "glaze-core.exe is not running".into(),
            latency_ms: None,
        }
    } else if !input.policy.game_activity_enabled || !input.game_activity_seen {
        CheckResult {
            id: "glaze_running_and_stable".into(),
            status: CheckStatus::Inconclusive,
            detail: "game-activity.json was unavailable or disabled in config.json".into(),
            latency_ms: None,
        }
    } else if !instability.is_empty() {
        CheckResult {
            id: "glaze_running_and_stable".into(),
            status: CheckStatus::Fail,
            detail: format!(
                "Glaze process exited or restarted during observation: {}",
                instability.join(", ")
            ),
            latency_ms: None,
        }
    } else {
        CheckResult {
            id: "glaze_running_and_stable".into(),
            status: CheckStatus::Pass,
            detail: "Glaze processes remained alive with unchanged PIDs".into(),
            latency_ms: None,
        }
    };
    checks.push(glaze_check);

    let wallpaper_health = if input.start_pids.wallpaper.is_none() || !input.wallpaper_status_seen {
        CheckResult {
            id: "wallpaper_health".into(),
            status: CheckStatus::Inconclusive,
            detail: "glaze-wallpaper status shared memory was unavailable".into(),
            latency_ms: None,
        }
    } else if input.wallpaper_had_error_flag {
        CheckResult {
            id: "wallpaper_health".into(),
            status: CheckStatus::Fail,
            detail: "glaze-wallpaper reported stopped, gpu_lost, or desktop_lost".into(),
            latency_ms: None,
        }
    } else {
        CheckResult {
            id: "wallpaper_health".into(),
            status: CheckStatus::Pass,
            detail: "glaze-wallpaper reported no error states".into(),
            latency_ms: None,
        }
    };
    checks.push(wallpaper_health);

    match input.scenario {
        ObserveScenario::Snapshot => {
            checks.push(CheckResult {
                id: "snapshot_only".into(),
                status: CheckStatus::Inconclusive,
                detail: "single-point read-only snapshot; run over a session window with --scenario game-fullscreen or ordinary-app to test behavior"
                    .into(),
                latency_ms: None,
            });
        }
        ObserveScenario::GameFullscreen => {
            if input.pause_transitions == 0 {
                checks.push(CheckResult {
                    id: "observed_game_pause".into(),
                    status: CheckStatus::Inconclusive,
                    detail: "no fullscreen/game pause transition was observed; launch or focus the fullscreen game during the observation window"
                        .into(),
                    latency_ms: None,
                });
            } else {
                checks.push(CheckResult {
                    id: "observed_game_pause".into(),
                    status: CheckStatus::Pass,
                    detail: format!(
                        "observed {} fullscreen/game pause transition(s) (longest hold {} ms)",
                        input.pause_transitions, input.longest_pause_ms
                    ),
                    latency_ms: None,
                });

                if input.wallpaper_status_seen && input.policy.expects_any_wallpaper_hold() {
                    let status = if input.wallpaper_paused_during_game {
                        CheckStatus::Pass
                    } else if input.longest_pause_ms >= 500 {
                        CheckStatus::Fail
                    } else {
                        CheckStatus::Inconclusive
                    };
                    let detail = match status {
                        CheckStatus::Pass => {
                            "glaze-wallpaper entered game/fullscreen hold during paused session"
                                .into()
                        }
                        CheckStatus::Fail => {
                            "glaze-wallpaper did not enter game/fullscreen hold despite >=500ms pause"
                                .into()
                        }
                        _ => "pause interval was <500ms; too brief to confirm wallpaper hold".into(),
                    };
                    checks.push(CheckResult {
                        id: "observed_wallpaper_pause".into(),
                        status,
                        detail,
                        latency_ms: None,
                    });
                } else {
                    checks.push(CheckResult {
                        id: "observed_wallpaper_pause".into(),
                        status: CheckStatus::NotApplicable,
                        detail: "wallpaper hold checks disabled by config or engine unavailable"
                            .into(),
                        latency_ms: None,
                    });
                }

                if input.resume_transitions == 0 || input.ended_while_paused {
                    checks.push(CheckResult {
                        id: "observed_game_resume".into(),
                        status: CheckStatus::Inconclusive,
                        detail: "game/fullscreen session was still active when observation ended; Alt-Tab out or exit the game before timeout to verify resume"
                            .into(),
                        latency_ms: None,
                    });
                } else if input.wallpaper_stuck_after_resume
                    && input.longest_idle_after_resume_ms >= 1000
                {
                    checks.push(CheckResult {
                        id: "observed_game_resume".into(),
                        status: CheckStatus::Fail,
                        detail: "game-activity resumed to idle, but glaze-wallpaper kept a game/fullscreen hold for >=1000ms"
                            .into(),
                        latency_ms: None,
                    });
                } else {
                    checks.push(CheckResult {
                        id: "observed_game_resume".into(),
                        status: CheckStatus::Pass,
                        detail: format!(
                            "observed {} clean resume transition(s) back to idle",
                            input.resume_transitions
                        ),
                        latency_ms: None,
                    });
                }

                if input.start_pids.shell.is_some() && input.baseline_bars_visible {
                    let (status, detail) = if input.bars_hide_seen && input.bars_restore_seen {
                        (
                            CheckStatus::Pass,
                            "Glaze bars hid during fullscreen/game pause and restored on resume"
                                .into(),
                        )
                    } else if input.bars_hide_seen {
                        (
                            CheckStatus::Inconclusive,
                            "Glaze bars hid during pause, but bar restore was not observed before timeout"
                                .into(),
                        )
                    } else {
                        (
                            CheckStatus::NotApplicable,
                            "no change in visible Glaze bar count observed (bars may be on another monitor or auto-hidden)"
                                .into(),
                        )
                    };
                    checks.push(CheckResult {
                        id: "observed_bars_coverage".into(),
                        status,
                        detail,
                        latency_ms: None,
                    });
                }
            }
        }
        ObserveScenario::OrdinaryApp => {
            if input.sample_count < 2 || !input.game_activity_seen {
                checks.push(CheckResult {
                    id: "no_false_game_pause".into(),
                    status: CheckStatus::Inconclusive,
                    detail: "insufficient samples or game-activity unavailable to evaluate ordinary-app behavior"
                        .into(),
                    latency_ms: None,
                });
            } else if input.any_false_pause_in_ordinary {
                checks.push(CheckResult {
                    id: "no_false_game_pause".into(),
                    status: CheckStatus::Fail,
                    detail: "game-activity or wallpaper triggered a game/fullscreen pause during ordinary-app observation"
                        .into(),
                    latency_ms: None,
                });
            } else {
                checks.push(CheckResult {
                    id: "no_false_game_pause".into(),
                    status: CheckStatus::Pass,
                    detail: format!(
                        "no spurious game/fullscreen pause across {} samples",
                        input.sample_count
                    ),
                    latency_ms: None,
                });
            }
        }
    }

    let verdict = aggregate_verdict(&checks);
    let summary = summarize_checks(verdict, &checks);
    EvaluationSummary {
        verdict,
        summary,
        checks,
    }
}

fn wallpaper_matches_expected_hold(wp: &WallpaperStatusView, policy: &PolicySnapshot) -> bool {
    let game_ok = !policy.expects_wallpaper_game_hold() || wp.has_reason("game");
    let fs_ok = !policy.expects_wallpaper_fullscreen_hold() || wp.has_reason("fullscreen");
    game_ok && fs_ok
}

fn wallpaper_cleared_game_and_fullscreen(wp: &WallpaperStatusView) -> bool {
    !wp.has_reason("game") && !wp.has_reason("fullscreen")
}

fn select_target_monitor(monitors: &[Monitor], requested: Option<usize>) -> Result<usize> {
    ensure!(!monitors.is_empty(), "no active display monitors found");
    if let Some(index) = requested {
        ensure!(
            index < monitors.len(),
            "monitor index {index} out of range (found {} monitors)",
            monitors.len()
        );
        return Ok(index);
    }
    Ok(monitors.iter().position(|m| m.primary).unwrap_or(0))
}

fn centered_windowed_rect(work: Rect) -> Rect {
    let max_w = (work.width - 80).max(320);
    let max_h = (work.height - 80).max(240);
    let width = 640.min(max_w);
    let height = 400.min(max_h);
    let x = work.x + (work.width - width) / 2;
    let y = work.y + (work.height - height) / 2;
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn sanitize_monitors(monitors: &[Monitor]) -> Vec<SanitizedMonitor> {
    monitors
        .iter()
        .enumerate()
        .map(|(index, m)| SanitizedMonitor {
            index,
            primary: m.primary,
            x: m.rect.x,
            y: m.rect.y,
            width: m.rect.width,
            height: m.rect.height,
            dpi: m.dpi,
        })
        .collect()
}

fn unix_timestamp_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

// ============================================================================
// Live synthetic runner
// ============================================================================

fn run_synthetic(opts: &SyntheticOptions) -> Result<CompatibilityReport> {
    let _lock = DesktopLock::acquire(opts.lock_held, Duration::from_secs(opts.lock_timeout_secs))?;

    let started = Instant::now();
    let policy = PolicySnapshot::load();
    let monitors = monitor_infos();
    let target_index = select_target_monitor(&monitors, opts.monitor)?;
    let target_monitor = monitors[target_index].clone();
    let sanitized_monitors = sanitize_monitors(&monitors);

    let mut phases = Vec::new();
    let mut timings = SyntheticTimings::default();

    let preflight_pids = find_glaze_pids();
    let preflight_sample = sample_system(
        started,
        preflight_pids,
        &monitors,
        Some(target_index),
        Some(std::process::id()),
    );
    let preflight_game_activity_present = preflight_sample.game_activity.is_some();
    phases.push(PhaseRecord {
        phase: "preflight".into(),
        elapsed_ms: preflight_sample.elapsed_ms,
        sample: preflight_sample.clone(),
    });

    let mut wallpaper_status_available = preflight_sample.wallpaper.is_some();
    let mut wallpaper_had_error_flag = preflight_sample
        .wallpaper
        .as_ref()
        .is_some_and(WallpaperStatusView::has_error_flag);

    // If prerequisites are absent, return an honest inconclusive report without opening windows.
    if preflight_pids.core.is_none()
        || !policy.game_activity_enabled
        || !preflight_game_activity_present
    {
        timings.total_ms = started.elapsed().as_millis() as u64;
        let eval = evaluate_synthetic(&SyntheticEvalInput {
            policy: policy.clone(),
            preflight_pids,
            end_pids: preflight_pids,
            preflight_game_activity_present,
            aborted: false,
            windowed_foreground_acquired: false,
            windowed_initial_idle_reached: false,
            windowed_baseline_target_bars: 0,
            fullscreen_geometry_verified: false,
            fullscreen_foreground_maintained: false,
            fullscreen_end_game_active: false,
            fullscreen_end_wallpaper_expected_hold: false,
            fullscreen_end_target_bars: 0,
            windowed_restored_foreground_maintained: false,
            windowed_restored_game_active: false,
            windowed_restored_wallpaper_cleared: false,
            windowed_restored_target_bars: 0,
            after_exit_game_active: false,
            after_exit_foreground_is_fixture: false,
            after_exit_wallpaper_cleared: false,
            wallpaper_status_available,
            wallpaper_had_error_flag,
            timings: timings.clone(),
        });
        return Ok(CompatibilityReport {
            schema_version: SCHEMA_VERSION,
            mode: "synthetic".into(),
            label: opts.label.clone(),
            timestamp_unix_secs: unix_timestamp_secs(),
            verdict: eval.verdict,
            summary: eval.summary,
            policy,
            monitors: sanitized_monitors,
            target_monitor_index: Some(target_index),
            checks: eval.checks,
            timings: Some(timings),
            phases,
            observe: None,
            transitions: Vec::new(),
            output_path: opts.output.as_ref().map(|p| p.display().to_string()),
        });
    }

    let windowed_rect = centered_windowed_rect(target_monitor.work);
    let mut fixture = OwnedFixtureWindow::create(windowed_rect)?;
    let fixture_pid = std::process::id();

    let mut aborted = false;
    let mut windowed_foreground_acquired = false;
    let mut windowed_initial_idle_reached = false;
    let mut windowed_baseline_target_bars = 0usize;
    let mut fullscreen_geometry_verified = false;
    let mut fullscreen_foreground_maintained = false;
    let mut fullscreen_end_game_active = false;
    let mut fullscreen_end_wallpaper_expected_hold = false;
    let mut fullscreen_end_target_bars = 0usize;
    let mut windowed_restored_foreground_maintained = false;
    let mut windowed_restored_game_active = false;
    let mut windowed_restored_wallpaper_cleared = false;
    let mut windowed_restored_target_bars = 0usize;

    let mut cached_pids = preflight_pids;
    let mut last_pid_poll = Instant::now();
    let refresh_pids = |cached: &mut GlazePids, last: &mut Instant| {
        if last.elapsed() >= PROCESS_POLL_INTERVAL {
            *cached = find_glaze_pids();
            *last = Instant::now();
        }
    };

    // Phase 1: Ordinary windowed initial foreground.
    if fixture.activate_windowed(FOREGROUND_ACQUIRE_TIMEOUT) {
        windowed_foreground_acquired = true;
        let phase_start = Instant::now();
        loop {
            if INTERRUPTED.load(Ordering::SeqCst) {
                aborted = true;
                break;
            }
            pump_messages(POLL_STEP_MS);
            refresh_pids(&mut cached_pids, &mut last_pid_poll);
            let sample = sample_system(
                started,
                cached_pids,
                &monitors,
                Some(target_index),
                Some(fixture_pid),
            );
            update_wallpaper_flags(
                &sample,
                &mut wallpaper_status_available,
                &mut wallpaper_had_error_flag,
            );
            let idle = sample.game_activity.as_ref().is_some_and(|g| {
                !g.pause_background && g.foreground_source == ForegroundSource::Fixture
            });
            let wp_clear = sample
                .wallpaper
                .as_ref()
                .is_none_or(wallpaper_cleared_game_and_fullscreen);
            if idle && wp_clear {
                windowed_initial_idle_reached = true;
                timings.windowed_initial_ms = Some(phase_start.elapsed().as_millis() as u64);
                break;
            }
            if phase_start.elapsed() >= WINDOWED_SETTLE_TIMEOUT {
                break;
            }
        }
        if !aborted {
            pump_for(PHASE_SETTLE_HOLD);
            cached_pids = find_glaze_pids();
            last_pid_poll = Instant::now();
            let sample = sample_system(
                started,
                cached_pids,
                &monitors,
                Some(target_index),
                Some(fixture_pid),
            );
            update_wallpaper_flags(
                &sample,
                &mut wallpaper_status_available,
                &mut wallpaper_had_error_flag,
            );
            windowed_baseline_target_bars = sample
                .bars
                .as_ref()
                .and_then(|b| b.target_monitor_visible)
                .unwrap_or(0);
            phases.push(PhaseRecord {
                phase: "windowed_initial".into(),
                elapsed_ms: sample.elapsed_ms,
                sample,
            });
        }
    }

    // Phase 2: Foreground borderless fullscreen on target monitor.
    if windowed_foreground_acquired && !aborted {
        fixture.enter_borderless_fullscreen(target_monitor.rect)?;
        let phase_start = Instant::now();
        let expect_bars_hide = cached_pids.shell.is_some() && windowed_baseline_target_bars > 0;
        let expect_wp_pause =
            cached_pids.wallpaper.is_some() && policy.expects_any_wallpaper_hold();

        loop {
            if INTERRUPTED.load(Ordering::SeqCst) {
                aborted = true;
                break;
            }
            pump_messages(POLL_STEP_MS);
            refresh_pids(&mut cached_pids, &mut last_pid_poll);
            if fixture.covers(target_monitor.rect) {
                fullscreen_geometry_verified = true;
            }
            let sample = sample_system(
                started,
                cached_pids,
                &monitors,
                Some(target_index),
                Some(fixture_pid),
            );
            update_wallpaper_flags(
                &sample,
                &mut wallpaper_status_available,
                &mut wallpaper_had_error_flag,
            );
            let elapsed = phase_start.elapsed().as_millis() as u64;

            if timings.game_activity_engaged_ms.is_none()
                && sample.game_activity.as_ref().is_some_and(|g| {
                    g.pause_background && g.foreground_source == ForegroundSource::Fixture
                })
            {
                timings.game_activity_engaged_ms = Some(elapsed);
            }
            if let Some(wp) = &sample.wallpaper {
                if timings.wallpaper_game_hold_ms.is_none() && wp.has_reason("game") {
                    timings.wallpaper_game_hold_ms = Some(elapsed);
                }
                if timings.wallpaper_fullscreen_hold_ms.is_none() && wp.has_reason("fullscreen") {
                    timings.wallpaper_fullscreen_hold_ms = Some(elapsed);
                }
                if timings.wallpaper_paused_ms.is_none()
                    && wallpaper_matches_expected_hold(wp, &policy)
                {
                    timings.wallpaper_paused_ms = Some(elapsed);
                }
            }
            if expect_bars_hide
                && timings.bars_hidden_ms.is_none()
                && sample.bars.as_ref().and_then(|b| b.target_monitor_visible) == Some(0)
            {
                timings.bars_hidden_ms = Some(elapsed);
            }

            let all_engaged = timings.game_activity_engaged_ms.is_some()
                && (!expect_wp_pause || timings.wallpaper_paused_ms.is_some())
                && (!expect_bars_hide || timings.bars_hidden_ms.is_some());
            if all_engaged || phase_start.elapsed() >= FULLSCREEN_ENGAGE_TIMEOUT {
                break;
            }
        }

        if !aborted {
            let hold = PHASE_SETTLE_HOLD + Duration::from_secs(opts.hold_secs);
            pump_for(hold);
            fullscreen_geometry_verified = fixture.covers(target_monitor.rect);
            fullscreen_foreground_maintained = fixture.is_foreground();
            cached_pids = find_glaze_pids();
            last_pid_poll = Instant::now();
            let sample = sample_system(
                started,
                cached_pids,
                &monitors,
                Some(target_index),
                Some(fixture_pid),
            );
            update_wallpaper_flags(
                &sample,
                &mut wallpaper_status_available,
                &mut wallpaper_had_error_flag,
            );
            fullscreen_end_game_active = sample
                .game_activity
                .as_ref()
                .is_some_and(|g| g.pause_background);
            fullscreen_end_wallpaper_expected_hold = sample
                .wallpaper
                .as_ref()
                .is_some_and(|wp| wallpaper_matches_expected_hold(wp, &policy));
            fullscreen_end_target_bars = sample
                .bars
                .as_ref()
                .and_then(|b| b.target_monitor_visible)
                .unwrap_or(0);
            phases.push(PhaseRecord {
                phase: "borderless_fullscreen".into(),
                elapsed_ms: sample.elapsed_ms,
                sample,
            });
        }
    }

    // Phase 3: Return the same owned window to ordinary windowed mode.
    if windowed_foreground_acquired && !aborted {
        fixture.restore_windowed()?;
        let phase_start = Instant::now();
        let expect_bars_restore = cached_pids.shell.is_some() && windowed_baseline_target_bars > 0;
        let expect_wp_resume =
            cached_pids.wallpaper.is_some() && policy.expects_any_wallpaper_hold();

        loop {
            if INTERRUPTED.load(Ordering::SeqCst) {
                aborted = true;
                break;
            }
            pump_messages(POLL_STEP_MS);
            refresh_pids(&mut cached_pids, &mut last_pid_poll);
            let sample = sample_system(
                started,
                cached_pids,
                &monitors,
                Some(target_index),
                Some(fixture_pid),
            );
            update_wallpaper_flags(
                &sample,
                &mut wallpaper_status_available,
                &mut wallpaper_had_error_flag,
            );
            let elapsed = phase_start.elapsed().as_millis() as u64;

            if timings.game_activity_resumed_ms.is_none()
                && sample
                    .game_activity
                    .as_ref()
                    .is_some_and(|g| !g.pause_background)
            {
                timings.game_activity_resumed_ms = Some(elapsed);
            }
            if expect_wp_resume
                && timings.wallpaper_resumed_ms.is_none()
                && sample
                    .wallpaper
                    .as_ref()
                    .is_some_and(wallpaper_cleared_game_and_fullscreen)
            {
                timings.wallpaper_resumed_ms = Some(elapsed);
            }
            if expect_bars_restore
                && timings.bars_restored_ms.is_none()
                && sample
                    .bars
                    .as_ref()
                    .and_then(|b| b.target_monitor_visible)
                    .is_some_and(|count| count >= windowed_baseline_target_bars)
            {
                timings.bars_restored_ms = Some(elapsed);
            }

            let all_resumed = timings.game_activity_resumed_ms.is_some()
                && (!expect_wp_resume || timings.wallpaper_resumed_ms.is_some())
                && (!expect_bars_restore || timings.bars_restored_ms.is_some());
            if all_resumed || phase_start.elapsed() >= WINDOWED_RESUME_TIMEOUT {
                break;
            }
        }

        if !aborted {
            pump_for(PHASE_SETTLE_HOLD);
            windowed_restored_foreground_maintained = fixture.is_foreground();
            cached_pids = find_glaze_pids();
            let sample = sample_system(
                started,
                cached_pids,
                &monitors,
                Some(target_index),
                Some(fixture_pid),
            );
            update_wallpaper_flags(
                &sample,
                &mut wallpaper_status_available,
                &mut wallpaper_had_error_flag,
            );
            windowed_restored_game_active = sample
                .game_activity
                .as_ref()
                .is_some_and(|g| g.pause_background);
            windowed_restored_wallpaper_cleared = sample
                .wallpaper
                .as_ref()
                .is_some_and(wallpaper_cleared_game_and_fullscreen);
            windowed_restored_target_bars = sample
                .bars
                .as_ref()
                .and_then(|b| b.target_monitor_visible)
                .unwrap_or(0);
            phases.push(PhaseRecord {
                phase: "windowed_restored".into(),
                elapsed_ms: sample.elapsed_ms,
                sample,
            });
        }
    }

    // Phase 4: Destroy owned window, restore previous foreground focus, and verify clean exit.
    fixture.close_and_restore_focus();
    let exit_start = Instant::now();
    let mut after_exit_sample;
    loop {
        pump_messages(POLL_STEP_MS);
        cached_pids = find_glaze_pids();
        after_exit_sample = sample_system(
            started,
            cached_pids,
            &monitors,
            Some(target_index),
            Some(fixture_pid),
        );
        update_wallpaper_flags(
            &after_exit_sample,
            &mut wallpaper_status_available,
            &mut wallpaper_had_error_flag,
        );
        let settled = exit_start.elapsed() >= PHASE_SETTLE_HOLD
            && !after_exit_sample.game_activity.as_ref().is_some_and(|g| {
                g.pause_background && g.foreground_source == ForegroundSource::Fixture
            });
        if settled || exit_start.elapsed() >= EXIT_SETTLE_TIMEOUT {
            break;
        }
    }
    timings.exit_settled_ms = Some(exit_start.elapsed().as_millis() as u64);
    timings.total_ms = started.elapsed().as_millis() as u64;

    let end_pids = cached_pids;
    let after_exit_game_active = after_exit_sample
        .game_activity
        .as_ref()
        .is_some_and(|g| g.pause_background);
    let after_exit_foreground_is_fixture = after_exit_sample
        .game_activity
        .as_ref()
        .is_some_and(|g| g.foreground_source == ForegroundSource::Fixture);
    let after_exit_wallpaper_cleared = after_exit_sample
        .wallpaper
        .as_ref()
        .is_some_and(wallpaper_cleared_game_and_fullscreen);
    phases.push(PhaseRecord {
        phase: "after_exit".into(),
        elapsed_ms: after_exit_sample.elapsed_ms,
        sample: after_exit_sample,
    });

    let eval = evaluate_synthetic(&SyntheticEvalInput {
        policy: policy.clone(),
        preflight_pids,
        end_pids,
        preflight_game_activity_present,
        aborted,
        windowed_foreground_acquired,
        windowed_initial_idle_reached,
        windowed_baseline_target_bars,
        fullscreen_geometry_verified,
        fullscreen_foreground_maintained,
        fullscreen_end_game_active,
        fullscreen_end_wallpaper_expected_hold,
        fullscreen_end_target_bars,
        windowed_restored_foreground_maintained,
        windowed_restored_game_active,
        windowed_restored_wallpaper_cleared,
        windowed_restored_target_bars,
        after_exit_game_active,
        after_exit_foreground_is_fixture,
        after_exit_wallpaper_cleared,
        wallpaper_status_available,
        wallpaper_had_error_flag,
        timings: timings.clone(),
    });

    Ok(CompatibilityReport {
        schema_version: SCHEMA_VERSION,
        mode: "synthetic".into(),
        label: opts.label.clone(),
        timestamp_unix_secs: unix_timestamp_secs(),
        verdict: eval.verdict,
        summary: eval.summary,
        policy,
        monitors: sanitized_monitors,
        target_monitor_index: Some(target_index),
        checks: eval.checks,
        timings: Some(timings),
        phases,
        observe: None,
        transitions: Vec::new(),
        output_path: opts.output.as_ref().map(|p| p.display().to_string()),
    })
}

fn update_wallpaper_flags(
    sample: &DiagnosticSample,
    available: &mut bool,
    had_error_flag: &mut bool,
) {
    if let Some(wp) = &sample.wallpaper {
        *available = true;
        if wp.has_error_flag() {
            *had_error_flag = true;
        }
    }
}

// ============================================================================
// Read-only observe mode (zero desktop mutation, zero desktop.lock)
// ============================================================================

fn run_observe(opts: &ObserveOptions) -> Result<CompatibilityReport> {
    let started = Instant::now();
    let policy = PolicySnapshot::load();
    let monitors = monitor_infos();
    let sanitized_monitors = sanitize_monitors(&monitors);
    let start_pids = find_glaze_pids();
    let mut last_pids;

    let mut transitions: Vec<DiagnosticSample> = Vec::new();
    let mut last_signature: Option<String> = None;

    let mut sample_count = 0usize;
    let mut game_activity_seen = false;
    let mut wallpaper_status_seen = false;
    let mut wallpaper_had_error_flag = false;

    let mut currently_paused = false;
    let mut pause_started_ms: Option<u64> = None;
    let mut resume_started_ms: Option<u64> = None;
    let mut pause_transitions = 0usize;
    let mut resume_transitions = 0usize;
    let mut total_paused_ms = 0u64;
    let mut longest_pause_ms = 0u64;
    let mut longest_idle_after_resume_ms = 0u64;

    let mut wallpaper_game_hold_seen = false;
    let mut wallpaper_fullscreen_hold_seen = false;
    let mut wallpaper_released_seen = false;
    let mut wallpaper_paused_during_game = false;
    let mut wallpaper_stuck_after_resume = false;
    let mut any_false_pause_in_ordinary = false;

    let mut baseline_bars_total: Option<usize> = None;
    let mut bars_hide_seen = false;
    let mut bars_restore_seen = false;

    let duration = Duration::from_secs(opts.duration_secs);
    let interval = Duration::from_millis(opts.interval_ms);

    loop {
        last_pids = find_glaze_pids();
        let sample = sample_system(started, last_pids, &monitors, None, None);
        sample_count += 1;

        if let Some(ga) = &sample.game_activity {
            game_activity_seen = true;
            if ga.pause_background {
                any_false_pause_in_ordinary = true;
                if !currently_paused {
                    currently_paused = true;
                    pause_transitions += 1;
                    pause_started_ms = Some(sample.elapsed_ms);
                    resume_started_ms = None;
                }
            } else if currently_paused {
                currently_paused = false;
                resume_transitions += 1;
                if let Some(pstart) = pause_started_ms.take() {
                    let span = sample.elapsed_ms.saturating_sub(pstart);
                    total_paused_ms += span;
                    longest_pause_ms = longest_pause_ms.max(span);
                }
                resume_started_ms = Some(sample.elapsed_ms);
            }
        }

        if let Some(wp) = &sample.wallpaper {
            wallpaper_status_seen = true;
            if wp.has_error_flag() {
                wallpaper_had_error_flag = true;
            }
            if wp.has_reason("game") {
                wallpaper_game_hold_seen = true;
                any_false_pause_in_ordinary = true;
            }
            if wp.has_reason("fullscreen") {
                wallpaper_fullscreen_hold_seen = true;
                any_false_pause_in_ordinary = true;
            }
            if wp.has_flag("released") {
                wallpaper_released_seen = true;
            }
            if currently_paused && (wp.has_reason("game") || wp.has_reason("fullscreen")) {
                wallpaper_paused_during_game = true;
            }
            if let Some(rstart) = resume_started_ms {
                let idle_span = sample.elapsed_ms.saturating_sub(rstart);
                longest_idle_after_resume_ms = longest_idle_after_resume_ms.max(idle_span);
                if idle_span >= 1000 && !wallpaper_cleared_game_and_fullscreen(wp) {
                    wallpaper_stuck_after_resume = true;
                }
            }
        }

        if let Some(bars) = &sample.bars {
            if baseline_bars_total.is_none() && !currently_paused {
                baseline_bars_total = Some(bars.total_visible);
            }
            if let Some(base) = baseline_bars_total
                && base > 0
            {
                if currently_paused && bars.total_visible < base {
                    bars_hide_seen = true;
                }
                if !currently_paused && bars_hide_seen && bars.total_visible >= base {
                    bars_restore_seen = true;
                }
            }
        }

        let signature = transition_signature(&sample);
        if last_signature.as_deref() != Some(signature.as_str()) {
            last_signature = Some(signature);
            // Bound recorded transitions so a long noisy run still emits a compact JSON report.
            if transitions.len() < 200 {
                transitions.push(sample);
            }
        }

        if INTERRUPTED.load(Ordering::SeqCst) || started.elapsed() >= duration {
            break;
        }
        let remaining = duration.saturating_sub(started.elapsed());
        std::thread::sleep(interval.min(remaining));
    }

    let final_elapsed_ms = started.elapsed().as_millis() as u64;
    if currently_paused && let Some(pstart) = pause_started_ms {
        let span = final_elapsed_ms.saturating_sub(pstart);
        total_paused_ms += span;
        longest_pause_ms = longest_pause_ms.max(span);
    }

    let eval = evaluate_observe(&ObserveEvalInput {
        scenario: opts.scenario,
        policy: policy.clone(),
        start_pids,
        end_pids: last_pids,
        sample_count,
        game_activity_seen,
        wallpaper_status_seen,
        wallpaper_had_error_flag,
        pause_transitions,
        resume_transitions,
        ended_while_paused: currently_paused,
        longest_pause_ms,
        longest_idle_after_resume_ms,
        wallpaper_paused_during_game,
        wallpaper_stuck_after_resume,
        any_false_pause_in_ordinary,
        bars_hide_seen,
        bars_restore_seen,
        baseline_bars_visible: baseline_bars_total.is_some_and(|n| n > 0),
    });

    Ok(CompatibilityReport {
        schema_version: SCHEMA_VERSION,
        mode: "observe".into(),
        label: opts.label.clone(),
        timestamp_unix_secs: unix_timestamp_secs(),
        verdict: eval.verdict,
        summary: eval.summary,
        policy,
        monitors: sanitized_monitors,
        target_monitor_index: None,
        checks: eval.checks,
        timings: None,
        phases: Vec::new(),
        observe: Some(ObserveSummary {
            scenario: opts.scenario,
            sample_count,
            duration_ms: final_elapsed_ms,
            pause_transitions,
            resume_transitions,
            total_paused_ms,
            wallpaper_game_hold_seen,
            wallpaper_fullscreen_hold_seen,
            wallpaper_released_seen,
            bars_hide_seen,
            bars_restore_seen,
            interrupted: INTERRUPTED.load(Ordering::SeqCst),
        }),
        transitions,
        output_path: opts.output.as_ref().map(|p| p.display().to_string()),
    })
}

fn transition_signature(sample: &DiagnosticSample) -> String {
    serde_json::to_string(&(
        &sample.glaze_running,
        &sample.game_activity,
        &sample.wallpaper,
        &sample.bars,
    ))
    .unwrap_or_default()
}

// ============================================================================
// Read-only Glaze diagnostics (public local channels only)
// ============================================================================

fn sample_system(
    started: Instant,
    pids: GlazePids,
    monitors: &[Monitor],
    target_monitor: Option<usize>,
    fixture_pid: Option<u32>,
) -> DiagnosticSample {
    let game_activity = read_game_activity_view(pids, fixture_pid);
    let wallpaper = pids
        .wallpaper
        .and_then(read_wallpaper_status)
        .map(WallpaperStatusView::from_status);
    let bars = pids
        .shell
        .map(|shell_pid| read_shell_bars(shell_pid, monitors, target_monitor));

    DiagnosticSample {
        elapsed_ms: started.elapsed().as_millis() as u64,
        glaze_running: GlazePresence::from(pids),
        game_activity,
        wallpaper,
        bars,
    }
}

/// Enumerates only Glaze's own process names from the Toolhelp process list.
/// Never calls `OpenProcess` on any third-party or protected process.
fn find_glaze_pids() -> GlazePids {
    let mut pids = GlazePids::default();
    // SAFETY: snapshot handle is closed before returning.
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return pids;
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: `entry.dwSize` is initialized and `snapshot` stays valid until closed below.
    unsafe {
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            let pid = entry.th32ProcessID;
            if name.eq_ignore_ascii_case("glaze-core.exe") {
                pids.core.get_or_insert(pid);
            } else if name.eq_ignore_ascii_case("glaze-wallpaper.exe") {
                pids.wallpaper.get_or_insert(pid);
            } else if name.eq_ignore_ascii_case("glaze-shell.exe") {
                pids.shell.get_or_insert(pid);
            } else if name.eq_ignore_ascii_case("glaze-plugins.exe") {
                pids.plugins.get_or_insert(pid);
            }
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    pids
}

fn read_game_activity_view(pids: GlazePids, fixture_pid: Option<u32>) -> Option<GameActivityView> {
    let (snapshot, _owner) = game_activity::read()?;
    let fg = snapshot.activity.foreground_pid;
    let foreground_source = if fg == 0 {
        ForegroundSource::None
    } else if fixture_pid == Some(fg) {
        ForegroundSource::Fixture
    } else if [pids.core, pids.wallpaper, pids.shell, pids.plugins]
        .into_iter()
        .flatten()
        .any(|p| p == fg)
    {
        ForegroundSource::Glaze
    } else {
        ForegroundSource::External
    };
    Some(GameActivityView {
        publisher_alive: true,
        publisher_matches_core: pids.core == Some(snapshot.publisher_pid),
        pause_background: snapshot.activity.pause_background,
        reason: snapshot.activity.reason,
        foreground_source,
    })
}

/// Reads `Local\glaze.wallpaper.status.v1` read-only and closes the mapping immediately
/// so a wallpaper restart can retire the section cleanly.
fn read_wallpaper_status(expected_pid: u32) -> Option<WallpaperStatus> {
    #[repr(C)]
    struct Shared {
        header: AtomicU64,
        payload: AtomicU64,
    }
    if expected_pid == 0 {
        return None;
    }
    let wide = HSTRING::from(WALLPAPER_STATUS_NAME);
    // SAFETY: read-only mapping of Glaze's 16-byte atomic status header+payload; unmapped and
    // closed before returning.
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

/// Counts visible Glaze bar windows (`"Glaze top bar"`, `"Glaze dock"`) owned strictly by
/// `glaze-shell.exe`, mapped to monitor indices. Never queries class/title on any other process.
fn read_shell_bars(
    shell_pid: u32,
    monitors: &[Monitor],
    target_monitor: Option<usize>,
) -> BarsVisibilityView {
    struct Scan<'a> {
        shell_pid: u32,
        monitors: &'a [Monitor],
        top_visible: Vec<bool>,
        dock_visible: Vec<bool>,
    }

    unsafe extern "system" fn each_window(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` points to the stack-local `Scan` alive for the duration of `EnumWindows`.
        let scan = unsafe { &mut *(data.0 as *mut Scan<'_>) };
        let mut owner = 0u32;
        // SAFETY: read-only PID query on the enumerated window handle.
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut owner)) };
        if owner != scan.shell_pid {
            return true.into();
        }
        // SAFETY: read-only queries strictly on `glaze-shell.exe`'s own windows.
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() {
                return true.into();
            }
            let mut class_buf = [0u16; 64];
            let class_len = GetClassNameW(hwnd, &mut class_buf).max(0) as usize;
            let class = String::from_utf16_lossy(&class_buf[..class_len]);
            if !class.starts_with("glaze.ui") {
                return true.into();
            }
            let mut title_buf = [0u16; 64];
            let title_len = GetWindowTextW(hwnd, &mut title_buf).max(0) as usize;
            let title = String::from_utf16_lossy(&title_buf[..title_len]);
            let is_top = title == "Glaze top bar";
            let is_dock = title == "Glaze dock";
            if !is_top && !is_dock {
                return true.into();
            }
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_err() {
                return true.into();
            }
            let width = rect.right - rect.left;
            let height = rect.bottom - rect.top;
            if width <= 0 || height <= 0 {
                return true.into();
            }
            let cx = rect.left + width / 2;
            let cy = rect.top + height / 2;
            let monitor_idx = scan
                .monitors
                .iter()
                .position(|m| m.rect.contains_point(cx, cy))
                .or_else(|| nearest_monitor_index(scan.monitors, cx, cy));
            if let Some(idx) = monitor_idx {
                if is_top {
                    scan.top_visible[idx] = true;
                } else if is_dock {
                    scan.dock_visible[idx] = true;
                }
            }
        }
        true.into()
    }

    let mut scan = Scan {
        shell_pid,
        monitors,
        top_visible: vec![false; monitors.len()],
        dock_visible: vec![false; monitors.len()],
    };
    // SAFETY: `scan` lives for the entire synchronous `EnumWindows` call.
    unsafe {
        let _ = EnumWindows(Some(each_window), LPARAM(&raw mut scan as isize));
    }

    let by_monitor: Vec<MonitorBarsView> = monitors
        .iter()
        .enumerate()
        .map(|(index, m)| {
            let top = scan.top_visible[index];
            let dock = scan.dock_visible[index];
            MonitorBarsView {
                monitor_index: index,
                primary: m.primary,
                top_bar_visible: top,
                dock_visible: dock,
                visible_count: usize::from(top) + usize::from(dock),
            }
        })
        .collect();
    let total_visible: usize = by_monitor.iter().map(|m| m.visible_count).sum();
    let (target_monitor_visible, other_monitors_visible) = match target_monitor {
        Some(idx) => {
            let target = by_monitor.get(idx).map_or(0, |m| m.visible_count);
            (Some(target), Some(total_visible.saturating_sub(target)))
        }
        None => (None, None),
    };
    BarsVisibilityView {
        total_visible,
        target_monitor_visible,
        other_monitors_visible,
        by_monitor,
    }
}

fn nearest_monitor_index(monitors: &[Monitor], x: i32, y: i32) -> Option<usize> {
    monitors
        .iter()
        .enumerate()
        .min_by_key(|(_, m)| {
            let (cx, cy) = m.rect.center();
            let dx = i64::from(x - cx);
            let dy = i64::from(y - cy);
            dx * dx + dy * dy
        })
        .map(|(i, _)| i)
}

// ============================================================================
// Desktop lock & harmless owned native window (RAII cleanup guaranteed)
// ============================================================================

struct DesktopLock {
    path: PathBuf,
    owned: bool,
}

impl DesktopLock {
    fn lock_path() -> Result<PathBuf> {
        let local = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set")?;
        Ok(Path::new(&local).join(r"Temp\glaze-tools\desktop.lock"))
    }

    fn acquire(caller_holds_lock: bool, timeout: Duration) -> Result<Self> {
        let path = Self::lock_path()?;
        if caller_holds_lock {
            ensure!(
                path.is_dir(),
                "--lock-held was set, but {} does not exist",
                path.display()
            );
            return Ok(Self { path, owned: false });
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        let deadline = Instant::now() + timeout;
        loop {
            match std::fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path, owned: true }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    if Instant::now() >= deadline || INTERRUPTED.load(Ordering::SeqCst) {
                        bail!("timed out waiting for desktop lock {}", path.display());
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("acquiring desktop lock {}", path.display()));
                }
            }
        }
    }
}

impl Drop for DesktopLock {
    fn drop(&mut self) {
        if self.owned {
            // Delete only our empty lock directory; never remove recursively.
            let _ = std::fs::remove_dir(&self.path);
        }
    }
}

struct OwnedFixtureWindow {
    instance: HMODULE,
    hwnd: Option<HWND>,
    windowed_rect: Rect,
    previous_foreground: Option<HWND>,
    class_registered: bool,
}

impl OwnedFixtureWindow {
    fn create(windowed_rect: Rect) -> Result<Self> {
        // SAFETY: read-only foreground handle capture before creating our window.
        let previous = unsafe { GetForegroundWindow() };
        let previous_foreground = (!previous.is_invalid()).then_some(previous);

        // SAFETY: current process module handle is valid for the lifetime of the process.
        let instance = unsafe { GetModuleHandleW(None)? };
        let class = WNDCLASSW {
            lpfnWndProc: Some(fixture_wndproc),
            hInstance: instance.into(),
            lpszClassName: FIXTURE_CLASS,
            // SAFETY: Windows owns the stock brush for the lifetime of the fixture.
            hbrBackground: HBRUSH(unsafe { GetStockObject(BLACK_BRUSH) }.0),
            ..Default::default()
        };
        // SAFETY: static class name and callback owned by this process.
        let registered = unsafe { RegisterClassW(&class) } != 0;

        // SAFETY: creates one harmless ordinary top-level window owned by this thread.
        let hwnd = match unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                FIXTURE_CLASS,
                FIXTURE_TITLE,
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                windowed_rect.x,
                windowed_rect.y,
                windowed_rect.width,
                windowed_rect.height,
                None,
                None,
                Some(instance.into()),
                None,
            )
        } {
            Ok(hwnd) => hwnd,
            Err(error) => {
                if registered {
                    // SAFETY: unregisters our own class when window creation fails.
                    let _ = unsafe { UnregisterClassW(FIXTURE_CLASS, Some(instance.into())) };
                }
                return Err(error.into());
            }
        };

        Ok(Self {
            instance,
            hwnd: Some(hwnd),
            windowed_rect,
            previous_foreground,
            class_registered: registered,
        })
    }

    /// Requests foreground focus for our own window using standard Win32 activation APIs only.
    /// Never simulates mouse/keyboard input and never touches foreign threads.
    fn activate_windowed(&self, timeout: Duration) -> bool {
        let Some(hwnd) = self.hwnd else {
            return false;
        };
        // SAFETY: only operates on our own newly created window handle.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
        }
        let start = Instant::now();
        while start.elapsed() < timeout && !INTERRUPTED.load(Ordering::SeqCst) {
            pump_messages(POLL_STEP_MS);
            if self.is_foreground() {
                return true;
            }
        }
        self.is_foreground()
    }

    fn enter_borderless_fullscreen(&self, monitor: Rect) -> Result<()> {
        let hwnd = self.hwnd.context("fixture window already closed")?;
        // SAFETY: mutates only our own window's style and screen bounds to borderless fullscreen.
        unsafe {
            SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_POPUP | WS_VISIBLE).0 as isize);
            SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                monitor.x,
                monitor.y,
                monitor.width,
                monitor.height,
                SWP_FRAMECHANGED | SWP_SHOWWINDOW,
            )?;
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
        }
        Ok(())
    }

    fn restore_windowed(&self) -> Result<()> {
        let hwnd = self.hwnd.context("fixture window already closed")?;
        let r = self.windowed_rect;
        // SAFETY: restores only our own window back to ordinary windowed style and bounds.
        unsafe {
            SetWindowLongPtrW(
                hwnd,
                GWL_STYLE,
                (WS_OVERLAPPEDWINDOW | WS_VISIBLE).0 as isize,
            );
            SetWindowPos(
                hwnd,
                Some(HWND_NOTOPMOST),
                r.x,
                r.y,
                r.width,
                r.height,
                SWP_FRAMECHANGED | SWP_SHOWWINDOW,
            )?;
            let _ = SetForegroundWindow(hwnd);
        }
        Ok(())
    }

    fn is_foreground(&self) -> bool {
        self.hwnd.is_some_and(|hwnd| {
            // SAFETY: read-only foreground comparison against our own window handle.
            unsafe { GetForegroundWindow() == hwnd }
        })
    }

    fn covers(&self, monitor: Rect) -> bool {
        let Some(hwnd) = self.hwnd else {
            return false;
        };
        let mut rect = RECT::default();
        // SAFETY: read-only rect query on our own window handle.
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            return false;
        }
        game_activity::covers_monitor(
            [rect.left, rect.top, rect.right, rect.bottom],
            [
                monitor.x,
                monitor.y,
                monitor.x + monitor.width,
                monitor.y + monitor.height,
            ],
        )
    }

    fn close_and_restore_focus(&mut self) {
        if let Some(hwnd) = self.hwnd.take() {
            // SAFETY: destroys only our own window on the thread that created it.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            pump_messages(20);
        }
        if self.class_registered {
            self.class_registered = false;
            // SAFETY: unregisters our own class after destroying its sole window.
            unsafe {
                let _ = UnregisterClassW(FIXTURE_CLASS, Some(self.instance.into()));
            }
        }
        if let Some(prev) = self.previous_foreground.take() {
            // SAFETY: restores focus only if the previously foreground window still exists and
            // is visible and non-minimized; never restores/moves minimized windows.
            unsafe {
                if IsWindow(Some(prev)).as_bool()
                    && IsWindowVisible(prev).as_bool()
                    && !IsIconic(prev).as_bool()
                {
                    let _ = SetForegroundWindow(prev);
                }
            }
        }
    }
}

impl Drop for OwnedFixtureWindow {
    fn drop(&mut self) {
        self.close_and_restore_focus();
    }
}

unsafe extern "system" fn fixture_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CLOSE || (msg == WM_KEYDOWN && wparam.0 == 27) {
        INTERRUPTED.store(true, Ordering::SeqCst);
        return LRESULT(0);
    }
    if msg == WM_PAINT {
        let mut paint = PAINTSTRUCT::default();
        let mut rect = RECT::default();
        let mut message: Vec<_> = "Glaze  ·  Checking fullscreen behavior  ·  Esc to exit"
            .encode_utf16()
            .collect();
        // SAFETY: the paint DC belongs to this window and is released in the same callback.
        unsafe {
            let dc = BeginPaint(hwnd, &mut paint);
            let _ = GetClientRect(hwnd, &mut rect);
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, windows::Win32::Foundation::COLORREF(0x00dddddd));
            DrawTextW(
                dc,
                &mut message,
                &mut rect,
                DT_CENTER | DT_SINGLELINE | DT_VCENTER,
            );
            let _ = EndPaint(hwnd, &paint);
        }
        return LRESULT(0);
    }
    // SAFETY: forwards unchanged arguments for our own harmless window.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn pump_messages(milliseconds: u32) {
    // SAFETY: pumps only this thread's message queue for our own fixture window.
    unsafe {
        MsgWaitForMultipleObjects(None, false, milliseconds, QS_ALLINPUT);
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn pump_for(duration: Duration) {
    let end = Instant::now() + duration;
    while Instant::now() < end && !INTERRUPTED.load(Ordering::SeqCst) {
        let remaining_ms = end
            .saturating_duration_since(Instant::now())
            .as_millis()
            .min(u128::from(POLL_STEP_MS)) as u32;
        pump_messages(remaining_ms.max(1));
    }
}

fn install_ctrl_c_handler() {
    // SAFETY: installs a handler that only flips an atomic flag so cleanup and JSON emission run.
    let _ = unsafe { SetConsoleCtrlHandler(Some(on_ctrl_c), true) };
}

unsafe extern "system" fn on_ctrl_c(_event: u32) -> BOOL {
    INTERRUPTED.store(true, Ordering::SeqCst);
    true.into()
}

// ============================================================================
// Focused deterministic unit tests for evaluation, policy, and CLI logic
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn default_policy() -> PolicySnapshot {
        PolicySnapshot::from_config(&Config::default(), true)
    }

    fn running_pids() -> GlazePids {
        GlazePids {
            core: Some(100),
            wallpaper: Some(200),
            shell: Some(300),
            plugins: Some(400),
        }
    }

    fn passing_synthetic_input() -> SyntheticEvalInput {
        SyntheticEvalInput {
            policy: default_policy(),
            preflight_pids: running_pids(),
            end_pids: running_pids(),
            preflight_game_activity_present: true,
            aborted: false,
            windowed_foreground_acquired: true,
            windowed_initial_idle_reached: true,
            windowed_baseline_target_bars: 2,
            fullscreen_geometry_verified: true,
            fullscreen_foreground_maintained: true,
            fullscreen_end_game_active: true,
            fullscreen_end_wallpaper_expected_hold: true,
            fullscreen_end_target_bars: 0,
            windowed_restored_foreground_maintained: true,
            windowed_restored_game_active: false,
            windowed_restored_wallpaper_cleared: true,
            windowed_restored_target_bars: 2,
            after_exit_game_active: false,
            after_exit_foreground_is_fixture: false,
            after_exit_wallpaper_cleared: true,
            wallpaper_status_available: true,
            wallpaper_had_error_flag: false,
            timings: SyntheticTimings {
                total_ms: 2100,
                windowed_initial_ms: Some(40),
                game_activity_engaged_ms: Some(35),
                wallpaper_game_hold_ms: Some(60),
                wallpaper_fullscreen_hold_ms: Some(55),
                wallpaper_paused_ms: Some(60),
                bars_hidden_ms: Some(80),
                game_activity_resumed_ms: Some(45),
                wallpaper_resumed_ms: Some(70),
                bars_restored_ms: Some(90),
                exit_settled_ms: Some(310),
            },
        }
    }

    #[test]
    fn synthetic_happy_path_passes_with_all_timings() {
        let eval = evaluate_synthetic(&passing_synthetic_input());
        assert_eq!(eval.verdict, Verdict::Pass);
        assert!(eval.checks.iter().all(|c| c.status == CheckStatus::Pass));
    }

    #[test]
    fn synthetic_denied_foreground_is_honestly_inconclusive() {
        let mut input = passing_synthetic_input();
        input.windowed_foreground_acquired = false;
        let eval = evaluate_synthetic(&input);
        assert_eq!(eval.verdict, Verdict::Inconclusive);
        assert!(eval.checks.iter().any(
            |c| c.id == "fixture_foreground_windowed" && c.status == CheckStatus::Inconclusive
        ));
    }

    #[test]
    fn synthetic_missing_core_or_disabled_game_activity_is_inconclusive() {
        let mut no_core = passing_synthetic_input();
        no_core.preflight_pids.core = None;
        assert_eq!(evaluate_synthetic(&no_core).verdict, Verdict::Inconclusive);

        let mut disabled = passing_synthetic_input();
        disabled.policy.game_activity_enabled = false;
        assert_eq!(evaluate_synthetic(&disabled).verdict, Verdict::Inconclusive);
    }

    #[test]
    fn synthetic_fails_when_game_activity_or_wallpaper_does_not_engage_or_resume() {
        let mut missed_engage = passing_synthetic_input();
        missed_engage.timings.game_activity_engaged_ms = None;
        missed_engage.fullscreen_end_game_active = false;
        let eval = evaluate_synthetic(&missed_engage);
        assert_eq!(eval.verdict, Verdict::Fail);
        assert!(
            eval.checks
                .iter()
                .any(|c| c.id == "game_activity_fullscreen_engage"
                    && c.status == CheckStatus::Fail)
        );

        let mut stuck_wallpaper = passing_synthetic_input();
        stuck_wallpaper.windowed_restored_wallpaper_cleared = false;
        stuck_wallpaper.timings.wallpaper_resumed_ms = None;
        let eval = evaluate_synthetic(&stuck_wallpaper);
        assert_eq!(eval.verdict, Verdict::Fail);
        assert!(
            eval.checks
                .iter()
                .any(|c| c.id == "wallpaper_resume" && c.status == CheckStatus::Fail)
        );
    }

    #[test]
    fn synthetic_respects_keep_and_no_fullscreen_pause_policy() {
        let mut input = passing_synthetic_input();
        input.policy.during_games = "keep".into();
        input.policy.pause_on_fullscreen = false;
        input.timings.wallpaper_paused_ms = None;
        input.timings.wallpaper_resumed_ms = None;
        input.fullscreen_end_wallpaper_expected_hold = false;
        let eval = evaluate_synthetic(&input);
        assert_eq!(eval.verdict, Verdict::Pass);
        assert!(eval.checks.iter().any(
            |c| c.id == "wallpaper_fullscreen_pause" && c.status == CheckStatus::NotApplicable
        ));
        assert!(
            eval.checks
                .iter()
                .any(|c| c.id == "wallpaper_resume" && c.status == CheckStatus::NotApplicable)
        );
    }

    #[test]
    fn synthetic_handles_zero_baseline_bars_without_false_failure_and_catches_visible_bar_leak() {
        let mut no_bars = passing_synthetic_input();
        no_bars.windowed_baseline_target_bars = 0;
        no_bars.timings.bars_hidden_ms = None;
        no_bars.timings.bars_restored_ms = None;
        let eval = evaluate_synthetic(&no_bars);
        assert_eq!(eval.verdict, Verdict::Pass);
        assert!(
            eval.checks
                .iter()
                .any(|c| c.id == "bars_fullscreen_hide" && c.status == CheckStatus::NotApplicable)
        );

        let mut leaked_bar = passing_synthetic_input();
        leaked_bar.fullscreen_end_target_bars = 1;
        leaked_bar.timings.bars_hidden_ms = None;
        let eval = evaluate_synthetic(&leaked_bar);
        assert_eq!(eval.verdict, Verdict::Fail);
        assert!(
            eval.checks
                .iter()
                .any(|c| c.id == "bars_fullscreen_hide" && c.status == CheckStatus::Fail)
        );
    }

    #[test]
    fn synthetic_detects_process_restart_and_allows_external_fullscreen_after_exit() {
        let mut restarted = passing_synthetic_input();
        restarted.end_pids.shell = Some(999);
        assert_eq!(evaluate_synthetic(&restarted).verdict, Verdict::Fail);

        // Restoring focus to an already-fullscreen user app after our fixture exits must not fail.
        let mut external_fs = passing_synthetic_input();
        external_fs.after_exit_game_active = true;
        external_fs.after_exit_foreground_is_fixture = false;
        external_fs.after_exit_wallpaper_cleared = false;
        assert_eq!(evaluate_synthetic(&external_fs).verdict, Verdict::Pass);

        // Staying paused citing our exited fixture PID MUST fail.
        let mut stale_fixture = external_fs;
        stale_fixture.after_exit_foreground_is_fixture = true;
        assert_eq!(evaluate_synthetic(&stale_fixture).verdict, Verdict::Fail);
    }

    #[test]
    fn wallpaper_hold_evaluation_works_even_when_other_apps_cover_desktop() {
        let policy = default_policy();
        let covered_idle = WallpaperStatusView::from_status(WallpaperStatus {
            pid: 200,
            reasons: HoldReasons::default().with(HoldReason::Battery, true),
            flags: StatusFlags::COVERED,
            screens_total: 2,
            screens_visible: 0,
        });
        assert!(!wallpaper_matches_expected_hold(&covered_idle, &policy));
        assert!(wallpaper_cleared_game_and_fullscreen(&covered_idle));

        let covered_game = WallpaperStatusView::from_status(WallpaperStatus {
            pid: 200,
            reasons: HoldReasons::default()
                .with(HoldReason::Battery, true)
                .with(HoldReason::Game, true)
                .with(HoldReason::Fullscreen, true),
            flags: StatusFlags::COVERED,
            screens_total: 2,
            screens_visible: 0,
        });
        assert!(wallpaper_matches_expected_hold(&covered_game, &policy));
        assert!(!wallpaper_cleared_game_and_fullscreen(&covered_game));
    }

    #[test]
    fn observe_game_fullscreen_is_inconclusive_when_untested_or_incomplete() {
        let base = ObserveEvalInput {
            scenario: ObserveScenario::GameFullscreen,
            policy: default_policy(),
            start_pids: running_pids(),
            end_pids: running_pids(),
            sample_count: 100,
            game_activity_seen: true,
            wallpaper_status_seen: true,
            wallpaper_had_error_flag: false,
            pause_transitions: 0,
            resume_transitions: 0,
            ended_while_paused: false,
            longest_pause_ms: 0,
            longest_idle_after_resume_ms: 0,
            wallpaper_paused_during_game: false,
            wallpaper_stuck_after_resume: false,
            any_false_pause_in_ordinary: false,
            bars_hide_seen: false,
            bars_restore_seen: false,
            baseline_bars_visible: true,
        };
        // Untested real game (zero pause transitions) MUST NOT pass.
        assert_eq!(evaluate_observe(&base).verdict, Verdict::Inconclusive);

        // Entered fullscreen but never exited before timeout -> inconclusive.
        let mut no_exit = base.clone();
        no_exit.pause_transitions = 1;
        no_exit.ended_while_paused = true;
        no_exit.longest_pause_ms = 5000;
        no_exit.wallpaper_paused_during_game = true;
        assert_eq!(evaluate_observe(&no_exit).verdict, Verdict::Inconclusive);

        // Full enter -> pause -> exit -> resume cycle -> pass.
        let mut full_cycle = no_exit;
        full_cycle.ended_while_paused = false;
        full_cycle.resume_transitions = 1;
        full_cycle.longest_idle_after_resume_ms = 2000;
        full_cycle.bars_hide_seen = true;
        full_cycle.bars_restore_seen = true;
        assert_eq!(evaluate_observe(&full_cycle).verdict, Verdict::Pass);

        // Stuck wallpaper after game exit -> fail.
        let mut stuck = full_cycle;
        stuck.wallpaper_stuck_after_resume = true;
        assert_eq!(evaluate_observe(&stuck).verdict, Verdict::Fail);
    }

    #[test]
    fn observe_ordinary_app_passes_when_idle_and_fails_on_spurious_pause() {
        let mut input = ObserveEvalInput {
            scenario: ObserveScenario::OrdinaryApp,
            policy: default_policy(),
            start_pids: running_pids(),
            end_pids: running_pids(),
            sample_count: 40,
            game_activity_seen: true,
            wallpaper_status_seen: true,
            wallpaper_had_error_flag: false,
            pause_transitions: 0,
            resume_transitions: 0,
            ended_while_paused: false,
            longest_pause_ms: 0,
            longest_idle_after_resume_ms: 0,
            wallpaper_paused_during_game: false,
            wallpaper_stuck_after_resume: false,
            any_false_pause_in_ordinary: false,
            bars_hide_seen: false,
            bars_restore_seen: false,
            baseline_bars_visible: true,
        };
        assert_eq!(evaluate_observe(&input).verdict, Verdict::Pass);

        input.any_false_pause_in_ordinary = true;
        assert_eq!(evaluate_observe(&input).verdict, Verdict::Fail);

        input.scenario = ObserveScenario::Snapshot;
        input.any_false_pause_in_ordinary = false;
        assert_eq!(evaluate_observe(&input).verdict, Verdict::Inconclusive);
    }

    #[test]
    fn cli_parser_and_monitor_sanitization_enforce_bounds_and_privacy() {
        let cmd = parse_cli(
            [
                "synthetic",
                "--monitor",
                "1",
                "--hold-secs",
                "2",
                "--lock-held",
                "--label",
                "multi-monitor.pass",
            ]
            .into_iter()
            .map(String::from),
        )
        .unwrap();
        assert!(matches!(
            cmd,
            Some(Command::Synthetic(SyntheticOptions {
                monitor: Some(1),
                hold_secs: 2,
                lock_held: true,
                ..
            }))
        ));
        assert!(
            parse_cli(
                ["synthetic", "--hold-secs", "30"]
                    .into_iter()
                    .map(String::from)
            )
            .is_err()
        );
        assert!(
            parse_cli(
                ["observe", "--label", "C:\\Users\\secret"]
                    .into_iter()
                    .map(String::from)
            )
            .is_err()
        );

        let monitors = vec![
            Monitor {
                device: r"\\.\DISPLAY1".into(),
                rect: Rect {
                    x: 0,
                    y: 0,
                    width: 2560,
                    height: 1440,
                },
                work: Rect {
                    x: 0,
                    y: 40,
                    width: 2560,
                    height: 1360,
                },
                dpi: 144,
                primary: true,
            },
            Monitor {
                device: r"\\.\DISPLAY2".into(),
                rect: Rect {
                    x: -1920,
                    y: 0,
                    width: 1920,
                    height: 1080,
                },
                work: Rect {
                    x: -1920,
                    y: 0,
                    width: 1920,
                    height: 1040,
                },
                dpi: 96,
                primary: false,
            },
        ];
        assert_eq!(select_target_monitor(&monitors, None).unwrap(), 0);
        assert_eq!(select_target_monitor(&monitors, Some(1)).unwrap(), 1);
        assert!(select_target_monitor(&monitors, Some(2)).is_err());

        let sanitized = sanitize_monitors(&monitors);
        let json = serde_json::to_string(&sanitized).unwrap();
        assert!(!json.contains("DISPLAY1"));
        assert!(!json.contains("DISPLAY2"));
    }
}
