//! Settings actions, desktop menu transactions and recovery confirmations.

use glaze_config::desktop_menu::{Builtin, Entry, default_items};
use serde_json::{Value, json};

use crate::actions::{Action, FieldId};
use crate::app::App;
use crate::docs::{DocId, Op, StartedOver};

fn entries(app: &App) -> Vec<Entry> {
    app.get(DocId::Config, "/desktop_menu/items")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_else(default_items)
}

/// The documents a setup file carries, by their key in it. Connections stay out: they can
/// hold tokens, and they belong to this PC's apps.
const SETUP: [(&str, DocId); 3] = [("config", DocId::Config), ("bars", DocId::Bars), ("widgets", DocId::Widgets)];

/// One file with your whole desktop setup: `{"glaze_setup": 1, "config": …, "bars": …, "widgets": …}`.
pub fn setup_file(app: &App) -> Value {
    let mut file = serde_json::json!({ "glaze_setup": 1 });
    for (name, doc) in SETUP {
        file[name] = app.docs.doc(doc).raw.clone();
    }
    file
}

/// The edits that load a setup file: each document it carries is replaced whole. The caller
/// applies them as one undoable step, so every file's own parser checks it first.
pub fn setup_ops(text: &str) -> Result<Vec<Op>, String> {
    let file: Value = serde_json::from_str(text).map_err(|e| format!("That file isn't a Glaze setup: {e}"))?;
    if file.get("glaze_setup").and_then(Value::as_u64).is_none() {
        return Err("That file isn't a Glaze setup.".into());
    }
    let ops: Vec<Op> = SETUP
        .iter()
        .filter_map(|(name, doc)| file.get(*name).filter(|v| v.is_object()).map(|v| Op { doc: *doc, path: String::new(), value: Some(v.clone()) }))
        .collect();
    if ops.is_empty() {
        return Err("That setup file is empty.".into());
    }
    Ok(ops)
}

pub fn run(app: &mut App, action: Action) {
    match action {
        Action::ExportSetup => {
            let Some(path) = crate::dialogs::save(app.window, "Export setup", "Glaze setup.json", crate::dialogs::SETUP) else { return };
            let text = serde_json::to_string_pretty(&setup_file(app)).unwrap_or_default();
            match std::fs::write(&path, text) {
                Ok(()) => app.toast("Setup exported", Some(("Show".into(), Action::Reveal(path.clone())))),
                Err(e) => app.alert(format!("Couldn't export the setup: {e}")),
            }
        }
        Action::ImportSetup => {
            let Some(path) = crate::dialogs::pick(app.window, "Import setup", false, crate::dialogs::SETUP) else { return };
            match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|text| setup_ops(&text)) {
                Ok(ops) => {
                    let before = app.docs.undo_count();
                    app.apply("Import setup", ops);
                    if app.docs.undo_count() > before {
                        app.toast_undo("Setup imported");
                    }
                }
                Err(e) => app.alert(e),
            }
        }
        Action::ToggleAutostart(on) => {
            match crate::system::autostart(if on { "on" } else { "off" }) {
                Ok(state) => app.system.autostart = Some(state),
                Err(e) => app.alert(format!("{e:#}")),
            }
        }
        Action::MenuReset => app.apply(
            "Reset the menu",
            vec![Op {
                doc: DocId::Config,
                path: "/desktop_menu/items".into(),
                value: None,
            }],
        ),
        Action::MenuAdd(what) => {
            let mut items = entries(app);
            match what.as_str() {
                "custom" => {
                    let label = app
                        .text(&FieldId::Text(DocId::Studio, "/menu_label".into()))
                        .trim()
                        .to_owned();
                    let command = app
                        .text(&FieldId::Text(DocId::Studio, "/menu_command".into()))
                        .trim()
                        .to_owned();
                    if label.is_empty() || command.is_empty() {
                        app.alert("Give your item a name and a program");
                        return;
                    }
                    items.push(Entry::Custom(glaze_config::desktop_menu::Custom {
                        label,
                        command,
                        args: vec![],
                    }));
                    app.texts
                        .remove(&FieldId::Text(DocId::Studio, "/menu_label".into()));
                    app.texts
                        .remove(&FieldId::Text(DocId::Studio, "/menu_command".into()));
                }
                id => {
                    let Ok(builtin) = serde_json::from_value::<Builtin>(json!(id)) else {
                        return;
                    };
                    items.push(Entry::Builtin(builtin));
                }
            }
            set_items(app, items, "Add a menu item");
        }
        Action::StartOver(doc) => {
            if doc == DocId::Config && app.docs.error(DocId::Config).is_none() {
                // Look's start over: only the look goes (a backup of the file is kept).
                if let Some(path) = app.docs.doc(DocId::Config).path.clone() {
                    let _ = std::fs::copy(&path, path.with_extension("json.bak"));
                }
                app.apply(
                    "Start over: look",
                    vec![Op {
                        doc: DocId::Config,
                        path: "/look".into(),
                        value: None,
                    }],
                );
                app.toast(
                    "Your look is back to the wallpaper's (config.json.bak keeps the old one)",
                    None,
                );
                return;
            }
            let defaults = match doc {
                DocId::Bars => "{ \"version\": 1 }\n".to_owned(),
                // The current layout version: an older one would be upgraded (and refused) again.
                DocId::Widgets => format!(
                    "{{ \"version\": {}, \"instances\": [] }}\n",
                    glaze_widgets::layout::VERSION
                ),
                _ => "{}\n".to_owned(),
            };
            match app
                .docs
                .start_over(doc, &defaults, |backup| confirm_start_over(doc, backup))
            {
                Ok(StartedOver::Declined) => {}
                Ok(StartedOver::Done(backup)) => app.toast(
                    format!(
                        "Started over{}",
                        backup.map_or(String::new(), |b| format!(
                            "; the old file is {}",
                            b.file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default()
                        ))
                    ),
                    None,
                ),
                Err(e) => app.alert(format!("{e:#}")),
            }
        }
        Action::ShowFile(doc) => {
            if let Some(path) = app.docs.doc(doc).path.clone() {
                crate::system::reveal(&path);
            }
        }
        _ => {}
    }
}

