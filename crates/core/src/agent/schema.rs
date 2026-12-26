//! Discoverable `help`, `capabilities`, `schema`, and `examples` JSON payloads for `glaze-ctl`.
//!
//! Enum catalogs are built directly from Glaze's owning crates so documentation stays aligned with
//! real parser behavior.

use serde_json::{Value, json};

use crate::agent::cli::MAX_PATCH_INPUT_BYTES;
use crate::agent::docs::{
    DocId, MAX_DOC_FILE_BYTES, MAX_INTEGRATIONS_BYTES, inspect_widgets_catalog,
};
use crate::agent::patch::{
    EXIT_CONFLICT, EXIT_IO, EXIT_OK, EXIT_POLICY, EXIT_USAGE, EXIT_VALIDATION, MAX_OPS_PER_PATCH,
    MAX_SUMMARY_LEN,
};
use crate::agent::pointer::{MAX_POINTER_DEPTH, MAX_POINTER_SEGMENT_LEN, MAX_VALUE_DEPTH};
use crate::agent::store::{
    DEFAULT_LOCK_TIMEOUT_MS, MAX_HISTORY_ENTRIES, MAX_HISTORY_TOTAL_BYTES, MAX_LOCK_TIMEOUT_MS,
};

pub const CLI_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const SCHEMA_VERSION: u32 = 1;

/// Each built-in bar module: what it shows, and what its text can say and draw.
fn bar_modules() -> Value {
    let about = |about: &glaze_bars::modules::About| {
        let mut entry = json!({ "name": about.name, "shows": about.says });
        if !about.fields.is_empty() {
            entry["format_fields"] = about.fields.iter().map(|(field, _)| *field).collect();
        }
        if about.level.is_some() {
            entry["graph"] = json!(true);
        }
        if !about.quiet.is_empty() {
            entry["quiet_when"] = json!(about.quiet);
        }
        (about.id.to_owned(), entry)
    };
    Value::Object(glaze_bars::modules::MODULES.iter().map(about).collect())
}

/// Concise plain-text usage for `-h` / `--help`.
pub const PLAIN_HELP: &str = "\
glaze-ctl - the Glaze desktop from a terminal, for people and their agents

USAGE:
  glaze-ctl <COMMAND> [ARGS]       (JSON answers; `glaze-ctl <COMMAND> --help` says what one takes)

FOR AGENTS:
  connect [AGENT ...]   Give Glaze to claude, codex, opencode, gemini, cursor or vscode, or put
                        glaze-ctl in every terminal (`terminal`). Alone, says which have it
  disconnect <AGENT>    Take it away again
  mcp                   Serve the commands below over the Model Context Protocol
  claude-status         Claude Code's status line (its `statusLine` setting): lets Glaze show its limits

COMMANDS:
{tools}
SETTINGS FILES, STEP BY STEP (previews first; for scripts):
  help                  Emit the full contract of these as JSON
  capabilities          Emit supported docs, patch ops, catalogs, and safety limits
  schema [DOC]          Emit typed path/value schema (all docs or config|bars|widgets|integrations)
  examples [TOPIC]      Emit runnable JSON examples (theme|appearance|system|displays|widgets|removals|workflow)
  inspect [DOC ...]     Read current config state, state_token, displays, themes, or widget catalog
  validate [DOC ...]    Validate config files with their real owning parsers
  patch                 Preview (default) or apply (--apply --expected-state <TOKEN>) a JSON patch
  history [--limit N]   List bounded undo history metadata
  undo                  Preview (default) or apply (--apply --expected-state <TOKEN>) an undo step

GLOBAL OPTIONS:
  --config-dir <PATH>       Override %APPDATA%\\glaze (isolated state defaults to <PATH>\\.glaze-ctl)
  --state-dir <PATH>        Override %LOCALAPPDATA%\\glaze\\agent-ctl (lock & undo history)
  --compact                 Emit compact single-line JSON
  --lock-timeout-ms <N>     Profile lock wait timeout in ms (default 2000, max 10000)
  -h, --help                Show this help text
";

