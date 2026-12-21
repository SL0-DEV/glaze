//! Structured patch and undo engine: preview by default, explicit apply with fresh-state checks,
//! first-class widget placement operations, no-op detection, and cross-file backup/rollback.

use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::Result;
use glaze_widgets::layout::{Layout, VERSION as WIDGETS_VERSION};
use glaze_widgets::manifest::valid_id;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::agent::docs::{
    DocId, DocStatus, classify_parse_error, inspect_displays, parse_owned, same_monitor_name,
    theme_exists,
};
use crate::agent::pointer::{
    DiffEntry, check_value_depth, diff_values, format_pointer, parse_pointer, remove_at, set_at,
};
use crate::agent::privacy::{
    check_pointer_mutation, is_secret_key, redact_at_path, reject_secret_keys_in_value,
};
use crate::agent::store::{
    AgentPaths, DocumentBytes, HistoryDocBackup, HistoryIndex, HistoryRecord, LockError,
    ProfileLock, StateSnapshot, compute_state_token, is_safe_history_id, read_history_record,
    remove_history_record, sha256_hex, utc_now_rfc3339, write_history_record,
};

/// Maximum operations accepted in a single patch request.
pub const MAX_OPS_PER_PATCH: usize = 128;
/// Maximum byte length of a patch summary string.
pub const MAX_SUMMARY_LEN: usize = 200;

/// Deterministic CLI exit codes.
pub const EXIT_OK: u8 = 0;
pub const EXIT_USAGE: u8 = 1;
pub const EXIT_VALIDATION: u8 = 2;
pub const EXIT_POLICY: u8 = 3;
pub const EXIT_CONFLICT: u8 = 4;
pub const EXIT_IO: u8 = 5;

/// Structured error returned by all agent operations.
#[derive(Debug, Clone, Serialize)]
pub struct AgentError {
    pub code: &'static str,
    #[serde(skip)]
    pub exit_code: u8,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

impl AgentError {
    pub fn usage(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            exit_code: EXIT_USAGE,
            message: message.into(),
            details: None,
        }
    }

    pub fn validation(
        code: &'static str,
        message: impl Into<String>,
        details: Option<Value>,
    ) -> Self {
        Self {
            code,
            exit_code: EXIT_VALIDATION,
            message: message.into(),
            details,
        }
    }

    pub fn policy(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            exit_code: EXIT_POLICY,
            message: message.into(),
            details: None,
        }
    }

    pub fn conflict(
        code: &'static str,
        message: impl Into<String>,
        details: Option<Value>,
    ) -> Self {
        Self {
            code,
            exit_code: EXIT_CONFLICT,
            message: message.into(),
            details,
        }
    }

    pub fn io(code: &'static str, message: impl Into<String>, details: Option<Value>) -> Self {
        Self {
            code,
            exit_code: EXIT_IO,
            message: message.into(),
            details,
        }
    }
}

/// Top-level JSON patch request accepted by `glaze-ctl patch`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchRequest {
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub expected_state: Option<String>,
    pub ops: Vec<PatchOp>,
}

/// One typed operation inside a patch request.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum PatchOp {
    /// Set a typed JSON value at an RFC 6901 pointer in `doc`.
    Set {
        doc: DocId,
        path: String,
        value: Value,
    },
    /// Remove the key or array element at an RFC 6901 pointer in `doc` (pruning empty objects).
    Remove { doc: DocId, path: String },
    /// Add a desktop widget instance to `widgets.json`.
    WidgetAdd {
        widget: String,
        monitor: String,
        cell: [u32; 2],
        #[serde(default)]
        size: Option<[u32; 2]>,
        #[serde(default)]
        instance: Option<String>,
        #[serde(default)]
        settings: Option<Map<String, Value>>,
        #[serde(default)]
        appearance: Option<Map<String, Value>>,
    },
    /// Move, reassign display, and/or resize an existing widget instance by ID.
    WidgetMove {
        instance: String,
        #[serde(default)]
        monitor: Option<String>,
        #[serde(default)]
        cell: Option<[u32; 2]>,
        #[serde(default)]
        size: Option<[u32; 2]>,
    },
    /// Remove an existing widget instance from `widgets.json` by ID.
    WidgetRemove { instance: String },
    /// Merge settings into a widget instance (`null` removes a setting key).
    WidgetSetSettings {
        instance: String,
        values: Map<String, Value>,
    },
    /// Patch appearance on a widget instance (`instance: Some(id)`) or top-level widgets (`None`).
    WidgetSetAppearance {
        #[serde(default)]
        instance: Option<String>,
        values: Map<String, Value>,
    },
}

impl PatchOp {
    pub const fn doc(&self) -> DocId {
        match self {
            Self::Set { doc, .. } | Self::Remove { doc, .. } => *doc,
            Self::WidgetAdd { .. }
            | Self::WidgetMove { .. }
            | Self::WidgetRemove { .. }
            | Self::WidgetSetSettings { .. }
            | Self::WidgetSetAppearance { .. } => DocId::Widgets,
        }
    }
}

