# Per-user Windows preferences and game activity

`config.json` has an optional `system` section, independent of theme styling. Every field is
optional. Absent or `null` leaves Windows alone; removing a field restores its original value.
Unknown fields/choices fail config validation. Studio controls are a follow-up; config works now.

```json
{
  "system": {
    "game_mode": true,
    "show_extensions": true,
    "show_hidden": false,
    "separate_process": true,
    "power_mode": "balanced",
    "game_activity": true,
    "foreground_first": true
  }
}
```

These are preferences, with no preset or universal speed/FPS claim. None needs elevation under
normal user permissions; device policy or unsupported Windows APIs can reject a change. All are
unmanaged by default. The read-only game observer is enabled by default; `game_activity: false`
removes it. [Foreground first](#foreground-first) is on by default too. The example above is illustrative; it is not installed on the machine.

## Settings and evidence

Registry paths below are under `HKEY_CURRENT_USER`.

| Field | Values / implementation | Intended effect and primary source |
|---|---|---|
| `game_mode` | Boolean; `Software\Microsoft\GameBar\AutoGameModeEnabled`, DWORD 0/1 | Windows' Game Mode preference. Microsoft documents the registry mapping in its [Windows 11 settings reference](https://learn.microsoft.com/en-us/windows/apps/develop/settings/settings-windows-11#gaming-game-bar-game-mode-gaming-shortcuts). The old [Game Mode resource APIs](https://learn.microsoft.com/en-us/previous-versions/windows/desktop/gamemode/game-mode-portal) are deprecated and are not used. Restart an already running game before comparing behavior. |
| `show_extensions` | Boolean; `Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced\HideFileExt`, DWORD 0 when shown, 1 when hidden | Explorer's extension preference, corresponding to `SSF_SHOWEXTENSIONS` / `fShowExtensions`. This improves filename visibility, without a speed claim. [Shell flags](https://learn.microsoft.com/en-us/windows/win32/shell/ssf-constants), [shell state](https://learn.microsoft.com/en-us/windows/win32/api/shlobj_core/ns-shlobj_core-shellstatea). Individual file classes can still override extension display; [Microsoft's explanation](https://devblogs.microsoft.com/oldnewthing/20241120-00/?p=110547). |
| `show_hidden` | Boolean; same Explorer Advanced key, `Hidden`, DWORD 1 when shown, 2 when hidden | Corresponds to `SSF_SHOWALLOBJECTS` / `fShowAllObjects`. Protected operating-system files keep their own separate preference. [Shell state contract](https://learn.microsoft.com/en-us/windows/win32/api/shlobj_core/ns-shlobj_core-shellstatea). |
| `separate_process` | Boolean; same key, `SeparateProcess`, DWORD 0/1 | Folder-window process isolation (`SSF_SEPPROCESS` / `fSepProcess`), not one process per tab and not a measured speed optimization. New folder windows use the preference; existing Explorer processes are never restarted. [Documented flag](https://learn.microsoft.com/en-us/windows/win32/shell/ssf-constants), [documented behavior](https://learn.microsoft.com/en-us/windows/win32/api/shlobj_core/ns-shlobj_core-shellstatea). |
| `power_mode` | `"efficiency"`, `"balanced"`, `"performance"`; Windows 11 `PowerGet/SetUserConfiguredACPowerMode` and DC counterparts | Windows' own power-mode vote for AC and battery, saving/restoring the two originals independently. No power plan is imported or replaced. [Getter](https://learn.microsoft.com/en-us/windows/win32/api/powrprof/nf-powrprof-powergetuserconfiguredacpowermode), [setter and mode GUIDs](https://learn.microsoft.com/en-us/windows/win32/api/powrprof/nf-powrprof-powersetuserconfiguredacpowermode), [DC setter](https://learn.microsoft.com/en-us/windows/win32/api/powrprof/nf-powrprof-powersetuserconfigureddcpowermode). Windows may override the effective mode; an accepted user vote is not a performance guarantee. DLL exports are looked up only on use; missing APIs produce an error and roll back the transaction. |
| `game_activity` | Boolean; default on, explicit false disables | Observes/publishes the background-pause hint below. It changes no Windows preference. |
| `foreground_first`, `foreground_first_exempt` | Boolean, default on; list of program names | The app in front goes first while the processor is full. See [below](#foreground-first). |

The Explorer flag semantics are public API contracts. Their registry backing is validated by
`SHGetSetSettings(..., false)` readback on this machine; it is not presented as a permanent registry
ABI guarantee. Windows also documents these preferences in its [common settings reference](https://learn.microsoft.com/en-us/windows/apps/develop/settings/settings-common#file-explorer-classic).

## Apply and undo

`glaze_tweaks::system::writes(&SystemConfig)` is the pure plan. `SystemTweaks::new()` first recovers
`%LOCALAPPDATA%\glaze\undo-system.json`, then `apply(&config.system)` follows config changes.
The theme's `undo.json` and classic-menu behavior are unchanged.

The existing `Undo<Store>` engine saves originals before any write. Registry originals retain the
exact type and bytes, including absence, unusual string terminators and value types. Created keys
are removed only if empty. Power entries use a virtual `@glaze/power-mode` namespace in the same
journal: AC/DC GUIDs are restored with the supported API, never written to a guessed registry key.
The complete plan is captured before the first write. A failed read prevents the transaction;
a failed write attempts full rollback and retains the journal if rollback fails.

Changing/removing a field restores the previous transaction before applying the remaining desired
fields. Identical config events do no work. With no managed preferences, core recovers any crash
journal once and drops the unused controller. There is no settings timer, registry watcher or worker.
Explorer receives a bounded `WM_SETTINGCHANGE` (`ShellState`) broadcast on real changes and restore.
Visibility flags read back live; process isolation applies to newly opened folder windows. Core
restores on quit and panic, and RAII covers error returns. A hard kill/abort is recovered on core's
next start, after the existing single-instance check. A second core cannot undo a live core.

The API restores preferences when Glaze exits. A power preference is not intentionally retained
after exit. A user editing an actively managed preference should first remove that field from
`system`, so Glaze relinquishes it before the manual edit.

## Foreground first

```json
{ "system": { "foreground_first": false, "foreground_first_exempt": ["handbrake.exe"] } }
```

When the processor is full, the app you are using should not wait behind other work. On by default
(`foreground_first` absent or true); false changes no program's priority and has no timer or hook.
Studio: Settings › Performance › **Front app first**. Task Manager: right-click a program ›
**Never make it wait**.

It only uses Windows' own priority classes, set from outside (`SetPriorityClass`, what Task Manager's
"Set priority" does). Work that waits still gets every core nothing else wants, so a build in the
background loses next to nothing.

### The rules (`crates/tweaks/src/foreground_first`)

- **Full** means 70 % of all processors busy over the last second (`GetSystemTimes`). Below that
  there is an idle processor for every thread that wants one, so nothing is looked at or changed.
- **Families.** A process and everything it started, cut at launchers (Explorer, svchost, Glaze's
  own programs...), so two apps started from the dock are separate.
- **The background goes to idle priority.** A family that used half a core or more in that busy
  time is lowered as a whole; its later processes inherit it from Windows.
- **The app in front keeps its place**, with everything it started. Glaze's own panels and the
  desktop don't count as "in front": the app they open over stays first. Only the console programs
  the front app runs (compilers, `node`, scripts) go one step down, to below normal, when they are
  what fills the processor. A build then doesn't slow the editor or terminal it was started from,
  and still goes ahead of the background. Shells, terminal editors and coding agents themselves
  stay level with their window.
- **Sound goes on.** Whatever plays or records sound right now, with its own other processes (a
  browser's pages), is left alone. Checked at most every 3 s, and only while something would wait.
- **Never touched:** games (in a store's folder, or on Windows' own list of games it has seen,
  `System\GameConfigStore`), anti-cheat programs, Windows' own programs, services, recorders,
  remote desktops and headsets with everything they start (OBS, ShareX, Sunshine, SteamVR...),
  your own list, and anything that chose another priority itself. A program's path is read first,
  with a handle that can only look; a game never sees one that could change it.
- **Back at once** when a lowered app comes to the front, and after 30 s without a full processor.

### Undo and recovery

Every process is written to `%LOCALAPPDATA%\glaze\foreground-first-<session>.json` **before** it is
lowered, by PID and creation time. If that fails, nothing is lowered. Turning it off, quitting,
the panic hotkey and a crash's next start put everything back, including children that inherited
the priority. An app that changed its own priority meanwhile keeps its choice. A child that was
idle before its parent was lowered (Chromium idles hidden pages itself) is never claimed. A session
mutex owns the file, so two governors never work against each other.

### Cost

A thread of its own, ahead of normal ones, so that it acts exactly when nothing else gets a turn. At
rest it wakes once a second, together with other timers, for one `GetSystemTimes` call. While the
processor is full it lists all processes once a second (`NtQuerySystemInformation`, no process
opened), and opens the ones it changes. The first look decides 0.25 s after the processor is found
full.

### Evidence

2026-11-07, Ryzen 7 7800X3D: 60 Hz frames of a fixed 4 ms of work against a 16-thread busy loop,
8 s each (480 frames), rounds off and on in turn.

| | Missed frames | Work p99 |
|---|---:|---:|
| No load | 0 | 4.8 ms |
| Load, off | 167 / 164 / 151 | 33 / 32 / 46 ms |
| Load, on | **0 / 23 / 15** | **4.9 / 12.8 / 10.9 ms** |

2026-12-25, a small Windows PC in a virtual machine (4 processors, no graphics card), 16 busy
threads in the background, three to five tries each:

| | Idle | Load, off | Load, on |
|---|---:|---:|---:|
| Glaze Files, start to window | 94 ms | 1361–2012 ms | **78–139 ms** |
| A Windows tool (`charmap`), start to window | 268 ms | 1112–1331 ms | **283–300 ms** |
| Start menu, key to picture | 94 ms | 176–190 ms | **78–103 ms** |
| Windows' Alt+Tab, key to picture | 169 ms | 286–405 ms | **141–186 ms** |

So with every processor busy, programs open as fast as on an idle PC. A window that is already in
front and draws little missed no frames there either way: Windows' own boost is enough for that.

Below normal alone was not enough against background work (110 missed), which is why the background
goes to idle. Windows' "efficiency mode" (EcoQoS) made the same work cost about 16 % more energy on
this desktop processor, so it isn't used.

### When the memory is full

A small Windows PC in a virtual machine (6 GB), a program that holds and keeps touching all free memory, and
after 28 seconds of that the key pressed three times: Start is on the screen in 73 to 94 ms, quick settings in
62 to 108 ms, as when idle. Two ways to protect the shell further were measured there and left out:

- A guaranteed part of the memory for the shell (`SetProcessWorkingSetSizeEx`): the shell's own part of the first
  press took 105 ms in each of three rounds, and 19 in each of the two without it, taken in turn.
- A lower memory priority for background programs: Windows then holds each of them to a sixteenth of the memory,
  and the program in the test got through 13 times less work.

### Limits

- An app in front that waits for another program in the background (a browser on a server started
  in another terminal) can wait longer while the processor is full. Put that program on the list.
- Services aren't lowered, however busy: Task Manager's **What's slow** names them.
- Live check: `cargo run -p glaze-tweaks --example live_foreground_first -- <seconds> [exempt.exe,...] [only.exe,...]`.
  On a PC with other work, give the third list, so only the test's own programs can be lowered.

## Settings shortcuts and deliberate omissions

The launcher's Settings vocabulary includes the following [documented Settings URIs](https://learn.microsoft.com/en-us/windows/apps/develop/launch/launch-settings).
Searching the names/keywords opens the native page. Page availability varies with Windows/SKU.

| Launcher entry / keywords | URI |
|---|---|
| Graphics, GPU, HAGS, MPO, windowed game optimizations | `ms-settings:display-advancedgraphics` |
| Game Mode, gaming | `ms-settings:gaming-gamemode` |
| Captures, background capture, Game DVR, record what happened | `ms-settings:gaming-gamedvr` |
| Power & battery, power mode | `ms-settings:powersleep` |
| Dev Drive / Disks & volumes, ReFS, VHD, build cache | `ms-settings:disksandvolumes` |
| For developers, long paths | `ms-settings:developers` |
| Windows Security, Defender | `ms-settings:windowsdefender` |

Opening a page does not change anything or supply admin rights. Graphics is the relevant location
for supported GPU options; **MPO has no native Settings toggle**. For developers is contextual help,
not a promise of a long-path toggle on every Windows build. [Research sections 7–8](research/explorer-and-files.md#7-developer-workloads)
explain the tradeoffs and evidence limits.

| Not applied | Why / primary source |
|---|---|
| HAGS | Hardware/driver-dependent, system-wide configuration, potentially admin/restart. Use Graphics and benchmark that machine. [Microsoft DirectX team](https://devblogs.microsoft.com/directx/hardware-accelerated-gpu-scheduling/). |
| Long paths | `HKLM\SYSTEM\CurrentControlSet\Control\FileSystem\LongPathsEnabled` requires admin; the app also needs `longPathAware`. Compatibility, not a build-speed claim. [Microsoft contract](https://learn.microsoft.com/en-us/windows/win32/fileio/maximum-file-path-limitation). |
| Defender exclusions / performance configuration | Administrative configuration changes scanning coverage. Diagnose before proposing targeted changes; Glaze neither elevates nor alters protection. [Performance analyzer](https://learn.microsoft.com/en-us/defender-endpoint/tune-performance-defender-antivirus), [exclusions](https://learn.microsoft.com/en-us/defender-endpoint/microsoft-defender-antivirus-exclusions-overview). |
| Dev Drive creation/trust | Needs admin and a user-chosen new volume/VHD; not an in-place conversion of the user's files. [Dev Drive setup](https://learn.microsoft.com/en-us/windows/dev-drive/). |
| MPO disabling | An HKLM vendor troubleshooting workaround requiring admin/restart, with composition/power tradeoffs. No generic optimization is offered. [NVIDIA workaround](https://nvidia.custhelp.com/app/answers/detail/a_id/5157/), [MPO benefits](https://nvidia.custhelp.com/app/answers/detail/a_id/5159/). |
| Historical background capture | Its [WinRT settings API](https://learn.microsoft.com/en-us/uwp/api/windows.media.capture.appcapturesettings.ishistoricalcaptureenabled) is restricted to provisioned developer accounts. The old device policy is not a current per-user capture switch. Use Captures; do not confuse capture with Game Bar installation. |
| Windowed-game optimizations | Supported user feature, but the reviewed source describes the UI rather than a public external write API. Use Graphics; restart affected games. [Microsoft support](https://support.microsoft.com/en-us/windows/hardware/display-graphics/optimizations-for-windowed-games-in-windows-11). |
| Automatic folder-type discovery overrides | No supported general per-user switch or measured benefit was established in the research. No BagMRU/FolderTypes registry overrides or blanket folder-template changes. |

## Game activity API

`glaze_tweaks::game_activity` exports:

- `classify(notification_state: Option<i32>, foreground_covers_monitor: bool, foreground_pid: u32) -> Activity`:
  pure policy, prioritizing `QUNS_RUNNING_D3D_FULL_SCREEN`, `QUNS_PRESENTATION_MODE`, `QUNS_BUSY`, then
  monitor coverage. **Busy requires actual foreground monitor coverage**; it cannot latch a
  pause after exit, minimize or focus-away. Quiet time alone does not pause anything.
- `covers_monitor(window: [i32; 4], monitor: [i32; 4]) -> bool`: physical screen rectangles
  `[left, top, right, bottom]`, including negative monitor coordinates and one-pixel tolerance.
- `Activity { pause_background: bool, reason: Reason, foreground_pid: u32 }`, with
  `Reason::{Idle, Fullscreen, Direct3d, Busy, Presentation}`.
- `GameWatcher::start() -> Result<GameWatcher>`: one session publisher, on a thread that pumps
  Win32 messages. It is bound to that thread. Drop removes every hook, hidden window, file and
  publisher lease. `system.game_activity: false` creates none of these resources; absent/null enables it.
- `path() -> Result<PathBuf>`: `%LOCALAPPDATA%\glaze\game-activity.json`.
- `read() -> Option<(Snapshot, Owner)>`, where `Snapshot { publisher_pid, publisher_started,
  activity }` identifies the publisher by PID **and process creation time**. Missing/corrupt data,
  dead publisher or reused PID returns `None`. `Snapshot::open_owner()` also validates identity.
- `watch(changed) -> Result<glaze_fswatch::Watch>`: native directory notifications for atomic
  replacement/removal, released on drop. Callback should post to the consumer's loop.
- `Owner::handle() -> HANDLE`: add this process handle to the consumer's wait set while holding
  `Owner`. A signaled handle invalidates the signal immediately after a crash. Re-read/replace the
  owner on file notifications. Missing/dead publisher means resume/no activity override.

The watcher has out-of-context foreground, foreground location, minimize and desktop-switch
WinEvent hooks, plus a hidden top-level window for presentation/display settings broadcasts. It
uses the HWND supplied by `EVENT_SYSTEM_FOREGROUND` for that transition: querying
`GetForegroundWindow` inside the callback can still return the previous window. Geometry events
and the paused-only fallback query the current foreground normally. No idle recheck is added.
It queries `SHQueryUserNotificationState` when those events occur. It publishes only when the sampled
activity changes, by atomic file replacement. It creates no worker thread and injects nothing.
Idle has no timer. While paused, one **1 Hz** timer on the existing hidden window rechecks the
hint/geometry in case Windows misses an event; resume/drop removes it. Consumers use event-driven
filesystem watches, with no polling timer.
[WinEvent contract](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwineventhook),
[notification-state limitations](https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shqueryusernotificationstate).

This is a conservative background-pause **hint**, not identification of a running game. Fullscreen
video, editors and presentations can match. Windowed games may not match. Notification state has
no fullscreen start/stop notification of its own; foreground/geometry events are the trigger, so
idle-to-active internal changes without one can remain unseen until the next relevant event.
An existing pause is rechecked once a second so missed exit events cannot strand it. The foreground
geometry check excludes Explorer's desktop/taskbars and the publishing process. It uses a scoped
per-monitor-DPI-aware thread context for physical coordinates. The observer retains memory while
enabled: zero rendering/jobs and literal zero product footprint are different policies.

## Games

Core enables the event-driven observer unless `system.game_activity` is explicitly false. Absent
or null inherits on. Windows preferences remain opt-in. The original observer measurement was
0% of one core over 30 s (1.35 MiB for the entire debug probe, one thread, no timer/worker).

The shared **core → child control message** is the existing atomic `game-activity.json`
`Snapshot { publisher_pid, publisher_started, activity: Activity { pause_background, reason,
foreground_pid } }`. Start watching before the initial read, re-read on `watch` notifications,
retain `Owner`, and include `Owner::handle()` in the normal blocking wait. Missing/corrupt/dead
publisher means resume. Never add a polling timer. Index consumers pause background scans and
reconciliation, keep a single pending reconciliation, and resume after the hint clears. Explicit
file operations are not cancelled by this hint. See [index.md](index.md).

**Pause during games:** `engine.during_games` defaults to `"pause"`: the wallpaper stops on
every screen while the hint is active. With the installed theme still available, it is revealed
immediately; after 10 s the engine releases its drawing resources, retaining the GPU device for
fast resume. Without a usable still, drawing pauses on the held frame and resources remain.
Choose `"keep"` to keep uncovered screens animating; ordinary coverage, tray, battery and lock
holds still apply. Changing this setting does not disable background quiescence in the shell,
plugins or index. To remove the observer itself, use `system.game_activity: false`.

The shell drops game-time clock/stats/custom-command deadlines and provider subscriptions on
all screens. Covered screens keep their existing visibility behavior; visible secondary bars
keep their cached content until resume. Widgets hold fetchers, stats, media/audio and motion.
The game hold is independent of tray pause, battery, lock and display-off holds.
The shared shell WinEvent source, including its 25 ms event-batching sleep, is released during
the hold. Resume recreates it and takes fresh bar/widget window snapshots before reconciliation.
The desktop menu's mouse hook and the tray-host worker also leave during games, returning
notification-area ownership to Explorer until resume. This avoids handling a game's mouse
input or third-party tray updates while the shell is quiescent.

The shell relays `glaze_plugin_api::wire::HostMsg::GameActivity(bool)` to its helper (appended
to the wire enum, preserving existing discriminants). It precedes opens after a helper restart.
While true, the helper has **no background deadline**: timers, retries, move flushes and idle
unloads stop. Plugin code receives no background I/O/system events. Queued state coalesces to
the latest per system source/window; open/close and distinct request completions retain their
identity. Websocket messages and raw pipe chunks retain arrival order and their read credit
under the existing 64-event cap (pipes use 16 KiB chunks). Replies sharing one socket cannot
replace one another. A paused socket that fills its 64-message backlog is closed; resume delivers
the retained messages followed by a close event explaining the game-pause backlog limit, so
the plugin can reconnect. Later transport closure cannot overwrite that reason. Other
connections stay open, with pipes applying read backpressure. Queued connection writes
wait too. WinHTTP transport keepalives remain: the documented default is 30 s, with
[a 15 s minimum and no documented disable value](https://learn.microsoft.com/en-us/windows/win32/winhttp/option-flags#winhttp_option_web_socket_keepalive_interval).
Live probing rejected changing this option on an already upgraded socket with
`ERROR_WINHTTP_INCORRECT_HANDLE_STATE`. Preserving the connection therefore does not promise
zero transport timer wakes. Incoming peer traffic can also wake its reader.
On false, retained events resume and an overdue periodic timer fires once,
then schedules from now. There is no catch-up timer burst. Coalesced system state may lose
intermediate updates during the hold; transport-level incoming traffic still wakes its reader.

This is background quiescence, not process exit. Processes retain private memory, incoming OS/
network events still run, and the wallpaper's existing covered policy retains the GPU device
(see [Hidden = free](performance.md#hidden--free-6-november-2026-round-2)). It therefore cannot
promise literal zero memory or zero driver wakes. No injection, game setting, priority, timer
resolution, active copy job or other application's process is changed.

## Verification (2026-11-06)

Checks use `CARGO_TARGET_DIR=C:\glaze-targets\system-tweaks`.

- Config tests cover defaults, absent/null, strict names/enum choices and round trips.
- Tweaks tests cover each setting's desired writes, boolean polarity, exact original type/bytes,
  absence, changed/removed fields, idempotence, drop, crash recovery and partial-write rollback.
- `cargo check -p glaze-core -p glaze-shell` passed. Strict Clippy for config/tweaks passed;
  broader strict core Clippy initially encountered an unrelated bars unsafe-comment warning.
- The real-registry/API probe applied both boolean values for each of the four registry settings
  and all three power modes, then removed each setting. Each pass compared **all six** originals
  (four registry values plus AC/DC power) byte-for-byte; all passed. `reg query` output and shell
  flag readbacks are in [the live log](../crates/tweaks/evidence/system-live.txt).
- `SHGetSetSettings(..., false)` confirmed all three Explorer flags live. This verifies the
  preference, without claiming that existing Explorer windows migrate between processes.

Verified visually: native Settings showed [Game Mode Off](../crates/tweaks/evidence/game-mode-off.png)
and [On](../crates/tweaks/evidence/game-mode-on.png), plus [Best Power Efficiency](../crates/tweaks/evidence/power-efficiency.png),
[Balanced](../crates/tweaks/evidence/power-balanced.png) and [Best Performance](../crates/tweaks/evidence/power-performance.png).
Every captured case restored the same six originals afterwards. Captures used the existing
DPI-aware PrintWindow helper under the desktop lock. Computer Use was unavailable in this runtime.

The [hard-kill test](../crates/tweaks/evidence/crash-recovery.txt) killed only the two owned probe
processes. It verified the persisted [system journal](../crates/tweaks/evidence/system-crash-journal.json),
then restarted the controller and compared its recovered registry bytes/types/absence and AC/DC
power modes with the exact pre-crash baseline. The signal reader rejected a killed publisher,
and a fresh watcher acquired the abandoned lease and removed the stale publication on drop.
[Signal lifetime evidence](../crates/tweaks/evidence/game-crash-read.txt).

| Check / plan requirement | Measured result |
|---|---|
| Boolean settings and all power modes restore exactly | 11/11 live cases; all six original values checked after each |
| Optional observer idle CPU, target 0% | **0% of one core** over 30.004 seconds |
| Enabled observer footprint (whole debug probe, not a core memory delta) | **1.35 MiB private, one thread**; no worker/timer |
| Disable/drop releases the observer | Publication removed; same-thread start/drop again passed |
| Disabled preferences | No retained controller allocation, hook, timer or worker; crash recovery still runs at startup |

The [idle measurement](../crates/tweaks/evidence/game-activity-idle.json) excludes startup. The
[initial lifecycle probe](../crates/tweaks/evidence/game-activity-live.txt) received a Busy hint,
but Windows did not grant its child foreground focus. The later
[owned game lifecycle](../crates/core/evidence/game-lifecycle.json) now verifies focus-away,
minimize and exit. [Consumer assertions](../crates/core/evidence/game-lifecycle-consumers.json)
verify three shell/helper resumes with unchanged PIDs. There was no game/PresentMon frame-time benchmark.
No performance improvement is inferred from preference readback.

Config tests: 20 passed. Tweaks tests: 41 passed. Core: 16 passed, four ignored. Shell: 140 passed,
10 ignored. The release workspace build passed after unrelated in-progress files/shell edits
settled. The native release was deployed through `scripts/deploy-local.ps1`; the user's open
Studio window was preserved. User config was never changed by these probes. All preference
originals were restored; no probe process or scratch recovery journal was left active.

All implementation edits are in the assigned tweaks/config/core/launcher paths. The shared
`Value::Raw` addition was included in the folder-routing agent's `e4d8770` journal commit; the
system preference reader/writer and its example compatibility arm are in `234ddbc`. The
already-committed folder-routing module's additive export was included alongside the new exports.
No theme styling behavior or Studio implementation was changed by this slice.
The shared, already-dirty `Cargo.lock` contains the new tweaks → config dependency alongside other
agents' package changes; it is left for the orchestrator to commit together.

## Studio follow-ups

Add optional controls for the five managed preferences, with an explicit “Leave Windows alone”
choice, and a default-on activity-observer switch. Link unsupported/admin actions to their native
pages with the limits above. Do not add a “boost” preset. No `crates/studio` files were edited.
