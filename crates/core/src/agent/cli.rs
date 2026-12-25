//! Command-line parsing and JSON envelope formatting for `glaze-ctl`.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{Value, json};

use crate::agent::desk::Desk;
use crate::agent::docs::{
    DocId, InspectOptions, current_grid_spec, inspect_displays, inspect_doc, inspect_themes,
    inspect_widgets_catalog,
};
use crate::agent::mcp::Server;
use crate::agent::patch::{
    AgentError, EXIT_OK, EXIT_USAGE, EXIT_VALIDATION, PatchRequest, apply_patch, apply_undo,
    preview_patch, preview_undo,
};
use crate::agent::schema::{
    PLAIN_HELP, capabilities_payload, examples_payload, help_payload, schema_payload,
};
use crate::agent::store::{
    AgentPaths, DEFAULT_LOCK_TIMEOUT_MS, HistoryIndex, MAX_HISTORY_ENTRIES,
    MAX_HISTORY_TOTAL_BYTES, MAX_LOCK_TIMEOUT_MS, StateSnapshot,
};
use crate::agent::words;

/// Maximum JSON input payload accepted for `patch` via `--json`, `--file`, or `--stdin` (256 KiB).
pub const MAX_PATCH_INPUT_BYTES: usize = 256 * 1024;

/// Rendered outcome of one CLI invocation (used both by `main` and by tests).
#[derive(Debug, Clone)]
pub struct CliOutput {
    pub exit_code: u8,
    pub stdout: String,
}

#[derive(Debug, Default)]
struct GlobalOpts {
    config_dir: Option<PathBuf>,
    state_dir: Option<PathBuf>,
    compact: bool,
    lock_timeout_ms: Option<u64>,
    help: bool,
}

/// Runs `glaze-ctl` using process arguments and real stdin, printing stdout and returning exit code.
pub fn run_from_env() -> ExitCode {
    glaze_agent::keep_own_pipes();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Ok((global, rest)) = parse_global_opts(&args)
        && !global.help
        && rest.first().is_some_and(|command| command == "mcp")
    {
        return serve(&global);
    }
    if args.iter().map(String::as_str).eq(["claude-status"]) {
        return claude_status();
    }
    let out = execute(&args, None);
    // Whoever asked may be gone by now: some answers wait for the person at the desktop.
    let _ = std::io::stdout().write_all(out.stdout.as_bytes());
    ExitCode::from(out.exit_code)
}