/// Structured JSON help returned by `glaze-ctl help`.
pub fn help_payload() -> Value {
    json!({
        "name": "glaze-ctl",
        "cli_version": CLI_VERSION,
        "schema_version": SCHEMA_VERSION,
        "summary": "Local-only JSON CLI for inspecting, validating, previewing, applying, and undoing Glaze configuration files.",
        "guarantees": [
            "Local file operations only: no remote listeners, sockets, or background daemons.",
            "No automatic command execution: edits JSON configuration files only; running Glaze processes watch files independently.",
            "Preview by default: `patch` and `undo` do not modify disk unless `--apply` and `--expected-state` are passed.",
            "Fresh-state concurrency checks: `--apply` verifies on-disk hashes under an exclusive profile lock before writing.",
            "Atomic writes with backup and cross-file rollback on error.",
            "Privacy and credential protection: never reads Windows Credential Manager; rejects credential keys and redacts private user data by default."
        ],
        "global_options": [
            { "flag": "--config-dir <PATH>", "description": "Override %APPDATA%\\glaze; isolated state defaults to <PATH>\\.glaze-ctl." },
            { "flag": "--state-dir <PATH>", "description": "Override %LOCALAPPDATA%\\glaze\\agent-ctl for lock and undo history." },
            { "flag": "--compact", "description": "Emit single-line JSON instead of pretty-printed JSON." },
            { "flag": "--lock-timeout-ms <N>", "description": format!("Profile lock wait timeout in ms (default {DEFAULT_LOCK_TIMEOUT_MS}, max {MAX_LOCK_TIMEOUT_MS}).") },
            { "flag": "-h, --help", "description": "Print plain-text usage and exit 0." }
        ],
        "commands": [
            { "name": "help", "usage": "glaze-ctl help", "mutates": false },
            { "name": "capabilities", "usage": "glaze-ctl capabilities", "mutates": false },
            { "name": "schema", "usage": "glaze-ctl schema [config|bars|widgets|integrations]", "mutates": false },
            { "name": "examples", "usage": "glaze-ctl examples [theme|appearance|system|displays|widgets|removals|workflow]", "mutates": false },
            { "name": "inspect", "usage": "glaze-ctl inspect [doc ...] [--effective] [--displays] [--themes] [--widgets-catalog] [--monitor <DEVICE>] [--include-private]", "mutates": false },
            { "name": "validate", "usage": "glaze-ctl validate [doc ...]", "mutates": false },
            { "name": "patch", "usage": "glaze-ctl patch (--json <JSON> | --file <PATH> | --stdin) [--apply] [--expected-state <TOKEN>] [--summary <TEXT>] [--include-private]", "mutates": "only with --apply" },
            { "name": "history", "usage": "glaze-ctl history [--limit <N>]", "mutates": false },
            { "name": "undo", "usage": "glaze-ctl undo [--id <HISTORY_ID>] [--apply] [--expected-state <TOKEN>] [--include-private]", "mutates": "only with --apply" }
        ],
        "exit_codes": {
            "ok": EXIT_OK,
            "usage_or_input_error": EXIT_USAGE,
            "validation_or_schema_error": EXIT_VALIDATION,
            "policy_or_credential_denied": EXIT_POLICY,
            "stale_state_or_lock_conflict": EXIT_CONFLICT,
            "io_or_write_error": EXIT_IO
        }
    })
}

