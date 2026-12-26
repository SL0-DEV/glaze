# Use Glaze from your own agent

Claude Code, Codex, OpenCode, Gemini CLI, Cursor, VS Code and any other MCP client can run Glaze:
change settings, make wallpapers, place widgets, find files, free up space, end programs, play music
and edit pictures. They do it through `glaze-ctl.exe`, which is both an MCP server and a command
line. Nothing listens on the network, and nothing stays running once the agent is closed.

## Connect one

In Studio, open **Settings → AI & agents** and choose **Connect** beside the agent. Or in PowerShell:

```powershell
$ctl = Join-Path $env:LOCALAPPDATA 'Programs\Glaze\glaze-ctl.exe'
& $ctl connect                  # which agents are on this PC, and whether they are connected
& $ctl connect claude codex     # also: opencode, gemini, cursor, vscode
& $ctl connect terminal         # puts glaze-ctl on your PATH
```

Glaze asks each agent's own command to add the server and never edits an agent's settings file. An
agent that is already open sees it after a restart. `glaze-ctl disconnect claude` takes it out again,
and so does uninstalling Glaze. OpenCode, Cursor and VS Code have no command for that: remove
`glaze` in their own MCP settings.

Any other MCP client takes this:

```json
{ "mcpServers": { "glaze": { "command": "C:\\Users\\you\\AppData\\Local\\Programs\\Glaze\\glaze-ctl.exe", "args": ["mcp"] } } }
```

## What it can do

| Part | Tools |
| --- | --- |
| Desktop | `glaze`, `desktop_picture`, `open` |
| Settings | `settings_find`, `settings_change`, `config_read`, `config_change`, `changes`, `undo_change` |
| Themes | `themes`, `theme_use` |
| Wallpapers | `wallpapers`, `wallpaper_show`, `wallpaper_use`, `wallpaper_add`, `wallpaper_guide`, `wallpaper_make`, `wallpaper_remove`, `wallpapers_online`, `wallpaper_get` |
| Widgets | `widgets`, `widgets_change` |
| Files and storage | `files_find`, `storage_map`, `storage_suggestions`, `files_recycle`, `recycle_bin`, `files_restore`, `files_list_zip`, `files_extract`, `files_places`, `files_index_status` |
| Programs | `programs`, `program_end`, `startup_programs`, `startup_change`, `performance`, `app_history`, `whats_slow` |
| Windows | `windows_settings`, `windows_setting_change`, `windows_apps`, `windows_app_change`, `windows_network_usage`, `system_list`, `system_change`, `registry_read`, `events_find`, `devices`, `disks` |
| Open windows | `windows`, `window_move`, `window_layouts` |
| Clock | `clock_read`, `clock_set` (for example `timer tea 4 min`, `alarm 7:30`, `focus`, `stop <id>`, `stopwatch` or `pause`) |
| Plans and to-dos | `agenda_read`, `agenda_change` |
| The shelf | `shelf_read`, `shelf_change` |
| Volume of the PC and of each program, and the output | `sound` |
| Brightness of all screens or of one | `brightness` |
| What is left of AI plans | `ai_limits` |
| Notes and documents | `notes_find`, `notes_read` (PDF, Word, Excel, e-books and web pages too), `notes_write`, `notes_pdf`, `notes_open`, `notes_compare` |
| Capture | `capture_read` (text and QR codes in a picture file), `speech_write_down` (what is said in a sound or video file, once [dictation](dictation.md) is set up) |
| Music and pictures | `playing`, `play`, `music_find`, `playlist_save`, `photo_edit` |

Work that takes longer than a few seconds answers with a `job`; the MCP tool `wait` returns the rest.

Every tool is a command too, for agents without MCP and for scripts. Each prints one JSON object:

```powershell
glaze-ctl settings_find "dock size"
glaze-ctl settings_change dock_size=52 top_clock_seconds=true
glaze-ctl theme_use nord --keep_wallpaper
glaze-ctl wallpaper_use "Snowfall" --display 2
glaze-ctl desktop_picture                    # a picture is saved, and the answer names its file
glaze-ctl changes                            # what agents changed, and which agent did
glaze-ctl undo_change
glaze-ctl help wallpaper_make                # what a tool takes
```