fn set_items(app: &mut App, items: Vec<Entry>, label: &str) {
    let value = serde_json::to_value(items).unwrap_or(Value::Null);
    app.apply(
        label,
        vec![Op {
            doc: DocId::Config,
            path: "/desktop_menu/items".into(),
            value: Some(value),
        }],
    );
}

/// Asks before Start over, in a modal dialog (Cancel is the default): what goes, and where the
/// current file is kept first.
fn confirm_start_over(doc: DocId, backup: Option<&std::path::Path>) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        IDOK, MB_DEFBUTTON2, MB_ICONWARNING, MB_OKCANCEL, MB_TASKMODAL, MessageBoxW,
    };
    let what = match doc {
        DocId::Widgets => "All your widgets and where they sit are removed.",
        DocId::Bars => "Your bars go back to the defaults.",
        _ => "These settings go back to the defaults.",
    };
    let kept = backup
        .and_then(|b| b.file_name())
        .map(|n| {
            format!(
                "\n\nThe current file is kept first as {}.",
                n.to_string_lossy()
            )
        })
        .unwrap_or_default();
    let text = windows::core::HSTRING::from(format!("Start over?\n\n{what}{kept}"));
    // SAFETY: a modal dialog on this (the UI) thread with owned strings.
    unsafe {
        MessageBoxW(
            None,
            &text,
            windows::core::w!("Start over"),
            MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2 | MB_TASKMODAL,
        ) == IDOK
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setup_file_loads_back_as_one_undo_step_and_rejects_other_files() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::window_app(true, &ui, (1280, 800));
        let file = setup_file(&app).to_string();
        let bars = app.docs.doc(DocId::Bars).raw.clone();
        app.run(Action::Preset("islands"));
        assert_ne!(app.docs.doc(DocId::Bars).raw, bars);
        let steps = app.docs.undo_count();
        app.apply("Import setup", setup_ops(&file).unwrap());
        assert_eq!(app.docs.doc(DocId::Bars).raw, bars);
        assert_eq!(app.docs.undo_count(), steps + 1);
        assert!(setup_ops("{}").is_err());
        assert!(setup_ops(r#"{"glaze_setup": 1}"#).is_err());
        assert!(setup_ops("not json").is_err());
    }
}
