# Check Glaze desktop compatibility

Use **synthetic** to check whether Glaze pauses the wallpaper, hides its bars, and
restores both around an owned fullscreen test window. Use **observe** to record how
Glaze behaves during an ordinary desktop or game session. The runner defaults to observation.

## What gets recorded

The runner reads Glaze's game activity file, wallpaper status, visible shell bar counts,
process health and policy settings. It records monitor geometry and timing. Reports
exclude application titles, third-party process IDs, user names and filesystem paths.
Use a short, non-identifying label for each report.

Observation leaves focus alone. The synthetic test requests focus for its own window
and returns focus on exit if the previous window is still available. Neither mode
simulates input, changes system settings or attaches to other applications.

## Installed tool

Setup includes `glaze-compat.exe`. From PowerShell, record a read-only snapshot with

```powershell
$compat = Join-Path $env:LOCALAPPDATA 'Programs\Glaze\glaze-compat.exe'
& $compat observe --scenario snapshot
```

A snapshot returns exit code 2 because it cannot establish a transition. Run
`& $compat synthetic` when ready for a brief fullscreen window.

## Build and unit tests

All Rust commands use `scripts/cargo1.ps1` (machine-wide build mutex).

Run the deterministic unit tests for evaluation logic, policy handling, CLI validation, and
privacy sanitization without touching the live desktop:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/cargo1.ps1 test -p glaze-core --bin glaze-compat
```

Build the compatibility binary:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/cargo1.ps1 build -p glaze-core --bin glaze-compat
```

## Automated synthetic test (opt-in)

The test window opens on the primary display by default. It goes from windowed to
borderless fullscreen, returns to windowed mode, then closes. The runner acquires
Glaze's desktop lock before starting and releases it during cleanup. Keep other
applications open. The wallpaper checks use game and fullscreen pause reasons so an
already covered desktop can still be tested.

A typical run takes a few seconds. To observe the wallpaper engine releasing resources
after ten seconds, add `-HoldSeconds 11`. If Windows denies foreground activation the
result is inconclusive.

Run from an interactive PowerShell window.

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/compatibility/run-compatibility.ps1 `
  -Mode synthetic -Build -Label synthetic-primary -Output compat-synthetic.json
```

For a secondary display, substitute its monitor index from the report.

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/compatibility/run-compatibility.ps1 `
  -Mode synthetic -Monitor 1 -Label synthetic-secondary -Output compat-synthetic-mon1.json
```

### Exit codes

| Exit code | Verdict | Meaning |
|---:|---|---|
| `0` | `pass` | All applicable compatibility checks passed. |
| `1` | `fail` | One or more checks failed (missed pause/resume, leaked bar, stuck hold, or Glaze process restart/error flag). |
| `2` | `inconclusive` | Preconditions or observations were incomplete (e.g., Glaze not running, foreground focus denied by Windows without simulated input, or real game did not complete enter+exit in `observe` mode). |
| `3` | error | CLI usage error, lock timeout, or filesystem I/O failure. |

### Machine-readable JSON schema (`schema_version: 1`)

Top-level fields emitted to stdout (and `-Output` when provided):

- `schema_version`, `mode` (`"synthetic"` | `"observe"`), `label`, `timestamp_unix_secs`
- `verdict` (`"pass"` | `"fail"` | `"inconclusive"`) and `summary`
- `policy`: `{ config_loaded, game_activity_enabled, during_games, pause_on_fullscreen, pause_on_battery, user_paused }`
- `monitors`: sanitized list of `{ index, primary, x, y, width, height, dpi }`
- `target_monitor_index`: monitor index targeted in synthetic mode
- `checks`: array of `{ id, status, detail, latency_ms? }` (`pass`, `fail`, `inconclusive`, `not_applicable`)
- `timings` (synthetic mode): `total_ms`, `windowed_initial_ms`, `game_activity_engaged_ms`,
  `wallpaper_game_hold_ms`, `wallpaper_fullscreen_hold_ms`, `wallpaper_paused_ms`,
  `bars_hidden_ms`, `game_activity_resumed_ms`, `wallpaper_resumed_ms`, `bars_restored_ms`,
  `exit_settled_ms`
- `phases` (synthetic mode): snapshots at `preflight`, `windowed_initial`, `borderless_fullscreen`,
  `windowed_restored`, and `after_exit`