/// Machine-readable capability manifest returned by `glaze-ctl capabilities`.
pub fn capabilities_payload() -> Value {
    let styles: Vec<Value> = glaze_config::look::Style::ALL
        .iter()
        .filter_map(|v| serde_json::to_value(v).ok())
        .collect();
    let presets: Vec<Value> = glaze_bars::presets::Preset::ALL
        .iter()
        .filter_map(|v| serde_json::to_value(v).ok())
        .collect();
    let top_designs: Vec<Value> = glaze_bars::presets::TopDesign::ALL
        .iter()
        .filter_map(|v| serde_json::to_value(v).ok())
        .collect();
    let dock_designs: Vec<Value> = glaze_bars::presets::DockDesign::ALL
        .iter()
        .filter_map(|v| serde_json::to_value(v).ok())
        .collect();
    let native_styles: Vec<Value> = glaze_bars::style::NativeStyle::ALL
        .iter()
        .filter_map(|v| serde_json::to_value(v).ok())
        .collect();
    let builtin_widgets: Vec<String> = inspect_widgets_catalog()
        .into_iter()
        .map(|entry| entry.id)
        .collect();

    json!({
        "cli_version": CLI_VERSION,
        "schema_version": SCHEMA_VERSION,
        "local_only": true,
        "preview_by_default": true,
        "requires_expected_state_on_apply": true,
        "documents": [
            {
                "doc": "config",
                "file": "config.json",
                "owner_parser": "glaze_config::Config::parse",
                "absent_behavior": "uses_defaults",
                "preserves_untouched_fields": true
            },
            {
                "doc": "bars",
                "file": "bars.json",
                "owner_parser": "glaze_bars::BarsConfig::parse",
                "absent_behavior": "uses_defaults",
                "supports_multi_display_overrides": true,
                "preserves_untouched_fields": true
            },
            {
                "doc": "widgets",
                "file": "widgets.json",
                "owner_parser": "glaze_widgets::layout::Layout::parse",
                "absent_behavior": "uses_defaults",
                "layout_version": glaze_widgets::layout::VERSION,
                "preserves_untouched_fields": true
            },
            {
                "doc": "integrations",
                "file": "integrations.json",
                "owner_parser": "glaze_integrations::config::Config::parse",
                "absent_behavior": "uses_defaults",
                "mutation_scope": "safe_boolean_toggles_only",
                "preserves_untouched_fields": true
            }
        ],
        "patch_ops": [
            { "op": "set", "description": "Set a typed JSON value at an RFC 6901 pointer in a document." },
            { "op": "remove", "description": "Remove a key or array element at an RFC 6901 pointer (pruning empty parent objects)." },
            { "op": "widget_add", "description": "Add a widget instance with auto-generated or explicit ID, display, cell, size, settings, and appearance." },
            { "op": "widget_move", "description": "Move, reassign display, and/or resize an existing widget instance by ID." },
            { "op": "widget_remove", "description": "Remove an existing widget instance by ID." },
            { "op": "widget_set_settings", "description": "Merge settings on an existing widget instance (null removes a key)." },
            { "op": "widget_set_appearance", "description": "Patch appearance on a widget instance or top-level widgets layer (null clears a field)." }
        ],
        "limits": {
            "max_patch_input_bytes": MAX_PATCH_INPUT_BYTES,
            "max_doc_file_bytes": MAX_DOC_FILE_BYTES,
            "max_integrations_bytes": MAX_INTEGRATIONS_BYTES,
            "max_ops_per_patch": MAX_OPS_PER_PATCH,
            "max_pointer_depth": MAX_POINTER_DEPTH,
            "max_pointer_segment_len": MAX_POINTER_SEGMENT_LEN,
            "max_value_depth": MAX_VALUE_DEPTH,
            "max_summary_len": MAX_SUMMARY_LEN,
            "max_history_entries": MAX_HISTORY_ENTRIES,
            "max_history_total_bytes": MAX_HISTORY_TOTAL_BYTES,
            "default_lock_timeout_ms": DEFAULT_LOCK_TIMEOUT_MS,
            "max_lock_timeout_ms": MAX_LOCK_TIMEOUT_MS
        },
        "privacy_policy": {
            "credential_manager_access": false,
            "widget_data_access": false,
            "redacts_private_fields_by_default": true,
            "blocks_command_and_webhook_injection": true,
            "blocks_credential_like_keys": true,
            "omits_absolute_user_profile_paths": true,
            "omits_monitor_hardware_edid_paths": true
        },
        "catalogs": {
            "look_styles": styles,
            "look_schemes": ["light", "dark", "auto"],
            "system_power_modes": ["efficiency", "balanced", "performance"],
            "engine_gpu_preferences": ["auto", "integrated", "high-performance"],
            "engine_during_games": ["pause", "keep"],
            "bars_presets": presets,
            "bars_top_designs": top_designs,
            "bars_dock_designs": dock_designs,
            "bars_native_styles": native_styles,
            "bars_color_tokens": glaze_bars::style::COLOR_TOKENS,
            "bars_animation_curves": glaze_bars::style::NAMED_CURVES,
            "builtin_widgets": builtin_widgets
        }
    })
}

/// Typed schema for one document or all managed documents.
pub fn schema_payload(doc: Option<DocId>) -> Value {
    match doc {
        Some(id) => json!({
            "schema_version": SCHEMA_VERSION,
            "doc": id.as_str(),
            "schema": doc_schema(id)
        }),
        None => json!({
            "schema_version": SCHEMA_VERSION,
            "documents": {
                "config": doc_schema(DocId::Config),
                "bars": doc_schema(DocId::Bars),
                "widgets": doc_schema(DocId::Widgets),
                "integrations": doc_schema(DocId::Integrations),
                "studio": doc_schema(DocId::Studio)
            }
        }),
    }
}

