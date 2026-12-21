//! RFC 6901 JSON Pointer parsing, bounded raw-JSON editing, and structured diff computation.
//!
//! Editing raw `serde_json::Value` documents preserves untouched keys and avoids materializing
//! omitted defaults, matching Glaze Studio's document editor (`crates/studio/src/docs.rs`).

use anyhow::{Result, bail, ensure};
use serde::Serialize;
use serde_json::{Map, Value};

/// Maximum segments in a JSON Pointer (`/a/b/c...`).
pub const MAX_POINTER_DEPTH: usize = 12;
/// Maximum byte length of one pointer segment.
pub const MAX_POINTER_SEGMENT_LEN: usize = 128;
/// Maximum nesting depth allowed in patch JSON values.
pub const MAX_VALUE_DEPTH: usize = 16;

/// Parses and validates a non-empty RFC 6901 JSON Pointer (`"/..."`).
pub fn parse_pointer(path: &str) -> Result<Vec<String>> {
    ensure!(
        path.starts_with('/'),
        "JSON pointer {path:?} must start with '/'"
    );
    let raw_segments: Vec<&str> = path.split('/').skip(1).collect();
    ensure!(
        !raw_segments.is_empty(),
        "JSON pointer must target a field beneath the document root"
    );
    ensure!(
        raw_segments.len() <= MAX_POINTER_DEPTH,
        "JSON pointer exceeds maximum depth of {MAX_POINTER_DEPTH}"
    );
    let mut tokens = Vec::with_capacity(raw_segments.len());
    for seg in raw_segments {
        ensure!(
            !seg.is_empty(),
            "JSON pointer {path:?} contains an empty segment"
        );
        ensure!(
            seg.len() <= MAX_POINTER_SEGMENT_LEN,
            "JSON pointer segment exceeds {MAX_POINTER_SEGMENT_LEN} bytes"
        );
        let decoded = unescape_token(seg)?;
        ensure!(
            !decoded.chars().any(|c| c.is_control()),
            "JSON pointer segment contains control characters"
        );
        tokens.push(decoded);
    }
    Ok(tokens)
}

/// Escapes one key for RFC 6901 JSON Pointer encoding.
pub fn escape_token(token: &str) -> String {
    token.replace('~', "~0").replace('/', "~1")
}

/// Builds a JSON Pointer string from unescaped segments.
pub fn format_pointer(tokens: &[String]) -> String {
    if tokens.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    for token in tokens {
        out.push('/');
        out.push_str(&escape_token(token));
    }
    out
}

fn unescape_token(segment: &str) -> Result<String> {
    let mut out = String::with_capacity(segment.len());
    let mut chars = segment.chars();
    while let Some(ch) = chars.next() {
        if ch == '~' {
            match chars.next() {
                Some('0') => out.push('~'),
                Some('1') => out.push('/'),
                _ => bail!("invalid JSON pointer escape in segment {segment:?}"),
            }
        } else {
            out.push(ch);
        }
    }
    Ok(out)
}