- `observe` & `transitions` (observe mode): sample counts, pause/resume transition counts, total
  paused duration, observed wallpaper/bar flags, and deduplicated state-transition timeline

## Read-only real-world observation mode

`run-compatibility.ps1` defaults to `-Mode observe`. It creates no windows, takes no `desktop.lock`,
never changes focus, and never touches or queries third-party processes.

Use it to gather evidence while you manually launch and play a game or use an ordinary application:

```powershell
# Real game session (launch/switch into fullscreen game, hold briefly, then Alt-Tab out or exit
# before the duration ends — or press Ctrl+C after exiting to emit the report immediately):
powershell -NoProfile -ExecutionPolicy Bypass -File tools/compatibility/run-compatibility.ps1 `
  -Mode observe -Scenario game-fullscreen -DurationSeconds 90 -Label borderless-game-run `
  -Output evidence-game.json

# Ordinary app session (use maximized browser/IDE/Explorer/overlays; verifies zero false pauses):
powershell -NoProfile -ExecutionPolicy Bypass -File tools/compatibility/run-compatibility.ps1 `
  -Mode observe -Scenario ordinary-app -DurationSeconds 45 -Label ordinary-desktop-run `
  -Output evidence-ordinary.json

# Point-in-time read-only diagnostic snapshot (always returns verdict=inconclusive):
powershell -NoProfile -ExecutionPolicy Bypass -File tools/compatibility/run-compatibility.ps1 `
  -Mode observe -Scenario snapshot
