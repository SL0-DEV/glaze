//! Focused isolated-directory tests for `glaze-ctl`.
//!
//! Every test runs inside its own unique temporary directory under `%TEMP%` via `--config-dir` /
//! `AgentPaths::for_test`, never mutating process environment variables, `%APPDATA%`,
//! `%LOCALAPPDATA%`, or the live desktop.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};

use crate::agent::cli::{CliOutput, MAX_PATCH_INPUT_BYTES, execute};
use crate::agent::docs::DocId;
use crate::agent::patch::{
    EXIT_CONFLICT, EXIT_IO, EXIT_OK, EXIT_POLICY, EXIT_USAGE, EXIT_VALIDATION, MAX_OPS_PER_PATCH,
};
use crate::agent::privacy::{REDACTED, REDACTED_SECRET};
use crate::agent::store::{AgentPaths, MAX_HISTORY_ENTRIES, ProfileLock};

static COUNTER: AtomicU64 = AtomicU64::new(1);

struct TestDir {
    root: PathBuf,
    paths: AgentPaths,
}

impl TestDir {
    fn new(label: &str) -> Self {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "glaze-ctl-test-{label}-{}-{seq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let paths = AgentPaths::for_test(&root);
        std::fs::create_dir_all(&paths.config_dir).expect("create config dir");
        std::fs::create_dir_all(&paths.state_dir).expect("create state dir");
        Self { root, paths }
    }

    fn write_doc(&self, doc: DocId, content: &str) {
        std::fs::write(self.paths.doc_path(doc), content).expect("write test doc");
    }