/// `glaze-ctl claude-status`: Claude Code's status line, which lets Glaze show its limits.
fn claude_status() -> ExitCode {
    let line = std::io::read_to_string(std::io::stdin()).map_err(anyhow::Error::from);
    match line.and_then(|given| glaze_config::limits::claude_status(&given)) {
        Ok(line) => {
            let _ = writeln!(std::io::stdout(), "{line}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

/// `glaze-ctl mcp`: serves an agent until it closes our input.
fn serve(global: &GlobalOpts) -> ExitCode {
    glaze_telemetry::used(glaze_telemetry::Feature::Agents);
    match resolve_paths(global) {
        Ok(paths) => {
            Server::new(desk(paths, global)).run(std::io::stdin().lock(), std::io::stdout());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{}", error.message);
            ExitCode::from(error.exit_code)
        }
    }
}

fn desk(paths: AgentPaths, global: &GlobalOpts) -> Desk {
    let wait = global.lock_timeout_ms.unwrap_or(DEFAULT_LOCK_TIMEOUT_MS);
    Desk {
        paths,
        lock_timeout: Duration::from_millis(wait.min(MAX_LOCK_TIMEOUT_MS)),
    }
}

/// Executes `glaze-ctl` with explicit arguments and optional mock stdin bytes (for tests).
pub fn execute(args: &[String], mock_stdin: Option<&[u8]>) -> CliOutput {
    let (global, rest) = match parse_global_opts(args) {
        Ok(parsed) => parsed,
        Err(err) => return render_error(err, false),
    };

    // `help <tool>` is `<tool> --help`.
    let (help, about) = match rest.as_slice() {
        [help, tool, ..] if help == "help" => (true, words::tool(tool)),
        [tool, ..] => (global.help, words::tool(tool)),
        [] => (true, None),
    };
    if help {
        return CliOutput {
            exit_code: EXIT_OK,
            stdout: about.map_or_else(|| PLAIN_HELP.replace("{tools}", &words::list()), words::help),
        };
    }

    let lock_timeout_ms = global.lock_timeout_ms.unwrap_or(DEFAULT_LOCK_TIMEOUT_MS);
    if lock_timeout_ms > MAX_LOCK_TIMEOUT_MS {
        return render_error(
            AgentError::usage(
                "invalid_args",
                format!("--lock-timeout-ms must be at most {MAX_LOCK_TIMEOUT_MS}"),
            ),
            global.compact,
        );
    }
    let lock_timeout = Duration::from_millis(lock_timeout_ms);

    let cmd = rest[0].as_str();
    let cmd_args = &rest[1..];

    let result: Result<(u8, Value), AgentError> = match cmd {
        "help" => {
            if !cmd_args.is_empty() {
                Err(AgentError::usage(
                    "invalid_args",
                    "`help` takes no arguments",
                ))
            } else {
                Ok((EXIT_OK, help_payload()))
            }
        }
        "capabilities" => {
            if !cmd_args.is_empty() {
                Err(AgentError::usage(
                    "invalid_args",
                    "`capabilities` takes no arguments",
                ))
            } else {
                Ok((EXIT_OK, capabilities_payload()))
            }
        }
        "schema" => handle_schema(cmd_args),
        "examples" => handle_examples(cmd_args),
        "inspect" => resolve_paths(&global).and_then(|paths| handle_inspect(&paths, cmd_args)),
        "validate" => resolve_paths(&global).and_then(|paths| handle_validate(&paths, cmd_args)),
        "patch" => resolve_paths(&global)
            .and_then(|paths| handle_patch(&paths, cmd_args, mock_stdin, lock_timeout)),
        "history" => resolve_paths(&global).and_then(|paths| handle_history(&paths, cmd_args)),
        "undo" => {
            resolve_paths(&global).and_then(|paths| handle_undo(&paths, cmd_args, lock_timeout))
        }
        "connect" => words::connect(cmd_args)
            .map(|v| (EXIT_OK, v))
            .map_err(tool_failed),
        "disconnect" => words::disconnect(cmd_args)
            .map(|v| (EXIT_OK, v))
            .map_err(tool_failed),
        other if let Some(tool) = words::tool(other) => resolve_paths(&global).and_then(|paths| {
            let stdin = || read_bounded_stdin(mock_stdin).map_err(|e| anyhow::anyhow!(e.message));
            words::run(&desk(paths, &global), tool, cmd_args, stdin)
                .map(|v| (EXIT_OK, v))
                .map_err(tool_failed)
        }),
        other => Err(AgentError::usage(
            "unknown_command",
            format!("unknown command {other:?}; run `glaze-ctl help` or `glaze-ctl capabilities`"),
        )),
    };

    match result {
        Ok((code, payload)) => render_ok(code, payload, global.compact),
        Err(err) => render_error(err, global.compact),
    }
}

fn tool_failed(error: anyhow::Error) -> AgentError {
    AgentError::usage("failed", format!("{error:#}"))
}

fn resolve_paths(global: &GlobalOpts) -> Result<AgentPaths, AgentError> {
    AgentPaths::resolve(global.config_dir.clone(), global.state_dir.clone())
        .map_err(|e| AgentError::io("paths_unavailable", format!("{e:#}"), None))
}

fn parse_global_opts(args: &[String]) -> Result<(GlobalOpts, Vec<String>), AgentError> {
    let mut global = GlobalOpts::default();
    let mut rest = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                global.help = true;
                i += 1;
            }
            "--compact" => {
                global.compact = true;
                i += 1;
            }
            "--config-dir" => {
                let value = args.get(i + 1).ok_or_else(|| {
                    AgentError::usage("invalid_args", "--config-dir requires a path")
                })?;
                global.config_dir = Some(PathBuf::from(value));
                i += 2;
            }
            "--state-dir" => {
                let value = args.get(i + 1).ok_or_else(|| {
                    AgentError::usage("invalid_args", "--state-dir requires a path")
                })?;
                global.state_dir = Some(PathBuf::from(value));
                i += 2;
            }
            "--lock-timeout-ms" => {
                let value = args.get(i + 1).ok_or_else(|| {
                    AgentError::usage("invalid_args", "--lock-timeout-ms requires an integer")
                })?;
                let parsed: u64 = value.parse().map_err(|_| {
                    AgentError::usage(
                        "invalid_args",
                        format!("invalid --lock-timeout-ms value {value:?}"),
                    )
                })?;
                global.lock_timeout_ms = Some(parsed);
                i += 2;
            }
            _ => {
                rest.push(args[i].clone());
                i += 1;
            }
        }
    }
    Ok((global, rest))
}

fn handle_schema(args: &[String]) -> Result<(u8, Value), AgentError> {
    if args.len() > 1 {
        return Err(AgentError::usage(
            "invalid_args",
            "`schema` accepts at most one document name (config|bars|widgets|integrations)",
        ));
    }
    let doc = match args.first() {
        Some(name) => Some(DocId::parse_name(name).ok_or_else(|| {
            AgentError::usage(
                "unknown_doc",
                format!(
                    "unknown document {name:?}; expected config, bars, widgets, or integrations"
                ),
            )
        })?),
        None => None,
    };
    Ok((EXIT_OK, schema_payload(doc)))
}

fn handle_examples(args: &[String]) -> Result<(u8, Value), AgentError> {
    if args.len() > 1 {
        return Err(AgentError::usage(
            "invalid_args",
            "`examples` accepts at most one topic name",
        ));
    }
    let payload = examples_payload(args.first().map(String::as_str))
        .map_err(|msg| AgentError::usage("unknown_topic", msg))?;
    Ok((EXIT_OK, payload))
}

fn handle_inspect(paths: &AgentPaths, args: &[String]) -> Result<(u8, Value), AgentError> {
    let mut selected: Vec<DocId> = Vec::new();
    let mut opts = InspectOptions {
        include_raw: true,
        include_effective: false,
        include_private: false,
        monitor: None,
    };
    let mut want_displays = false;
    let mut want_themes = false;
    let mut want_catalog = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--effective" => {
                opts.include_effective = true;
                i += 1;
            }
            "--displays" => {
                want_displays = true;
                i += 1;
            }
            "--themes" => {
                want_themes = true;
                i += 1;
            }
            "--widgets-catalog" => {
                want_catalog = true;
                i += 1;
            }
            "--include-private" => {
                opts.include_private = true;
                i += 1;
            }
            "--monitor" => {
                let value = args.get(i + 1).ok_or_else(|| {
                    AgentError::usage("invalid_args", "--monitor requires a display name")
                })?;
                opts.monitor = Some(value.clone());
                opts.include_effective = true;
                i += 2;
            }
            flag if flag.starts_with('-') => {
                return Err(AgentError::usage(
                    "invalid_args",
                    format!("unknown inspect flag {flag:?}"),
                ));
            }
            name => {
                let doc = DocId::parse_name(name).ok_or_else(|| {
                    AgentError::usage(
                        "unknown_doc",
                        format!("unknown document {name:?}; expected config, bars, widgets, or integrations"),
                    )
                })?;
                if !selected.contains(&doc) {
                    selected.push(doc);
                }
                i += 1;
            }
        }
    }

    if selected.is_empty() {
        selected.extend(DocId::ALL);
    }

    let (state, _) = StateSnapshot::capture(paths)
        .map_err(|e| AgentError::io("io_error", format!("{e:#}"), None))?;

    let mut documents = BTreeMap::new();
    for doc in selected {
        let report = inspect_doc(paths, doc, &opts);
        documents.insert(doc.as_str().to_owned(), report);
    }

    let mut payload = serde_json::Map::new();
    payload.insert(
        "state".into(),
        serde_json::to_value(&state).unwrap_or(Value::Null),
    );
    payload.insert(
        "documents".into(),
        serde_json::to_value(&documents).unwrap_or(Value::Null),
    );
    payload.insert(
        "private_redacted".into(),
        Value::Bool(!opts.include_private),
    );

    if want_displays {
        let grid_spec = current_grid_spec(paths);
        payload.insert(
            "displays".into(),
            serde_json::to_value(inspect_displays(&grid_spec)).unwrap_or(Value::Null),
        );
    }
    if want_themes {
        let active_theme = documents
            .get("config")
            .and_then(|r| r.raw.as_ref())
            .and_then(|v| v.get("theme"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| {
                let cfg = inspect_doc(
                    paths,
                    DocId::Config,
                    &InspectOptions {
                        include_raw: false,
                        include_effective: true,
                        include_private: false,
                        monitor: None,
                    },
                );
                cfg.effective
                    .and_then(|v| v.get("theme").and_then(Value::as_str).map(str::to_owned))
                    .unwrap_or_else(|| glaze_theme::DEFAULT_THEME.to_owned())
            });
        payload.insert(
            "themes".into(),
            serde_json::to_value(inspect_themes(paths, &active_theme)).unwrap_or(Value::Null),
        );
    }
    if want_catalog {
        payload.insert(
            "widgets_catalog".into(),
            serde_json::to_value(inspect_widgets_catalog()).unwrap_or(Value::Null),
        );
    }

    Ok((EXIT_OK, Value::Object(payload)))
}