A tool that takes more than a few words takes a JSON object. In PowerShell 5.1, pipe it in, as that
version drops the quotes inside an argument:

```powershell
'{"ops": [{"op": "widget_add", "widget": "weather", "monitor": "main", "at": "top right"}]}' |
  glaze-ctl widgets_change --stdin
```

## What stays with you

- **Glaze asks you first**, in a window on your screen, before it moves files or wallpapers to the
  Recycle Bin or ends a program. **Ask me first** in Settings → AI & agents switches that off.
- **Changes can be taken back** with `undo_change`: settings go back to what they were, and files
  come back from the Recycle Bin. Older changes can go back while later ones stay, unless both
  changed the same thing. Edited pictures are always new copies.
- **Some things are not theirs to change:** what you share, the assistant, and the rules for agents.
  They cannot set commands to run, and credentials never leave the PC's credential store.
- `desktop_picture` is Glaze's own drawing of the desktop. No window of yours is ever in it.

These rules guard against mistakes. They are no wall: an agent that can run commands on your PC can
do whatever you can, with or without Glaze.

What a tool answers goes to the agent, and so to the model behind it: names of files and programs,
settings, and the pictures you ask it to edit. Glaze sends nothing itself. Private settings such as
webhooks and pinned paths are hidden.

# Settings files in detail

The commands below work on the files themselves, for scripts that want full control. They read and
edit the same four configuration files as Studio. Changes start as a preview. Applying them requires
a state token, and each applied patch has an undo record.

## Installed copy

Open PowerShell and run the following to inspect the command set without changing any settings.

```powershell
$ctl = Join-Path $env:LOCALAPPDATA 'Programs\Glaze\glaze-ctl.exe'
& $ctl capabilities
```

## Try it in a separate profile

Build the local CLI from the repository root. These examples assume the default target
directory. Substitute your Cargo target if you use another directory.

```powershell
powershell -NoProfile -File scripts/cargo1.ps1 build -p glaze-core --bin glaze-ctl --target-dir C:\glaze-targets\main
$ctl = 'C:\glaze-targets\main\debug\glaze-ctl.exe'
$profileDir = Join-Path $env:TEMP ('glaze-example-' + [guid]::NewGuid().ToString('N'))
& $ctl --config-dir $profileDir inspect --displays --widgets-catalog
$sample = & $ctl --config-dir $profileDir examples appearance | ConvertFrom-Json
$request = $sample.example.patch | ConvertTo-Json -Depth 16
$request | & $ctl --config-dir $profileDir patch --stdin
```

For the commands below, run `glaze-ctl.exe` from a directory on PATH or substitute
`& $ctl` for `glaze-ctl`. Omitting `--config-dir` targets your live profile.

## Supported files