/// Per-document diff summary returned by preview, apply, and undo.
#[derive(Debug, Clone, Serialize)]
pub struct DocChangeSummary {
    pub doc: DocId,
    pub file: &'static str,
    pub exists_before: bool,
    pub exists_after: bool,
    pub changed: bool,
    pub changes: Vec<DiffEntry>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Output payload for `glaze-ctl patch` (preview or apply).
#[derive(Debug, Clone, Serialize)]
pub struct PatchReport {
    pub mode: &'static str,
    pub applied: bool,
    pub noop: bool,
    pub changed: bool,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history_id: Option<String>,
    pub expected_state: String,
    pub state_before: StateSnapshot,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state_after: Option<StateSnapshot>,
    pub documents: Vec<DocChangeSummary>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub apply_hint: Option<String>,
}

/// Output payload for `glaze-ctl undo` (preview or apply).
#[derive(Debug, Clone, Serialize)]
pub struct UndoReport {
    pub mode: &'static str,
    pub applied: bool,
    pub history_id: String,
    pub summary: String,
    pub matches_recorded_after: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub diverged_docs: Vec<String>,
    pub expected_state: String,
    pub state_before: StateSnapshot,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state_after: Option<StateSnapshot>,
    pub documents: Vec<DocChangeSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub apply_hint: Option<String>,
}

/// Planned write for one changed document.
struct StagedDoc {
    doc: DocId,
    existed_before: bool,
    before_text: Option<String>,
    before_raw: Value,
    after_raw: Value,
    after_text: String,
    sha256_before: Option<String>,
    sha256_after: String,
    changed: bool,
    warnings: Vec<String>,
}

/// Validates request-level bounds and resolves summary text.
fn validate_request(req: &PatchRequest, cli_summary: Option<&str>) -> Result<String, AgentError> {
    if req.ops.is_empty() {
        return Err(AgentError::usage(
            "empty_ops",
            "patch request must contain at least one operation in `ops`",
        ));
    }
    if req.ops.len() > MAX_OPS_PER_PATCH {
        return Err(AgentError::usage(
            "too_many_ops",
            format!(
                "patch request contains {} ops; maximum allowed is {MAX_OPS_PER_PATCH}",
                req.ops.len()
            ),
        ));
    }
    let summary = cli_summary
        .or(req.summary.as_deref())
        .unwrap_or("Agent configuration patch")
        .trim();
    if summary.is_empty() {
        return Err(AgentError::usage(
            "invalid_summary",
            "patch summary must not be empty when provided",
        ));
    }
    if summary.len() > MAX_SUMMARY_LEN || summary.chars().any(|c| c.is_control()) {
        return Err(AgentError::usage(
            "invalid_summary",
            format!(
                "patch summary must be at most {MAX_SUMMARY_LEN} bytes and contain no control characters"
            ),
        ));
    }
    Ok(summary.to_owned())
}

/// Simulates a patch against the current on-disk snapshot without writing anything.
pub fn preview_patch(
    paths: &AgentPaths,
    req: &PatchRequest,
    cli_summary: Option<&str>,
    include_private: bool,
) -> Result<PatchReport, AgentError> {
    let summary = validate_request(req, cli_summary)?;
    let (state_before, disk_bytes) = StateSnapshot::capture(paths)
        .map_err(|e| AgentError::io("io_error", format!("{e:#}"), None))?;

    let (staged, warnings) = stage_patch(paths, req, &disk_bytes)?;
    let changed = staged.iter().any(|s| s.changed);
    let documents = staged
        .iter()
        .map(|s| summarize_staged(s, include_private))
        .collect();
    let expected_state = state_before.state_token.clone();
    let apply_hint = if changed {
        Some(format!(
            "glaze-ctl patch --apply --expected-state {expected_state} --file <patch.json>"
        ))
    } else {
        None
    };

    Ok(PatchReport {
        mode: "preview",
        applied: false,
        noop: !changed,
        changed,
        summary,
        history_id: None,
        expected_state,
        state_before,
        state_after: None,
        documents,
        warnings,
        apply_hint,
    })
}

/// Applies a patch atomically under the profile lock after verifying fresh `expected_state`.
pub fn apply_patch(
    paths: &AgentPaths,
    req: &PatchRequest,
    cli_expected_state: Option<&str>,
    cli_summary: Option<&str>,
    lock_timeout: Duration,
    include_private: bool,
) -> Result<PatchReport, AgentError> {
    let summary = validate_request(req, cli_summary)?;
    let expected_state = resolve_expected_state(cli_expected_state, req.expected_state.as_deref())?;

    let _lock = ProfileLock::acquire(paths, lock_timeout).map_err(map_lock_error)?;
    let (state_before, disk_bytes) = StateSnapshot::capture(paths)
        .map_err(|e| AgentError::io("io_error", format!("{e:#}"), None))?;

    if state_before.state_token != expected_state {
        return Err(AgentError::conflict(
            "stale_state",
            "on-disk configuration changed since expected_state was captured; re-inspect or re-preview before applying",
            Some(serde_json::json!({
                "expected_state": expected_state,
                "actual_state": state_before.state_token,
            })),
        ));
    }

    let (staged, warnings) = stage_patch(paths, req, &disk_bytes)?;
    let changed_docs: Vec<&StagedDoc> = staged.iter().filter(|s| s.changed).collect();
    if changed_docs.is_empty() {
        let documents = staged
            .iter()
            .map(|s| summarize_staged(s, include_private))
            .collect();
        return Ok(PatchReport {
            mode: "apply",
            applied: false,
            noop: true,
            changed: false,
            summary,
            history_id: None,
            expected_state,
            state_after: Some(state_before.clone()),
            state_before,
            documents,
            warnings,
            apply_hint: None,
        });
    }

    // Compute projected `state_after` token before allocating the history record.
    let mut projected_docs = state_before.documents.clone();
    for item in &changed_docs {
        projected_docs.insert(
            item.doc.as_str().to_owned(),
            crate::agent::store::DocFingerprint::from_bytes(item.after_text.as_bytes()),
        );
    }
    let projected_after_token = compute_state_token(&projected_docs);

    let mut index = HistoryIndex::load(paths)
        .map_err(|e| AgentError::io("history_error", format!("{e:#}"), None))?;
    let timestamp_utc = utc_now_rfc3339();
    let history_id = index.allocate_id(&timestamp_utc, &projected_after_token);

    let record = HistoryRecord {
        id: history_id.clone(),
        timestamp_utc,
        summary: summary.clone(),
        state_before: state_before.state_token.clone(),
        state_after: projected_after_token,
        docs: changed_docs
            .iter()
            .map(|item| HistoryDocBackup {
                doc: item.doc,
                existed_before: item.existed_before,
                before_text: item.before_text.clone(),
                after_text: item.after_text.clone(),
                sha256_before: item.sha256_before.clone(),
                sha256_after: item.sha256_after.clone(),
            })
            .collect(),
    };

    // Persist backup snapshot BEFORE touching any config file.
    write_history_record(paths, &record)
        .map_err(|e| AgentError::io("backup_failed", format!("{e:#}"), None))?;

    // Write each changed file atomically; roll back all previously written files on any error.
    let mut written: Vec<&StagedDoc> = Vec::new();
    for item in &changed_docs {
        let result = ensure_unchanged(paths, item.doc, item.before_text.as_deref())
            .and_then(|()| write_doc_file(paths, item.doc, &item.after_raw, &item.after_text));
        if let Err(err) = result {
            let rollback_errors = rollback_staged(paths, &written);
            if rollback_errors.is_empty() {
                remove_history_record(paths, &history_id);
            }
            return Err(AgentError::io(
                "write_failed",
                format!("failed writing {}: {err:#}", item.doc.filename()),
                Some(serde_json::json!({
                    "failed_doc": item.doc.as_str(),
                    "rolled_back": rollback_errors.is_empty(),
                    "rollback_errors": rollback_errors,
                })),
            ));
        }
        written.push(item);
    }

    // Never adopt a concurrent Studio edit as the CLI's output. Undo may only
    // replace exactly what this patch wrote.
    let committed = StateSnapshot::capture(paths).and_then(|(state, _)| {
        anyhow::ensure!(
            state.state_token == record.state_after,
            "profile changed during apply"
        );
        index.commit(paths, &record)?;
        Ok(state)
    });
    let state_after = committed.map_err(|err| {
        let rollback_errors = rollback_staged(paths, &written);
        if rollback_errors.is_empty() {
            remove_history_record(paths, &history_id);
        }
        AgentError::io("history_commit_failed", format!("{err:#}"), Some(serde_json::json!({
            "history_id": history_id, "rolled_back": rollback_errors.is_empty(), "rollback_errors": rollback_errors
        })))
    })?;

    let documents = staged
        .iter()
        .map(|s| summarize_staged(s, include_private))
        .collect();

    Ok(PatchReport {
        mode: "apply",
        applied: true,
        noop: false,
        changed: true,
        summary,
        history_id: Some(history_id),
        expected_state,
        state_before,
        state_after: Some(state_after),
        documents,
        warnings,
        apply_hint: None,
    })
}

/// Previews undoing the latest active (or named) history entry without changing disk.
pub fn preview_undo(
    paths: &AgentPaths,
    id: Option<&str>,
    include_private: bool,
) -> Result<UndoReport, AgentError> {
    if let Some(wanted) = id
        && !is_safe_history_id(wanted)
    {
        return Err(AgentError::usage(
            "invalid_history_id",
            format!("invalid history id {wanted:?}"),
        ));
    }
    let index = HistoryIndex::load(paths)
        .map_err(|e| AgentError::io("history_error", format!("{e:#}"), None))?;
    let meta = index.find_target(id).ok_or_else(|| {
        AgentError::io(
            "not_found",
            match id {
                Some(wanted) => format!("no history entry with id {wanted:?}"),
                None => "no active history entry available to undo".into(),
            },
            None,
        )
    })?;
    if meta.undone {
        return Err(AgentError::conflict(
            "already_undone",
            format!("history entry {:?} has already been undone", meta.id),
            None,
        ));
    }
    let record = read_history_record(paths, &meta.id)
        .map_err(|e| AgentError::io("history_error", format!("{e:#}"), None))?;
    let (state_before, disk_bytes) = StateSnapshot::capture(paths)
        .map_err(|e| AgentError::io("io_error", format!("{e:#}"), None))?;

    let diverged_docs = find_diverged_docs(&record, &disk_bytes);
    let matches_recorded_after = diverged_docs.is_empty();
    let documents = build_undo_diffs(&record, include_private);
    let expected_state = state_before.state_token.clone();
    let apply_hint = if matches_recorded_after {
        Some(format!(
            "glaze-ctl undo --id {} --apply --expected-state {expected_state}",
            record.id
        ))
    } else {
        None
    };

    Ok(UndoReport {
        mode: "preview",
        applied: false,
        history_id: record.id,
        summary: record.summary,
        matches_recorded_after,
        diverged_docs,
        expected_state,
        state_before,
        state_after: None,
        documents,
        apply_hint,
    })
}

/// Applies an undo atomically under the profile lock after verifying fresh `expected_state` and
/// confirming no affected file was modified since the patch was recorded.
pub fn apply_undo(
    paths: &AgentPaths,
    id: Option<&str>,
    expected_state: Option<&str>,
    lock_timeout: Duration,
    include_private: bool,
) -> Result<UndoReport, AgentError> {
    if let Some(wanted) = id
        && !is_safe_history_id(wanted)
    {
        return Err(AgentError::usage(
            "invalid_history_id",
            format!("invalid history id {wanted:?}"),
        ));
    }
    let expected_state = expected_state.ok_or_else(|| {
        AgentError::usage(
            "missing_expected_state",
            "undo --apply requires --expected-state <state_token> from inspect, patch, or undo preview",
        )
    })?;

    let _lock = ProfileLock::acquire(paths, lock_timeout).map_err(map_lock_error)?;
    let (state_before, disk_bytes) = StateSnapshot::capture(paths)
        .map_err(|e| AgentError::io("io_error", format!("{e:#}"), None))?;

    if state_before.state_token != expected_state {
        return Err(AgentError::conflict(
            "stale_state",
            "on-disk configuration changed since expected_state was captured",
            Some(serde_json::json!({
                "expected_state": expected_state,
                "actual_state": state_before.state_token,
            })),
        ));
    }

    let mut index = HistoryIndex::load(paths)
        .map_err(|e| AgentError::io("history_error", format!("{e:#}"), None))?;
    let meta = index.find_target(id).cloned().ok_or_else(|| {
        AgentError::io(
            "not_found",
            match id {
                Some(wanted) => format!("no history entry with id {wanted:?}"),
                None => "no active history entry available to undo".into(),
            },
            None,
        )
    })?;
    if meta.undone {
        return Err(AgentError::conflict(
            "already_undone",
            format!("history entry {:?} has already been undone", meta.id),
            None,
        ));
    }

    let record = read_history_record(paths, &meta.id)
        .map_err(|e| AgentError::io("history_error", format!("{e:#}"), None))?;

    let diverged_docs = find_diverged_docs(&record, &disk_bytes);
    if !diverged_docs.is_empty() {
        return Err(AgentError::conflict(
            "diverged_from_history",
            "refusing to undo because one or more files changed after this patch was applied",
            Some(serde_json::json!({
                "history_id": record.id,
                "diverged_docs": diverged_docs,
            })),
        ));
    }

    // Restore each file in reverse order; on any error, roll already-restored files back to `after`.
    let mut restored: Vec<&HistoryDocBackup> = Vec::new();
    for item in record.docs.iter().rev() {
        let res = ensure_unchanged(paths, item.doc, Some(&item.after_text)).and_then(|()| {
            match &item.before_text {
                Some(text) => restore_bytes(paths, item.doc, text.as_bytes()),
                None => remove_if_present(paths, item.doc),
            }
        });
        if let Err(err) = res {
            let rollback_errors = rollback_undo(paths, &restored);
            return Err(AgentError::io(
                "write_failed",
                format!("failed restoring {}: {err:#}", item.doc.filename()),
                Some(serde_json::json!({
                    "failed_doc": item.doc.as_str(),
                    "rolled_back": rollback_errors.is_empty(),
                    "rollback_errors": rollback_errors,
                })),
            ));
        }
        restored.push(item);
    }

    index.mark_undone(&record.id);
    let state_after = StateSnapshot::capture(paths)
        .and_then(|(state, _)| {
            index.save(paths)?;
            Ok(state)
        })
        .map_err(|err| {
            let rollback_errors = rollback_undo(paths, &restored);
            AgentError::io(
                "history_commit_failed",
                format!("{err:#}"),
                Some(serde_json::json!({
                    "rolled_back": rollback_errors.is_empty(), "rollback_errors": rollback_errors
                })),
            )
        })?;
    let documents = build_undo_diffs(&record, include_private);

    Ok(UndoReport {
        mode: "apply",
        applied: true,
        history_id: record.id,
        summary: record.summary,
        matches_recorded_after: true,
        diverged_docs: Vec::new(),
        expected_state: expected_state.to_owned(),
        state_before,
        state_after: Some(state_after),
        documents,
        apply_hint: None,
    })
}

fn resolve_expected_state(cli: Option<&str>, body: Option<&str>) -> Result<String, AgentError> {
    match (cli, body) {
        (Some(a), Some(b)) if a != b => Err(AgentError::usage(
            "conflicting_expected_state",
            "--expected-state flag and JSON expected_state field disagree",
        )),
        (Some(a), _) | (None, Some(a)) if !a.trim().is_empty() => Ok(a.trim().to_owned()),
        _ => Err(AgentError::usage(
            "missing_expected_state",
            "patch --apply requires expected_state (pass --expected-state <token> or include expected_state in JSON)",
        )),
    }
}

fn map_lock_error(err: LockError) -> AgentError {
    match err {
        LockError::Busy { timeout_ms } => AgentError::conflict(
            "lock_busy",
            format!("another glaze-ctl operation holds the profile lock (waited {timeout_ms} ms)"),
            Some(serde_json::json!({ "timeout_ms": timeout_ms })),
        ),
        LockError::Io(msg) => AgentError::io("io_error", msg, None),
    }
}

/// Applies all patch operations in memory, validates every touched document with its owning
/// parser, and computes advisory warnings.
fn stage_patch(
    paths: &AgentPaths,
    req: &PatchRequest,
    disk_bytes: &DocumentBytes,
) -> Result<(Vec<StagedDoc>, Vec<String>), AgentError> {
    let mut touched: Vec<DocId> = Vec::new();
    for op in &req.ops {
        let doc = op.doc();
        if !touched.contains(&doc) {
            touched.push(doc);
        }
    }

    let mut working: BTreeMap<DocId, WorkingDoc> = BTreeMap::new();
    for &doc in &touched {
        let current = disk_bytes.get(&doc).and_then(Option::as_deref);
        let work = load_working_doc(doc, current)?;
        working.insert(doc, work);
    }

    let mut global_warnings = Vec::new();
    for (op_index, op) in req.ops.iter().enumerate() {
        let doc = op.doc();
        let work = working.get_mut(&doc).expect("touched doc initialized");
        apply_single_op(paths, doc, work, op, op_index, &mut global_warnings)?;
    }

    let mut staged = Vec::with_capacity(touched.len());
    for doc in touched {
        let work = working.remove(&doc).expect("touched doc present");
        let changed = work.after_raw != work.initial_raw;
        if !changed {
            staged.push(StagedDoc {
                doc,
                existed_before: work.existed_before,
                before_text: work.before_text.clone(),
                before_raw: work.before_raw,
                after_raw: work.after_raw,
                after_text: work.before_text.unwrap_or_default(),
                sha256_before: work.sha256_before.clone(),
                sha256_after: work.sha256_before.unwrap_or_default(),
                changed: false,
                warnings: Vec::new(),
            });
            continue;
        }

        let after_text = serde_json::to_string_pretty(&work.after_raw)
            .map(|s| s + "\n")
            .map_err(|e| AgentError::io("serialize_error", e.to_string(), None))?;

        let parsed = parse_owned(doc, &after_text).map_err(|err| {
            AgentError::validation(
                "validation_failed",
                format!("patched {} failed validation: {err:#}", doc.filename()),
                Some(serde_json::json!({ "doc": doc.as_str() })),
            )
        })?;

        if doc == DocId::Widgets {
            check_placements(&work.initial_raw, &work.after_raw)?;
        }
        let mut doc_warnings = parsed.warnings;
        collect_advisory_warnings(
            paths,
            doc,
            &work.after_raw,
            &parsed.effective,
            &mut doc_warnings,
        );

        let sha256_after = sha256_hex(after_text.as_bytes());
        staged.push(StagedDoc {
            doc,
            existed_before: work.existed_before,
            before_text: work.before_text,
            before_raw: work.before_raw,
            after_raw: work.after_raw,
            after_text,
            sha256_before: work.sha256_before,
            sha256_after,
            changed: true,
            warnings: doc_warnings,
        });
    }

    Ok((staged, global_warnings))
}

struct WorkingDoc {
    existed_before: bool,
    before_text: Option<String>,
    sha256_before: Option<String>,
    /// Raw JSON as it existed before (`{}` if absent), for diffing.
    before_raw: Value,
    /// Initial working JSON before ops (includes default `version` when absent), for no-op check.
    initial_raw: Value,
    /// Mutated working JSON after ops.
    after_raw: Value,
}

fn load_working_doc(doc: DocId, bytes: Option<&[u8]>) -> Result<WorkingDoc, AgentError> {
    let Some(bytes) = bytes else {
        let initial = doc.initial_absent_raw();
        return Ok(WorkingDoc {
            existed_before: false,
            before_text: None,
            sha256_before: None,
            before_raw: Value::Object(Map::new()),
            initial_raw: initial.clone(),
            after_raw: initial,
        });
    };

    let sha = sha256_hex(bytes);
    let text = std::str::from_utf8(bytes).map_err(|_| {
        AgentError::validation(
            "malformed_document",
            format!(
                "existing {} is not valid UTF-8; refusing to overwrite",
                doc.filename()
            ),
            Some(serde_json::json!({ "doc": doc.as_str() })),
        )
    })?;

    match parse_owned(doc, text) {
        Ok(parsed) => Ok(WorkingDoc {
            existed_before: true,
            before_text: Some(text.to_owned()),
            sha256_before: Some(sha),
            before_raw: parsed.raw.clone(),
            initial_raw: parsed.raw.clone(),
            after_raw: parsed.raw,
        }),
        Err(err) => {
            let (status, line) = classify_parse_error(doc, text, &err);
            let code = match status {
                DocStatus::NewerFormat => "newer_format",
                DocStatus::InvalidInstances => "invalid_instances",
                _ => "malformed_document",
            };
            Err(AgentError::validation(
                code,
                format!(
                    "refusing to edit existing {} ({code}): {err:#}",
                    doc.filename()
                ),
                Some(serde_json::json!({
                    "doc": doc.as_str(),
                    "status": status,
                    "line": line,
                })),
            ))
        }
    }
}

fn apply_single_op(
    paths: &AgentPaths,
    doc: DocId,
    work: &mut WorkingDoc,
    op: &PatchOp,
    op_index: usize,
    warnings: &mut Vec<String>,
) -> Result<(), AgentError> {
    match op {
        PatchOp::Set { path, value, .. } => {
            let tokens = parse_pointer(path).map_err(|e| {
                AgentError::validation(
                    "invalid_pointer",
                    format!("ops[{op_index}]: {e:#}"),
                    Some(serde_json::json!({ "op_index": op_index, "path": path })),
                )
            })?;
            check_value_depth(value, 0).map_err(|e| {
                AgentError::validation("value_too_deep", format!("ops[{op_index}]: {e:#}"), None)
            })?;
            check_pointer_mutation(doc, &tokens, Some(value)).map_err(|pe| {
                AgentError::policy(pe.code, format!("ops[{op_index}]: {}", pe.message))
            })?;

            // Warn if editing top-level bars fields while monitor overrides also exist.
            if doc == DocId::Bars
                && tokens.first().map(String::as_str) != Some("overrides")
                && let Some(overrides) = work.after_raw.get("overrides").and_then(Value::as_object)
                && !overrides.is_empty()
            {
                let pointer = format_pointer(&tokens);
                let shadowed: Vec<&str> = overrides
                    .iter()
                    .filter(|(_, layer)| layer.pointer(&pointer).is_some())
                    .map(|(k, _)| k.as_str())
                    .collect();
                if !shadowed.is_empty() {
                    warnings.push(format!(
                        "bars.json {path} is also overridden per monitor by: {}",
                        shadowed.join(", ")
                    ));
                }
            }

            set_at(&mut work.after_raw, &tokens, value.clone()).map_err(|e| {
                AgentError::validation(
                    "invalid_pointer",
                    format!("ops[{op_index}]: {e:#}"),
                    Some(serde_json::json!({ "op_index": op_index, "path": path })),
                )
            })
        }
        PatchOp::Remove { path, .. } => {
            let tokens = parse_pointer(path).map_err(|e| {
                AgentError::validation(
                    "invalid_pointer",
                    format!("ops[{op_index}]: {e:#}"),
                    Some(serde_json::json!({ "op_index": op_index, "path": path })),
                )
            })?;
            check_pointer_mutation(doc, &tokens, None).map_err(|pe| {
                AgentError::policy(pe.code, format!("ops[{op_index}]: {}", pe.message))
            })?;
            let _ = remove_at(&mut work.after_raw, &tokens).map_err(|e| {
                AgentError::validation(
                    "invalid_pointer",
                    format!("ops[{op_index}]: {e:#}"),
                    Some(serde_json::json!({ "op_index": op_index, "path": path })),
                )
            })?;
            Ok(())
        }
        PatchOp::WidgetAdd {
            widget,
            monitor,
            cell,
            size,
            instance,
            settings,
            appearance,
        } => apply_widget_add(
            paths,
            &mut work.after_raw,
            op_index,
            widget,
            monitor,
            *cell,
            *size,
            instance.as_deref(),
            settings.as_ref(),
            appearance.as_ref(),
            warnings,
        ),
        PatchOp::WidgetMove {
            instance,
            monitor,
            cell,
            size,
        } => apply_widget_move(
            &mut work.after_raw,
            op_index,
            instance,
            monitor.as_deref(),
            *cell,
            *size,
        ),
        PatchOp::WidgetRemove { instance } => {
            apply_widget_remove(&mut work.after_raw, op_index, instance)
        }
        PatchOp::WidgetSetSettings { instance, values } => {
            apply_widget_set_settings(&mut work.after_raw, op_index, instance, values, warnings)
        }
        PatchOp::WidgetSetAppearance { instance, values } => {
            apply_widget_set_appearance(&mut work.after_raw, op_index, instance.as_deref(), values)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_widget_add(
    paths: &AgentPaths,
    root: &mut Value,
    op_index: usize,
    widget: &str,
    monitor: &str,
    cell: [u32; 2],
    size: Option<[u32; 2]>,
    instance_id: Option<&str>,
    settings: Option<&Map<String, Value>>,
    appearance: Option<&Map<String, Value>>,
    warnings: &mut Vec<String>,
) -> Result<(), AgentError> {
    if !valid_id(widget) {
        return Err(AgentError::validation(
            "invalid_widget_id",
            format!(
                "ops[{op_index}]: widget id {widget:?} must be lowercase [a-z0-9-], max 64 chars"
            ),
            None,
        ));
    }
    if monitor.trim().is_empty() || monitor.chars().any(|c| c.is_control()) {
        return Err(AgentError::validation(
            "invalid_monitor",
            format!("ops[{op_index}]: monitor name must be non-empty without control characters"),
            None,
        ));
    }

    let current_layout = parse_layout_from_value(root, op_index)?;
    let builtins = glaze_widgets::registry::builtins();
    let manifest = builtins.get(widget).map(|i| &i.manifest);

    // Studio retains removed instances for undo. A fresh widget must never
    // pick up a previous instance's notes, account selection or other data.
    let storage = paths.config_dir.join("widget-data");
    let retained =
        |id: &str| storage.join(id).exists() || storage.join(format!("{id}.json")).exists();
    let chosen_id = match instance_id {
        Some(explicit) => {
            if !valid_id(explicit) {
                return Err(AgentError::validation(
                    "invalid_instance_id",
                    format!(
                        "ops[{op_index}]: instance id {explicit:?} must be lowercase [a-z0-9-], max 64 chars"
                    ),
                    None,
                ));
            }
            if current_layout.get(explicit).is_some() || retained(explicit) {
                return Err(AgentError::validation(
                    "duplicate_instance",
                    format!(
                        "ops[{op_index}]: widget instance {explicit:?} already exists or has retained data"
                    ),
                    None,
                ));
            }
            explicit.to_owned()
        }
        None => current_layout.new_id_avoiding(widget, retained),
    };

    let chosen_size = match (size, manifest) {
        (Some(s), _) => s,
        (None, Some(m)) => m.size.default,
        (None, None) => {
            return Err(AgentError::validation(
                "missing_widget_size",
                format!(
                    "ops[{op_index}]: size [cols, rows] is required for non-builtin widget {widget:?}"
                ),
                None,
            ));
        }
    };
    if chosen_size[0] < 1 || chosen_size[1] < 1 {
        return Err(AgentError::validation(
            "invalid_widget_size",
            format!("ops[{op_index}]: widget size must be at least [1, 1]"),
            None,
        ));
    }

    if let Some(m) = manifest {
        let (total, on_monitor) =
            current_layout.count_of(widget, |i| same_monitor_name(&i.monitor, monitor));
        if !m.instances.allows(total, on_monitor) {
            return Err(AgentError::validation(
                "instance_limit",
                format!(
                    "ops[{op_index}]: widget {widget:?} does not allow another instance on {monitor:?} (rule: {:?})",
                    m.instances
                ),
                None,
            ));
        }
        check_manifest_size(op_index, widget, chosen_size, &m.size)?;
    } else {
        warnings.push(format!(
            "widget {widget:?} is not in the built-in catalog; ensure it is installed in Glaze"
        ));
    }

    let mut obj = Map::new();
    obj.insert("instance".into(), Value::String(chosen_id));
    obj.insert("widget".into(), Value::String(widget.to_owned()));
    obj.insert("monitor".into(), Value::String(widget_device(monitor)));
    obj.insert("cell".into(), serde_json::json!(cell));
    obj.insert("size".into(), serde_json::json!(chosen_size));

    if let Some(settings_map) = settings {
        let mut validated = Map::new();
        for (k, v) in settings_map {
            check_value_depth(v, 0).map_err(|e| {
                AgentError::validation("value_too_deep", format!("ops[{op_index}]: {e:#}"), None)
            })?;
            if is_secret_key(k) {
                return Err(AgentError::policy(
                    "credential_rejected",
                    format!("ops[{op_index}]: refusing credential-like widget setting key {k:?}"),
                ));
            }
            reject_secret_keys_in_value(v, &format!("widget_add.settings.{k}")).map_err(|pe| {
                AgentError::policy(pe.code, format!("ops[{op_index}]: {}", pe.message))
            })?;
            if !v.is_null() {
                let fitted = fit_builtin_setting(manifest, op_index, k, v, warnings)?;
                validated.insert(k.clone(), fitted);
            }
        }
        if !validated.is_empty() {
            obj.insert("settings".into(), Value::Object(validated));
        }
    }

    if let Some(app_map) = appearance {
        for v in app_map.values() {
            check_value_depth(v, 0).map_err(|e| {
                AgentError::validation("value_too_deep", format!("ops[{op_index}]: {e:#}"), None)
            })?;
        }
        let next = glaze_widgets::look::patch(&glaze_theme::Appearance::default(), app_map)
            .map_err(|e| {
                AgentError::validation(
                    "invalid_appearance",
                    format!("ops[{op_index}]: {e:#}"),
                    None,
                )
            })?;
        let serialized = glaze_widgets::look::json_of(&next);
        if !serialized.is_empty() {
            obj.insert("appearance".into(), Value::Object(serialized));
        }
    }

    let root_map = root.as_object_mut().ok_or_else(|| {
        AgentError::validation(
            "malformed_document",
            "widgets.json root is not an object",
            None,
        )
    })?;
    if !root_map.contains_key("version") {
        root_map.insert("version".into(), Value::from(WIDGETS_VERSION));
    }
    let instances = root_map
        .entry("instances".to_owned())
        .or_insert_with(|| Value::Array(Vec::new()));
    let arr = instances.as_array_mut().ok_or_else(|| {
        AgentError::validation(
            "malformed_document",
            "widgets.json instances is not an array",
            None,
        )
    })?;
    arr.push(Value::Object(obj));
    Ok(())
}

fn apply_widget_move(
    root: &mut Value,
    op_index: usize,
    instance: &str,
    monitor: Option<&str>,
    cell: Option<[u32; 2]>,
    size: Option<[u32; 2]>,
) -> Result<(), AgentError> {
    if monitor.is_none() && cell.is_none() && size.is_none() {
        return Err(AgentError::usage(
            "invalid_widget_move",
            format!("ops[{op_index}]: widget_move requires at least one of monitor, cell, or size"),
        ));
    }
    if let Some(m) = monitor
        && (m.trim().is_empty() || m.chars().any(|c| c.is_control()))
    {
        return Err(AgentError::validation(
            "invalid_monitor",
            format!("ops[{op_index}]: monitor name must be non-empty without control characters"),
            None,
        ));
    }
    if let Some(s) = size
        && (s[0] < 1 || s[1] < 1)
    {
        return Err(AgentError::validation(
            "invalid_widget_size",
            format!("ops[{op_index}]: widget size must be at least [1, 1]"),
            None,
        ));
    }

    let current_layout = parse_layout_from_value(root, op_index)?;
    let existing = current_layout.get(instance).ok_or_else(|| {
        AgentError::validation(
            "instance_not_found",
            format!("ops[{op_index}]: widget instance {instance:?} not found"),
            None,
        )
    })?;
    let builtins = glaze_widgets::registry::builtins();
    if let Some(manifest) = builtins.get(&existing.widget).map(|i| &i.manifest) {
        if let Some(s) = size {
            check_manifest_size(op_index, &existing.widget, s, &manifest.size)?;
        }
        if let Some(target_monitor) = monitor
            && target_monitor != existing.monitor
            && manifest.instances == glaze_widgets::manifest::InstanceRule::PerMonitor
        {
            let (_, on_target) = current_layout.count_of(&existing.widget, |i| {
                i.instance != instance && same_monitor_name(&i.monitor, target_monitor)
            });
            if on_target > 0 {
                return Err(AgentError::validation(
                    "instance_limit",
                    format!(
                        "ops[{op_index}]: widget {:?} allows at most one instance per monitor and already exists on {target_monitor:?}",
                        existing.widget
                    ),
                    None,
                ));
            }
        }
    }

    let entry = find_instance_mut(root, instance, op_index)?;
    if let Some(m) = monitor {
        entry.insert("monitor".into(), Value::String(widget_device(m)));
    }
    if let Some(c) = cell {
        entry.insert("cell".into(), serde_json::json!(c));
    }
    if let Some(s) = size {
        entry.insert("size".into(), serde_json::json!(s));
    }
    Ok(())
}

fn apply_widget_remove(
    root: &mut Value,
    op_index: usize,
    instance: &str,
) -> Result<(), AgentError> {
    let arr = root
        .get_mut("instances")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| {
            AgentError::validation(
                "instance_not_found",
                format!("ops[{op_index}]: widget instance {instance:?} not found"),
                None,
            )
        })?;
    let pos = arr
        .iter()
        .position(|v| v.get("instance").and_then(Value::as_str) == Some(instance))
        .ok_or_else(|| {
            AgentError::validation(
                "instance_not_found",
                format!("ops[{op_index}]: widget instance {instance:?} not found"),
                None,
            )
        })?;
    arr.remove(pos);
    Ok(())
}

fn apply_widget_set_settings(
    root: &mut Value,
    op_index: usize,
    instance: &str,
    values: &Map<String, Value>,
    warnings: &mut Vec<String>,
) -> Result<(), AgentError> {
    let builtins = glaze_widgets::registry::builtins();
    let entry = find_instance_mut(root, instance, op_index)?;
    let widget_id = entry
        .get("widget")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let manifest = builtins.get(&widget_id).map(|i| &i.manifest);

    let mut current = entry
        .get("settings")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    for (k, v) in values {
        check_value_depth(v, 0).map_err(|e| {
            AgentError::validation("value_too_deep", format!("ops[{op_index}]: {e:#}"), None)
        })?;
        if is_secret_key(k) {
            return Err(AgentError::policy(
                "credential_rejected",
                format!("ops[{op_index}]: refusing credential-like widget setting key {k:?}"),
            ));
        }
        reject_secret_keys_in_value(v, &format!("widget_set_settings.{instance}.{k}")).map_err(
            |pe| AgentError::policy(pe.code, format!("ops[{op_index}]: {}", pe.message)),
        )?;
        if v.is_null() {
            current.remove(k);
        } else {
            let fitted = fit_builtin_setting(manifest, op_index, k, v, warnings)?;
            current.insert(k.clone(), fitted);
        }
    }

    if current.is_empty() {
        entry.remove("settings");
    } else {
        entry.insert("settings".into(), Value::Object(current));
    }
    Ok(())
}

fn apply_widget_set_appearance(
    root: &mut Value,
    op_index: usize,
    instance: Option<&str>,
    values: &Map<String, Value>,
) -> Result<(), AgentError> {
    for v in values.values() {
        check_value_depth(v, 0).map_err(|e| {
            AgentError::validation("value_too_deep", format!("ops[{op_index}]: {e:#}"), None)
        })?;
    }
    let target = match instance {
        Some(id) => find_instance_mut(root, id, op_index)?,
        None => root.as_object_mut().ok_or_else(|| {
            AgentError::validation(
                "malformed_document",
                "widgets.json root is not an object",
                None,
            )
        })?,
    };
    let existing: glaze_theme::Appearance = match target.get("appearance") {
        Some(v) => serde_json::from_value(v.clone()).map_err(|e| {
            AgentError::validation("invalid_appearance", format!("ops[{op_index}]: {e}"), None)
        })?,
        None => glaze_theme::Appearance::default(),
    };
    let next = glaze_widgets::look::patch(&existing, values).map_err(|e| {
        AgentError::validation(
            "invalid_appearance",
            format!("ops[{op_index}]: {e:#}"),
            None,
        )
    })?;
    let serialized = glaze_widgets::look::json_of(&next);
    if serialized.is_empty() {
        target.remove("appearance");
    } else {
        target.insert("appearance".into(), Value::Object(serialized));
    }
    Ok(())
}

/// The Shell uses exact Windows device names. Accept the same short names as bars.
fn widget_device(name: &str) -> String {
    let bare = name
        .trim()
        .strip_prefix(r"\\.\")
        .unwrap_or(name.trim())
        .to_ascii_uppercase();
    if bare
        .strip_prefix("DISPLAY")
        .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
    {
        format!(r"\\.\{bare}")
    } else {
        name.to_owned()
    }
}

/// Check the final arrangement so a two-widget swap can be one patch. Leave
/// untouched layouts alone, including placements saved for disconnected displays.
fn check_placements(before: &Value, after: &Value) -> Result<(), AgentError> {
    let before = parse_layout_from_value(before, 0)?;
    let after = parse_layout_from_value(after, 0)?;
    let displays = std::cell::LazyCell::new(|| inspect_displays(&after.grid));
    for item in &after.instances {
        if before.get(&item.instance).is_some_and(|old| {
            old.monitor == item.monitor && old.cell == item.cell && old.size == item.size
        }) {
            continue;
        }
        if let Some(display) = displays
            .iter()
            .find(|d| same_monitor_name(&item.monitor, &d.device))
        {
            let grid = &display.widget_grid;
            if item.cell[0].saturating_add(item.size[0]) > grid.cols
                || item.cell[1].saturating_add(item.size[1]) > grid.rows
            {
                return Err(AgentError::validation(
                    "widget_out_of_bounds",
                    format!(
                        "{} does not fit the {} by {} grid on {}",
                        item.instance, grid.cols, grid.rows, display.device
                    ),
                    Some(serde_json::json!({"instance":item.instance, "grid":grid})),
                ));
            }
        }
        if let Some(blocker) = after.instances.iter().find(|other| {
            item.instance != other.instance
                && same_monitor_name(&item.monitor, &other.monitor)
                && glaze_widgets::layout::overlaps(item.cell, item.size, other.cell, other.size)
        }) {
            return Err(AgentError::validation(
                "widget_overlap",
                format!(
                    "{} would overlap {} on {}",
                    item.instance, blocker.instance, item.monitor
                ),
                Some(serde_json::json!({"instance":item.instance, "occupied_by":blocker.instance})),
            ));
        }
    }
    Ok(())
}

fn parse_layout_from_value(root: &Value, op_index: usize) -> Result<Layout, AgentError> {
    let text = serde_json::to_string(root)
        .map_err(|e| AgentError::io("serialize_error", e.to_string(), None))?;
    Layout::parse(&text).map_err(|e| {
        AgentError::validation(
            "malformed_document",
            format!("ops[{op_index}]: widgets.json failed to parse: {e:#}"),
            None,
        )
    })
}

fn find_instance_mut<'a>(
    root: &'a mut Value,
    instance: &str,
    op_index: usize,
) -> Result<&'a mut Map<String, Value>, AgentError> {
    let arr = root
        .get_mut("instances")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| {
            AgentError::validation(
                "instance_not_found",
                format!("ops[{op_index}]: widget instance {instance:?} not found"),
                None,
            )
        })?;
    arr.iter_mut()
        .find(|v| v.get("instance").and_then(Value::as_str) == Some(instance))
        .and_then(Value::as_object_mut)
        .ok_or_else(|| {
            AgentError::validation(
                "instance_not_found",
                format!("ops[{op_index}]: widget instance {instance:?} not found"),
                None,
            )
        })
}

fn check_manifest_size(
    op_index: usize,
    widget: &str,
    size: [u32; 2],
    spec: &glaze_widgets::manifest::SizeSpec,
) -> Result<(), AgentError> {
    if size[0] < spec.min[0] || size[1] < spec.min[1] {
        return Err(AgentError::validation(
            "invalid_widget_size",
            format!(
                "ops[{op_index}]: widget {widget:?} requires minimum size {:?}, got {size:?}",
                spec.min
            ),
            None,
        ));
    }
    if let Some(max) = spec.max
        && (size[0] > max[0] || size[1] > max[1])
    {
        return Err(AgentError::validation(
            "invalid_widget_size",
            format!("ops[{op_index}]: widget {widget:?} allows maximum size {max:?}, got {size:?}"),
            None,
        ));
    }
    Ok(())
}

fn fit_builtin_setting(
    manifest: Option<&glaze_widgets::manifest::WidgetManifest>,
    op_index: usize,
    key: &str,
    value: &Value,
    warnings: &mut Vec<String>,
) -> Result<Value, AgentError> {
    let Some(m) = manifest else {
        return Ok(value.clone());
    };
    if let Some(setting) = m.settings.iter().find(|s| s.key() == key) {
        setting.fit(value).ok_or_else(|| {
            AgentError::validation(
                "invalid_widget_setting",
                format!(
                    "ops[{op_index}]: invalid value for setting {key:?} of widget {:?}",
                    m.id
                ),
                None,
            )
        })
    } else {
        warnings.push(format!(
            "setting {key:?} is not declared in built-in manifest for widget {:?}",
            m.id
        ));
        Ok(value.clone())
    }
}

fn collect_advisory_warnings(
    paths: &AgentPaths,
    doc: DocId,
    raw: &Value,
    effective: &Value,
    warnings: &mut Vec<String>,
) {
    match doc {
        DocId::Config => {
            if let Some(theme) = effective.get("theme").and_then(Value::as_str)
                && !theme_exists(paths, theme)
            {
                warnings.push(format!(
                    "theme {theme:?} was not found in discovered theme directories"
                ));
            }
            if raw.pointer("/classic_context_menu") == Some(&Value::Bool(true)) {
                warnings.push(
                    "classic_context_menu takes effect after Windows Explorer restarts".into(),
                );
            }
            if raw
                .pointer("/experimental/app_styler")
                .and_then(Value::as_bool)
                == Some(true)
            {
                warnings.push(
                    "experimental.app_styler is opt-in and only runs while glaze-core is active"
                        .into(),
                );
            }
        }
        DocId::Bars => {
            let dock_enabled = effective
                .pointer("/dock/enabled")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let explicit_taskbar_mode = raw.pointer("/taskbar/mode").is_some();
            if dock_enabled && !explicit_taskbar_mode {
                warnings.push(
                    "enabling the dock hides the native Windows taskbar unless taskbar.mode is explicitly set"
                        .into(),
                );
            }
        }
        DocId::Widgets | DocId::Integrations => {}
    }
}

fn summarize_staged(item: &StagedDoc, include_private: bool) -> DocChangeSummary {
    let changes = if item.changed {
        diff_values(&item.before_raw, &item.after_raw)
            .into_iter()
            .map(|entry| redact_diff_entry(item.doc, entry, include_private))
            .collect()
    } else {
        Vec::new()
    };
    DocChangeSummary {
        doc: item.doc,
        file: item.doc.filename(),
        exists_before: item.existed_before,
        exists_after: item.existed_before || item.changed,
        changed: item.changed,
        changes,
        warnings: item.warnings.clone(),
    }
}

fn redact_diff_entry(doc: DocId, entry: DiffEntry, include_private: bool) -> DiffEntry {
    DiffEntry {
        before: entry
            .before
            .map(|v| redact_at_path(doc, &entry.path, &v, include_private)),
        after: entry
            .after
            .map(|v| redact_at_path(doc, &entry.path, &v, include_private)),
        path: entry.path,
        kind: entry.kind,
    }
}

fn write_doc_file(paths: &AgentPaths, doc: DocId, raw: &Value, text: &str) -> Result<()> {
    let path = paths.doc_path(doc);
    match doc {
        DocId::Widgets => Layout::save_value(raw, &path),
        DocId::Config | DocId::Bars | DocId::Integrations => {
            glaze_bars::files::write_atomic(&path, text.as_bytes())
        }
    }
}

fn restore_bytes(paths: &AgentPaths, doc: DocId, bytes: &[u8]) -> Result<()> {
    let path = paths.doc_path(doc);
    match doc {
        DocId::Widgets => glaze_widgets::files::write_atomic(&path, bytes),
        DocId::Config | DocId::Bars | DocId::Integrations => {
            glaze_bars::files::write_atomic(&path, bytes)
        }
    }
}

fn remove_if_present(paths: &AgentPaths, doc: DocId) -> Result<()> {
    let path = paths.doc_path(doc);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn ensure_unchanged(paths: &AgentPaths, doc: DocId, expected: Option<&str>) -> Result<()> {
    match std::fs::read(paths.doc_path(doc)) {
        Ok(bytes) if expected.map(str::as_bytes) == Some(bytes.as_slice()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && expected.is_none() => Ok(()),
        _ => anyhow::bail!("{} changed during the transaction", doc.filename()),
    }
}

fn rollback_staged(paths: &AgentPaths, written: &[&StagedDoc]) -> Vec<String> {
    let mut errors = Vec::new();
    for item in written.iter().rev() {
        if let Err(err) = ensure_unchanged(paths, item.doc, Some(&item.after_text)) {
            errors.push(err.to_string());
            continue;
        }
        let res = if item.existed_before {
            let original = item.before_text.as_deref().unwrap_or("");
            restore_bytes(paths, item.doc, original.as_bytes())
        } else {
            remove_if_present(paths, item.doc)
        };
        if let Err(err) = res {
            errors.push(format!("{}: {err:#}", item.doc.filename()));
        }
    }
    errors
}

fn rollback_undo(paths: &AgentPaths, restored: &[&HistoryDocBackup]) -> Vec<String> {
    let mut errors = Vec::new();
    for item in restored.iter().rev() {
        if let Err(err) = ensure_unchanged(paths, item.doc, item.before_text.as_deref()) {
            errors.push(err.to_string());
            continue;
        }
        if let Err(err) = restore_bytes(paths, item.doc, item.after_text.as_bytes()) {
            errors.push(format!("{}: {err:#}", item.doc.filename()));
        }
    }
    errors
}

fn find_diverged_docs(record: &HistoryRecord, disk_bytes: &DocumentBytes) -> Vec<String> {
    let mut diverged = Vec::new();
    for item in &record.docs {
        let actual_hash = disk_bytes
            .get(&item.doc)
            .and_then(Option::as_deref)
            .map(sha256_hex);
        if actual_hash.as_deref() != Some(item.sha256_after.as_str()) {
            diverged.push(item.doc.as_str().to_owned());
        }
    }
    diverged
}

fn build_undo_diffs(record: &HistoryRecord, include_private: bool) -> Vec<DocChangeSummary> {
    record
        .docs
        .iter()
        .map(|item| {
            let current_val: Value = serde_json::from_str(&item.after_text)
                .unwrap_or_else(|_| Value::Object(Map::new()));
            let target_val: Value = item
                .before_text
                .as_deref()
                .and_then(|t| serde_json::from_str(t).ok())
                .unwrap_or_else(|| Value::Object(Map::new()));
            let changes = diff_values(&current_val, &target_val)
                .into_iter()
                .map(|entry| redact_diff_entry(item.doc, entry, include_private))
                .collect();
            DocChangeSummary {
                doc: item.doc,
                file: item.doc.filename(),
                exists_before: true,
                exists_after: item.existed_before,
                changed: true,
                changes,
                warnings: Vec::new(),
            }
        })
        .collect()
}