fn handle_validate(paths: &AgentPaths, args: &[String]) -> Result<(u8, Value), AgentError> {
    let mut selected: Vec<DocId> = Vec::new();
    for arg in args {
        if arg.starts_with('-') {
            return Err(AgentError::usage(
                "invalid_args",
                format!("unknown validate flag {arg:?}"),
            ));
        }
        let doc = DocId::parse_name(arg).ok_or_else(|| {
            AgentError::usage(
                "unknown_doc",
                format!(
                    "unknown document {arg:?}; expected config, bars, widgets, or integrations"
                ),
            )
        })?;
        if !selected.contains(&doc) {
            selected.push(doc);
        }
    }
    if selected.is_empty() {
        selected.extend(DocId::ALL);
    }

    let (state, _) = StateSnapshot::capture(paths)
        .map_err(|e| AgentError::io("io_error", format!("{e:#}"), None))?;

    let opts = InspectOptions {
        include_raw: false,
        include_effective: false,
        include_private: false,
        monitor: None,
    };
    let mut documents = BTreeMap::new();
    let mut all_valid = true;
    for doc in selected {
        let report = inspect_doc(paths, doc, &opts);
        if !report.valid {
            all_valid = false;
        }
        documents.insert(doc.as_str().to_owned(), report);
    }

    let exit_code = if all_valid { EXIT_OK } else { EXIT_VALIDATION };
    Ok((
        exit_code,
        json!({
            "valid": all_valid,
            "state": state,
            "documents": documents
        }),
    ))
}

