use super::*;

#[test]
fn patterns_preserve_compound_endings_and_reject_unknown_filters() {
    let f = Filter::parse("Archives (*.tar.gz; *.zip)".into()).unwrap();
    assert!(f.accepts("archive.TAR.GZ"));
    assert!(!f.accepts("archive.gz"));
    assert!(Filter::parse("Any (*.*)".into()).unwrap().accepts("README"));
    assert!(Filter::parse("Images".into()).is_none());
}

#[test]
fn a_save_dialog_keeps_one_selection_and_can_cancel_during_validation() -> Result<()> {
    let _ole = crate::app::tests::OleGuard::init();
    let (answers, rx) = std::sync::mpsc::channel();
    let mut app = App::create(None, (640, 420), || {
        Ok((
            std::env::temp_dir().to_string_lossy().into_owned(),
            Some(Request {
                mode: Mode::Save,
                title: "Save a copy".into(),
                button: "Save".into(),
                name: "notes.2026.txt".into(),
                filters: vec![
                    Filter::parse("Text (*.txt)".into()).unwrap(),
                    Filter::parse("Markdown (*.md)".into()).unwrap(),
                ],
                current: 0,
                extras: vec!["Upload from mobile".into()],
                answers,
            }),
        ))
    })?;
    app.pick_update(Update::Several(true))?;
    assert!(!app.multiple());
    app.pick_filter(1)?;
    // The asking program's own button is in the menu.
    app.command(Command::Extra(0))?;
    assert!(matches!(rx.try_recv(), Ok(Answer::Extra(0))));
    let picker = app.picker.as_mut().unwrap();
    assert_eq!(picker.name.text()?, "notes.2026.md");
    // A second Enter keeps the file that is there; replacing it takes another key first.
    let mut ui = Ui::new()?;
    let mut press = |app: &mut App, keys: &[u16]| -> Result<()> {
        app.pick_update(Update::Replace(r"C:\old.txt".into()))?;
        keys.iter().try_for_each(|key| app.pick_key(&mut ui, *key, Default::default()).map(drop))
    };
    press(&mut app, &[0x0d])?;
    assert!(rx.try_recv().is_err() && app.picker.as_ref().unwrap().replace.is_none());
    press(&mut app, &[0x09, 0x0d])?;
    assert!(matches!(rx.try_recv(), Ok(Answer::Choose { replace: true, .. })));
    let picker = app.picker.as_mut().unwrap();
    picker.pending = true;
    app.request_close();
    assert!(matches!(rx.try_recv(), Ok(Answer::Cancel)));
    Ok(())
}

#[test]
#[ignore = "writes picker fixtures to GLAZE_FILES_RENDER_DIR"]
fn render_picker() -> Result<()> {
    let _ole = crate::app::tests::OleGuard::init();
    let out = PathBuf::from(std::env::var("GLAZE_FILES_RENDER_DIR")?);
    let mut ui = Ui::new()?;
    let (answers, _rx) = std::sync::mpsc::channel();
    let root = r"C:\Users\Alex\Pictures";
    let mut app = App::create(None, (640, 420), || {
        Ok((
            out.to_string_lossy().into_owned(),
            Some(Request {
                mode: Mode::Open,
                title: String::new(),
                button: String::new(),
                name: "Winter collection.png".into(),
                filters: vec![Filter::parse("Pictures (*.png; *.jpg)".into()).unwrap()],
                current: 0,
                extras: vec![],
                answers,
            }),
        ))
    })?;
    app.sidebar.truncate(8);
    app.preferences.widths.clear();
    app.tabs[0].path = root.into();
    for state in [
        "recent", "open", "folder", "save", "replace", "empty", "loading", "denied", "new",
    ] {
        let p = app.picker.as_mut().unwrap();
        let (mode, title, button) = match state {
            "folder" => (Mode::Folder, "Choose a destination", "Select Folder"),
            "save" | "replace" | "new" => (Mode::Save, "Save a copy", "Save"),
            _ => (Mode::Open, "Choose a picture", "Open"),
        };
        p.mode = mode;
        p.title = title.into();
        p.button = button.into();
        p.replace = (state == "replace").then(|| format!(r"{root}\Winter collection.png"));
        app.location = Some(if state == "recent" {
            Location {
                path: RECENT.into(),
                name: "Recent".into(),
                parent: None,
                filesystem: false,
            }
        } else {
            Location {
                path: root.into(),
                name: "Pictures".into(),
                parent: Some(r"C:\Users\Alex".into()),
                filesystem: true,
            }
        });
        app.loading = state == "loading";
        app.error = (state == "denied").then(|| "You don’t have access to this folder.".into());
        app.preferences.view = if state == "recent" {
            View::Icons
        } else {
            View::Details
        };
        app.shown = Arc::new(if matches!(state, "empty" | "loading" | "denied") {
            vec![]
        } else {
            [
                "Copied picture",
                "Landscapes",
                "Portraits",
                "Winter collection.png",
                "Cabin.jpg",
                "Skyline.jpg",
            ]
            .into_iter()
            .enumerate()
            .filter(|(i, _)| {
                if state == "recent" {
                    *i == 0 || *i > 2
                } else {
                    *i > 0 && (*i < 3 || mode != Mode::Folder)
                }
            })
            .map(|(i, name)| FileEntry {
                path: if i == 0 {
                    PICTURE.into()
                } else {
                    format!(r"{root}\{name}")
                },
                name: name.into(),
                directory: matches!(i, 1 | 2),
                kind: if matches!(i, 1 | 2) {
                    "Folder"
                } else {
                    "Picture"
                }
                .into(),
                hidden: false,
                from: None,
                size: (i > 2).then_some(crate::model::Size::Exact(823456)),
                modified: 134100000000000000,
            })
            .collect()
        });
        app.selection.clear();
        app.tabs[0].path = app.location.as_ref().unwrap().path.clone();
        if state == "open" {
            app.selection.choose(2, false, false);
        }
        for (scheme, look) in [(Scheme::Dark, "dark"), (Scheme::Light, "light")] {
            app.theme = Theme::new(Style::Liquid, scheme, glaze_ui::theme::SYSTEM_BLUE);
            let style = app.theme.font.style(TextRole::Body, 1.);
            app.editor.set_style(&style, app.theme.color.label);
            app.picker
                .as_ref()
                .unwrap()
                .name
                .set_style(&style, app.theme.color.label);
            app.focus(match state {
                "new" => Field::Rename(app.shown.iter().find(|e| e.directory).unwrap().path.clone()),
                "save" => Field::Name,
                _ => Field::None,
            })?;
            for (w, h) in [(640, 420), (1100, 720)] {
                app.scroll.reset();
                app.geometry = Geometry::default();
                let list = crate::view::compose_scaled(&mut app, &mut ui, (w, h), 12., false, 1.);
                assert!(list.hits.iter().any(|h| h.id
                    == match state {
                        "new" => crate::app::EDIT_FIELD,
                        "replace" => REPLACE,
                        _ => ACCEPT,
                    }));
                let image = glaze_ui::render(&mut ui, &list, w, h)?;
                glaze_ui::golden::write(&image, &out.join(format!("{state}-{look}-{w}.png")))?;
            }
        }
    }
    Ok(())
}