/// Checks that a JSON value does not exceed [`MAX_VALUE_DEPTH`].
pub fn check_value_depth(value: &Value, depth: usize) -> Result<()> {
    ensure!(
        depth <= MAX_VALUE_DEPTH,
        "JSON value exceeds maximum nesting depth of {MAX_VALUE_DEPTH}"
    );
    match value {
        Value::Array(items) => {
            for item in items {
                check_value_depth(item, depth + 1)?;
            }
        }
        Value::Object(map) => {
            for v in map.values() {
                check_value_depth(v, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Sets a value at `tokens` in `root`, creating intermediate objects as needed.
///
/// Rejects attempting to index past an array's end (except appending at `len` or `"-"` at the
/// leaf) or traversing through a scalar into a child segment.
pub fn set_at(root: &mut Value, tokens: &[String], value: Value) -> Result<()> {
    ensure!(root.is_object(), "document root must be a JSON object");
    set_inner(root, tokens, value)
}

fn set_inner(node: &mut Value, tokens: &[String], value: Value) -> Result<()> {
    let Some((first, rest)) = tokens.split_first() else {
        *node = value;
        return Ok(());
    };
    match node {
        Value::Object(map) => {
            if rest.is_empty() {
                map.insert(first.clone(), value);
                return Ok(());
            }
            let child = map
                .entry(first.clone())
                .or_insert_with(|| Value::Object(Map::new()));
            if child.is_null() {
                *child = Value::Object(Map::new());
            }
            if !child.is_object() && !child.is_array() {
                bail!("cannot descend through non-container at segment {first:?}");
            }
            set_inner(child, rest, value)
        }
        Value::Array(items) => {
            if first == "-" {
                ensure!(
                    rest.is_empty(),
                    "array append '-' must be the final segment"
                );
                items.push(value);
                return Ok(());
            }
            let idx: usize = first
                .parse()
                .map_err(|_| anyhow::anyhow!("expected array index, got {first:?}"))?;
            if idx < items.len() {
                if rest.is_empty() {
                    items[idx] = value;
                    Ok(())
                } else {
                    set_inner(&mut items[idx], rest, value)
                }
            } else if idx == items.len() && rest.is_empty() {
                items.push(value);
                Ok(())
            } else {
                bail!("array index {idx} out of bounds (length {})", items.len());
            }
        }
        _ => bail!("cannot traverse into non-container at segment {first:?}"),
    }
}

/// Removes the value at `tokens` if present, pruning ancestor objects that become empty.
/// Returns whether anything was actually removed.
pub fn remove_at(root: &mut Value, tokens: &[String]) -> Result<bool> {
    ensure!(root.is_object(), "document root must be a JSON object");
    let (removed, _empty) = remove_inner(root, tokens)?;
    Ok(removed)
}

fn remove_inner(node: &mut Value, tokens: &[String]) -> Result<(bool, bool)> {
    let Some((first, rest)) = tokens.split_first() else {
        return Ok((false, false));
    };
    match node {
        Value::Object(map) => {
            let removed = if rest.is_empty() {
                map.remove(first).is_some()
            } else if let Some(child) = map.get_mut(first) {
                let (removed, child_empty) = remove_inner(child, rest)?;
                if child_empty {
                    map.remove(first);
                }
                removed
            } else {
                false
            };
            Ok((removed, map.is_empty()))
        }
        Value::Array(items) => {
            let idx: usize = first
                .parse()
                .map_err(|_| anyhow::anyhow!("expected array index, got {first:?}"))?;
            if idx >= items.len() {
                return Ok((false, false));
            }
            let removed = if rest.is_empty() {
                items.remove(idx);
                true
            } else {
                remove_inner(&mut items[idx], rest)?.0
            };
            Ok((removed, false))
        }
        _ => Ok((false, false)),
    }
}

/// One leaf-level difference between two JSON documents.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DiffEntry {
    pub path: String,
    pub kind: DiffKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DiffKind {
    Add,
    Replace,
    Remove,
}

/// Computes a bounded, deterministic list of leaf diffs between `before` and `after`.
pub fn diff_values(before: &Value, after: &Value) -> Vec<DiffEntry> {
    let mut out = Vec::new();
    let mut path = Vec::new();
    collect_diff(before, after, &mut path, &mut out);
    out
}

fn collect_diff(before: &Value, after: &Value, path: &mut Vec<String>, out: &mut Vec<DiffEntry>) {
    if before == after {
        return;
    }
    match (before, after) {
        (Value::Object(a), Value::Object(b)) => {
            let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
            keys.sort();
            keys.dedup();
            for key in keys {
                path.push(key.clone());
                match (a.get(key), b.get(key)) {
                    (None, Some(v)) => out.push(DiffEntry {
                        path: format_pointer(path),
                        kind: DiffKind::Add,
                        before: None,
                        after: Some(v.clone()),
                    }),
                    (Some(v), None) => out.push(DiffEntry {
                        path: format_pointer(path),
                        kind: DiffKind::Remove,
                        before: Some(v.clone()),
                        after: None,
                    }),
                    (Some(va), Some(vb)) => collect_diff(va, vb, path, out),
                    (None, None) => {}
                }
                path.pop();
            }
        }
        _ => {
            out.push(DiffEntry {
                path: format_pointer(path),
                kind: DiffKind::Replace,
                before: Some(before.clone()),
                after: Some(after.clone()),
            });
        }
    }
}