fn handle_patch(
    paths: &AgentPaths,
    args: &[String],
    mock_stdin: Option<&[u8]>,
    lock_timeout: Duration,
) -> Result<(u8, Value), AgentError> {
    let mut apply = false;
    let mut expected_state: Option<String> = None;
    let mut summary: Option<String> = None;
    let mut include_private = false;
    let mut input_json: Option<String> = None;
    let mut input_file: Option<PathBuf> = None;
    let mut use_stdin = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--apply" => {
                apply = true;
                i += 1;
            }
            "--preview" | "--dry-run" => {
                apply = false;
                i += 1;
            }
            "--include-private" => {
                include_private = true;
                i += 1;
            }
            "--stdin" => {
                use_stdin = true;
                i += 1;
            }
            "--expected-state" => {
                let value = args.get(i + 1).ok_or_else(|| {
                    AgentError::usage("invalid_args", "--expected-state requires a state token")
                })?;
                expected_state = Some(value.clone());
                i += 2;
            }
            "--summary" => {
                let value = args
                    .get(i + 1)
                    .ok_or_else(|| AgentError::usage("invalid_args", "--summary requires text"))?;
                summary = Some(value.clone());
                i += 2;
            }
            "--json" => {
                let value = args.get(i + 1).ok_or_else(|| {
                    AgentError::usage("invalid_args", "--json requires a JSON string")
                })?;
                input_json = Some(value.clone());
                i += 2;
            }
            "--file" | "--input" => {
                let value = args.get(i + 1).ok_or_else(|| {
                    AgentError::usage("invalid_args", "--file requires a file path or '-'")
                })?;
                if value == "-" {
                    use_stdin = true;
                } else {
                    input_file = Some(PathBuf::from(value));
                }
                i += 2;
            }
            other => {
                return Err(AgentError::usage(
                    "invalid_args",
                    format!("unknown patch argument {other:?}"),
                ));
            }
        }
    }

    let source_count = usize::from(input_json.is_some())
        + usize::from(input_file.is_some())
        + usize::from(use_stdin);
    if source_count == 0 {
        return Err(AgentError::usage(
            "missing_input",
            "patch requires one input source: --json <JSON>, --file <PATH>, or --stdin",
        ));
    }
    if source_count > 1 {
        return Err(AgentError::usage(
            "ambiguous_input",
            "provide only one of --json, --file, or --stdin",
        ));
    }

    let raw_text = if let Some(text) = input_json {
        if text.len() > MAX_PATCH_INPUT_BYTES {
            return Err(AgentError::usage(
                "input_too_large",
                format!("patch input exceeds maximum of {MAX_PATCH_INPUT_BYTES} bytes"),
            ));
        }
        text
    } else if let Some(path) = input_file {
        read_bounded_file(&path)?
    } else {
        read_bounded_stdin(mock_stdin)?
    };

    let request: PatchRequest = serde_json::from_str(&raw_text)
        .map_err(|e| AgentError::usage("invalid_json", format!("invalid patch JSON: {e}")))?;

    let report = if apply {
        apply_patch(
            paths,
            &request,
            expected_state.as_deref(),
            summary.as_deref(),
            lock_timeout,
            include_private,
        )?
    } else {
        preview_patch(paths, &request, summary.as_deref(), include_private)?
    };

    let value = serde_json::to_value(&report)
        .map_err(|e| AgentError::io("serialize_error", e.to_string(), None))?;
    Ok((EXIT_OK, value))
}