    fn read_doc(&self, doc: DocId) -> Option<String> {
        match std::fs::read_to_string(self.paths.doc_path(doc)) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => panic!("unexpected read error: {e}"),
        }
    }

    fn run(&self, extra_args: &[&str]) -> (u8, Value) {
        self.run_with_stdin(extra_args, None)
    }

    fn run_with_stdin(&self, extra_args: &[&str], stdin: Option<&[u8]>) -> (u8, Value) {
        let mut args = vec![
            "--config-dir".to_owned(),
            self.paths.config_dir.display().to_string(),
            "--state-dir".to_owned(),
            self.paths.state_dir.display().to_string(),
        ];
        args.extend(extra_args.iter().map(|s| (*s).to_owned()));
        let out: CliOutput = execute(&args, stdin);
        let json: Value = serde_json::from_str(&out.stdout)
            .unwrap_or_else(|e| panic!("CLI stdout was not valid JSON ({e}): {}", out.stdout));
        (out.exit_code, json)
    }

    fn config_path(&self, name: &str) -> PathBuf {
        self.paths.config_dir.join(name)
    }

    fn state_dir(&self) -> &Path {
        &self.paths.state_dir
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn discoverable_help_capabilities_schema_and_examples_return_valid_json() {
    let dir = TestDir::new("discover");

    let plain = execute(&["--help".into()], None);
    assert_eq!(plain.exit_code, EXIT_OK);
    assert!(plain.stdout.contains("glaze-ctl"));
    assert!(plain.stdout.contains("--expected-state"));

    let (code, help) = dir.run(&["help"]);
    assert_eq!(code, EXIT_OK);
    assert_eq!(help["ok"], true);
    assert!(help["commands"].as_array().is_some_and(|a| a.len() >= 8));

    let (code, caps) = dir.run(&["capabilities"]);
    assert_eq!(code, EXIT_OK);
    assert_eq!(caps["ok"], true);
    assert_eq!(caps["local_only"], true);
    assert_eq!(caps["preview_by_default"], true);
    assert_eq!(caps["requires_expected_state_on_apply"], true);
    assert!(
        caps["catalogs"]["builtin_widgets"]
            .as_array()
            .is_some_and(|w| w.iter().any(|v| v == "clock"))
    );

    let (code, schema) = dir.run(&["schema"]);
    assert_eq!(code, EXIT_OK);
    assert!(schema["documents"]["config"].is_object());
    assert!(schema["documents"]["bars"].is_object());
    assert!(schema["documents"]["widgets"].is_object());
    assert!(schema["documents"]["integrations"].is_object());

    let (code, cfg_schema) = dir.run(&["schema", "config"]);
    assert_eq!(code, EXIT_OK);
    assert_eq!(cfg_schema["doc"], "config");
    assert!(cfg_schema["schema"]["paths"]["/look/windows"].is_object());

    let (code, examples) = dir.run(&["examples", "widgets"]);
    assert_eq!(code, EXIT_OK);
    assert_eq!(examples["topic"], "widgets");
    assert!(examples["example"]["patch"]["ops"].is_array());
    let (_, guide) = dir.run(&["examples"]);
    for (topic, sample) in guide["examples"].as_object().unwrap() {
        let Some(patch) = sample.get("patch") else {
            continue;
        };
        let (status, result) = dir.run(&["patch", "--json", &patch.to_string()]);
        assert_eq!(status, EXIT_OK, "invalid example {topic}: {result}");
        assert_eq!(result["applied"], false);
    }
}

#[test]
fn absent_files_validate_as_defaults_and_noop_removal_creates_nothing() {
    let dir = TestDir::new("absent");

    let (code, val) = dir.run(&["validate"]);
    assert_eq!(code, EXIT_OK);
    assert_eq!(val["ok"], true);
    assert_eq!(val["valid"], true);
    for name in ["config", "bars", "widgets", "integrations"] {
        assert_eq!(val["documents"][name]["exists"], false);
        assert_eq!(val["documents"][name]["status"], "absent_defaults");
    }

    let (code, insp) = dir.run(&["inspect", "--effective"]);
    assert_eq!(code, EXIT_OK);
    assert_eq!(insp["documents"]["config"]["effective"]["theme"], "aurora");
    let token = insp["state"]["state_token"]
        .as_str()
        .expect("state token")
        .to_owned();

    // Removing a missing key from an absent file is a clean no-op and must not create any file.
    let patch = json!({
        "summary": "No-op removal",
        "ops": [
            { "op": "remove", "doc": "config", "path": "/look/accent" },
            { "op": "remove", "doc": "bars", "path": "/overrides/DISPLAY2" }
        ]
    })
    .to_string();

    let (code, applied) = dir.run(&[
        "patch",
        "--apply",
        "--expected-state",
        &token,
        "--json",
        &patch,
    ]);
    assert_eq!(code, EXIT_OK);
    assert_eq!(applied["noop"], true);
    assert_eq!(applied["applied"], false);
    assert!(applied["history_id"].is_null());
    assert!(dir.read_doc(DocId::Config).is_none());
    assert!(dir.read_doc(DocId::Bars).is_none());

    let (code, hist) = dir.run(&["history"]);
    assert_eq!(code, EXIT_OK);
    assert_eq!(hist["total"], 0);
}

#[test]
fn preview_by_default_writes_nothing_then_apply_edits_all_four_files_and_preserves_untouched_fields()
 {
    let dir = TestDir::new("edit-all");

    // Seed existing files with fields that must survive untouched (including legacy integrations.t3
    // and existing custom bars vars).
    dir.write_doc(
        DocId::Config,
        r##"{"theme":"aurora","look":{"accent":"#112233","windows":{"corners":"round"}}}"##,
    );
    dir.write_doc(
        DocId::Bars,
        r#"{"version":1,"vars":{"--custom-glow":"8px"},"top":{"height":32}}"#,
    );
    dir.write_doc(
        DocId::Integrations,
        r#"{"media":{"enabled":true},"t3":{"enabled":false,"endpoint":"ws://127.0.0.1:3773/ws","threadLinks":{"abc":"https://example.com/t/abc"}}}"#,
    );

    let patch = json!({
        "summary": "Configure dark look, multi-display bars, widgets, and notifications",
        "ops": [
            { "op": "set", "doc": "config", "path": "/theme", "value": "rain-city" },
            { "op": "set", "doc": "config", "path": "/look/style", "value": "liquid" },
            { "op": "set", "doc": "config", "path": "/look/appearance", "value": "dark" },
            { "op": "set", "doc": "config", "path": "/look/windows/accent", "value": null },
            { "op": "remove", "doc": "config", "path": "/look/accent" },
            { "op": "set", "doc": "config", "path": "/system/show_extensions", "value": true },
            { "op": "set", "doc": "config", "path": "/system/power_mode", "value": "balanced" },
            { "op": "set", "doc": "bars", "path": "/dock/enabled", "value": true },
            { "op": "set", "doc": "bars", "path": "/overrides/DISPLAY2/top/height", "value": 26 },
            {
                "op": "widget_add",
                "widget": "clock",
                "monitor": r"\\.\DISPLAY1",
                "cell": [0, 0],
                "size": [6, 4],
                "appearance": { "surface": "glass", "opacity": 0.5 }
            },
            {
                "op": "widget_move",
                "instance": "clock-1",
                "monitor": r"\\.\DISPLAY2",
                "cell": [2, 1],
                "size": [8, 4]
            },
            {
                "op": "widget_set_settings",
                "instance": "clock-1",
                "values": { "customNote": "kept" }
            },
            {
                "op": "widget_set_appearance",
                "instance": "clock-1",
                "values": { "opacity": null, "radius": 18 }
            },
            { "op": "set", "doc": "integrations", "path": "/notifications/enabled", "value": true },
            { "op": "set", "doc": "integrations", "path": "/notifications/showText", "value": false }
        ]
    })
    .to_string();

    // Default patch invocation is preview-only: nothing changes on disk.
    let (code, preview) = dir.run_with_stdin(&["patch", "--stdin"], Some(patch.as_bytes()));
    assert_eq!(code, EXIT_OK);
    assert_eq!(preview["mode"], "preview");
    assert_eq!(preview["applied"], false);
    assert_eq!(preview["changed"], true);
    assert_eq!(preview["noop"], false);
    assert!(dir.read_doc(DocId::Widgets).is_none());
    assert!(dir.read_doc(DocId::Config).unwrap().contains("aurora"));

    let expected_state = preview["expected_state"]
        .as_str()
        .expect("expected_state")
        .to_owned();

    // Explicit apply writes all four files and records one history step.
    let (code, applied) = dir.run_with_stdin(
        &[
            "patch",
            "--apply",
            "--expected-state",
            &expected_state,
            "--stdin",
        ],
        Some(patch.as_bytes()),
    );
    assert_eq!(code, EXIT_OK);
    assert_eq!(applied["mode"], "apply");
    assert_eq!(applied["applied"], true);
    assert!(applied["history_id"].as_str().is_some());

    // Verify with real owning parsers directly!
    let cfg_text = dir.read_doc(DocId::Config).expect("config written");
    let cfg = glaze_config::Config::parse(&cfg_text).expect("valid config.json");
    assert_eq!(cfg.theme, "rain-city");
    assert_eq!(cfg.look.accent, None);
    assert_eq!(
        cfg.look.windows.accent,
        Some(None),
        "tri-state null preserved"
    );
    assert_eq!(
        cfg.look.windows.corners,
        Some(Some(glaze_config::Corners::Round))
    );
    assert_eq!(cfg.system.show_extensions, Some(true));
    assert_eq!(
        cfg.system.power_mode,
        Some(glaze_config::PowerMode::Balanced)
    );

    let bars_text = dir.read_doc(DocId::Bars).expect("bars written");
    let bars = glaze_bars::BarsConfig::parse(&bars_text).expect("valid bars.json");
    assert!(bars.dock.enabled);
    assert_eq!(bars.vars.get("--custom-glow"), Some(&json!("8px")));
    let d2 = bars
        .for_monitor(r"\\.\DISPLAY2", false)
        .expect("DISPLAY2 override");
    assert_eq!(d2.top.height, 26.0);

    let widgets_text = dir.read_doc(DocId::Widgets).expect("widgets written");
    let layout = glaze_widgets::layout::Layout::parse(&widgets_text).expect("valid widgets.json");
    let clock = layout.get("clock-1").expect("clock-1 placed");
    assert_eq!(clock.monitor, r"\\.\DISPLAY2");
    assert_eq!(clock.cell, [2, 1]);
    assert_eq!(clock.size, [8, 4]);
    assert_eq!(clock.settings.get("customNote"), Some(&json!("kept")));
    assert_eq!(clock.appearance.opacity, None, "null cleared opacity");
    assert_eq!(clock.appearance.radius, Some(18.0));

    let integ_text = dir
        .read_doc(DocId::Integrations)
        .expect("integrations written");
    let integ =
        glaze_integrations::config::Config::parse(&integ_text).expect("valid integrations.json");
    assert!(integ.notifications.enabled);
    assert!(!integ.notifications.show_text);
    // Untouched legacy `t3` raw section survived on disk because we patched raw JSON!
    let integ_raw: Value = serde_json::from_str(&integ_text).unwrap();
    assert_eq!(integ_raw["t3"]["endpoint"], "ws://127.0.0.1:3773/ws");
}

#[test]
fn privacy_redacts_private_and_secret_fields_and_blocks_unsafe_mutations() {
    let dir = TestDir::new("privacy");

    dir.write_doc(
        DocId::Bars,
        r#"{"version":1,"dock":{"pinned":[{"path":"C:\\Users\\alice\\secret-app.exe","name":"Work"}]}}"#,
    );
    dir.write_doc(
        DocId::Widgets,
        r#"{"version":2,"instances":[{"instance":"notes-1","widget":"notes","monitor":"\\\\.\\DISPLAY1","cell":[0,0],"size":[4,4],"settings":{"text":"my private diary","apiToken":"should-never-appear"}}]}"#,
    );
    dir.write_doc(
        DocId::Integrations,
        r#"{"notifications":{"enabled":true,"appIds":{"C:\\Users\\alice\\app.exe":"App.Id"}},"grok":{"enabled":false,"routines":[{"id":"daily","title":"Daily","url":"https://hooks.example.com/private","input":{"prompt":"secret"}}]},"t3":{"endpoint":"ws://127.0.0.1:3773/ws"}}"#,
    );

    // Default inspect redacts private values AND secret/legacy keys.
    let (code, insp) = dir.run(&["inspect"]);
    assert_eq!(code, EXIT_OK);
    let dumped = insp.to_string();
    assert!(!dumped.contains("my private diary"));
    assert!(!dumped.contains("should-never-appear"));
    assert!(!dumped.contains("secret-app.exe"));
    assert!(!dumped.contains("alice"));
    assert!(!dumped.contains("hooks.example.com"));
    assert!(!dumped.contains("127.0.0.1:3773"));
    assert_eq!(
        insp["documents"]["widgets"]["raw"]["instances"][0]["settings"]["text"],
        REDACTED
    );
    assert_eq!(
        insp["documents"]["widgets"]["raw"]["instances"][0]["settings"]["apiToken"],
        REDACTED_SECRET
    );
    assert_eq!(
        insp["documents"]["integrations"]["raw"]["t3"],
        REDACTED_SECRET
    );

    // Even with --include-private, secret-like keys and legacy t3 remain unconditionally redacted.
    let (code, priv_insp) = dir.run(&["inspect", "--include-private"]);
    assert_eq!(code, EXIT_OK);
    let priv_dumped = priv_insp.to_string();
    assert!(priv_dumped.contains("my private diary"));
    assert!(!priv_dumped.contains("should-never-appear"));
    assert!(!priv_dumped.contains("127.0.0.1:3773"));

    // Policy blocks credentials, command injection, webhooks, and version tampering.
    let blocked_cases = [
        (
            "credential_rejected",
            json!({"ops":[{"op":"widget_set_settings","instance":"notes-1","values":{"api_token":"abc"}}]}),
        ),
        (
            "policy_denied",
            json!({"ops":[{"op":"set","doc":"config","path":"/desktop_menu/items","value":[{"label":"Run","command":"cmd.exe"}]}]}),
        ),
        (
            "policy_denied",
            json!({"ops":[{"op":"set","doc":"bars","path":"/modules/custom:evil/command","value":"powershell.exe"}]}),
        ),
        (
            "policy_denied",
            json!({"ops":[{"op":"set","doc":"bars","path":"/overrides/DISPLAY2/modules/clock/click/left","value":{"exec":"calc.exe"}}]}),
        ),
        (
            "policy_denied",
            json!({"ops":[{"op":"set","doc":"integrations","path":"/grok/routines","value":[]}]}),
        ),
        (
            "policy_denied",
            json!({"ops":[{"op":"set","doc":"bars","path":"/version","value":2}]}),
        ),
        (
            "policy_denied",
            json!({"ops":[{"op":"set","doc":"widgets","path":"/version","value":1}]}),
        ),
    ];

    for (expected_code, body) in blocked_cases {
        let (code, resp) = dir.run(&["patch", "--json", &body.to_string()]);
        assert_eq!(code, EXIT_POLICY, "case {body} returned {resp}");
        assert_eq!(resp["ok"], false);
        assert_eq!(resp["error"]["code"], expected_code);
    }
}

#[test]
fn invalid_inputs_bad_schema_and_malformed_or_newer_files_are_rejected_without_touching_disk() {
    let dir = TestDir::new("invalid");

    // Oversized input rejected before JSON parsing.
    let huge = vec![b' '; MAX_PATCH_INPUT_BYTES + 16];
    let (code, resp) = dir.run_with_stdin(&["patch", "--stdin"], Some(&huge));
    assert_eq!(code, EXIT_USAGE);
    assert_eq!(resp["error"]["code"], "input_too_large");

    // Too many ops rejected.
    let many_ops: Vec<Value> = (0..=MAX_OPS_PER_PATCH)
        .map(|_| json!({"op":"set","doc":"config","path":"/paused","value":true}))
        .collect();
    let (code, resp) = dir.run(&["patch", "--json", &json!({"ops": many_ops}).to_string()]);
    assert_eq!(code, EXIT_USAGE);
    assert_eq!(resp["error"]["code"], "too_many_ops");

    // Invalid value ranges rejected by real owning parsers.
    for bad_op in [
        json!({"op":"set","doc":"config","path":"/look/material/clarity","value":2.5}),
        json!({"op":"set","doc":"config","path":"/engine/fps","value":0}),
        json!({"op":"set","doc":"config","path":"/system/power_mode","value":"turbo"}),
        json!({"op":"set","doc":"bars","path":"/top/height","value":4}),
        json!({"op":"set","doc":"config","path":"/bad~2escape","value":true}),
    ] {
        let (code, resp) = dir.run(&["patch", "--json", &json!({"ops":[bad_op]}).to_string()]);
        assert_eq!(code, EXIT_VALIDATION, "expected validation failure: {resp}");
    }

    // Existing malformed file and newer-format file are reported and never overwritten.
    let malformed = "{\n  broken\n}";
    let newer = r#"{"future_field":true}"#;
    dir.write_doc(DocId::Config, malformed);
    dir.write_doc(DocId::Bars, newer);

    let (code, val) = dir.run(&["validate"]);
    assert_eq!(code, EXIT_VALIDATION);
    assert_eq!(val["valid"], false);
    assert_eq!(val["documents"]["config"]["status"], "malformed");
    assert_eq!(val["documents"]["config"]["error_line"], 2);
    assert_eq!(val["documents"]["bars"]["status"], "newer_format");

    let token = val["state"]["state_token"].as_str().unwrap().to_owned();
    let (code, resp) = dir.run(&[
        "patch",
        "--apply",
        "--expected-state",
        &token,
        "--json",
        r#"{"ops":[{"op":"set","doc":"bars","path":"/top/enabled","value":false}]}"#,
    ]);
    assert_eq!(code, EXIT_VALIDATION);
    assert_eq!(resp["error"]["code"], "newer_format");
    assert_eq!(dir.read_doc(DocId::Config).as_deref(), Some(malformed));
    assert_eq!(dir.read_doc(DocId::Bars).as_deref(), Some(newer));
}

#[test]
fn concurrent_human_edit_and_profile_lock_prevent_overwriting_changes() {
    let dir = TestDir::new("concurrency");
    dir.write_doc(DocId::Config, r#"{"theme":"aurora"}"#);

    // 1) Human modifies config.json between preview and apply -> stale_state conflict.
    let patch = r#"{"summary":"Switch theme","ops":[{"op":"set","doc":"config","path":"/theme","value":"rain-city"}]}"#;
    let (code, preview) = dir.run(&["patch", "--json", patch]);
    assert_eq!(code, EXIT_OK);
    let stale_token = preview["expected_state"].as_str().unwrap().to_owned();

    // Human edits the file directly.
    dir.write_doc(DocId::Config, r#"{"theme":"seascape","paused":true}"#);

    let (code, resp) = dir.run(&[
        "patch",
        "--apply",
        "--expected-state",
        &stale_token,
        "--json",
        patch,
    ]);
    assert_eq!(code, EXIT_CONFLICT);
    assert_eq!(resp["error"]["code"], "stale_state");
    assert!(dir.read_doc(DocId::Config).unwrap().contains("seascape"));

    // 2) Active ProfileLock causes a concurrent invocation to fail cleanly with lock_busy.
    let (_, fresh) = dir.run(&["inspect"]);
    let fresh_token = fresh["state"]["state_token"].as_str().unwrap().to_owned();
    let held_lock =
        ProfileLock::acquire(&dir.paths, Duration::from_millis(100)).expect("acquire test lock");
    let (code, busy) = dir.run(&[
        "--lock-timeout-ms",
        "60",
        "patch",
        "--apply",
        "--expected-state",
        &fresh_token,
        "--json",
        patch,
    ]);
    assert_eq!(code, EXIT_CONFLICT);
    assert_eq!(busy["error"]["code"], "lock_busy");
    drop(held_lock);

    // 3) Two threads racing apply with the same expected_state: exactly one wins, one gets stale_state.
    let cfg_dir = dir.paths.config_dir.display().to_string();
    let st_dir = dir.paths.state_dir.display().to_string();
    let t1_tok = fresh_token.clone();
    let t2_tok = fresh_token;
    let cfg1 = cfg_dir.clone();
    let st1 = st_dir.clone();

    let h1 = std::thread::spawn(move || {
        execute(
            &[
                "--config-dir".into(),
                cfg1,
                "--state-dir".into(),
                st1,
                "patch".into(),
                "--apply".into(),
                "--expected-state".into(),
                t1_tok,
                "--json".into(),
                r#"{"ops":[{"op":"set","doc":"config","path":"/theme","value":"aurora"}]}"#.into(),
            ],
            None,
        )
    });
    let h2 = std::thread::spawn(move || {
        execute(
            &[
                "--config-dir".into(),
                cfg_dir,
                "--state-dir".into(),
                st_dir,
                "patch".into(),
                "--apply".into(),
                "--expected-state".into(),
                t2_tok,
                "--json".into(),
                r#"{"ops":[{"op":"set","doc":"config","path":"/theme","value":"rain-city"}]}"#
                    .into(),
            ],
            None,
        )
    });

    let r1 = h1.join().expect("thread 1");
    let r2 = h2.join().expect("thread 2");
    let codes = [r1.exit_code, r2.exit_code];
    assert!(
        (codes == [EXIT_OK, EXIT_CONFLICT]) || (codes == [EXIT_CONFLICT, EXIT_OK]),
        "expected one success and one conflict, got {codes:?} ({} / {})",
        r1.stdout,
        r2.stdout
    );
}

#[test]
fn undo_restores_modified_and_deletes_created_files_and_refuses_diverged_state() {
    let dir = TestDir::new("undo");
    let original_config = "{\n  \"theme\": \"aurora\"\n}\n";
    dir.write_doc(DocId::Config, original_config);

    let (_, insp) = dir.run(&["inspect"]);
    let token = insp["state"]["state_token"].as_str().unwrap().to_owned();

    let patch = json!({
        "summary": "Change theme and create widgets.json",
        "ops": [
            { "op": "set", "doc": "config", "path": "/theme", "value": "rain-city" },
            { "op": "widget_add", "widget": "clock", "monitor": r"\\.\DISPLAY1", "cell": [0, 0], "size": [6, 4] }
        ]
    })
    .to_string();

    let (code, applied) = dir.run(&[
        "patch",
        "--apply",
        "--expected-state",
        &token,
        "--json",
        &patch,
    ]);
    assert_eq!(code, EXIT_OK);
    let history_id = applied["history_id"].as_str().unwrap().to_owned();
    let after_token = applied["state_after"]["state_token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(dir.read_doc(DocId::Widgets).is_some());

    // Undo preview does not touch disk.
    let (code, undo_prev) = dir.run(&["undo"]);
    assert_eq!(code, EXIT_OK);
    assert_eq!(undo_prev["mode"], "preview");
    assert_eq!(undo_prev["applied"], false);
    assert_eq!(undo_prev["history_id"], history_id);
    assert_eq!(undo_prev["matches_recorded_after"], true);
    assert!(dir.read_doc(DocId::Widgets).is_some());

    // Apply undo restores config.json verbatim and removes newly created widgets.json.
    let (code, undone) = dir.run(&["undo", "--apply", "--expected-state", &after_token]);
    assert_eq!(code, EXIT_OK);
    assert_eq!(undone["applied"], true);
    assert_eq!(
        dir.read_doc(DocId::Config).as_deref(),
        Some(original_config)
    );
    assert!(dir.read_doc(DocId::Widgets).is_none());

    // Repeating undo on the same id fails with already_undone.
    let after_undo_token = undone["state_after"]["state_token"]
        .as_str()
        .unwrap()
        .to_owned();
    let (code, again) = dir.run(&[
        "undo",
        "--id",
        &history_id,
        "--apply",
        "--expected-state",
        &after_undo_token,
    ]);
    assert_eq!(code, EXIT_CONFLICT);
    assert_eq!(again["error"]["code"], "already_undone");

    // Apply another patch, then human edits config.json -> undo refuses diverged_from_history.
    let (code, applied2) = dir.run(&[
        "patch",
        "--apply",
        "--expected-state",
        &after_undo_token,
        "--json",
        r#"{"ops":[{"op":"set","doc":"config","path":"/paused","value":true}]}"#,
    ]);
    assert_eq!(code, EXIT_OK);
    let id2 = applied2["history_id"].as_str().unwrap().to_owned();

    dir.write_doc(DocId::Config, r#"{"theme":"seascape","paused":false}"#);
    let (_, after_human) = dir.run(&["inspect"]);
    let human_token = after_human["state"]["state_token"]
        .as_str()
        .unwrap()
        .to_owned();

    let (code, diverged) = dir.run(&[
        "undo",
        "--id",
        &id2,
        "--apply",
        "--expected-state",
        &human_token,
    ]);
    assert_eq!(code, EXIT_CONFLICT);
    assert_eq!(diverged["error"]["code"], "diverged_from_history");
    assert!(dir.read_doc(DocId::Config).unwrap().contains("seascape"));
}

#[test]
fn multi_file_write_failure_rolls_back_earlier_files_atomically() {
    let dir = TestDir::new("rollback");
    let orig_config = r#"{"theme":"aurora"}"#;
    let orig_bars = r#"{"version":1,"top":{"height":32}}"#;
    dir.write_doc(DocId::Config, orig_config);
    dir.write_doc(DocId::Bars, orig_bars);

    let (_, insp) = dir.run(&["inspect"]);
    let token = insp["state"]["state_token"].as_str().unwrap().to_owned();

    // Deterministically block the atomic write of bars.json (the last file in the transaction)
    // by placing a directory at `bars.json.tmp`, matching Studio's docs.rs failure test pattern.
    let blocker = dir.config_path("bars.json.tmp");
    std::fs::create_dir(&blocker).expect("create temp blocker");

    let patch = json!({
        "summary": "Multi-file edit that fails on bars.json",
        "ops": [
            { "op": "set", "doc": "config", "path": "/theme", "value": "rain-city" },
            { "op": "widget_add", "widget": "clock", "monitor": r"\\.\DISPLAY1", "cell": [0, 0], "size": [6, 4] },
            { "op": "set", "doc": "bars", "path": "/top/height", "value": 40 }
        ]
    })
    .to_string();

    let (code, resp) = dir.run(&[
        "patch",
        "--apply",
        "--expected-state",
        &token,
        "--json",
        &patch,
    ]);
    assert_eq!(code, EXIT_IO);
    assert_eq!(resp["error"]["code"], "write_failed");
    assert_eq!(resp["error"]["details"]["failed_doc"], "bars");
    assert_eq!(resp["error"]["details"]["rolled_back"], true);

    // Every earlier file was rolled back cleanly: config restored, created widgets.json deleted,
    // bars untouched, and no history entry committed.
    assert_eq!(dir.read_doc(DocId::Config).as_deref(), Some(orig_config));
    assert_eq!(dir.read_doc(DocId::Bars).as_deref(), Some(orig_bars));
    assert!(dir.read_doc(DocId::Widgets).is_none());

    let (_, hist) = dir.run(&["history"]);
    assert_eq!(hist["total"], 0);
    let _ = std::fs::remove_dir(&blocker);
}

#[test]
fn widget_add_respects_retained_storage_and_windows_device_aliases() {
    let dir = TestDir::new("retained");
    let storage = dir.paths.config_dir.join("widget-data");
    std::fs::create_dir_all(storage.join("clock-1")).unwrap();
    std::fs::write(storage.join("clock-2.json"), b"{}").unwrap();
    let mut op = json!({"op":"widget_add", "widget":"clock","monitor":"display990","cell":[0,0]});
    let submit = |op: &Value, args: &[&str]| {
        let request = json!({"ops":[op]}).to_string();
        let mut cmd = vec!["patch", "--json", &request];
        cmd.extend_from_slice(args);
        dir.run(&cmd)
    };
    let (code, preview) = submit(&op, &[]);
    assert_eq!(code, EXIT_OK, "{preview}");
    let (code, applied) = submit(
        &op,
        &[
            "--apply",
            "--expected-state",
            preview["expected_state"].as_str().unwrap(),
        ],
    );
    assert_eq!(code, EXIT_OK, "{applied}");
    let layout =
        glaze_widgets::layout::Layout::parse(&dir.read_doc(DocId::Widgets).unwrap()).unwrap();
    assert_eq!(layout.get("clock-3").unwrap().monitor, r"\\.\DISPLAY990");
    op["instance"] = json!("clock-2");
    let (_, denied) = submit(&op, &[]);
    assert_eq!(denied["error"]["code"], "duplicate_instance");
}

#[test]
fn widget_placement_is_checked_after_all_moves_on_each_display() {
    let dir = TestDir::new("placement");
    let add = |id: &str, monitor: &str| {
        json!({
            "op":"widget_add","instance":id,"widget":"clock","monitor":monitor,
            "cell":[0, 0], "size":[6, 4]
        })
    };
    let mut ops = vec![add("first", "one"), add("other", "two")];
    let preview = |ops: &[Value]| dir.run(&["patch", "--json", &json!({"ops":ops}).to_string()]);
    let (code, report) = preview(&ops);
    assert_eq!(code, EXIT_OK, "{report}");
    ops.push(json!({"op":"widget_move","instance":"other","monitor":"one"}));
    let (code, report) = preview(&ops);
    assert_eq!(code, EXIT_VALIDATION, "{report}");
    assert_eq!(report["error"]["code"], "widget_overlap");
    ops.push(json!({"op":"widget_move","instance":"first","monitor":"two"}));
    let (code, report) = preview(&ops);
    assert_eq!(code, EXIT_OK, "{report}");
    assert!(dir.read_doc(DocId::Widgets).is_none());
}

#[test]
fn history_write_failure_cannot_leave_an_untracked_change() {
    let dir = TestDir::new("history-rollback");
    let before = r#"{"theme":"original"}"#;
    dir.write_doc(DocId::Config, before);
    let patch = r#"{"ops":[{"op":"set","doc":"config","path":"/theme","value":"updated"}]}"#;
    let (_, preview) = dir.run(&["patch", "--json", patch]);
    // File writes succeed, then the atomic replacement of the history index fails.
    let blocker = dir.paths.history_index_path().with_extension("json.tmp");
    std::fs::create_dir_all(&blocker).unwrap();
    let (code, report) = dir.run(&[
        "patch",
        "--apply",
        "--expected-state",
        preview["expected_state"].as_str().unwrap(),
        "--json",
        patch,
    ]);
    assert_eq!(code, EXIT_IO, "{report}");
    assert_eq!(report["error"]["code"], "history_commit_failed");
    assert_eq!(report["error"]["details"]["rolled_back"], true);
    assert_eq!(dir.read_doc(DocId::Config).as_deref(), Some(before));
}

#[test]
fn history_is_bounded_to_max_entries() {
    let dir = TestDir::new("history-cap");
    let (_, insp) = dir.run(&["inspect"]);
    let mut token = insp["state"]["state_token"].as_str().unwrap().to_owned();

    for i in 0..(MAX_HISTORY_ENTRIES + 3) {
        let patch = json!({
            "summary": format!("Step {i}"),
            "ops": [
                { "op": "set", "doc": "config", "path": "/theme", "value": format!("theme-{i}") }
            ]
        })
        .to_string();
        let (code, resp) = dir.run(&[
            "patch",
            "--apply",
            "--expected-state",
            &token,
            "--json",
            &patch,
        ]);
        assert_eq!(code, EXIT_OK, "step {i} failed: {resp}");
        token = resp["state_after"]["state_token"]
            .as_str()
            .unwrap()
            .to_owned();
    }

    let (code, hist) = dir.run(&["history"]);
    assert_eq!(code, EXIT_OK);
    assert_eq!(hist["total"], MAX_HISTORY_ENTRIES);
    assert_eq!(hist["count"], MAX_HISTORY_ENTRIES);

    // On-disk history directory holds only index.json + at most MAX_HISTORY_ENTRIES record files.
    let files: Vec<_> = std::fs::read_dir(dir.state_dir().join("history"))
        .expect("read history dir")
        .flatten()
        .collect();
    assert_eq!(files.len(), MAX_HISTORY_ENTRIES + 1);
}