```

Honest verdict rules in `observe` mode:

- `game-fullscreen`: requires at least one observed pause transition **and** a clean resume back to
  idle before the observation ends. If you never enter fullscreen, or remain in fullscreen until
  timeout, the verdict is `inconclusive` (exit `2`). If Glaze restarts, hits `gpu_lost` /
  `desktop_lost` / `stopped`, fails to hold wallpaper during a `>=500 ms` pause, or keeps wallpaper
  paused `>=1000 ms` after returning to idle, the verdict is `fail` (exit `1`).
- `ordinary-app`: passes only if Glaze remains healthy and never falsely triggers
  `game-activity.json` or wallpaper `game`/`fullscreen` holds across the sample window.

## Manual compatibility matrix

Copy [matrix-template.json](../tools/compatibility/matrix-template.json) to record a real test
pass on a target machine. Keep every untested row as `not_tested` and attach the matching
`-Mode observe` JSON output for every executed row.

### 1. Gaming (standard / non-anti-cheat titles)

| Matrix ID | Scenario | Steps | Expected Glaze behavior | Failure modes to watch |
|---|---|---|---|---|
| `game-borderless-single` | Borderless fullscreen game on primary display | Start `-Mode observe -Scenario game-fullscreen`. Launch game in borderless fullscreen, play briefly, Alt-Tab to desktop, return, then exit game. | `game-activity.json` engages (`fullscreen` or `busy`); wallpaper sets `game`/`fullscreen` hold; target-monitor bars hide; Alt-Tab and exit restore bars and wallpaper cleanly. | Bars remain visible over game; stuck pause after Alt-Tab or exit; Glaze restart. |
| `game-exclusive-d3d` | Exclusive fullscreen Direct3D game | Start `-Mode observe -Scenario game-fullscreen`. Launch game in exclusive fullscreen, switch away with Alt-Tab, return, then exit. | `game-activity.json` engages (`direct3d` or `fullscreen`); wallpaper holds cleanly without `gpu_lost` or `desktop_lost`; bars and wallpaper recover after mode switches and exit. | `GPU_LOST` / `DESKTOP_LOST` stuck after mode switch; orphaned hidden taskbar or missing bars. |
| `game-windowed` | Windowed (non-fullscreen) game | Start `-Mode observe -Scenario ordinary-app`. Run a game in an ordinary movable window alongside desktop apps. | No false `pause_background` or wallpaper game/fullscreen hold; bars stay responsive and clickable. | Spurious fullscreen detection on a non-fullscreen window. |
| `game-multi-monitor` | Multi-monitor fullscreen game | Run fullscreen game on one display with another display uncovered. Test default `engine.during_games: "pause"` and optional `"keep"`. | Bars hide on the game display while secondary display bars remain intact; wallpaper pauses all screens under `"pause"` (or keeps uncovered screens under `"keep"`); all screens resume on exit. | Secondary monitor bars vanish unexpectedly; wrong monitor detected on mixed-DPI / negative-coordinate layouts. |
| `game-long-hold-release` | Fullscreen hold >12 seconds | Hold fullscreen game >12 s under `-Mode observe -Scenario game-fullscreen`, then exit. | `wallpaper_released_seen: true` (`StatusFlags::RELEASED` engages after ~10 s); wallpaper resumes cleanly on exit without a black frame or engine restart. | Black/frozen wallpaper after release resume; engine crash on resource re-creation. |

### 2. Anti-cheat protected games

> [!IMPORTANT]
> **Anti-cheat testing discipline:** Test only user-owned installations with standard protection
> enabled. Never run debuggers, hooks, injectors, input simulators, handle probes, or third-party
> overlays alongside anti-cheat tests. Use **only** `-Mode observe` (strictly read-only Glaze
> diagnostics) and record whether `experimental.app_styler` was off (recommended baseline) or on.

| Matrix ID | Scenario | Steps | Expected Glaze behavior | Failure modes to watch |
|---|---|---|---|---|
| `anticheat-kernel-borderless` | Kernel anti-cheat title in borderless fullscreen (e.g. Vanguard, EAC, BattlEye, Ricochet) | Confirm Glaze is running normally (baseline: `experimental.app_styler: false`). Start `-Mode observe -Scenario game-fullscreen`. Launch game normally, enter menu/practice range, Alt-Tab once, exit cleanly. | Game launches without anti-cheat warning, block, or kick; Glaze observes pause via standard Win32 shell/WinEvent signals only; no cursor/input interference; clean resume on exit. | Anti-cheat refusal to launch or disconnect; cursor trap or focus fight; Glaze crash or stuck pause. |
| `anticheat-kernel-exclusive` | Kernel anti-cheat title in exclusive fullscreen | Same read-only setup as above with exclusive fullscreen enabled in game settings. | Game launches and exits cleanly; no `gpu_lost` / `desktop_lost` recovery stall; taskbar/bars return cleanly. | Mode-switch stall; taskbar or bar corruption after exit; anti-cheat warning. |
| `anticheat-usermode` | User-mode anti-cheat title (e.g. VAC or similar) | Same read-only setup as above. | Game launches and plays normally; Glaze pauses on fullscreen and resumes cleanly on Alt-Tab/exit. | Spurious overlays/focus steal; stuck pause after exit. |

### 3. Ordinary applications

| Matrix ID | Scenario | Steps | Expected Glaze behavior | Failure modes to watch |
|---|---|---|---|---|
| `ordinary-maximized-productivity` | Maximized browser, IDE, File Explorer, Office/PDF | Start `-Mode observe -Scenario ordinary-app`. Switch between maximized captioned apps across monitors. | `game-activity.json` stays `idle`; no `game` or `fullscreen` wallpaper hold (`StatusFlags::COVERED` is expected when desktop is covered); top bar stays visible; dock follows `hide_when_maximized`. | Maximized captioned window misclassified as borderless fullscreen. |
| `ordinary-fullscreen-video-presentation` | Browser F11, fullscreen video player, or slideshow presentation | Start `-Mode observe -Scenario game-fullscreen`. Enter F11 / fullscreen video / presentation mode, hold briefly, then press Esc/F11 to exit. | Intentional conservative pause (`fullscreen` or `presentation`); bars hide on the fullscreen display; clean immediate resume on exit. | Pause sticks after exiting F11/video; bars fail to reappear. |
| `ordinary-overlays-and-pip` | Picture-in-Picture video, Snipping Tool, Task Manager, screen recorder HUD | Start `-Mode observe -Scenario ordinary-app`. Open and move overlay/always-on-top windows over ordinary desktop apps. | Tool/overlay windows do not falsely trigger fullscreen game pause or hide Glaze bars. | Transparent/tool overlay causes fullscreen pause flicker or hides bars. |
| `ordinary-uac-lock-sleep` | UAC elevation prompt, Win+L lock/unlock, Sleep/Resume | Observe before and after triggering a normal UAC dialog, locking/unlocking the session, and sleeping/resuming with apps open. | No stuck `game`, `fullscreen`, or `locked` hold after returning; bars and wallpaper recover with no restart loop. | Stuck paused wallpaper after unlock/resume; repeated shell/wallpaper restarts. |

## Interpreting results

A synthetic pass covers the local fullscreen transition on the tested monitor.
Record each real title or application separately in the matrix with its observation
report. Keep other rows marked `not_tested` until there is evidence for each one.