fn handle_history(paths: &AgentPaths, args: &[String]) -> Result<(u8, Value), AgentError> {
    let mut limit = MAX_HISTORY_ENTRIES;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--limit" => {
                let value = args.get(i + 1).ok_or_else(|| {
                    AgentError::usage("invalid_args", "--limit requires a positive integer")
                })?;
                limit = value.parse::<usize>().map_err(|_| {
                    AgentError::usage("invalid_args", format!("invalid --limit value {value:?}"))
                })?;
                if limit == 0 || limit > MAX_HISTORY_ENTRIES {
                    return Err(AgentError::usage(
                        "invalid_args",
                        format!("--limit must be between 1 and {MAX_HISTORY_ENTRIES}"),
                    ));
                }
                i += 2;
            }
            other => {
                return Err(AgentError::usage(
                    "invalid_args",
                    format!("unknown history argument {other:?}"),
                ));
            }
        }
    }

    let index = HistoryIndex::load(paths)
        .map_err(|e| AgentError::io("history_error", format!("{e:#}"), None))?;
    let entries: Vec<_> = index.entries.iter().rev().take(limit).cloned().collect();
    Ok((
        EXIT_OK,
        json!({
            "count": entries.len(),
            "total": index.entries.len(),
            "entries": entries,
            "limits": {
                "max_entries": MAX_HISTORY_ENTRIES,
                "max_total_bytes": MAX_HISTORY_TOTAL_BYTES
            }
        }),
    ))
}

