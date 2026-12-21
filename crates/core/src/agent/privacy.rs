//! Privacy redaction and mutation safety policy for `glaze-ctl`.
//!
//! Goals:
//! - Never read Windows Credential Manager or store/accept credential fields.
//! - Reject agent mutations that inject arbitrary executables, custom commands, webhooks, or
//!   named pipes while preserving any human-authored entries already on disk.
//! - Redact local/private user data in `inspect`, `patch`, and `undo` outputs by default; secrets
//!   and retired legacy integration sections remain redacted unconditionally.

use serde_json::{Map, Value};

use crate::agent::docs::DocId;
use crate::agent::pointer::format_pointer;

/// Replacement marker emitted for redacted output values.
pub const REDACTED: &str = "<redacted>";
/// Replacement marker emitted for unconditionally redacted secrets or retired legacy data.
pub const REDACTED_SECRET: &str = "<redacted:secret>";

/// Key substrings treated as credentials/secrets anywhere in configuration or widget settings.
const SECRET_KEY_PARTS: &[&str] = &[
    "token",
    "secret",
    "password",
    "passwd",
    "apikey",
    "api_key",
    "authorization",
    "bearer",
    "cookie",
    "credential",
    "privatekey",
    "private_key",
];

/// Policy violation encountered while validating a patch operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyError {
    pub code: &'static str,
    pub message: String,
}

impl PolicyError {
    fn credential(msg: impl Into<String>) -> Self {
        Self {
            code: "credential_rejected",
            message: msg.into(),
        }
    }

    fn denied(msg: impl Into<String>) -> Self {
        Self {
            code: "policy_denied",
            message: msg.into(),
        }
    }
}

/// Returns true if a JSON key name looks like a credential or secret container.
pub fn is_secret_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    SECRET_KEY_PARTS.iter().any(|part| lower.contains(part))
}