| Document | File (`%APPDATA%\glaze\`) | Owning parser | Agent scope |
| --- | --- | --- | --- |
| `config` | `config.json` | `glaze_config::Config::parse` | Themes, look/appearance, tri-state `look.windows`, system preferences, engine preferences, pause flags, built-in `desktop_menu` items |
| `bars` | `bars.json` | `glaze_bars::BarsConfig::parse` | Presets, top/dock designs, multi-display `monitors` and `overrides`, layout, modules, look, animation, flyout configs |
| `widgets` | `widgets.json` | `glaze_widgets::layout::Layout::parse` | Grid spec, overlay visibility, appearance layers, per-display widget placement (`widget_add`, `widget_move`, `widget_remove`, `widget_set_settings`, `widget_set_appearance`) |
| `integrations` | `integrations.json` | `glaze_integrations::config::Config::parse` | Safe boolean preference toggles only (`notifications`, `media`, `launcher`, `calendar`, `discord`) |

Running Glaze processes (`glaze-core`, `glaze-wallpaper`, `glaze-shell`) watch these JSON files
independently. These commands never open network listeners, start daemons, execute commands or
webhooks, or change the Windows registry.

## Commands

All commands except `-h` / `--help` write one JSON object to `stdout` with `"ok": true | false`.

```text
glaze-ctl [GLOBAL OPTIONS] <COMMAND> [ARGS]
```

### Global options

- `--config-dir <PATH>` — override `%APPDATA%\glaze`. When set without `--state-dir`, lock and
  undo state default to `<PATH>\.glaze-ctl` so isolated profiles remain self-contained.
- `--state-dir <PATH>` — override `%LOCALAPPDATA%\glaze\agent-ctl`.
- `--compact` — emit compact single-line JSON.
- `--lock-timeout-ms <N>` — exclusive profile lock wait timeout in ms (default `2000`, max `10000`).
- `-h`, `--help` — print concise plain-text usage and exit `0`.

### Discovery

- `glaze-ctl help` — JSON contract (commands, global flags, guarantees, exit codes).
- `glaze-ctl capabilities` — machine-readable manifest of supported docs, patch ops, safety limits,
  privacy policy, and live enum/widget catalogs from Glaze's owning crates.
- `glaze-ctl schema [config|bars|widgets|integrations]` — typed paths, enum values, numeric ranges,
  tri-state semantics, and protected paths.
- `glaze-ctl examples [theme|appearance|system|displays|widgets|removals|workflow]` — runnable JSON
  examples.

### Inspection and validation

- `glaze-ctl inspect [doc ...] [--effective] [--displays] [--themes] [--widgets-catalog] [--monitor <DEVICE>] [--include-private]`
  - Returns `state.state_token`, per-document SHA-256 fingerprints, validation status, raw JSON
    (redacted by default), and optional resolved defaults (`--effective`), per-monitor bar
    resolution (`--monitor \\.\DISPLAY2`), attached Windows displays with computed widget grids
    (`--displays`), discovered themes (`--themes`), and built-in widget schemas (`--widgets-catalog`).
  - Absent files report `"exists": false`, `"valid": true`, `"status": "absent_defaults"`.
- `glaze-ctl validate [doc ...]`
  - Validates all four documents (or those listed) with their owning parsers.
  - Exits `0` when all checked files are valid (including absent files) and `2` if any file is
    malformed, uses a newer schema version/unknown fields (`newer_format`), has invalid widget
    instance/widget IDs (`invalid_instances`), or cannot be read (`unavailable`).

### Patching (preview by default, then explicit apply)

```powershell
# 1. Preview (default: writes nothing, acquires no write lock, creates no history)
glaze-ctl patch --file patch.json

# 2. Explicit apply with fresh expected_state from inspect or preview
glaze-ctl patch --apply --expected-state glaze-state-v1:<32-hex> --file patch.json
```

Choose one input source. In Windows PowerShell 5.1, prefer `--stdin` or `--file` because passing JSON as a native argument can drop its quotation marks.

- `--json <JSON>` — inline JSON patch document
- `--file <PATH>` (alias `--input <PATH>`; `-` reads stdin)
- `--stdin` — read JSON patch document from stdin

### Patch options
- `--preview` / `--dry-run` — explicit preview mode (the default)
- `--apply` — write each file atomically. Requires `--expected-state <TOKEN>` (or matching
  `"expected_state"` in the JSON payload)
- `--expected-state <TOKEN>` — fresh-state token verified under the exclusive profile lock before
  writing
- `--summary <TEXT>` — override the patch's human-readable history summary (max 200 bytes)
- `--include-private` — include non-secret private fields in diff output (secrets remain redacted)

### History and undo

- `glaze-ctl history [--limit <N>]` — lists bounded undo metadata (newest first, up to 32 entries;
  summaries are visible, so keep them free of personal information).
- `glaze-ctl undo [--id <HISTORY_ID>]` — previews undoing the latest active entry (or `--id`),
  reporting whether on-disk files still match the recorded post-patch hashes.
- `glaze-ctl undo [--id <HISTORY_ID>] --apply --expected-state <TOKEN>` — atomically restores
  modified files to their exact pre-patch bytes and deletes files created from absent state.
  Refuses with `diverged_from_history` if a human edited any affected file after the patch.

## Patch JSON format

```json
{
  "summary": "Optional description (max 200 bytes)",
  "expected_state": "optional-state-token-for-apply",
  "ops": [
    { "op": "set", "doc": "config", "path": "/theme", "value": "rain-city" },
    { "op": "remove", "doc": "config", "path": "/look/accent" },
    { "op": "widget_add", "widget": "clock", "monitor": "\\\\.\\DISPLAY1", "cell": [0, 0], "size": [6, 4] },
    { "op": "widget_move", "instance": "clock-1", "monitor": "\\\\.\\DISPLAY2", "cell": [2, 0], "size": [8, 4] },
    { "op": "widget_set_settings", "instance": "clock-1", "values": { "showSeconds": true } },
    { "op": "widget_set_appearance", "instance": "clock-1", "values": { "opacity": 0.6, "blur": null } },
    { "op": "widget_remove", "instance": "clock-1" }
  ]
}
```

### Typed paths, values, tri-state `null`, and removals

- `set` writes a typed JSON value at an RFC 6901 JSON Pointer (`~0` for `~`, `~1` for `/`).
- `remove` deletes the key (pruning ancestor objects that become empty) or removes an array element.
- Tri-state fields in `config.json` (`/look/windows/*`) preserve all three states distinctly:
  - `remove` -> field is absent (follows the active wallpaper theme's `windows` section)
  - `set` with `"value": null` -> explicit `null` ("As is": leave Windows' own setting untouched)
  - `set` with a typed value -> user override
- Untouched fields and omitted defaults are preserved because patches operate on raw JSON and are
  validated by the owning parsers rather than re-serializing every default field.
- A patch that produces no effective change (for example, removing a non-existent key from an absent
  file) returns `"noop": true` and `"applied": false`. No file is created or
  rewritten and no history entry is recorded.

## Safety limits, concurrency, and rollback

### Hard bounds

| Limit | Value |
| --- | --- |
| Max patch input (`--json`, `--file`, `--stdin`) | 256 KiB |
| Max `config.json`, `bars.json`, `widgets.json` size | 1 MiB |
| Max `integrations.json` size | 256 KiB |
| Max operations per patch | 128 |
| Max JSON Pointer depth | 12 segments |
| Max JSON Pointer segment length | 128 bytes |
| Max nested JSON value depth | 16 |
| Max summary length | 200 bytes |
| Max retained undo history entries | 32 |
| Max combined undo history size | 4 MiB |
| Profile lock timeout | default 2000 ms, max 10000 ms |

### Concurrency, fresh state, and atomic rollback

- `patch --apply` and `undo --apply` acquire `<state-dir>\lock` with
  Windows exclusive sharing (`share_mode(0)`). The OS releases the handle automatically if a
  process exits unexpectedly, preventing stale lock files. Concurrent callers wait up to
  `--lock-timeout-ms` and otherwise exit with `lock_busy` (exit code `4`).
- Under the lock, `glaze-ctl` re-reads all four files on disk and
  recomputes `state_token` (SHA-256 over all four file fingerprints). If anything changed since
  `expected_state` was captured, the command aborts with `stale_state` before writing anything.
- Existing files that fail validation or belong to a newer Glaze
  schema (`newer_format`, unknown fields, or future `version`) are never overwritten or reset.
- Before mutating any config file, `glaze-ctl` writes a
  pre-image backup record into `<state-dir>\history\<id>.json` atomically. Files are then written
  atomically (`Layout::save_value` for `widgets.json`, `glaze_bars::files::write_atomic` for the
  others). If a file or the undo index cannot be written, Glaze rolls back in reverse order.
  It leaves any concurrent human edit untouched and reports incomplete rollback. The files
  are individually atomic. A watcher may briefly see part of a multi-file change.
- Widget placement checks the final layout, allowing swaps in a single patch. Moving a widget
  onto another one on the same monitor returns `widget_overlap`. New placements on connected
  displays must fit within the reported grid. Placements saved for disconnected displays stay intact.
  New widgets skip instance IDs with retained data. An explicit ID with retained data is rejected.
- Undo history contains the original file contents, including private settings. Keep the
  history directory local and exclude it from shared reports.

## Privacy and security boundaries

- `glaze-ctl` never reads or modifies Windows Credential Manager and
  never reads the contents of widget storage, Studio state, or logs. When adding a widget it
  checks for existing storage paths to avoid attaching a previous widget's data.
- Any path or JSON key containing `token`, `secret`, `password`,
  `passwd`, `apikey`, `api_key`, `authorization`, `bearer`, `cookie`, `credential`, `privatekey`,
  or `private_key` is rejected on mutation (`credential_rejected`, exit `3`) and unconditionally
  redacted (`<redacted:secret>`) on output.
- `glaze-ctl` never changes `privacy`: only the person at the PC chooses what is shared.
- `glaze-ctl` refuses to write custom `desktop_menu` command
  objects, `bars.json` custom module `command`/`args`, `bars.json` click `exec`/`open` objects,
  `/version` fields, or `integrations.json` endpoints/pipes/webhooks/OAuth client IDs/appIds/`t3`
  (`policy_denied`, exit `3`). Existing human-authored values already on disk are preserved
  untouched.
- `inspect` and diff outputs redact private user data (`widgets` instance
  `settings` values, `bars` pinned paths and custom command targets, `config` `index` paths and
  custom menu commands, and `integrations` endpoints/pipes/IDs/webhooks) as `<redacted>` unless
  `--include-private` is explicitly passed. Secret keys and legacy `integrations.t3` stay redacted
  even with `--include-private`.
- Reports identify documents by filename. `--displays` omits hardware device paths.

## Exit codes

| Exit code | Meaning | Example error codes |
| --- | --- | --- |
| `0` | Success | — |
| `1` | CLI usage or input error | `invalid_args`, `unknown_command`, `input_too_large`, `invalid_json`, `missing_expected_state`, `too_many_ops` |
| `2` | Validation or schema error | `validation_failed`, `malformed_document`, `newer_format`, `invalid_instances`, `invalid_pointer`, `instance_limit` |
| `3` | Privacy or safety policy denial | `credential_rejected`, `policy_denied` |
| `4` | Freshness or concurrency conflict | `stale_state`, `diverged_from_history`, `already_undone`, `lock_busy` |
| `5` | I/O, history lookup, or write/rollback error | `io_error`, `write_failed`, `backup_failed`, `not_found` |

## Examples

### 1. Inspect current state, displays, and themes

```powershell
glaze-ctl inspect --effective --displays --themes
```

### 2. Switch theme and customize appearance (preview -> apply)

```powershell
$patch = @'
{
  "summary": "Switch to rain-city with dark liquid look",
  "ops": [
    { "op": "set", "doc": "config", "path": "/theme", "value": "rain-city" },
    { "op": "set", "doc": "config", "path": "/look/style", "value": "liquid" },
    { "op": "set", "doc": "config", "path": "/look/appearance", "value": "dark" },
    { "op": "set", "doc": "config", "path": "/look/windows/accent", "value": null },
    { "op": "set", "doc": "config", "path": "/system/power_mode", "value": "balanced" }
  ]
}
'@

# Preview first (no disk writes)
$preview = $patch | glaze-ctl patch --stdin | ConvertFrom-Json
if (!$preview.ok) { throw $preview.error.message }
$preview.documents

# Apply using the exact state_token from preview
$patch | glaze-ctl patch --apply --expected-state $preview.expected_state --stdin
```

### 3. Multi-display bar override and widget placement

```powershell
$patch = @'
{
  "summary": "Compact top bar on DISPLAY2 and place clock widget",
  "ops": [
    { "op": "set", "doc": "bars", "path": "/overrides/DISPLAY2/top/height", "value": 26 },
    { "op": "widget_add", "widget": "clock", "monitor": "\\\\.\\DISPLAY2", "cell": [0, 0], "size": [6, 4] }
  ]
}
'@

$preview = $patch | glaze-ctl patch --stdin | ConvertFrom-Json
if (!$preview.ok) { throw $preview.error.message }
$preview.documents
$patch | glaze-ctl patch --apply --expected-state $preview.expected_state --stdin
```

### 4. Undo the last patch safely

```powershell
$undoPreview = glaze-ctl undo | ConvertFrom-Json
glaze-ctl undo --id $undoPreview.history_id --apply --expected-state $undoPreview.expected_state
```