fn doc_schema(doc: DocId) -> Value {
    match doc {
        DocId::Config => json!({
            "file": "config.json",
            "unknown_fields": "rejected_by_owner_parser",
            "paths": {
                "/theme": { "type": "string", "description": "Theme ID (e.g. 'aurora', 'rain-city') or folder path." },
                "/display_themes": { "type": "object", "nullable_or_remove": "absent shows /theme on every display", "description": "Another wallpaper on some displays: display name (as in 'capabilities --displays') to theme ID. /theme stays the main display's." },
                "/rotation/every": { "type": "integer", "default": 0, "description": "Minutes a wallpaper stays before the next one. 0 never changes it." },
                "/rotation/from": { "type": "enum", "values": ["favorites", "all"] },
                "/rotation/shuffle": { "type": "boolean", "default": true },
                "/paused": { "type": "boolean", "default": false },
                "/wallpaper_enabled": { "type": "boolean", "default": true, "description": "Run the Glaze wallpaper engine. Off leaves the background to Windows or another app." },
                "/pause_on_battery": { "type": "boolean", "default": true },
                "/pause_on_fullscreen": { "type": "boolean", "default": true },
                "/static_snapshot": { "type": "boolean", "default": true },
                "/classic_context_menu": { "type": "boolean", "default": false, "note": "Requires Explorer restart." },
                "/system/game_mode": { "type": "boolean", "nullable_or_remove": "absent leaves Windows unchanged" },
                "/system/show_extensions": { "type": "boolean", "nullable_or_remove": "absent leaves Windows unchanged" },
                "/system/show_hidden": { "type": "boolean", "nullable_or_remove": "absent leaves Windows unchanged" },
                "/system/separate_process": { "type": "boolean", "nullable_or_remove": "absent leaves Windows unchanged" },
                "/system/power_mode": { "type": "enum", "values": ["efficiency", "balanced", "performance"] },
                "/system/game_activity": { "type": "boolean", "default": true },
                "/system/foreground_first": { "type": "boolean", "default": true, "description": "While the processor is full, the app in front goes first and busy background programs wait. Games and Windows' own programs are never touched." },
                "/system/foreground_first_exempt": { "type": "array", "items": "program name, e.g. 'handbrake.exe'", "description": "Programs that never wait, with everything they start." },
                "/engine/gpu": { "type": "enum", "values": ["auto", "integrated", "high-performance"] },
                "/engine/idle_fps": { "type": "integer|null", "range": [5, 60], "note": "Additional limit after 60 seconds without input." },
                "/engine/fps": { "type": "integer|null", "range": [1, 360] },
                "/engine/during_games": { "type": "enum", "values": ["pause", "keep"] },
                "/engine/wallpapers/<theme_id>/gpu": { "type": "enum", "values": ["auto", "integrated", "high-performance"] },
                "/engine/wallpapers/<theme_id>/fps": { "type": "integer", "range": [1, 360] },
                "/look/style": { "type": "enum", "values": ["liquid", "oneui", "solid", "fluent", "mono"] },
                "/look/appearance": { "type": "enum", "values": ["light", "dark", "auto"] },
                "/look/accent": { "type": "paint", "format": "'auto' or '#rrggbb'" },
                "/look/material/clarity": { "type": "number", "range": [0.0, 1.0] },
                "/look/material/blur": { "type": "number", "range": [0.0, 32.0] },
                "/look/material/refraction": { "type": "number", "range": [0.0, 1.0] },
                "/look/material/highlight": { "type": "number", "range": [0.0, 1.0] },
                "/look/material/tint": { "type": "paint", "format": "'auto' or '#rrggbb'" },
                "/look/text/font": { "type": "string" },
                "/look/text/size": { "type": "number", "range": [0.5, 2.0] },
                "/look/text/shadow": { "type": "boolean" },
                "/look/text/tone": { "type": "enum", "values": ["auto", "light", "dark"] },
                "/look/text/icons": { "type": "enum", "values": ["lucide", "fluent"] },
                "/look/text/icon_pack": { "type": "string" },
                "/look/shape/corners": { "type": "number", "range": [0.0, 48.0] },
                "/look/shape/edge": { "type": "boolean" },
                "/look/bars": { "type": "object", "fields": ["style", "material"] },
                "/look/widgets": { "type": "object", "fields": ["style", "material"] },
                "/look/menus": { "type": "object", "fields": ["style", "material"] },
                "/look/windows": {
                    "type": "tri_state_object",
                    "tri_state_semantics": "remove = follow wallpaper theme; set to null = keep Windows setting ('as is'); set to value = override",
                    "fields": {
                        "accent": "'auto' | '#rrggbb' | null",
                        "border": "'auto' | '#rrggbb' | null",
                        "caption": "'#rrggbb' | null",
                        "caption_text": "'#rrggbb' | null",
                        "corners": "'default' | 'round' | 'small' | 'square' | null",
                        "backdrop": "'auto' | 'none' | 'mica' | 'acrylic' | 'tabbed' | null",
                        "accent_on_taskbar": "boolean | null",
                        "accent_on_title_bars": "boolean | null",
                        "apps": "'match' | 'light' | 'dark' | 'as-is'",
                        "cursors": "string | null"
                    }
                },
                "/desktop_menu/enabled": { "type": "boolean", "default": true },
                "/desktop_menu/items": {
                    "type": "array<builtin_string>",
                    "allowed_builtins": ["separator", "view", "sort", "refresh", "new", "paste", "wallpaper", "widgets", "add-widget", "studio", "display", "personalize", "terminal", "more"],
                    "policy": "custom command objects are rejected by glaze-ctl (existing entries preserved)"
                },
                "/time/hours": { "type": "enum", "values": ["auto", "12", "24"], "default": "auto" },
                "/time/hijri": { "type": "enum", "values": ["off", "beside", "primary"], "default": "off" },
                "/time/hijri_method": { "type": "enum", "values": ["umm-al-qura", "civil"], "default": "umm-al-qura" },
                "/time/hijri_offset": { "type": "integer", "range": [-2, 2], "default": 0 },
                "/time/first_day": { "type": "enum", "values": ["auto", "saturday", "sunday", "monday"], "default": "auto" },
                "/time/week_numbers": { "type": "boolean", "default": false },
                "/capture/shortcuts": { "type": "boolean", "default": false },
                "/capture/copy": { "type": "boolean", "default": true },
                "/capture/save": { "type": "boolean", "default": true },
                "/capture/folder": { "type": "string" },
                "/capture/cursor": { "type": "boolean", "default": false },
                "/capture/markup": { "type": "boolean", "default": false },
                "/capture/reader": { "type": "boolean", "default": true },
                "/capture/recording/sound": { "type": "boolean", "default": true },
                "/capture/recording/mic": { "type": "boolean", "default": false },
                "/capture/recording/pointer": { "type": "boolean", "default": true },
                "/capture/recording/gif": { "type": "boolean", "default": false },
                "/dictation/shortcut": { "type": "boolean", "default": false },
                "/dictation/model": { "type": "enum", "values": ["quick", "accurate", "languages"], "nullable_or_remove": "absent is accurate with an Arabic keyboard on a fast PC, else quick" },
                "/dictation/language": { "type": "string", "nullable_or_remove": "absent hears the language each time" },
                "/dictation/tidy": { "type": "boolean", "default": true, "note": "written as if typed: no um, repeats or what was taken back; spoken new lines, lists, numbers" },
                "/dictation/pause": { "type": "integer", "values": [0, 3, 5, 10, 30], "default": 5, "note": "seconds of silence that end it without the keys held; 0 never" },
                "/dictation/words": { "type": "string", "nullable_or_remove": true, "note": "the person's spellings, one on each line: Glaze, or cloud code = Claude Code" },
                "/fun/booby_mode": { "type": "boolean", "default": false },
                "/fun/booby_sound": { "type": "boolean", "default": true },
                "/replace/tasks": { "type": "boolean", "default": false },
                "/replace/settings": { "type": "boolean", "default": false },
                "/replace/search": { "type": "boolean", "default": false },
                "/replace/notes": { "type": "boolean", "default": false },
                "/replace/photos": { "type": "boolean", "default": false },
                "/replace/media": { "type": "boolean", "default": false },
                "/replace/calculator": { "type": "boolean", "default": false },
                "/replace/clock": { "type": "boolean", "default": false },
                "/replace/switcher": { "type": "boolean", "default": false, "note": "Alt+Tab" },
                "/arrange/keys": { "type": "boolean", "default": false, "note": "Win and an arrow: a frame shows where the window goes." },
                "/arrange/drag": { "type": "boolean", "default": false, "note": "Win and the mouse move and resize windows." },
                "/arrange/gap": { "type": "integer", "range": [0, 48], "default": 0, "note": "Room around placed windows, in px." },
                "/arrange/zones": { "type": "array", "note": "[left, top, width, height] each, in fractions of the screen; a window dragged with Shift drops into one." },
                "/tiling/style": { "type": "enum", "values": ["off", "share", "scroll"], "default": "off", "note": "Windows arrange themselves: all share the screen, or keep their size in a row that goes on beside it. Set /arrange/gap to 8 with it." },
                "/tiling/default_width": { "type": "number", "range": [0.05, 1], "default": 0.5, "note": "In a row: the part of the screen a new window gets." },
                "/tiling/preset_widths": { "type": "array", "default": [0.333, 0.5, 0.667], "note": "The parts Win+Z goes through." },
                "/tiling/center_focused_column": { "type": "enum", "values": ["never", "always", "on-overflow"], "default": "never" },
                "/tiling/float": { "type": "array", "note": "Files of programs that are left where they are, such as spotify.exe." },
                "/tiling/keybindings": { "type": "array", "note": "All keys, if not the usual ones: {key: virtual key, ctrl, shift, alt, command: {action, direction}}. The Windows key is implied. See docs/tiling.md." },
                "/replace/volume": { "type": "boolean", "default": false, "note": "The volume keys, and Win+Space for the keyboard's language" },
                "/experimental/files_default": { "type": "boolean", "default": false },
                "/experimental/file_index": { "type": "boolean", "default": false },
                "/experimental/app_styler": { "type": "boolean", "default": false },
                "/experimental/without_explorer": { "type": "boolean", "default": false, "note": "From the next sign-in." }
            }
        }),
        DocId::Bars => json!({
            "file": "bars.json",
            "unknown_fields": "rejected_by_owner_parser",
            "protected_paths": ["/version", "/modules/*/command", "/modules/*/args", "/modules/*/click/* (exec/open objects)"],
            "paths": {
                "/preset": { "type": "enum", "values": glaze_bars::presets::Preset::ALL },
                "/taskbar/mode": { "type": "enum", "values": ["keep", "autohide", "hide"] },
                "/taskbar/alignment": { "type": "enum", "values": ["left", "center"] },
                "/performance": { "type": "enum", "values": ["auto", "on", "off"] },
                "/icons": { "type": "string", "description": "Icon pack folder name (1..64 safe chars)." },
                "/top/design": { "type": "enum", "values": glaze_bars::presets::TopDesign::ALL },
                "/top/enabled": { "type": "boolean" },
                "/top/monitors": { "type": "'all' | 'primary' | string[]", "description": "Display names like '\\\\.\\DISPLAY2'." },
                "/top/layout": { "type": "enum", "values": ["strip", "floating", "islands"] },
                "/top/position": { "type": "enum", "values": ["top", "bottom"] },
                "/top/hide_when_maximized": { "type": "boolean" },
                "/top/autohide": { "type": "boolean", "description": "Slide away until the pointer reaches the edge." },
                "/top/reserve": { "type": "boolean", "description": "Keep windows clear of the bar; also /dock/reserve." },
                "/top/maximized": { "type": "enum", "values": ["solid", "glass", "transparent", "blend", null], "description": "Its look while a window fills the display; also /dock/maximized. blend takes the window's color beside the bar." },
                "/top/align": { "type": "enum", "values": ["start", "center", "end"], "description": "Where a bar narrower than its display sits." },
                "/top/click/<trigger>": { "type": "action", "triggers": ["left", "double", "middle", "right", "wheelUp", "wheelDown"], "description": "On the empty parts of the bar; also /dock/click." },
                "/top/height": { "type": "number", "range": [20.0, 80.0] },
                "/top/margin": { "type": "number", "range": [0.0, 64.0] },
                "/top/padding": { "type": "number", "range": [0.0, 48.0] },
                "/top/spacing": { "type": "number", "range": [0.0, 32.0] },
                "/top/width": { "type": "'full' | 'auto' | number(120..8192) | '10%'..'100%'" },
                "/top/icon": { "type": "number", "range": [10.0, 32.0] },
                "/top/left": { "type": "array<module_ref>" },
                "/top/center": { "type": "array<module_ref>" },
                "/top/right": { "type": "array<module_ref>" },
                "/top/clock/seconds": { "type": "boolean" },
                "/top/clock/format": { "type": "string", "max_len": 64 },
                "/dock/design": { "type": "enum", "values": glaze_bars::presets::DockDesign::ALL },
                "/dock/enabled": { "type": "boolean" },
                "/dock/monitors": { "type": "'all' | 'primary' | string[]" },
                "/dock/style": { "type": "enum", "values": ["floating", "taskbar"] },
                "/dock/position": { "type": "enum", "values": ["bottom", "top", "left", "right"] },
                "/dock/size": { "type": "number", "range": [16.0, 128.0] },
                "/dock/autohide": { "type": "boolean" },
                "/dock/hide_when_maximized": { "type": "boolean" },
                "/dock/magnify": { "type": "boolean | { enabled, scale(1..3), range(1..8) }" },
                "/dock/running": { "type": "boolean | 'monitor'" },
                "/dock/indicator": { "type": "enum", "values": ["dot", "dots", "bar", "line", "pill", "tile", "glow", "none"] },
                "/dock/app_click": { "type": "enum", "values": ["minimize", "cycle", "previews", "keep"], "description": "A click on the app that is already in front." },
                "/dock/app_middle": { "type": "enum", "values": ["new", "close", "none"] },
                "/dock/app_wheel": { "type": "enum", "values": ["windows", "volume", "none"], "description": "The wheel over an app: its windows in turn, or its volume." },
                "/dock/folders": { "type": "enum", "values": ["grid", "list", "open"], "description": "A click on a folder kept on the dock: its newest things as pictures or as a list, or its window." },
                "/dock/app_icons": { "type": "enum", "values": ["color", "gray", "mono"] },
                "/dock/dim": { "type": "boolean", "description": "Fade the apps that aren't in front." },
                "/dock/extras": { "type": "array<'desktop'|'trash'>" },
                "/dock/align": { "type": "enum", "values": ["start", "center"] },
                "/dock/islands": { "type": "boolean" },
                "/modules/<id>": {
                    "type": "object",
                    "ids": bar_modules(),
                    "custom": "custom:<id> with text and/or icon is a button; with command it shows a program's output",
                    "fields": {
                        "show": ["icon", "text", "both"],
                        "format": "its text, with {field} for the module's fields",
                        "tooltip": "the same, when pointed at",
                        "graph": ["line", "bars", "ring", "level"],
                        "max": "longest text, 40..600",
                        "quiet": "boolean: only show it when it has something to say",
                        "warn": "0..100, where it turns orange",
                        "alert": "0..100, where it turns red",
                        "drive": "disk: a letter",
                        "place": "weather: a city",
                        "units": ["metric", "imperial"],
                        "icon": "an icon's name, an emoji or a picture file",
                        "icons": glaze_bars::modules::ICONS,
                        "text": "a button's text",
                        "click": "{ left, double, middle, right, wheelUp, wheelDown }: a built-in action's name, { open }, or { run } with a launcher command"
                    }
                },
                "/appearance": { "type": "glaze_theme::Appearance", "fields": ["surface", "tint", "opacity", "blur", "radius", "border", "text", "accent", "font", "scale", "shadow"] },
                "/look": { "type": "glaze_bars::style::Look", "note": "Shared look; also valid under /top/look and /dock/look." },
                "/animation": { "type": "glaze_bars::style::Motion", "note": "Shared motion; also valid under /top/animation and /dock/animation." },
                "/launcher": { "type": "object", "fields": ["winKey", "layout", "files", "pinned", "snippets ([{name, text, short?}]; short unfolds into text while typing anywhere, e.g. ';addr'; {date}, {time}, {clipboard} and {cursor} work in text)"] },
                "/tray": { "type": "object", "fields": ["host", "pinned"] },
                "/calendar": { "type": "object", "fields": ["zones (max 4)", "firstDay ('monday'|'sunday'|'saturday')"] },
                "/overrides/<monitor_key>": {
                    "type": "partial_bars_object",
                    "monitor_keys": "'primary', 'secondary', or device name like 'DISPLAY2'",
                    "disallowed_in_overrides": ["version", "taskbar", "overrides", "vars", "icons", "dock.pinned"]
                }
            }
        }),
        DocId::Widgets => json!({
            "file": "widgets.json",
            "layout_version": glaze_widgets::layout::VERSION,
            "unknown_fields": "rejected_by_owner_parser",
            "protected_paths": ["/version", "credential-like keys inside instances[*].settings"],
            "recommended_ops": ["widget_add", "widget_move", "widget_remove", "widget_set_settings", "widget_set_appearance"],
            "paths": {
                "/grid/cell": { "type": "number", "range": "0 (icon grid) or 16..1024" },
                "/grid/gap": { "type": "number", "range": [0.0, 256.0] },
                "/grid/margin": { "type": "number", "range": [0.0, 1024.0] },
                "/overlay": { "type": "boolean", "default": true },
                "/appearance": {
                    "type": "glaze_theme::Appearance",
                    "fields": {
                        "surface": "'none' | 'glass' | 'solid'",
                        "tint": "'#rrggbb'",
                        "opacity": "0.0..=1.0",
                        "blur": "0.0..=64.0",
                        "radius": "0.0..=48.0",
                        "border": "boolean",
                        "text": "'light' | 'dark'",
                        "accent": "'auto' | '#rrggbb'",
                        "font": "string",
                        "scale": "0.5..=2.0",
                        "shadow": "boolean",
                        "style": "'minimal' | 'depth' | 'neon' | 'paper' | 'aero' | 'liquid'"
                    }
                },
                "/instances": {
                    "type": "array<Instance>",
                    "item_fields": {
                        "instance": "lowercase [a-z0-9-] unique id (max 64 chars)",
                        "widget": "lowercase [a-z0-9-] widget id (max 64 chars)",
                        "monitor": "display device name, e.g. '\\\\.\\DISPLAY1'",
                        "cell": "[col, row] non-negative integers",
                        "size": "[cols, rows] integers >= [1, 1]",
                        "settings": "object (redacted by default on inspect; no secret keys)",
                        "appearance": "glaze_theme::Appearance"
                    }
                }
            }
        }),
        DocId::Integrations => json!({
            "file": "integrations.json",
            "unknown_fields": "rejected_by_owner_parser",
            "mutation_policy": "Only safe boolean preference toggles are writable; credentials, webhooks, named pipes, endpoints, OAuth client IDs, appIds, and retired /t3 are protected (and preserved if already present).",
            "writable_paths": {
                "/notifications/enabled": { "type": "boolean", "default": false },
                "/notifications/showText": { "type": "boolean", "default": true },
                "/notifications/discordPreviews": { "type": "boolean", "default": false },
                "/media/enabled": { "type": "boolean", "default": true },
                "/launcher/enabled": { "type": "boolean", "default": true },
                "/calendar/enabled": { "type": "boolean", "default": true },
                "/calendar/windows": { "type": "boolean", "default": true },
                "/discord/enabled": { "type": "boolean", "default": false },
                "/discord/rpc": { "type": "boolean", "default": false },
                "/discord/voiceControls": { "type": "boolean", "default": false }
            }
        }),
        DocId::Studio => json!({
            "file": "studio.json",
            "mutation_policy": "Studio's own file. Only the path below is writable; nothing in it can be read.",
            "writable_paths": {
                "/replace/file_dialogs": { "type": "boolean", "default": false, "description": "Glaze's open and save windows in place of Windows' in other programs." }
            }
        }),
    }
}