/// Recursively checks an incoming patch value for secret-like object keys.
pub fn reject_secret_keys_in_value(value: &Value, context_path: &str) -> Result<(), PolicyError> {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                if is_secret_key(k) {
                    return Err(PolicyError::credential(format!(
                        "refusing credential-like field {k:?} under {context_path}; credentials belong in Windows Credential Manager, not JSON config"
                    )));
                }
                reject_secret_keys_in_value(v, context_path)?;
            }
        }
        Value::Array(items) => {
            for item in items {
                reject_secret_keys_in_value(item, context_path)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Checks whether a `set` or `remove` operation on `doc` at `tokens` is allowed by safety policy.
pub fn check_pointer_mutation(
    doc: DocId,
    tokens: &[String],
    value: Option<&Value>,
) -> Result<(), PolicyError> {
    let path = format_pointer(tokens);
    for seg in tokens {
        if is_secret_key(seg) {
            return Err(PolicyError::credential(format!(
                "refusing credential-like path {path}; credentials belong in Windows Credential Manager"
            )));
        }
    }
    if let Some(val) = value {
        reject_secret_keys_in_value(val, &path)?;
    }

    match doc {
        DocId::Config => check_config_mutation(tokens, value),
        DocId::Bars => check_bars_mutation(tokens, value),
        DocId::Widgets => check_widgets_mutation(tokens, value),
        DocId::Integrations => check_integrations_mutation(tokens),
    }
}

fn check_config_mutation(tokens: &[String], value: Option<&Value>) -> Result<(), PolicyError> {
    let head = tokens.first().map(String::as_str).unwrap_or("");
    if head == "desktop_menu" {
        if tokens.len() == 1 {
            if let Some(val) = value
                && contains_custom_desktop_menu_command(val.get("items"))
            {
                return Err(PolicyError::denied(
                    "desktop_menu custom command entries cannot be added or modified by glaze-ctl; use built-in menu item names only",
                ));
            }
        } else if tokens.get(1).map(String::as_str) == Some("items")
            && let Some(val) = value
        {
            let is_custom = if tokens.len() == 2 {
                contains_custom_desktop_menu_command(Some(val))
            } else {
                val.is_object()
                    || matches!(
                        tokens.get(3).map(String::as_str),
                        Some("command" | "args" | "label")
                    )
            };
            if is_custom {
                return Err(PolicyError::denied(
                    "desktop_menu custom command entries cannot be added or modified by glaze-ctl; use built-in menu item names only",
                ));
            }
        }
    }
    Ok(())
}

fn contains_custom_desktop_menu_command(items: Option<&Value>) -> bool {
    items
        .and_then(Value::as_array)
        .is_some_and(|list| list.iter().any(Value::is_object))
}

fn check_bars_mutation(tokens: &[String], value: Option<&Value>) -> Result<(), PolicyError> {
    let head = tokens.first().map(String::as_str).unwrap_or("");
    if head == "version" {
        return Err(PolicyError::denied(
            "bars.json /version is managed by Glaze and cannot be edited directly",
        ));
    }
    // Check both top-level and per-display override subtrees (`/overrides/<display>/...`).
    let effective = if head == "overrides" && tokens.len() >= 3 {
        &tokens[2..]
    } else if head == "overrides" && tokens.len() == 2 {
        if let Some(val) = value
            && let Some(modules) = val.get("modules")
        {
            check_bars_modules_object(modules)?;
        }
        return Ok(());
    } else if head == "overrides" && tokens.len() == 1 {
        if let Some(map) = value.and_then(Value::as_object) {
            for layer in map.values() {
                if let Some(modules) = layer.get("modules") {
                    check_bars_modules_object(modules)?;
                }
            }
        }
        return Ok(());
    } else {
        tokens
    };

    if effective.first().map(String::as_str) == Some("modules") {
        match effective.len() {
            1 => {
                if let Some(val) = value {
                    check_bars_modules_object(val)?;
                }
            }
            2 => {
                if let Some(val) = value {
                    check_bars_module_entry(val)?;
                }
            }
            _ => {
                let field = effective[2].as_str();
                if matches!(field, "command" | "args") {
                    return Err(PolicyError::denied(
                        "bars.json custom module command/args cannot be edited by glaze-ctl",
                    ));
                }
                if field == "click"
                    && let Some(val) = value
                {
                    if effective.len() == 3 {
                        check_bars_click_map(val)?;
                    } else if effective.len() == 4 {
                        check_bars_click_action(val)?;
                    } else {
                        return Err(PolicyError::denied(
                            "bars.json click exec/open targets cannot be edited by glaze-ctl; use built-in action names only",
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

fn check_bars_modules_object(modules: &Value) -> Result<(), PolicyError> {
    if let Some(map) = modules.as_object() {
        for entry in map.values() {
            check_bars_module_entry(entry)?;
        }
    }
    Ok(())
}

fn check_bars_module_entry(entry: &Value) -> Result<(), PolicyError> {
    let Some(map) = entry.as_object() else {
        return Ok(());
    };
    if map.contains_key("command") || map.contains_key("args") {
        return Err(PolicyError::denied(
            "bars.json custom module command/args cannot be edited by glaze-ctl",
        ));
    }
    if let Some(click) = map.get("click") {
        check_bars_click_map(click)?;
    }
    Ok(())
}

fn check_bars_click_map(click: &Value) -> Result<(), PolicyError> {
    if let Some(map) = click.as_object() {
        for action in map.values() {
            check_bars_click_action(action)?;
        }
    }
    Ok(())
}

fn check_bars_click_action(action: &Value) -> Result<(), PolicyError> {
    if action.is_object() {
        return Err(PolicyError::denied(
            "bars.json click actions with exec/open objects cannot be edited by glaze-ctl; use built-in action names only",
        ));
    }
    Ok(())
}

fn check_widgets_mutation(tokens: &[String], value: Option<&Value>) -> Result<(), PolicyError> {
    if tokens.first().map(String::as_str) == Some("version") {
        return Err(PolicyError::denied(
            "widgets.json /version is managed by Glaze and cannot be edited directly",
        ));
    }
    if let Some(val) = value {
        reject_secret_keys_in_value(val, &format_pointer(tokens))?;
    }
    Ok(())
}

/// Safe preference paths writable in `integrations.json`.
///
/// Endpoints, pipes, OAuth client IDs, webhooks, AUMID maps, and retired legacy `t3` stay
/// protected from agent mutation (while existing values on disk are preserved untouched).
const ALLOWED_INTEGRATION_PATHS: &[(&str, &str)] = &[
    ("notifications", "enabled"),
    ("notifications", "showText"),
    ("notifications", "discordPreviews"),
    ("media", "enabled"),
    ("launcher", "enabled"),
    ("calendar", "enabled"),
    ("calendar", "windows"),
    ("discord", "enabled"),
    ("discord", "rpc"),
    ("discord", "voiceControls"),
];

fn check_integrations_mutation(tokens: &[String]) -> Result<(), PolicyError> {
    if tokens.first().map(String::as_str) == Some("t3") {
        return Err(PolicyError::denied(
            "integrations.json /t3 is a retired legacy section and cannot be modified by glaze-ctl",
        ));
    }
    if tokens.len() == 2
        && ALLOWED_INTEGRATION_PATHS
            .iter()
            .any(|&(section, key)| section == tokens[0] && key == tokens[1])
    {
        return Ok(());
    }
    Err(PolicyError::denied(format!(
        "integrations.json path {} is protected (only safe boolean preference toggles are writable via glaze-ctl)",
        format_pointer(tokens)
    )))
}

/// Redacts private and secret fields from a document JSON value for stdout output.
///
/// Returns the sanitized JSON value along with the list of JSON pointers that were redacted.
pub fn redact_document(doc: DocId, value: &Value, include_private: bool) -> (Value, Vec<String>) {
    let mut redacted_paths = Vec::new();
    let mut path = Vec::new();
    let out = redact_node(doc, value, include_private, &mut path, &mut redacted_paths);
    redacted_paths.sort();
    redacted_paths.dedup();
    (out, redacted_paths)
}

/// Redacts a leaf value at a specific document path (used for preview/apply/undo diff entries).
pub fn redact_at_path(
    doc: DocId,
    pointer_path: &str,
    value: &Value,
    include_private: bool,
) -> Value {
    let mut tokens: Vec<String> = pointer_path
        .split('/')
        .skip(1)
        .map(|seg| seg.replace("~1", "/").replace("~0", "~"))
        .collect();
    let mut ignored = Vec::new();
    redact_node(doc, value, include_private, &mut tokens, &mut ignored)
}

fn redact_node(
    doc: DocId,
    value: &Value,
    include_private: bool,
    path: &mut Vec<String>,
    redacted: &mut Vec<String>,
) -> Value {
    if let Some(last) = path.last()
        && is_secret_key(last)
    {
        redacted.push(format_pointer(path));
        return Value::String(REDACTED_SECRET.to_owned());
    }
    if is_always_redacted(doc, path) {
        redacted.push(format_pointer(path));
        return Value::String(REDACTED_SECRET.to_owned());
    }
    if !include_private && is_private_path(doc, path) {
        redacted.push(format_pointer(path));
        let preserve_keys = doc == DocId::Widgets
            && path.first().map(String::as_str) == Some("instances")
            && path.get(2).map(String::as_str) == Some("settings");
        return redact_private_summary(value, preserve_keys);
    }

    match value {
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                path.push(k.clone());
                let sanitized = redact_node(doc, v, include_private, path, redacted);
                path.pop();
                out.insert(k.clone(), sanitized);
            }
            Value::Object(out)
        }
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for (i, item) in items.iter().enumerate() {
                path.push(i.to_string());
                let sanitized = redact_node(doc, item, include_private, path, redacted);
                path.pop();
                out.push(sanitized);
            }
            Value::Array(out)
        }
        _ => value.clone(),
    }
}

/// Redacts private values. Preserves setting key names only for widget `settings` maps; maps whose
/// keys can be local file paths (such as `notifications.appIds`) are collapsed to `<redacted>`.
fn redact_private_summary(value: &Value, preserve_keys: bool) -> Value {
    match value {
        Value::Object(map) if preserve_keys => {
            let mut out = Map::new();
            for k in map.keys() {
                let marker = if is_secret_key(k) {
                    REDACTED_SECRET
                } else {
                    REDACTED
                };
                out.insert(k.clone(), Value::String(marker.to_owned()));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|_| Value::String(REDACTED.to_owned()))
                .collect(),
        ),
        _ => Value::String(REDACTED.to_owned()),
    }
}

fn is_always_redacted(doc: DocId, path: &[String]) -> bool {
    doc == DocId::Integrations && path.first().map(String::as_str) == Some("t3")
}

fn is_private_path(doc: DocId, path: &[String]) -> bool {
    let seg = |i: usize| path.get(i).map(String::as_str);
    match doc {
        DocId::Config => {
            (seg(0) == Some("index") && matches!(seg(1), Some("include" | "exclude")))
                || (seg(0) == Some("desktop_menu")
                    && seg(1) == Some("items")
                    && matches!(seg(3), Some("command" | "args")))
        }
        DocId::Bars => {
            // Handle both top-level and `/overrides/<monitor>/...`
            let offset = if seg(0) == Some("overrides") && path.len() >= 3 {
                2
            } else {
                0
            };
            let s0 = seg(offset);
            let s1 = seg(offset + 1);
            let s2 = seg(offset + 2);
            let s3 = seg(offset + 3);
            let s4 = seg(offset + 4);
            (matches!(s0, Some("dock" | "launcher")) && s1 == Some("pinned") && s3 == Some("path"))
                || (s0 == Some("modules") && matches!(s2, Some("command" | "args")))
                || (s0 == Some("modules")
                    && s2 == Some("click")
                    && matches!(s4, Some("exec" | "open")))
                || (s0 == Some("look") && s1 == Some("background") && s2 == Some("path"))
                || (matches!(s0, Some("top" | "dock"))
                    && s1 == Some("look")
                    && s2 == Some("background")
                    && s3 == Some("path"))
        }
        DocId::Widgets => seg(0) == Some("instances") && seg(2) == Some("settings"),
        DocId::Integrations => match (seg(0), seg(1)) {
            (Some("notifications"), Some("appIds")) => true,
            (Some("calendar"), Some("googleClientId" | "microsoftClientId")) => true,
            (Some("discord"), Some("clientId" | "pipe" | "channelIds")) => true,
            (Some("obs"), Some("endpoint")) => true,
            (Some("docker"), Some("pipe" | "containers")) => true,
            (Some("tailscale"), Some("pipe")) => true,
            (Some("grok"), Some("routines")) => {
                matches!(seg(3), Some("url" | "input"))
            }
            _ => false,
        },
    }
}