fn handle_undo(
    paths: &AgentPaths,
    args: &[String],
    lock_timeout: Duration,
) -> Result<(u8, Value), AgentError> {
    let mut apply = false;
    let mut id: Option<String> = None;
    let mut expected_state: Option<String> = None;
    let mut include_private = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--apply" => {
                apply = true;
                i += 1;
            }
            "--preview" | "--dry-run" => {
                apply = false;
                i += 1;
            }
            "--include-private" => {
                include_private = true;
                i += 1;
            }
            "--id" => {
                let value = args.get(i + 1).ok_or_else(|| {
                    AgentError::usage("invalid_args", "--id requires a history id")
                })?;
                id = Some(value.clone());
                i += 2;
            }
            "--expected-state" => {
                let value = args.get(i + 1).ok_or_else(|| {
                    AgentError::usage("invalid_args", "--expected-state requires a state token")
                })?;
                expected_state = Some(value.clone());
                i += 2;
            }
            other => {
                return Err(AgentError::usage(
                    "invalid_args",
                    format!("unknown undo argument {other:?}"),
                ));
            }
        }
    }

    let report = if apply {
        apply_undo(
            paths,
            id.as_deref(),
            expected_state.as_deref(),
            lock_timeout,
            include_private,
        )?
    } else {
        preview_undo(paths, id.as_deref(), include_private)?
    };

    let value = serde_json::to_value(&report)
        .map_err(|e| AgentError::io("serialize_error", e.to_string(), None))?;
    Ok((EXIT_OK, value))
}

fn read_bounded_file(path: &std::path::Path) -> Result<String, AgentError> {
    let file = std::fs::File::open(path)
        .map_err(|e| AgentError::io("io_error", format!("opening patch file: {e}"), None))?;
    read_bounded_reader(file)
}

fn read_bounded_stdin(mock_stdin: Option<&[u8]>) -> Result<String, AgentError> {
    match mock_stdin {
        Some(bytes) => read_bounded_reader(bytes),
        None => read_bounded_reader(std::io::stdin().lock()),
    }
}

fn read_bounded_reader<R: Read>(reader: R) -> Result<String, AgentError> {
    let mut buf = Vec::new();
    let limit = (MAX_PATCH_INPUT_BYTES as u64) + 1;
    reader
        .take(limit)
        .read_to_end(&mut buf)
        .map_err(|e| AgentError::io("io_error", format!("reading patch input: {e}"), None))?;
    if buf.len() > MAX_PATCH_INPUT_BYTES {
        return Err(AgentError::usage(
            "input_too_large",
            format!("patch input exceeds maximum of {MAX_PATCH_INPUT_BYTES} bytes"),
        ));
    }
    String::from_utf8(buf)
        .map_err(|_| AgentError::usage("invalid_utf8", "patch input must be valid UTF-8"))
}

fn render_ok(exit_code: u8, payload: Value, compact: bool) -> CliOutput {
    let ok = exit_code == EXIT_OK;
    let envelope = match payload {
        Value::Object(map) => {
            let mut ordered = serde_json::Map::new();
            ordered.insert("ok".into(), Value::Bool(ok));
            for (k, v) in map {
                ordered.insert(k, v);
            }
            Value::Object(ordered)
        }
        other => json!({ "ok": ok, "data": other }),
    };
    CliOutput {
        exit_code,
        stdout: serialize_json(&envelope, compact),
    }
}

fn render_error(err: AgentError, compact: bool) -> CliOutput {
    let code = if err.exit_code == 0 {
        EXIT_USAGE
    } else {
        err.exit_code
    };
    let envelope = json!({
        "ok": false,
        "error": err
    });
    CliOutput {
        exit_code: code,
        stdout: serialize_json(&envelope, compact),
    }
}

fn serialize_json(value: &Value, compact: bool) -> String {
    let rendered = if compact {
        serde_json::to_string(value)
    } else {
        serde_json::to_string_pretty(value)
    }
    .unwrap_or_else(|_| {
        r#"{"ok":false,"error":{"code":"serialize_error","message":"failed to format JSON"}}"#
            .into()
    });
    format!("{rendered}\n")
}