/// Runnable examples grouped by topic.
pub fn examples_payload(topic: Option<&str>) -> Result<Value, String> {
    let all = json!({
        "theme": {
            "description": "Switch the active wallpaper theme via config.json.",
            "command": "glaze-ctl patch --file theme-patch.json",
            "patch": {
                "summary": "Switch wallpaper theme to rain-city",
                "ops": [
                    { "op": "set", "doc": "config", "path": "/theme", "value": "rain-city" }
                ]
            }
        },
        "appearance": {
            "description": "Customize global look, material clarity/blur, and Windows styling layer.",
            "patch": {
                "summary": "Use liquid dark look with subtle blur",
                "ops": [
                    { "op": "set", "doc": "config", "path": "/look/style", "value": "liquid" },
                    { "op": "set", "doc": "config", "path": "/look/appearance", "value": "dark" },
                    { "op": "set", "doc": "config", "path": "/look/material/clarity", "value": 0.75 },
                    { "op": "set", "doc": "config", "path": "/look/material/blur", "value": 14.0 },
                    { "op": "set", "doc": "config", "path": "/look/windows/corners", "value": "round" },
                    { "op": "set", "doc": "config", "path": "/look/windows/accent", "value": null }
                ]
            }
        },
        "system": {
            "description": "Set reversible per-user Windows preferences in config.json.",
            "patch": {
                "summary": "Enable file extensions and balanced power mode",
                "ops": [
                    { "op": "set", "doc": "config", "path": "/system/show_extensions", "value": true },
                    { "op": "set", "doc": "config", "path": "/system/power_mode", "value": "balanced" },
                    { "op": "set", "doc": "config", "path": "/pause_on_fullscreen", "value": true }
                ]
            }
        },
        "displays": {
            "description": "Configure bars across multiple displays with per-monitor overrides.",
            "patch": {
                "summary": "Show dock on all displays and compact top bar on DISPLAY2",
                "ops": [
                    { "op": "set", "doc": "bars", "path": "/dock/enabled", "value": true },
                    { "op": "set", "doc": "bars", "path": "/dock/monitors", "value": "all" },
                    { "op": "set", "doc": "bars", "path": "/overrides/DISPLAY2/top/height", "value": 26 },
                    { "op": "set", "doc": "bars", "path": "/overrides/DISPLAY2/dock/hide_when_maximized", "value": true }
                ]
            }
        },
        "widgets": {
            "description": "Add, move/resize, style, and remove widgets on specific displays.",
            "patch": {
                "summary": "Place clock widget on DISPLAY1 and weather widget on DISPLAY2",
                "ops": [
                    {
                        "op": "widget_add",
                        "widget": "clock",
                        "monitor": "\\\\.\\DISPLAY1",
                        "cell": [0, 0],
                        "size": [6, 4],
                        "appearance": { "surface": "glass", "opacity": 0.55 }
                    },
                    {
                        "op": "widget_add",
                        "widget": "weather",
                        "monitor": "\\\\.\\DISPLAY2",
                        "cell": [0, 0],
                        "size": [6, 4]
                    }
                ]
            }
        },
        "removals": {
            "description": "Remove fields to inherit defaults or theme layers (distinct from explicit null in look.windows).",
            "patch": {
                "summary": "Reset custom look accent and remove DISPLAY2 bar override",
                "ops": [
                    { "op": "remove", "doc": "config", "path": "/look/accent" },
                    { "op": "remove", "doc": "config", "path": "/system/power_mode" },
                    { "op": "remove", "doc": "bars", "path": "/overrides/DISPLAY2" }
                ]
            }
        },
        "workflow": {
            "description": "End-to-end preview, apply with fresh expected_state, and undo workflow.",
            "steps": [
                "glaze-ctl inspect --effective --displays --themes",
                "glaze-ctl patch --json '{\"summary\":\"Switch theme\",\"ops\":[{\"op\":\"set\",\"doc\":\"config\",\"path\":\"/theme\",\"value\":\"aurora\"}]}'",
                "glaze-ctl patch --apply --expected-state <STATE_TOKEN_FROM_PREVIEW> --json '{\"summary\":\"Switch theme\",\"ops\":[{\"op\":\"set\",\"doc\":\"config\",\"path\":\"/theme\",\"value\":\"aurora\"}]}'",
                "glaze-ctl undo",
                "glaze-ctl undo --apply --expected-state <STATE_TOKEN_AFTER_APPLY>"
            ]
        }
    });

    match topic {
        None => Ok(json!({ "examples": all })),
        Some(name) => match all.get(name) {
            Some(entry) => Ok(json!({ "topic": name, "example": entry })),
            None => Err(format!(
                "unknown examples topic {name:?}; expected one of: theme, appearance, system, displays, widgets, removals, workflow"
            )),
        },
    }
}
