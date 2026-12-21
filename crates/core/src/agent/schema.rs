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

/// Concise plain-text usage for `-h` / `--help`.
pub const PLAIN_HELP: &str = "\
glaze-ctl - local JSON control CLI for Glaze desktop configuration

USAGE:
  glaze-ctl [GLOBAL OPTIONS] <COMMAND> [ARGS]

COMMANDS:
  help                  Emit full CLI contract as JSON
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

SAFE WORKFLOW:
  1. glaze-ctl inspect --effective --displays --themes
  2. glaze-ctl patch --file patch.json                (preview by default; writes nothing)
  3. glaze-ctl patch --apply --expected-state <TOKEN> --file patch.json
  4. glaze-ctl undo --apply --expected-state <TOKEN>  (reverts last patch safely)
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
                "integrations": doc_schema(DocId::Integrations)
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
                "/paused": { "type": "boolean", "default": false },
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
                "/engine/gpu": { "type": "enum", "values": ["auto", "integrated", "high-performance"] },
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
                "/experimental/files_default": { "type": "boolean", "default": false },
                "/experimental/file_index": { "type": "boolean", "default": false },
                "/experimental/app_styler": { "type": "boolean", "default": false }
            }
        }),
        DocId::Bars => json!({
            "file": "bars.json",
            "unknown_fields": "rejected_by_owner_parser",
            "protected_paths": ["/version", "/modules/*/command", "/modules/*/args", "/modules/*/click/* (exec/open objects)"],
            "paths": {
                "/preset": { "type": "enum", "values": ["monochrome", "macos", "windows11", "windows10", "chromeos", "islands", "neon-glass", "floating", "pill", "edge"] },
                "/taskbar/mode": { "type": "enum", "values": ["keep", "autohide", "hide"] },
                "/taskbar/alignment": { "type": "enum", "values": ["left", "center"] },
                "/performance": { "type": "enum", "values": ["auto", "on", "off"] },
                "/icons": { "type": "string", "description": "Icon pack folder name (1..64 safe chars)." },
                "/top/design": { "type": "enum", "values": ["monochrome", "macos", "fluent", "capsule", "minimal", "islands", "neon", "floating"] },
                "/top/enabled": { "type": "boolean" },
                "/top/monitors": { "type": "'all' | 'primary' | string[]", "description": "Display names like '\\\\.\\DISPLAY2'." },
                "/top/layout": { "type": "enum", "values": ["strip", "floating", "islands"] },
                "/top/position": { "type": "enum", "values": ["top", "bottom"] },
                "/top/hide_when_maximized": { "type": "boolean" },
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
                "/dock/design": { "type": "enum", "values": ["monochrome", "macos", "windows11", "windows10", "chromeos", "fluent", "islands", "neon", "floating", "minimal", "edge"] },
                "/dock/enabled": { "type": "boolean" },
                "/dock/monitors": { "type": "'all' | 'primary' | string[]" },
                "/dock/style": { "type": "enum", "values": ["floating", "taskbar"] },
                "/dock/position": { "type": "enum", "values": ["bottom", "top", "left", "right"] },
                "/dock/size": { "type": "number", "range": [16.0, 128.0] },
                "/dock/autohide": { "type": "boolean" },
                "/dock/hide_when_maximized": { "type": "boolean" },
                "/dock/magnify": { "type": "boolean | { enabled, scale(1..3), range(1..8) }" },
                "/dock/running": { "type": "boolean | 'monitor'" },
                "/dock/indicator": { "type": "enum", "values": ["dot", "bar", "glow", "pill", "none"] },
                "/dock/extras": { "type": "array<'desktop'|'trash'>" },
                "/dock/align": { "type": "enum", "values": ["start", "center"] },
                "/dock/islands": { "type": "boolean" },
                "/appearance": { "type": "glaze_theme::Appearance", "fields": ["surface", "tint", "opacity", "blur", "radius", "border", "text", "accent", "font", "scale", "shadow"] },
                "/look": { "type": "glaze_bars::style::Look", "note": "Shared look; also valid under /top/look and /dock/look." },
                "/animation": { "type": "glaze_bars::style::Motion", "note": "Shared motion; also valid under /top/animation and /dock/animation." },
                "/launcher": { "type": "object", "fields": ["winKey", "layout", "files", "pinned"] },
                "/tray": { "type": "object", "fields": ["host", "pinned"] },
                "/calendar": { "type": "object", "fields": ["zones (max 4)", "firstDay ('monday'|'sunday'|'saturday')"] },
                "/audio": { "type": "object", "fields": ["switchOutput"] },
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
