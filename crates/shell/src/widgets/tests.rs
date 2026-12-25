use super::*;
use glaze_ui::calendar::Date;
use glaze_ui::{DisplayList, Op, Point, golden, render};

/// Exercises the real desktop-child surfaces without moving the user's mouse.
/// Run under the desktop lock with fresh APPDATA and LOCALAPPDATA directories.
#[test]
#[ignore = "live desktop, requires isolated profile and GLAZE_WIDGET_EDIT_FIXTURE"]
fn add_then_edit_through_the_desktop_grid() -> Result<()> {
    use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, PeekMessageW, PM_REMOVE};
    let path = files::layout()?;
    anyhow::ensure!(
        std::env::var_os("GLAZE_WIDGET_EDIT_FIXTURE").is_some() && !path.exists(),
        "requires an empty widget profile"
    );
    glaze_desktop::enable_dpi_awareness();
    Layout::default().save(&path)?;
    let mut ui = Ui::new()?;
    let window = inbox::Inbox::new()?;
    let mut host = Widgets::new(&mut ui, window.hwnd(), &[])?;
    let screens = host.monitors.len();
    assert!(screens > 0);
    for (i, (widget, option)) in [("system-monitor", "vary"), ("now-playing", "tint")]
        .into_iter().enumerate()
    {
        let monitor = i % screens;
        let area = host.monitors[monitor].work;
        request_add_at((area.x + 120, area.y + 150));
        let mut msg = MSG::default();
        // SAFETY: reads our own inbox's posted command into a writable local.
        unsafe {
            assert!(PeekMessageW(&mut msg, Some(window.hwnd()), WM_ADD_AT, WM_ADD_AT, PM_REMOVE).as_bool());
            DispatchMessageW(&msg);
        }
        while let Some(msg) = inbox::next() {
            host.handle(&mut ui, msg);
        }
        let picker = host.picker.as_ref().expect("gallery");
        assert_eq!(picker.monitor, monitor);
        let index = edit::filter(&picker.choices, "").iter().position(|c| c.id == widget).unwrap();
        host.pick(&mut ui, Some(index));
        assert!(host.picker.is_none() && host.editing);
        let id = host.selected.clone().expect("new selection");
        let entry = &host.entries[&id];
        assert_eq!(entry.monitor, monitor);
        assert!(entry.surface.is_visible() && entry.painted);
        let (x, y) = entry.surface.origin();
        let grid = host.grids.iter().find(|g| g.monitor == monitor).unwrap().surface.id();
        let pointer = glaze_ui::Pointer { at: Point::default(), screen: (x + 30, y + 30) };
        host.on_event(&mut ui, grid, &Event::Release(pointer, Button::Right));
        assert!(host.picker.is_none(), "a right click on the new widget reopened Add");
        let menu = host.widget_menu.as_mut().unwrap();
        assert!(menu.is_open());
        menu.close();
        let previous = host.layout.clone();
        host.widget_command(&mut ui, &id, menu::Command::Set(option.into(), json!(true)));
        assert_eq!(Layout::load(&path)?.get(&id).unwrap().settings[option], true);
        host.undo(false);
        assert_eq!(Layout::load(&path)?, previous);
        host.undo(true);
        assert_eq!(Layout::load(&path)?.get(&id).unwrap().settings[option], true);
    }
    host.set_editing(&mut ui, false);
    Ok(())
}

fn fixture(id: &str, root: PathBuf) -> Model {
    let registry = registry::builtins();
    let manifest = &registry.get(id).unwrap().manifest;
    let mut layout = Layout::default();
    let instance = layout.add(id, "fixture", [0, 0], manifest.size.default);
    let grid = Grid::new(
        &layout.grid,
        [96.0; 2],
        RectF {
            x: 0.0,
            y: 0.0,
            width: 2560.0,
            height: 1440.0,
        },
    );
    let appearance = look::defaults();
    let placed = layout::place(layout.get(&instance).unwrap(), manifest, &grid, &appearance);
    let mut m = Model::new(placed, &mut Storage::new(root), now()).unwrap();
    m.visible = true;
    if m.kind == Widget::Calendar {
        m.placed
            .settings
            .insert("weekStart".into(), json!("monday"));
    }
    m.note =
        "# A quiet place\nIdeas, reminders and things to build.\n\nمرحبا بالعالم\n日本語のメモ"
            .into();
    m.events = vec![
        json!({"date":"2026-11-04","time":"09:30","title":"Design review","color":0}),
        json!({"date":"2026-11-04","time":"16:00","title":"Gym","color":1}),
        json!({"date":"2026-11-06","title":"Dad's birthday","color":4}),
        json!({"date":"2026-11-12","time":"19:00","title":"Dinner with Sam","color":2}),
    ];
    m.selected = now().date;
    m.month = now().date;
    m.tasks = vec![
        Task {
            text: "Plan the native desktop".into(),
            done: true,
        },
        Task {
            text: "Write something useful".into(),
            done: false,
        },
        Task {
            text: "Take a break".into(),
            done: false,
        },
    ];
    m.data = match m.kind {
        Widget::Media => {
            json!({"title":"A Walk in the Rain","artist":"City Lights","playing":false,"position":68,"duration":213})
        }
        Widget::Weather => {
            let codes = [0, 2, 3, 61, 95, 71, 45];
            let days: Vec<_> = (0..7)
                .map(|i| json!({"date": now().date.add_days(i).key(), "max": 28 + i % 3, "min": 21 + i % 2, "code": codes[i as usize]}))
                .collect();
            let hourly: Vec<_> = (0..12)
                .map(|i| json!({"time": format!("2026-11-04T{:02}:00", (14 + i) % 24), "temperature": 27 - i / 3, "code": (i % 4).min(3), "is_day": i < 4}))
                .collect();
            json!({"current":{"location":{"name":"Oslo"},"temperature":27,"condition":"Clear sky","code":0},"forecast":{"days":days,"hourly":hourly}})
        }
        Widget::Rss => {
            json!({"items":[{"title":"A simpler native desktop takes shape","source":"Glaze","published":1793790000,"link":"https://example.com/one"},{"title":"Software rendering, small surfaces and a sleeping event loop","source":"Engineering","published":1793788000,"link":"https://example.com/two"}]})
        }
        Widget::Crypto => {
            json!({"coins":[{"id":"bitcoin","name":"Bitcoin","price":71543.25,"change":1.42},{"id":"ethereum","name":"Ethereum","price":2641.80,"change":-0.81},{"id":"solana","name":"Solana","price":164.55,"change":2.35}]})
        }
        _ => Value::Null,
    };
    m.stats = Some(glaze_widgets::stats::SystemStats {
        cpu: 23.0,
        memory: glaze_widgets::stats::Usage {
            used: 7_000_000_000,
            total: 16_000_000_000,
        },
        gpu: Some(12.0),
        net: Some(glaze_widgets::stats::Net {
            up: 14000.0,
            down: 280000.0,
        }),
        disks: None,
        battery: None,
        uptime: 12345.0,
        network: None,
    });
    if m.kind == Widget::QuickToggles {
        use glaze_bars::flyouts::quick::{RadioInfo, RadioKind};
        m.stats.as_mut().unwrap().network = Some(glaze_widgets::stats::Network {
            kind: glaze_widgets::stats::LinkKind::Wifi,
            name: Some("Home".into()),
            signal: Some(80),
        });
        m.stats.as_mut().unwrap().battery = Some(glaze_widgets::stats::Battery { percent: 82, charging: false });
        let radio = |kind, on| RadioInfo { kind, name: String::new(), on };
        m.switches = Some(switches::Switches {
            controls: controls::State {
                radios: vec![radio(RadioKind::Wifi, true), radio(RadioKind::Bluetooth, true)],
                dnd: Some(false),
                night_light: Some(true),
                airplane: Some(false),
                ..Default::default()
            },
            sound: Some(true),
        });
    }
    for i in 0..80 {
        m.counts
            .insert(now().date.add_days(-i).key(), (i % 6) as u32);
    }
    m.photo.current = Some(Arc::new(glaze_ui::Image {
        width: 320,
        height: 200,
        pixels: (0..200)
            .flat_map(|y| {
                (0..320).flat_map(move |x| {
                    [
                        (80 + y / 3) as u8,
                        (60 + x / 4) as u8,
                        (30 + y / 4) as u8,
                        255,
                    ]
                })
            })
            .collect(),
    }));
    if matches!(m.kind, Widget::Steam | Widget::Epic) {
        view::games::populate_fixture(&mut m);
    }
    m
}
fn now() -> Stamp {
    Stamp {
        date: Date {
            year: 2026,
            month: 11,
            day: 4,
        },
        hour: 14,
        minute: 37,
        second: 0,
        ms: 1793792220000,
    }
}

#[test]
#[ignore = "compares real meter repaint strategies under the desktop lock"]
fn profile_system_repaint_cost() {
    use windows::Win32::{
        Foundation::FILETIME,
        System::Threading::{GetCurrentProcess, GetProcessTimes},
    };
    let busy = || {
        let (mut a, mut b, mut k, mut u) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        // SAFETY: read-only accounting of this test process into valid outputs.
        unsafe { GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut k, &mut u).unwrap() };
        let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        ticks(k) + ticks(u)
    };
    let root = temp("meter-repaint-cost");
    std::fs::create_dir_all(&root).unwrap();
    let mut ui = Ui::new().unwrap();
    let mut m = fixture("system-monitor", root.clone());
    m.placed.appearance.insert("style".into(), json!("liquid"));
    let tokens = tokens(&m.placed.appearance);
    let size = (m.placed.size[0] * 96 - 8, m.placed.size[1] * 96 - 8);
    let frames: Vec<_> = (0..60)
        .map(|i| {
            let stats = m.stats.as_mut().unwrap();
            stats.cpu = (i % 12) as f64;
            stats.gpu = Some((17 + i % 7) as f64);
            stats.net = Some(glaze_widgets::stats::Net {
                down: (i % 8) as f64 * 1000.0,
                up: (i % 5) as f64 * 1000.0,
            });
            view::view(
                &m,
                &tokens,
                view::Frame {
                    size,
                    scale: 1.0,
                    now: now(),
                    instant: Instant::now(),
                    editing: false,
                },
                &mut ui.text,
            )
        })
        .collect();
    for sparse in [false, true] {
        let mut surface = Surface::new(
            Kind::Popup { activate: false },
            "Widget repaint probe",
            Role::Pane,
        )
        .unwrap();
        for pass in 0..2 {
            let count = if pass == 0 { 120 } else { 1000 };
            let at = Instant::now();
            let before = busy();
            for i in 0..count {
                let list = frames[i % frames.len()].clone();
                if sparse {
                    surface.present_sparse(&mut ui, (0, 0), size, list).unwrap();
                } else {
                    surface.present(&mut ui, (0, 0), size, list).unwrap();
                }
            }
            if pass != 0 {
                println!(
                    "meter sparse={sparse} wall_us={} cpu_us={}",
                    at.elapsed().as_micros() / count as u128,
                    (busy() - before) / (count as u64 * 10)
                );
            }
        }
    }
    for capacity in [64, 192] {
        let mut ui = Ui::new().unwrap();
        ui.text.set_capacity(capacity);
        for pass in 0..2 {
            let count = if pass == 0 { 120 } else { 1000 };
            let at = Instant::now();
            let before = busy();
            for i in 0..count {
                let stats = m.stats.as_mut().unwrap();
                stats.cpu = (i % 12) as f64;
                stats.gpu = Some((17 + i % 7) as f64);
                stats.net = Some(glaze_widgets::stats::Net {
                    down: (i % 60) as f64 * 1000.0,
                    up: (i % 17) as f64 * 1000.0,
                });
                std::hint::black_box(view::view(
                    &m,
                    &tokens,
                    view::Frame {
                        size,
                        scale: 1.0,
                        now: now(),
                        instant: Instant::now(),
                        editing: false,
                    },
                    &mut ui.text,
                ));
            }
            if pass != 0 {
                println!(
                    "meter view cache={capacity} wall_us={} cpu_us={}",
                    at.elapsed().as_micros() / count as u128,
                    (busy() - before) / (count as u64 * 10)
                );
            }
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn media_timeline_updates_reuse_artwork_and_removing_art_clears_its_material() {
    let ui = Ui::new().unwrap();
    let root = temp("media-art-cache");
    let path = root.join("cover.png");
    let image = glaze_ui::Image {
        width: 2,
        height: 2,
        pixels: [40, 80, 160, 255].repeat(4),
    };
    golden::write(&image, &path).unwrap();
    let uri = format!(
        "data:image/png,image/x-png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(std::fs::read(&path).unwrap())
    );
    let mut m = fixture("now-playing", root.clone());
    let mut data = json!({"artwork":uri,"position":0,"playing":true});
    let widget = Rect::new(0.0, 0.0, 300.0, 150.0);
    update_artwork(&mut m, &ui, &data, widget, 1.0);
    let art = m.artwork.clone().unwrap();
    let material = m.artwork_backdrop.clone().unwrap();
    // The blur backdrop has the plate's shape: its corners are cut, its middle is opaque.
    assert_eq!((material.width, material.height), (192, 96));
    assert_eq!(material.pixels[3], 0, "the corner is transparent");
    let middle = ((48 * 192 + 96) * 4 + 3) as usize;
    assert_eq!(material.pixels[middle], 255);
    m.data = data.clone();
    data["position"] = json!(30);
    data["playing"] = json!(false);
    update_artwork(&mut m, &ui, &data, widget, 1.0);
    assert!(Arc::ptr_eq(&art, m.artwork.as_ref().unwrap()));
    assert!(Arc::ptr_eq(&material, m.artwork_backdrop.as_ref().unwrap()));
    // Covering a display drops all decoded images but leaves m.data intact.
    m.artwork = None;
    m.artwork_backdrop = None;
    m.artwork_tint = None;
    update_artwork(&mut m, &ui, &data, widget, 1.0);
    assert!(m.artwork.is_some() && m.artwork_backdrop.is_some() && m.artwork_tint.is_some());
    data["artwork"] = Value::Null;
    update_artwork(&mut m, &ui, &data, widget, 1.0);
    assert!(m.artwork.is_none() && m.artwork_backdrop.is_none() && m.artwork_tint.is_none());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn artwork_colors_reach_the_compact_play_button_and_respect_the_toggle() {
    let mut ui = Ui::new().unwrap();
    let mut m = fixture("now-playing", temp("media-color"));
    let mut pixels = [128, 128, 128, 255].repeat(16);
    pixels[..4].copy_from_slice(&[20, 90, 230, 255]);
    let (_, ink) = artwork_material(&glaze_ui::Image { width: 4, height: 4, pixels });
    let ink = ink.unwrap();
    assert!(ink.r - ink.b > 0.5, "a neutral background shouldn't wash out the hue");
    m.artwork_tint = Some(ink);
    let tokens = tokens(&m.placed.appearance);
    let mut button_color = |enabled| {
        m.placed.settings.insert("tint".into(), Value::Bool(enabled));
        let frame = view::Frame { size: (236, 105), scale: 1.0, now: now(), instant: Instant::now(), editing: false };
        let list = view::view(&m, &tokens, frame, &mut ui.text);
        let button = list.hits.iter().find(|h| h.id == view::PRIMARY).unwrap();
        list.ops.iter().find_map(|op| match op {
            Op::Fill { rect, color, .. } if *rect == button.rect => Some(*color),
            _ => None,
        }).unwrap()
    };
    let on = button_color(true);
    let off = button_color(false);
    assert_ne!(on, off);
    assert!(on.r > on.b);
    assert_eq!(button_color(true), on);
}

#[test]
fn system_color_option_survives_layout_round_trip_and_changes_the_gauges() {
    use glaze_ui::menu::Entry;
    let mut ui = Ui::new().unwrap();
    let registry = registry::builtins();
    let manifest = &registry.get("system-monitor").unwrap().manifest;
    let mut m = fixture("system-monitor", temp("system-color"));
    let mut layout = Layout::default();
    let id = layout.add("system-monitor", "fixture", [0, 0], manifest.size.default);
    let mut rings = |layout: &Layout| {
        m.placed.settings = manifest.resolve_settings(&layout.get(&id).unwrap().settings);
        let frame = view::Frame { size: (420, 260), scale: 1.0, now: now(), instant: Instant::now(), editing: false };
        let list = view::view(&m, &tokens(&m.placed.appearance), frame, &mut ui.text);
        list.ops.iter().filter_map(|op| match op {
            Op::Arc { color, sweep, .. } if *sweep < std::f32::consts::TAU => Some(*color),
            _ => None,
        }).collect::<Vec<_>>()
    };
    let colors = rings(&layout);
    assert!(colors.len() >= 3 && colors[0] != colors[1] && colors[1] != colors[2]);
    let rows = plugin_options::entries(&manifest.settings, &Default::default(), |key, value| (key.to_owned(), value));
    let row = rows.iter().find(|row| row.label() == "A color per metric").unwrap();
    let Entry::Action { command, checked: Some(true), .. } = row.plain() else { panic!("expected checked toggle") };
    let change = manifest.check_settings(serde_json::Map::from_iter([command.clone()])).unwrap();
    layout.set_settings(&id, change).unwrap();
    let saved = Layout::parse(&serde_json::to_string(&layout).unwrap()).unwrap();
    let uniform = rings(&saved);
    assert_eq!(uniform.len(), colors.len());
    assert!(uniform.iter().all(|ink| *ink == uniform[0]));
    assert_ne!(uniform, colors);
}

#[test]
fn gallery_fits_small_displays_and_reveals_keyboard_selection_across_groups() {
    let mut ui = Ui::new().unwrap();
    let theme = edit::chrome_theme();
    let scale = edit::picker_scale(Rect::new(-1280.0, 35.0, 1280.0, 640.0), 2.0);
    let (w, h) = edit::picker_size(scale);
    assert!(w <= 1280 && h <= 640);
    let choices: Vec<_> = (0..30).map(|i| edit::Choice {
        id: format!("test-{i}"), name: format!("Widget {i}"), category: format!("Section {}", i / 5),
        description: String::new(), size: [4, 3],
    }).collect();
    let shown = edit::filter(&choices, "");
    let mut scroll = glaze_ui::Scroll::new(&theme.motion);
    for selected in [0, 29, 0] {
        let list = edit::picker(&theme, scale, &Default::default(), &mut ui.text, &shown, edit::PickerState {
            query: "", field: None, selected, scroll: &mut scroll, reveal_selection: true,
            now: Instant::now(), notice: None, preview: None,
        });
        for id in [edit::PICK_ROW + selected as HitId, edit::PICK_ADD, edit::PICK_CLOSE] {
            let hit = list.hits.iter().find(|hit| hit.id == id).unwrap();
            assert!(hit.rect.width() > 0.0 && hit.rect.height() > 0.0);
            assert_eq!(list.hit_at(hit.rect.center()).map(|h| h.id), Some(id));
        }
    }
}

#[test]
fn a_bleed_photo_is_cropped_to_the_body_and_rounded_like_the_plate() {
    let root = temp("photo-round");
    let m = fixture("photo", root.clone());
    let photo = glaze_ui::Image { width: 300, height: 200, pixels: [90, 90, 90, 255].repeat(300 * 200) };
    // A square widget: a square body, so a square crop with transparent corners.
    let out = photo_bitmap(&m, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, photo);
    assert_eq!((out.width, out.height), (200, 200));
    assert_eq!(out.pixels[3], 0, "the corner is cut");
    assert_eq!(out.pixels[((100 * 200 + 100) * 4 + 3) as usize], 255);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn widget_styles_preserve_none_solid_and_explicit_text_controls() {
    let mut ui = Ui::new().unwrap();
    let mut m = fixture("quote", temp("appearance"));
    for style in ["minimal", "depth", "paper", "aero", "liquid"] {
        m.placed.appearance.insert("style".into(), json!(style));
        for surface in ["none", "solid"] {
            m.placed.appearance.insert("surface".into(), json!(surface));
            let tokens = tokens(&m.placed.appearance);
            let list = view::view(
                &m,
                &tokens,
                view::Frame {
                    size: (320, 128),
                    scale: 1.0,
                    now: now(),
                    instant: Instant::now(),
                    editing: false,
                },
                &mut ui.text,
            );
            let image = render(&mut ui, &list, 320, 128).unwrap();
            assert_eq!(
                image.pixel(8, 40)[3],
                if surface == "none" { 1 } else { 255 },
                "{style}/{surface}"
            );
            // The text tone picks the theme's scheme; its label is what the words are drawn in.
            let label = view::theme(&m, &tokens).color.label;
            assert!(
                list.ops
                    .iter()
                    .any(|op| matches!(op,Op::Text {color,..} if *color==label)),
                "{style}: explicit text colors survive"
            );
        }
    }
}

#[test]
fn explicit_widget_corners_and_edge_reach_the_drawn_body_even_for_pill_variants() {
    let mut ui = Ui::new().unwrap();
    let mut model = fixture("media-pill", temp("look-shape"));
    for radius in [0.0, 32.0] {
        model.corner_override = Some(radius);
        for edge in [false, true] {
            model.edge_override = Some(edge);
            let rect = Rect::new(0.0, 0.0, 320.0, 128.0);
            assert_eq!(view::plate_radius(&model, rect, 1.5), radius * 1.5);
            let list = view::view(&model, &tokens(&model.placed.appearance), view::Frame {
                size:(320,128), scale:1.0, now:now(), instant:Instant::now(), editing:false,
            }, &mut ui.text);
            assert!(list.ops.iter().any(|op| matches!(op, Op::Fill {rect: r, radius: actual, color} if *r == rect && *actual == radius && *color == Rgba::HIT)));
            assert_eq!(list.ops.iter().any(|op| matches!(op, Op::Stroke {rect:r,..} if *r == rect.inflate(-0.5))), edge);
        }
    }
    let user: glaze_config::Look = serde_json::from_value(json!({"shape":{"corners":0,"edge":true},"text":{"font":"Consolas","icons":"lucide"}})).unwrap();
    let theme = edit::chrome_look(&user, &ui.text);
    let state = edit::PillState { can_undo: false, can_redo: false, status: "Drag to move", tone: edit::Tone::Hint };
    let (list, _) = edit::pill(&theme, 1.0, &Default::default(), &mut ui.text, user.shape.corners, &state);
    assert!(list.ops.iter().any(|op| matches!(op, Op::Fill {radius,..} if *radius==0.0)));
    assert!(theme.border.is_some());
    assert_eq!(theme.font.family.as_ref(), "Consolas");
}

#[test]
fn metric_invalidation_uses_displayed_precision_and_stable_trace_identity() {
    let mut m = fixture("system-monitor", temp("metrics"));
    let before = metrics::visible(&m);
    m.stats.as_mut().unwrap().cpu += 0.1;
    assert_eq!(
        before,
        metrics::visible(&m),
        "subprecision changes do not repaint"
    );
    m.stats.as_mut().unwrap().cpu += 1.0;
    assert_ne!(before, metrics::visible(&m));
    m.placed.settings.insert("cpu".into(), json!(false));
    let selected = metrics::visible(&m);
    assert_eq!(selected[0].id, "ram");
    m.history.insert("ram".into(), [12.0, 42.0].into());
    assert_eq!(m.history[&selected[0].id][1], 42.0);
    assert!(metrics::visible(&m).iter().any(|metric| metric.id == "net"));
}

#[test]
fn activity_credits_follow_insertions_and_deletions_and_long_break_resets_cycle() {
    let mut todo = fixture("todo", temp("activity-indices"));
    todo.counted.insert(0, "2026-11-03".into());
    todo.counted.insert(2, "2026-11-04".into());
    todo.insert_counted(0);
    assert_eq!(todo.counted[&1], "2026-11-03");
    todo.remove_counted(2);
    assert_eq!(todo.counted[&1], "2026-11-03");
    assert_eq!(todo.counted[&2], "2026-11-04");
    let mut timer = Timer::idle(&todo.placed.settings, "long", 4);
    timer = timer.enter(&todo.placed.settings, "focus");
    assert_eq!(timer.sessions, 0);
}

#[test]
fn event_editor_validates_date_time_and_preserves_legacy_wire_data() {
    let today = Date::new(2026, 11, 3).unwrap();
    let old = json!({"id":"event-1","title":"Appointment","date":"2026-11-04","time":"09:30","color":3});
    let mut draft = model::EventDraft::new(Some(&old), today);
    let event = draft.event().unwrap();
    for part in ["title", "date", "time", "color"] {
        assert_eq!(event[part], old[part]);
    }
    draft.part = model::EventPart::Time;
    assert!(draft.capture("25:01", today).is_err());
    draft.capture("14:15", today).unwrap();
    assert_eq!(draft.event().unwrap()["time"], "14:15");
    draft.step_time(true);
    assert_eq!(draft.event().unwrap()["time"], "14:45");
    draft.capture("", today).unwrap();
    assert_eq!(draft.event().unwrap()["time"], "", "nothing lasts all day");
    draft.part = model::EventPart::Date;
    assert!(draft.capture("someday", today).is_err());
    draft.capture("2027-02-28", today).unwrap();
    assert_eq!(draft.event().unwrap()["date"], "2027-02-28");
    // Leaving a part as it was read never changes it.
    let shown = draft.shown(model::EventPart::Date);
    draft.capture(&shown, today).unwrap();
    assert_eq!(draft.event().unwrap()["date"], "2027-02-28");
    draft.title = "  ".into();
    assert!(draft.event().is_err());
    assert_eq!(view::price_label(0.00001234, "usd"), "$0.0000123");
    assert_eq!(view::price_label(0.00000000001234, "usd"), "$1.23e-11");
    assert_eq!(view::price_label(1234.2, "jpy"), "¥1,234");
    assert_eq!(view::price_label(95123.4, "usd"), "$95,123.40");
    assert_eq!(view::price_label(-1234567.0, "jpy"), "¥-1,234,567");
}

#[test]
fn long_content_scrolls_to_the_last_item_without_hits_outside_the_viewport() {
    let mut ui = Ui::new().unwrap();
    for id in ["notes", "todo", "rss", "calendar", "launcher"] {
        let mut m = fixture(id, temp("scroll-content"));
        match m.kind {
            Widget::Notes => m.note = (0..80).map(|i| format!("* [ ] Task {i}\n")).collect(),
            Widget::Todo => {
                m.tasks = (0..80)
                    .map(|i| Task {
                        text: format!("Task {i}"),
                        done: false,
                    })
                    .collect()
            }
            Widget::Rss => {
                m.data["items"]=json!((0..30).map(|i|json!({"title":format!("Headline {i}"),"link":format!("https://example.com/{i}")})).collect::<Vec<_>>());
                m.placed.settings.insert("maxItems".into(), json!(30));
            }
            Widget::Calendar => {
                m.placed.settings.insert("variant".into(), json!("agenda"));
                m.events = (0..80)
                    .map(|i| json!({"date":"2026-11-05","title":format!("Event {i}")}))
                    .collect();
            }
            Widget::Launcher => {
                m.placed.settings.insert("variant".into(), json!("list"));
                m.placed.settings.insert("shortcuts".into(),json!((0..24).map(|i|json!({"label":format!("App {i}"),"target":"https://example.com"})).collect::<Vec<_>>()));
            }
            _ => unreachable!(),
        }
        let tokens = tokens(&m.placed.appearance);
        let frame = || view::Frame {
            size: (320, 240),
            scale: 1.0,
            now: now(),
            instant: Instant::now(),
            editing: false,
        };
        let first = view::view(&m, &tokens, frame(), &mut ui.text);
        assert!(m.scroll_max.get() > 0.0, "{id} has overflow");
        m.scroll = m.scroll_max.get();
        let last = view::view(&m, &tokens, frame(), &mut ui.text);
        assert!(last.damage(&first).is_some(), "{id}: scroll repaints");
        let expected = match m.kind {
            Widget::Notes => view::NOTE_TASK + 79,
            Widget::Todo => view::ITEM + 79,
            Widget::Rss => view::ITEM + 29,
            Widget::Calendar => view::EDIT_TASK + 79,
            Widget::Launcher => view::ITEM + 23,
            _ => unreachable!(),
        };
        assert!(
            last.hits.iter().any(|h| h.id == expected),
            "{id}: final item is reachable"
        );
        assert!(
            last.hits
                .iter()
                .all(|h| h.rect.top >= 0.0 && h.rect.bottom <= 240.0),
            "{id}: clipped hit geometry"
        );
    }
}
/// After signing in the last forecast is there before the network is, but never one for another
/// place, or one so old that its "now" is wrong.
#[test]
fn a_recent_forecast_stands_in_until_the_first_answer() {
    let place = |city: &str| serde_json::Map::from_iter([("city".to_owned(), json!(city))]);
    let kept = json!({"for": data::weather_for(&place("Oslo")), "at": now().ms, "current": {"temperature": 21}});
    let shown = |city, minutes: i64| {
        !model::kept_forecast(kept.clone(), &place(city), now().ms + minutes * 60_000).is_null()
    };
    assert!(shown("Oslo", 1));
    assert!(!shown("Bergen", 1));
    assert!(!shown("Oslo", 9 * 60));
}

fn temp(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("glaze-n4-{name}-{}", std::process::id()))
}

#[test]
fn compact_flip_clock_keeps_seconds_and_period_clear_of_the_digit_cards() {
    let mut ui = Ui::new().unwrap();
    let mut model = fixture("clock", temp("compact-flip"));
    model.placed.settings.insert("variant".into(), json!("flip"));
    model.placed.settings.insert("format24".into(), json!(false));
    model.placed.settings.insert("showSeconds".into(), json!(true));
    let tokens = tokens(&model.placed.appearance);
    for (size, scale) in [((200, 96), 1.0), ((140, 80), 1.0), ((300, 144), 1.5)] {
        let list = view::view(&model, &tokens, view::Frame {
            size, scale, now: now(), instant: Instant::now(), editing: false,
        }, &mut ui.text);
        let texts: Vec<_> = list.ops.iter().filter_map(|op| match op {
            Op::Text { text, rect, .. } => Some((text.as_ref(), *rect)), _ => None,
        }).collect();
        let last_digit = texts.iter().filter(|(t, _)| matches!(*t, "2" | "3" | "7"))
            .map(|(_, r)| r.right).reduce(f32::max).expect("flip numerals");
        for label in ["00", "PM"] {
            let side = texts.iter().find(|(t, _)| *t == label).expect("seconds and period remain readable").1;
            assert!(side.left >= last_digit + 1.0, "{size:?} at {scale}: {label} overlaps digits: {side:?}, digit end {last_digit}");
            assert!(side.right <= size.0 as f32, "{label} leaves the specimen");
        }
        let seconds = texts.iter().find(|(t, _)| *t == "00").unwrap().1;
        let period = texts.iter().find(|(t, _)| *t == "PM").unwrap().1;
        assert!(seconds.bottom < period.top, "secondary lines overlap at {size:?}");
    }
}

/// A vertical gradient as an image (premultiplied BGRA), for a stand-in wallpaper.
fn gradient(width: u32, height: u32, top: [u8; 3], bottom: [u8; 3]) -> glaze_ui::Image {
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        let t = y as f32 / height.max(2) as f32;
        let c = |i: usize| (top[i] as f32 + (bottom[i] as f32 - top[i] as f32) * t) as u8;
        for _ in 0..width {
            pixels.extend_from_slice(&[c(2), c(1), c(0), 255]);
        }
    }
    glaze_ui::Image {
        width,
        height,
        pixels,
    }
}

/// One widget at one size in one scheme, over its plate's stand-in glass (the engine draws
/// the real glass): its content as an image and its plate's radius.
fn widget_shot(ui: &mut Ui, m: &mut Model, size: (u32, u32), dark: bool) -> (glaze_ui::Image, f32) {
    m.placed
        .appearance
        .insert("text".into(), json!(if dark { "light" } else { "dark" }));
    let tokens = tokens(&m.placed.appearance);
    let list = view::view(
        m,
        &tokens,
        view::Frame {
            size,
            scale: 1.0,
            now: now(),
            instant: Instant::now(),
            editing: false,
        },
        &mut ui.text,
    );
    let rect = Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
    (
        render(ui, &list, size.0, size.1).unwrap(),
        view::plate_radius(m, rect, 1.0),
    )
}

/// Paint that leaves a widget's frame (a pixel of antialiasing allowed): the first such op.
fn overflow(list: &DisplayList, size: (u32, u32)) -> Option<String> {
    let frame = Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32).inflate(1.0);
    list.ops.iter().find_map(|op| {
        let (kind, rect) = match op {
            Op::Text { rect, text, .. } => (format!("text {text:?}"), *rect),
            Op::Emphasis { rect, text, .. } => (format!("text {text:?}"), *rect),
            Op::Fill { rect, .. } => ("fill".into(), *rect),
            Op::Stroke { rect, .. } => ("stroke".into(), *rect),
            Op::Icon { rect, .. } => ("icon".into(), *rect),
            Op::Image { rect, .. } | Op::RoundedImage { rect, .. } => ("image".into(), *rect),
            Op::Clipped { rect, .. } | Op::TextField { rect, .. } => ("group".into(), *rect),
            Op::Arc { center, radius, .. } => (
                "arc".into(),
                Rect::new(center.x - radius, center.y - radius, radius * 2.0, radius * 2.0),
            ),
            Op::Line { from, to, .. } => (
                "line".into(),
                Rect {
                    left: from.x.min(to.x),
                    top: from.y.min(to.y),
                    right: from.x.max(to.x),
                    bottom: from.y.max(to.y),
                },
            ),
            _ => return None,
        };
        // A text box is a line box: its leading may pass the frame, its glyphs may not.
        let rect = if kind.starts_with("text") {
            let lead = rect.height() * 0.15;
            Rect { top: rect.top + lead, bottom: rect.bottom - lead, ..rect }
        } else {
            rect
        };
        let outside = rect.left < frame.left
            || rect.top < frame.top
            || rect.right > frame.right
            || rect.bottom > frame.bottom;
        (outside && rect.width() > 0.0 && rect.height() > 0.0).then(|| {
            format!(
                "{kind} at {:.0},{:.0} {:.0}×{:.0}",
                rect.left,
                rect.top,
                rect.width(),
                rect.height()
            )
        })
    })
}

/// The size sheet as a check: every widget at every size from its min to its max (one cell at a
/// time), on the fine grid of a 96 DIP and a 75 DIP (Windows' default) icon cell, renders
/// without panicking and keeps its paint inside its frame. Integration views are listed, not
/// failed: other owners fix those (GLAZE_SIZES=all fails them too).
#[test]
fn every_widget_renders_inside_its_frame_at_every_size() {
    let mut ui = Ui::new().unwrap();
    let root = temp("dense-sizes");
    let strict_all = std::env::var("GLAZE_SIZES").is_ok_and(|v| v == "all");
    let integrations = ["t3"];
    let mut failures = Vec::new();
    let mut reported = Vec::new();
    for (id, installed) in &registry::builtins().widgets {
        let mut m = fixture(id, root.clone());
        let tokens = tokens(&m.placed.appearance);
        for size in installed.manifest.size.sizes([16, 16]) {
            m.placed.size = size;
            for (cell, gap) in [(44.0_f32, 8.0_f32), (33.5, 8.0)] {
                let px = |n: u32| (n as f32 * cell + (n - 1) as f32 * gap).round() as u32;
                let frame = (px(size[0]), px(size[1]));
                let list = view::view(
                    &m,
                    &tokens,
                    view::Frame {
                        size: frame,
                        scale: 1.0,
                        now: now(),
                        instant: Instant::now(),
                        editing: false,
                    },
                    &mut ui.text,
                );
                if let Some(what) = overflow(&list, frame) {
                    let line = format!("{id} {}×{} ({cell} DIP cells, {}×{} px): {what}", size[0], size[1], frame.0, frame.1);
                    if integrations.contains(&id.as_str()) && !strict_all {
                        reported.push(line);
                    } else {
                        failures.push(line);
                    }
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(root);
    for line in &reported {
        eprintln!("integration view overflows: {line}");
    }
    assert!(failures.is_empty(), "{} overflow(s):
{}", failures.len(), failures.join("
"));
}

/// Size sheets for review: every widget at every allowed size, dark over a night backdrop and
/// light over a day one, each on a stand-in for the engine's glass (its tint and shadow).
#[test]
#[ignore = "writes docs/media/native/widget-*.png; run when widget views change"]
fn widget_size_sheets() {
    // The fine grid of a 96 DIP icon cell.
    const CELL: u32 = 44;
    const GAP: u32 = 8;
    let px = |n: u32| n * CELL + (n - 1) * GAP;
    let mut ui = Ui::new().unwrap();
    let root = temp("sheets");
    let only = std::env::var("GLAZE_SHEET").ok();
    let registry = registry::builtins();
    for (id, installed) in &registry.widgets {
        // The integration widgets keep their own goldens (`views/integrations`).
        let integration = ["t3"].contains(&id.as_str());
        if integration || only.as_deref().is_some_and(|o| o != id) {
            continue;
        }
        let mut sizes: Vec<_> = installed.manifest.size.sizes([16, 16]).collect();
        sizes.sort_by_key(|s| (s[1], s[0]));
        let rows: Vec<u32> = sizes.iter().map(|s| s[1]).collect::<BTreeSet<_>>().into_iter().collect();
        let margin = 24.0;
        let label = 22.0;
        let row_w = |h: u32| -> f32 {
            sizes
                .iter()
                .filter(|s| s[1] == h)
                .map(|s| px(s[0]) as f32 + margin)
                .sum::<f32>()
                + margin
        };
        let width = rows.iter().map(|&h| row_w(h)).fold(0.0, f32::max).ceil();
        let half = rows
            .iter()
            .map(|&h| px(h) as f32 + label + margin)
            .sum::<f32>()
            + margin;
        let height = (half * 2.0).ceil();
        let mut list = DisplayList::default();
        let mut m = fixture(id, root.clone());
        for (pass, dark) in [true, false].into_iter().enumerate() {
            let top = pass as f32 * half;
            let (from, to) = if dark {
                ([22, 30, 58], [40, 70, 96])
            } else {
                ([150, 190, 230], [228, 214, 196])
            };
            list.ops.push(Op::Image {
                rect: Rect::new(0.0, top, width, half),
                image: Arc::new(gradient(8, 64, from, to)),
                opacity: 1.0,
                source: None,
            });
            let theme = view::theme(&m, &tokens(&m.placed.appearance));
            let glass = if dark {
                Rgba::rgb8([28, 28, 30], 0.62)
            } else {
                Rgba::rgb8([245, 245, 247], 0.62)
            };
            let mut y = top + margin;
            for &h in &rows {
                let mut x = margin;
                for size in sizes.iter().filter(|s| s[1] == h) {
                    let (w, hh) = (px(size[0]), px(size[1]));
                    let (image, radius) = widget_shot(&mut ui, &mut m, (w, hh), dark);
                    let rect = Rect::new(x, y + label, w as f32, hh as f32);
                    list.ops.push(Op::Text {
                        rect: Rect::new(x + 2.0, y, 80.0, 18.0),
                        text: format!("{}×{}", size[0], size[1]).into(),
                        style: theme.font.style(glaze_ui::TextRole::Footnote, 1.0),
                        color: if dark {
                            Rgba::new(1.0, 1.0, 1.0, 0.7)
                        } else {
                            Rgba::new(0.0, 0.0, 0.0, 0.6)
                        },
                    });
                    list.ops.push(Op::Shadow {
                        rect,
                        radius,
                        spread: 14.0,
                        drop: 4.0,
                        color: Rgba::new(0.0, 0.0, 0.0, if dark { 0.3 } else { 0.12 }),
                    });
                    list.ops.push(Op::Fill {
                        rect,
                        radius,
                        color: glass,
                    });
                    list.ops.push(Op::Image {
                        rect,
                        image: Arc::new(image),
                        opacity: 1.0,
                        source: None,
                    });
                    x += w as f32 + margin;
                }
                y += px(h) as f32 + label + margin;
            }
        }
        let image = render(&mut ui, &list, width as u32, height as u32).unwrap();
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(format!("../../docs/media/native/widget-{id}.png"));
        golden::write(&image, &path).unwrap();
        eprintln!("wrote {}", path.display());
    }
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn every_native_widget_has_a_golden_and_hit_testable_body() {
    let mut ui = Ui::new().unwrap();
    let root = temp("goldens");
    let stamp = now();
    let instant = Instant::now();
    for id in registry::builtins().widgets.keys() {
        eprintln!("Checking golden: {id}");
        let m = fixture(id, root.clone());
        if m.kind == Widget::Plugin {
            continue;
        }
        let size = match m.kind {
            Widget::Clock => (320, 180),
            Widget::Calendar => (320, 310),
            Widget::Media if id == "media-pill" => (360, 96),
            Widget::Quote | Widget::Countdown => (320, 128),
            _ => (360, 240),
        };
        let tokens = tokens(&m.placed.appearance);
        let mut list = view::view(
            &m,
            &tokens,
            view::Frame {
                size,
                scale: 1.0,
                now: stamp,
                instant,
                editing: false,
            },
            &mut ui.text,
        );
        assert!(
            list.hits.iter().any(|h| h.id == view::BODY),
            "{id}: body hit"
        );
        let image = render(&mut ui, &list, size.0, size.1).unwrap();
        let radius = view::plate_radius(&m, Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32), 1.0)
            .min(size.0 as f32 / 2.0)
            .min(size.1 as f32 / 2.0);
        for y in 24..size.1 - 24 {
            for x in 24..size.0 - 24 {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let dx = px - px.clamp(radius, size.0 as f32 - radius);
                let dy = py - py.clamp(radius, size.1 as f32 - radius);
                if dx * dx + dy * dy > radius * radius {
                    continue;
                }
                assert!(image.pixel(x, y)[3] >= 1, "{id}: alpha hole at {x},{y}");
            }
        }
        // A neutral backdrop makes the transparent content readable in the reviewed PNG.
        list.ops.insert(
            0,
            Op::Fill {
                rect: Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32),
                radius: 0.0,
                color: Rgba::rgb8([36, 43, 53], 1.0),
            },
        );
        let image = render(&mut ui, &list, size.0, size.1).unwrap();
        golden::check(
            &image,
            &PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("src/widgets/golden/{id}.png")),
        )
        .unwrap();
    }
}

/// A shot of `list` over the reviewed PNGs' neutral backdrop, checked against `golden/<name>.png`.
fn check_golden(ui: &mut Ui, mut list: DisplayList, size: (u32, u32), name: &str) {
    list.ops.insert(
        0,
        Op::Fill { rect: Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32), radius: 0.0, color: Rgba::rgb8([36, 43, 53], 1.0) },
    );
    let image = render(ui, &list, size.0, size.1).unwrap();
    golden::check(&image, &PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("src/widgets/golden/{name}.png"))).unwrap();
}

/// Edit mode's own surfaces: the pill with a hint, with a two-line problem and with undo
/// available; the selected widget's controls (on a stand-in for its glass); the dotted grid
/// under a refused drop's ghost.
#[test]
fn edit_mode_chrome_goldens() {
    let mut ui = Ui::new().unwrap();
    let theme = edit::chrome_theme();
    for (name, state) in [
        ("edit-pill", edit::PillState { can_undo: false, can_redo: false, status: "Drag to move · Right-click a widget for options · Tab selects", tone: edit::Tone::Hint }),
        ("edit-pill-undo", edit::PillState { can_undo: true, can_redo: false, status: "Removed Weather. Ctrl+Z brings it back.", tone: edit::Tone::Notice }),
        ("edit-pill-problem", edit::PillState { can_undo: false, can_redo: false, status: "widgets.json: skipped \u{201c}Clock.Main\u{201d}. Ids use only a–z, 0–9 and -; fix the file to bring it back.", tone: edit::Tone::Problem }),
    ] {
        let (list, size) = edit::pill(&theme, 1.0, &Default::default(), &mut ui.text, None, &state);
        assert!(list.hits.iter().any(|h| h.id == edit::PILL_UNDO) && list.hits.iter().any(|h| h.id == edit::PILL_DONE));
        check_golden(&mut ui, list, size, name);
    }
    let mut m = fixture("weather", temp("edit-chrome"));
    m.edit_selected = true;
    let size = (364, 260);
    let strokes = |list: &DisplayList| list.ops.iter().filter(|op| matches!(op, Op::Stroke { color, .. } if color.a > 0.0)).count();
    let shown = view::view(&m, &tokens(&m.placed.appearance), view::Frame { size, scale: 1.0, now: now(), instant: Instant::now(), editing: false }, &mut ui.text);
    let mut list = view::view(&m, &tokens(&m.placed.appearance), view::Frame { size, scale: 1.0, now: now(), instant: Instant::now(), editing: true }, &mut ui.text);
    assert_eq!(strokes(&list), strokes(&shown), "edit controls draw no outline over the glass");
    let radius = view::plate_radius(&m, Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32), 1.0);
    list.ops.insert(0, Op::Fill { rect: Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32), radius, color: Rgba::rgb8([28, 28, 30], 0.62) });
    check_golden(&mut ui, list, size, "edit-selected");
    let grid = Grid { origin: [16.0, 16.0], cell: [44.0; 2], gap: 8.0, cols: 8, rows: 5 };
    let size = (448, 288);
    let mut list = edit::grid_view(&theme, &grid, size, 1.0);
    let ghost = grid.rect([2, 1], [4, 3]);
    let ghost_list = edit::ghost_view(&theme, (ghost.width as u32, ghost.height as u32), 22.0, false);
    list.ops.extend(ghost_list.translated(ghost.x as f32, ghost.y as f32).ops);
    check_golden(&mut ui, list, size, "edit-grid");
}

/// A held widget that has no data yet says it is paused, never "Locating…" or "Reading your PC".
#[test]
fn held_widgets_without_data_say_they_are_paused() {
    let mut ui = Ui::new().unwrap();
    for (id, size) in [("weather", (360, 240)), ("system-monitor", (360, 240)), ("now-playing", (360, 196)), ("media-pill", (360, 96)), ("rss", (360, 240))] {
        let mut m = fixture(id, temp("paused"));
        m.data = Value::Null;
        m.stats = None;
        m.paused = Some("Glaze is paused. Resume it from the tray.");
        let list = view::view(&m, &tokens(&m.placed.appearance), view::Frame { size, scale: 1.0, now: now(), instant: Instant::now(), editing: false }, &mut ui.text);
        let texts: Vec<String> = list.ops.iter().filter_map(|op| match op { Op::Text { text, .. } => Some(text.to_string()), _ => None }).collect();
        assert!(texts.iter().any(|t| t == "Paused"), "{id}: {texts:?}");
        check_golden(&mut ui, list, size, &format!("paused-{id}"));
    }
}

/// Windows corrects its clock while a window covers the widgets: the redraw everyone gets then
/// must not keep the shell awake until the widget is seen again.
#[test]
fn a_covered_widget_asks_for_no_time_it_would_not_use() {
    let past = Instant::now();
    let mut m = fixture("weather", temp("covered-deadline"));
    (m.next, m.fetch_at) = (Some(past), Some(past));
    assert_eq!(m.deadline(false), Some(past));
    assert_eq!(m.deadline(true), None, "held");
    m.visible = false;
    assert_eq!(m.deadline(false), None, "covered");
    (m.visible, m.next, m.fetching) = (true, None, true);
    assert_eq!(m.deadline(false), None, "the answer sets the next fetch");
}

#[test]
fn scheduled_ticks_stop_when_hidden_and_minute_clock_never_ticks_faster() {
    let instant = Instant::now();
    let now = now();
    let mut clock = fixture("clock", temp("scheduling"));
    clock.schedule(now, instant);
    assert_eq!(
        clock.next,
        Some(instant + Duration::from_secs(60) + time::CLOCK_SLACK)
    );
    clock.visible = false;
    clock.schedule(now, instant);
    assert_eq!(clock.next, None);
    let mut timer = fixture("timer", temp("scheduling"));
    timer.schedule(now, instant);
    assert_eq!(timer.next, None);
    timer.timer.ends_at = Some(now.ms + 125_000);
    timer.schedule(now, instant);
    assert_eq!(timer.next, Some(instant + Duration::from_secs(1)));
    let mut media = fixture("now-playing", temp("media-scheduling"));
    media.schedule(now, instant);
    assert_eq!(media.next, None, "paused media has no progress timer");
    media.data["playing"] = json!(true);
    media.schedule(now, instant);
    assert_eq!(
        media.next,
        Some(instant + Duration::from_secs(1) + time::CLOCK_SLACK),
        "visible elapsed/progress interpolates without polling SMTC"
    );
    media.data["duration"] = Value::Null;
    media.schedule(now, instant);
    assert_eq!(
        media.next, None,
        "unsupported/live timelines need no interpolation tick"
    );
    let mut system = fixture("system-monitor", temp("scheduling"));
    system.schedule(now, instant);
    assert_eq!(
        system.next, None,
        "stats service owns the 2 s sampling deadline"
    );
    let mut photo = fixture("photo", temp("scheduling"));
    photo.schedule(now, instant);
    assert_eq!(photo.next, None, "a single still photo has no frame timer");
}

#[test]
fn existing_notes_todo_timer_and_replacement_ids_load_without_rewriting_storage() {
    let root = temp("old-data");
    let mut storage = Storage::new(root.clone());
    storage
        .set("notes-1", "text", Some(json!("مرحبا · 日本語 · 한글")))
        .unwrap();
    storage
        .set(
            "todo-1",
            "items",
            Some(json!([{"text":"A saved task","done":true}])),
        )
        .unwrap();
    storage.set("timer-1","state",Some(json!({"mode":"focus","total":1500000,"remaining":450000,"endsAt":null,"finishedAt":null,"sessions":3}))).unwrap();
    let mut layout=Layout::parse(r#"{"instances":[{"instance":"notes-1","widget":"notes","monitor":"gone","cell":[0,0],"size":[2,2]},{"instance":"todo-1","widget":"todo","monitor":"gone","cell":[2,0],"size":[2,2]},{"instance":"timer-1","widget":"timer","monitor":"gone","cell":[4,0],"size":[2,2]},{"instance":"analog-clock-1","widget":"analog-clock","monitor":"gone","cell":[6,0],"size":[2,2]}]}"#).unwrap();
    let registry = registry::builtins();
    assert!(layout.migrate(|id| registry.replacement(id)));
    assert_eq!(layout.instances[3].instance, "analog-clock-1");
    assert_eq!(layout.instances[3].settings["variant"], "analog");
    let grid = Grid::new(
        &layout.grid,
        [96.0; 2],
        RectF {
            x: 0.0,
            y: 0.0,
            width: 1920.0,
            height: 1080.0,
        },
    );
    let models: Vec<_> = layout
        .instances
        .iter()
        .map(|i| {
            Model::new(
                layout::place(
                    i,
                    &registry.get(&i.widget).unwrap().manifest,
                    &grid,
                    &look::defaults(),
                ),
                &mut storage,
                now(),
            )
            .unwrap()
        })
        .collect();
    assert_eq!(models[0].note, "مرحبا · 日本語 · 한글");
    assert!(models[1].tasks[0].done);
    assert_eq!(models[2].timer.remaining, 450_000);
    assert_eq!(models[2].timer.sessions, 3);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn widget_actions_have_click_targets_and_edit_controls_cover_their_shapes() {
    let mut ui = Ui::new().unwrap();
    let instant = Instant::now();
    for (id, targets) in [
        ("clock", vec![view::BODY]),
        ("calendar", vec![view::PREVIOUS, view::NEXT, view::PRIMARY]),
        ("countdown", vec![view::PRIMARY]),
        ("system-monitor", vec![view::BODY]),
        (
            "media-pill",
            vec![view::PRIMARY, view::PREVIOUS, view::NEXT],
        ),
        ("weather", vec![view::PRIMARY]),
        ("photo", vec![view::PRIMARY]),
        ("notes", vec![view::FIELD]),
        ("rss", vec![view::ITEM]),
        ("crypto", vec![view::ITEM]),
        ("heatmap", vec![view::ITEM]),
        (
            "now-playing",
            vec![view::PRIMARY, view::PREVIOUS, view::NEXT],
        ),
        ("timer", vec![view::PRIMARY, view::RESET, view::NEXT, view::FIELD]),
        (
            "todo",
            vec![view::ITEM, view::EDIT_TASK, view::DELETE_TASK, view::FIELD],
        ),
        ("launcher", vec![view::ITEM, view::FIELD]),
        ("quote", vec![view::PRIMARY]),
        ("quick-toggles", vec![view::ITEM, view::ITEM + 7]),
    ] {
        let m = fixture(id, temp("hits"));
        let list = view::view(
            &m,
            &tokens(&m.placed.appearance),
            view::Frame {
                size: (420, 300),
                scale: 1.0,
                now: now(),
                instant,
                editing: false,
            },
            &mut ui.text,
        );
        for target in targets {
            let hit = list
                .hits
                .iter()
                .find(|h| h.id == target)
                .unwrap_or_else(|| panic!("{id}: hit {target}"));
            let p = Point::new(
                hit.rect.left + hit.rect.width() / 2.0,
                hit.rect.top + hit.rect.height() / 2.0,
            );
            assert_eq!(
                list.hit_at(p).unwrap().id,
                target,
                "{id}: target overlapped"
            );
        }
        let edit = |m: &Model, ui: &mut Ui| view::view(
            m,
            &tokens(&m.placed.appearance),
            view::Frame {
                size: (420, 300),
                scale: 1.0,
                now: now(),
                instant,
                editing: true,
            },
            &mut ui.text,
        );
        let list = edit(&m, &mut ui);
        assert!(!list.hits.iter().any(|h| h.id == view::REMOVE), "{id}: only the selected widget shows controls");
        let mut m = m;
        m.edit_selected = true;
        let list = edit(&m, &mut ui);
        for target in [view::REMOVE, view::MORE, view::RESIZE] {
            let hit = list.hits.iter().find(|h| h.id == target).unwrap_or_else(|| panic!("{id}: edit hit {target}"));
            let p = Point::new(hit.rect.left + hit.rect.width() / 2.0, hit.rect.top + hit.rect.height() / 2.0);
            assert_eq!(list.hit_at(p).unwrap().id, target, "{id}: edit control {target} overlapped");
        }
    }
}

#[test]
fn desktop_kind_is_a_top_level_layered_tool_window() {
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GWL_STYLE, GetParent, GetWindowLongPtrW, WS_CHILD, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
    };
    let mut ui = Ui::new().unwrap();
    let parent = Surface::new(
        Kind::Popup { activate: false },
        "Hidden test parent",
        Role::Pane,
    )
    .unwrap();
    let mut child = Surface::new(
        Kind::DesktopChild {
            parent: parent.hwnd(),
        },
        "Hidden widget child",
        Role::Pane,
    )
    .unwrap();
    // SAFETY: read-only style/parent queries on windows owned by this test.
    unsafe {
        assert!(GetParent(child.hwnd()).is_err());
        assert_eq!(
            GetWindowLongPtrW(child.hwnd(), GWL_STYLE) as u32 & WS_CHILD.0,
            0
        );
        assert_ne!(
            GetWindowLongPtrW(child.hwnd(), GWL_STYLE) as u32 & WS_POPUP.0,
            0
        );
        assert_ne!(
            GetWindowLongPtrW(child.hwnd(), GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0,
            0
        );
        assert_ne!(
            GetWindowLongPtrW(child.hwnd(), GWL_EXSTYLE) as u32 & WS_EX_LAYERED.0,
            0
        );
        assert_eq!(
            GetWindowLongPtrW(child.hwnd(), GWL_EXSTYLE) as u32 & WS_EX_NOACTIVATE.0,
            0,
            "clicks activate keyboard editing; the position guard preserves desktop order"
        );
    }
    let frame = DisplayList {
        ops: vec![Op::Fill {
            rect: Rect::new(0.0, 0.0, 40.0, 40.0),
            radius: 8.0,
            color: Rgba::HIT,
        }],
        ..Default::default()
    };
    assert!(
        child
            .present(&mut ui, (0, 0), (40, 40), frame.clone())
            .unwrap(),
        "ULW succeeds for a top-level desktop surface"
    );
    assert!(
        !child.present(&mut ui, (0, 0), (40, 40), frame).unwrap(),
        "identical child content never presents"
    );
}

#[test]
#[ignore = "read-only compatibility check against this user's actual layout and data"]
fn existing_user_layout_and_data_load_read_only() {
    let layout = Layout::load(&files::layout().unwrap()).unwrap();
    let registry = registry::builtins();
    let monitors = monitor_infos();
    let primary = monitors.iter().find(|m| m.primary).unwrap();
    let mut storage = Storage::new(files::user("widget-data").unwrap());
    let mut loaded = 0;
    for instance in &layout.instances {
        let Some(installed) = registry.get(&instance.widget) else {
            continue;
        };
        let monitor = monitors
            .iter()
            .find(|m| m.device == instance.monitor)
            .unwrap_or(primary);
        let placed = layout::place(
            instance,
            &installed.manifest,
            &grid_for(&layout, monitor),
            &look::defaults(),
        );
        Model::new(placed, &mut storage, Stamp::now()).unwrap();
        loaded += 1;
    }
    println!(
        "read-only existing layout: {loaded}/{} native instances loaded",
        layout.instances.len()
    );
    assert_eq!(loaded, layout.instances.len());
}

/// What is half typed when the focus goes elsewhere is kept, and an edited task without words goes.
#[test]
fn a_task_is_written_added_and_taken_out_by_its_words() {
    let mut m = fixture("todo", temp("todo-write"));
    m.tasks = vec![Task { text: "Milk".into(), done: false }];
    super::write_task(&mut m, "  Bread \n and butter ");
    assert_eq!(m.tasks[1].text, "Bread and butter");
    super::write_task(&mut m, "   ");
    assert_eq!(m.tasks.len(), 2);
    m.task_edit = Some(0);
    super::write_task(&mut m, "Oat milk");
    assert_eq!((m.tasks[0].text.as_str(), m.task_edit), ("Oat milk", None));
    m.task_edit = Some(0);
    super::write_task(&mut m, "");
    assert_eq!(m.tasks.len(), 1);
}

/// A click on another task ends the open edit first, which can move the one that was clicked.
#[test]
fn a_clicked_task_is_found_again_after_the_edit_before_it() {
    let mut m = fixture("todo", temp("todo-next"));
    let task = |text: &str| Task { text: text.into(), done: false };
    let mut next = |edited, words: &str, clicked| {
        m.tasks = vec![task("Milk"), task("Bread")];
        m.task_edit = edited;
        let before = (edited, m.tasks.len());
        super::write_task(&mut m, words);
        super::task_after(clicked, before, &m).map(|at| m.tasks[at].text.clone())
    };
    assert_eq!(next(Some(0), "", 1).as_deref(), Some("Bread"), "the emptied one before it went");
    assert_eq!(next(Some(0), "", 0), None, "it was that one");
    assert_eq!(next(Some(1), "", 0).as_deref(), Some("Milk"));
    assert_eq!(next(Some(0), "Oat milk", 1).as_deref(), Some("Bread"));
    assert_eq!(next(None, "Eggs", 1).as_deref(), Some("Bread"), "a new one below");
    m.placed.settings.insert("addPosition".into(), json!("top"));
    let mut top = |words: &str| {
        m.tasks = vec![task("Milk"), task("Bread")];
        super::write_task(&mut m, words);
        super::task_after(1, (None, 2), &m).map(|at| m.tasks[at].text.clone())
    };
    assert_eq!(top("Eggs").as_deref(), Some("Bread"), "a new one on top");
    assert_eq!(top(""), Some("Bread".into()));
}

/// A click puts the caret between the letters it was nearest to, in what the text was drawn from.
#[test]
fn a_click_on_a_task_or_a_note_finds_its_letter() {
    let mut ui = Ui::new().unwrap();
    let mut m = fixture("todo", temp("click-places"));
    m.placed.settings.insert("hideDone".into(), json!(false));
    m.tasks = vec![Task { text: "A long task that has to go on in a second line of its row".into(), done: false }];
    let tokens = tokens(&m.placed.appearance);
    let mut draw = |m: &Model, size| {
        let frame = view::Frame { size, scale: 1.0, now: now(), instant: Instant::now(), editing: false };
        view::view(m, &tokens, frame, &mut ui.text);
    };
    draw(&m, (260, 300));
    let lines: Vec<_> = m.places.borrow().iter().map(|p| (p.at, p.text.clone())).collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    for (at, words) in &lines {
        assert_eq!(&m.tasks[0].text[*at..at + words.len()], words);
    }
    let mut n = fixture("notes", temp("click-places-note"));
    n.note = "# Title\nSome **bold** words".into();
    draw(&n, (300, 300));
    let places = n.places.borrow();
    let bold = places.iter().find(|p| p.text.starts_with("bold")).unwrap();
    assert_eq!(&n.note[bold.at..bold.at + 4], "bold");
    let mut ui = Ui::new().unwrap();
    let end = glaze_ui::Point::new(bold.rect.right + 500.0, bold.rect.center().y);
    assert_eq!(model::place(&places, view::FIELD, end, &mut ui.text), Some(n.note.len()));
}

#[test]
fn a_day_says_its_year_only_when_it_is_another_one() {
    let today = Stamp::now().date;
    let (this, next) = (time::day_label(today), time::day_label(Date { year: today.year + 1, ..today }));
    let year = |y: i32| y.to_string();
    assert!(!this.contains(&year(today.year)), "{this}");
    assert!(next.contains(&year(today.year + 1)) || next.contains(&year(today.year + 1)[2..]), "{next}");
    assert!(this.contains(&today.day.to_string()), "{this}");
}

/// A click into a note or a task doesn't move its words: they stay where they were read.
#[test]
fn words_stand_still_when_they_are_opened_to_write() {
    let mut ui = Ui::new().unwrap();
    let surface = Surface::new(glaze_ui::Kind::Popup { activate: false }, "Note place", Role::TextInput).unwrap();
    // The rows and columns of ink: the top and bottom of the first and the last line.
    let ink = |image: &glaze_ui::Image| {
        let lit = |x: u32, y: u32| image.pixels[((y * image.width + x) * 4) as usize] > 150;
        let rows: Vec<u32> = (0..image.height).filter(|&y| (0..image.width).any(|x| lit(x, y))).collect();
        let left = (0..image.width).find(|&x| (0..image.height).any(|y| lit(x, y))).unwrap();
        (left, rows[0], rows[rows.len() - 1])
    };
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let size = ((300.0 * scale) as u32, (300.0 * scale) as u32);
        let mut m = fixture("notes", temp("note-place"));
        m.note = "HILL\nHILL\nHILL\nHILL\nHILL".into();
        let tokens = tokens(&m.placed.appearance);
        let mut draw = |m: &Model| {
            let frame = view::Frame { size, scale, now: now(), instant: Instant::now(), editing: false };
            let mut list = view::view(m, &tokens, frame, &mut ui.text);
            list.ops.retain(|op| !matches!(op, Op::Fill { .. }));
            render(&mut ui, &list, size.0, size.1).unwrap()
        };
        let read = ink(&draw(&m));
        let field = TextField::new(surface.hwnd(), Rect::new(0.0, 0.0, 100.0, 100.0), true, 13.0, tokens.colors.text).unwrap();
        m.writing = Some(writing::Writing::begin(&field, &m.note, 0, 0.0).unwrap());
        m.field = Some(field);
        draw(&m);
        m.field.as_ref().unwrap().prepare().unwrap();
        let write = ink(&draw(&m));
        let near = |a: (u32, u32, u32), b: (u32, u32, u32), px: u32| {
            let off = a.0.abs_diff(b.0).max(a.1.abs_diff(b.1)).max(a.2.abs_diff(b.2));
            assert!(off <= px, "{scale}: read {a:?}, write {b:?}");
        };
        near(read, write, 1);

        // Only the task's own words: the rest of its widget goes on as it is.
        let mut m = fixture("todo", temp("task-place"));
        m.tasks = vec![Task { text: "HILL HILL HILL HILL HILL HILL HILL HILL".into(), done: false }];
        let mut draw = |m: &Model| {
            let frame = view::Frame { size, scale, now: now(), instant: Instant::now(), editing: false };
            let mut list = view::view(m, &tokens, frame, &mut ui.text);
            list.ops.retain(|op| matches!(op, Op::Clipped { .. }));
            for op in &mut list.ops {
                if let Op::Clipped { ops, .. } = op {
                    *ops = ops.iter().filter(|op| matches!(op, Op::Emphasis { .. } | Op::TextField { .. })).cloned().collect();
                }
            }
            render(&mut ui, &list, size.0, size.1).unwrap()
        };
        let read = ink(&draw(&m));
        let field = TextField::new(surface.hwnd(), Rect::new(0.0, 0.0, 100.0, 100.0), true, 13.0, tokens.colors.text).unwrap();
        field.wrap_line();
        field.set_text(&m.tasks[0].text).unwrap();
        (m.task_edit, m.field) = (Some(0), Some(field));
        draw(&m);
        m.field.as_ref().unwrap().prepare().unwrap();
        near(read, ink(&draw(&m)), 2);
    }
}

/// The event editor once gave its field and its "Title: …" button the same id; AccessKit
/// panics on a duplicate child and the release build aborted (0xC0000409) as soon as a UI
/// Automation client read the widget. Every calendar view gives each hit its own id.
#[test]
fn calendar_views_and_the_event_editor_give_every_hit_its_own_id() {
    let mut ui = Ui::new().unwrap();
    let mut m = fixture("calendar", temp("calendar-hit-ids"));
    let tokens = tokens(&m.placed.appearance);
    for variant in ["month", "strip", "agenda"] {
        for editing in [false, true] {
            m.placed.settings.insert("variant".into(), json!(variant));
            let event = json!({"title":"Dentist","date":"2026-11-05"});
            m.event_draft = editing.then(|| model::EventDraft::new(Some(&event), now().date));
            for size in [(160, 160), (320, 310), (420, 420)] {
                let frame = view::Frame {
                    size,
                    scale: 1.0,
                    now: now(),
                    instant: Instant::now(),
                    editing: false,
                };
                let list = view::view(&m, &tokens, frame, &mut ui.text);
                let mut seen = std::collections::HashSet::new();
                for hit in &list.hits {
                    assert!(
                        seen.insert(hit.id),
                        "{variant} (editor: {editing}) at {size:?}: hit {} ({}) is not unique",
                        hit.id,
                        hit.label
                    );
                }
            }
        }
    }
}

/// The README's desktop scene, widgets half (`docs/media/readme`): a few built-in widgets at
/// their default sizes on a 2560×1440 screen at 150 %, content only on transparency, plus their
/// glass plates in the frame lab's `GLAZE_LAB_PLATES` form, so the engine's real glass can be
/// drawn under them; `widgets-editing.png` is the same in edit mode. Run with `GLAZE_README_SCENE=<dir>` (the bars half is in `bars::tests`).
#[test]
#[ignore = "writes images: GLAZE_README_SCENE=<dir>"]
fn readme_scene_widgets() {
    let Ok(dir) = std::env::var("GLAZE_README_SCENE") else {
        return;
    };
    let dir = PathBuf::from(dir);
    const SCALE: f32 = 1.5;
    let px = |n: u32| ((n as f32 * 44.0 + (n - 1) as f32 * 8.0) * SCALE).round() as u32;
    let mut ui = Ui::new().unwrap();
    let root = temp("readme-scene");
    let registry = registry::builtins();
    // Two columns from the top-left, like a desktop: (widget, column, row order).
    let columns: [&[&str]; 2] = [&["clock", "weather", "system-monitor"], &["calendar", "now-playing"]];
    let (left, top, gap) = (60.0_f32, 110.0_f32, 36.0_f32);
    let (mut list, mut editing_list) = (DisplayList::default(), DisplayList::default());
    let mut plates = String::new();
    let material = glaze_glass_ipc::Material::default();
    let mut x = left;
    for column in columns {
        let mut y = top;
        let mut column_w = 0.0_f32;
        for id in column {
            let installed = &registry.widgets[*id];
            let mut m = fixture(id, root.clone());
            m.placed.size = installed.manifest.size.default;
            m.placed.appearance.insert("text".into(), json!("light"));
            let size = (px(m.placed.size[0]), px(m.placed.size[1]));
            let tokens = tokens(&m.placed.appearance);
            for (editing, list) in [(false, &mut list), (true, &mut editing_list)] {
                let frame = view::Frame { size, scale: SCALE, now: now(), instant: Instant::now(), editing };
                list.ops.extend(view::view(&m, &tokens, frame, &mut ui.text).translated(x, y).ops);
            }
            let rect = Rect::new(x, y, size.0 as f32, size.1 as f32);
            let radius = view::plate_radius(&m, Rect::new(0.0, 0.0, rect.width(), rect.height()), SCALE);
            let [r, g, b, a] = material.tint;
            plates.push_str(&format!(
                "{x},{y},{},{},{radius},{},{},{},{},{r},{g},{b},{a}\n",
                rect.width(),
                rect.height(),
                material.clarity,
                material.blur,
                material.refraction,
                material.highlight
            ));
            y += size.1 as f32 + gap;
            column_w = column_w.max(size.0 as f32);
        }
        x += column_w + gap;
    }
    let image = render(&mut ui, &list, 2560, 1440).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    golden::write(&image, &dir.join("widgets.png")).unwrap();
    let image = render(&mut ui, &editing_list, 2560, 1440).unwrap();
    golden::write(&image, &dir.join("widgets-editing.png")).unwrap();
    std::fs::write(dir.join("widgets.plates"), plates).unwrap();
    let _ = std::fs::remove_dir_all(root);
}

#[test]
#[ignore = "run alone: sets process-wide clock preferences for the widget renders"]
fn dual_calendar_widget_goldens() {
    use glaze_config::time::{Hijri, Hours, TimeConfig};
    use glaze_bars::clock;
    let mut ui = Ui::new().unwrap();
    let root = temp("dual-calendar");
    let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden/widgets");
    let original = clock::preferences();
    for (mode, name, scale, dark) in [
        (Hijri::Beside, "beside-dark", 1.0_f32, true),
        (Hijri::Primary, "primary-light", 1.5, false),
    ] {
        clock::set_preferences(TimeConfig {
            hijri: mode, hours: Hours::Twelve, week_numbers: true, ..Default::default()
        });
        let mut calendar = fixture("calendar", root.clone());
        let calendar_tokens = tokens(&calendar.placed.appearance);
        for variant in ["month", "strip", "agenda"] {
            calendar.placed.settings.insert("variant".into(), json!(variant));
            for (w, h) in [(158, 75), (200, 148), (252, 252), (304, 304), (512, 408)] {
                let size = ((w as f32 * scale).round() as u32, (h as f32 * scale).round() as u32);
                let list = view::view(&calendar, &calendar_tokens, view::Frame {
                    size, scale, now: now(), instant: Instant::now(), editing: false,
                }, &mut ui.text);
                assert_eq!(overflow(&list, size), None, "{variant} at {size:?}");
            }
        }
        let mut sheet = DisplayList::default();
        for (id, variant, x, y, w, h) in [
            ("calendar", "month", 0, 0, 304, 304),
            ("calendar", "month", 320, 0, 356, 408),
            ("calendar", "strip", 0, 320, 304, 200),
            ("calendar", "month", 320, 424, 200, 96),
            ("clock", "flip", 536, 424, 140, 96),
            ("calendar", "agenda", 0, 536, 304, 252),
            ("clock", "desk", 320, 536, 356, 252),
        ] {
            let mut m = fixture(id, root.clone());
            m.placed.settings.insert("variant".into(), json!(variant));
            m.placed.appearance.insert("text".into(), json!(if dark { "light" } else { "dark" }));
            m.local_plate = true;
            let px = |n: u32| (n as f32 * scale).round() as u32;
            let size = (px(w), px(h));
            let list = view::view(&m, &tokens(&m.placed.appearance), view::Frame {
                size, scale, now: now(), instant: Instant::now(), editing: false,
            }, &mut ui.text);
            assert_eq!(overflow(&list, size), None, "{variant} at {size:?}");
            if id == "clock" {
                let pm = clock::day_period(now().hour);
                assert!(list.ops.iter().any(|op| matches!(op, Op::Text { text, .. } if text.as_ref() == pm)));
            }
            let image = render(&mut ui, &list, size.0, size.1).unwrap();
            sheet.ops.push(Op::Image {
                rect: Rect::new(px(x) as f32, px(y) as f32, size.0 as f32, size.1 as f32),
                image: Arc::new(image), opacity: 1.0, source: None,
            });
        }
        let image = render(&mut ui, &sheet, (676.0 * scale) as u32, (788.0 * scale) as u32).unwrap();
        golden::check(&image, &golden.join(format!("time-{name}.png"))).unwrap();
    }
    clock::set_preferences(original);
}

/// A second display that drops out while it wakes must not send its widgets across and back.
#[test]
fn widgets_wait_a_moment_for_a_display_that_left() {
    let screen = |device: &str, x: i32| {
        let rect = glaze_desktop::Rect { x, y: 0, width: 1920, height: 1080 };
        Monitor { device: device.into(), rect, work: rect, dpi: 96, primary: x == 0 }
    };
    let (both, one) = ([screen("D1", 0), screen("D2", 1920)], [screen("D1", 0)]);
    let start = Instant::now();
    let at = |ms: u64| start + Duration::from_millis(ms);
    let mut gone = None;
    use DisplayChange::{Displays, None as Nothing, Room};
    assert_eq!(display_change(&both, &one, &mut gone, at(0)), Nothing);
    assert_eq!(gone, Some(at(1_000)));
    assert_eq!(display_change(&both, &both, &mut gone, at(400)), Nothing, "it came back: nothing moved");
    assert_eq!(gone, None);

    assert_eq!(display_change(&both, &one, &mut gone, at(2_000)), Nothing);
    assert_eq!(display_change(&both, &one, &mut gone, at(2_900)), Nothing);
    assert_eq!(display_change(&both, &one, &mut gone, at(3_000)), Displays, "it stayed away");
    assert_eq!(gone, None);
    // A display that joins, or one that only changes its size, is taken at once.
    assert_eq!(display_change(&one, &both, &mut gone, at(4_000)), Displays);
    let moved = [screen("D1", 0), screen("D2", 2560)];
    assert_eq!(display_change(&both, &moved, &mut gone, at(4_000)), Displays);
    // The dock comes or goes: nobody's drag or text field ends for that.
    let mut docked = both.clone();
    docked[0].work.height -= 72;
    assert_eq!(display_change(&both, &docked, &mut gone, at(4_000)), Room);
}

/// A carried widget brings its own plate, opaque while it moves; once it has landed the plate
/// goes over the returning glass, and the face is the plain glass widget again.
#[test]
fn a_carried_widget_draws_its_own_plate_until_its_glass_is_back() {
    let mut ui = Ui::new().unwrap();
    let mut m = fixture("notes", std::env::temp_dir());
    let plate = glaze_ui::Rgba { r: 0.2, g: 0.3, b: 0.4, a: 1.0 };
    let landed = Instant::now();
    let mut plate_alpha = |lift: Option<super::model::Lift>, after_ms: u64| {
        m.lift = lift;
        let list = view::view(&m, &tokens(&m.placed.appearance), view::Frame {
            size: (240, 240), scale: 1.0, now: now(), instant: landed + Duration::from_millis(after_ms), editing: true,
        }, &mut ui.text);
        list.ops.iter().find_map(|op| match op {
            Op::Fill { color, .. } if (color.r, color.g, color.b) == (plate.r, plate.g, plate.b) => Some(color.a),
            _ => None,
        })
    };
    let carried = super::model::Lift { color: plate, landed: None };
    let down = super::model::Lift { landed: Some(landed), ..carried };
    assert_eq!(plate_alpha(None, 0), None);
    assert_eq!(plate_alpha(Some(carried), 5000), Some(1.0));
    assert_eq!(plate_alpha(Some(down), 100), Some(1.0), "the glass gets a moment to show");
    let half = plate_alpha(Some(down), 260).unwrap();
    assert!((0.3..0.7).contains(&half), "{half}");
    assert_eq!(down.opacity(landed + Duration::from_millis(400)), 0.0);
}

/// A tile switches only what this PC has, by the state Windows reported last.
#[test]
fn quick_toggles_switch_what_the_pc_has() {
    use glaze_bars::flyouts::{quick::RadioKind, toggles::Toggle};
    use switches::Switch;
    let state = |m: &Model, key| view::toggles::switch(m, key);
    let mut m = fixture("quick-toggles", temp("switches"));
    assert_eq!(state(&m, "wifi"), Some((Switch::Radio(RadioKind::Wifi), true)));
    assert_eq!(state(&m, "focus"), Some((Switch::Toggle(Toggle::Dnd), false)));
    assert_eq!(state(&m, "sound"), Some((Switch::Sound, true)));
    assert_eq!(state(&m, "display"), None, "a page");
    let mut ui = Ui::new().unwrap();
    let mut tiles = |m: &Model| {
        let frame = view::Frame { size: (420, 300), scale: 1.0, now: now(), instant: Instant::now(), editing: false };
        let list = view::view(m, &tokens(&m.placed.appearance), frame, &mut ui.text);
        view::TOGGLES.iter().zip(view::ITEM..).filter(|(_, id)| list.hits.iter().any(|h| h.id == *id)).map(|((key, ..), _)| *key).collect::<Vec<_>>()
    };
    assert_eq!(tiles(&m).len(), 8);
    // A desktop PC on a cable, without a radio or a battery.
    let stats = m.stats.as_mut().unwrap();
    stats.network.as_mut().unwrap().kind = glaze_widgets::stats::LinkKind::Ethernet;
    stats.battery = None;
    let shown = m.switches.as_mut().unwrap();
    (shown.controls.radios, shown.controls.airplane) = (Vec::new(), None);
    assert_eq!(state(&m, "wifi"), None, "a cable has no switch");
    assert_eq!(tiles(&m), ["wifi", "focus", "nightlight", "sound", "display"]);
    (m.switches, m.stats) = (None, None);
    assert_eq!(state(&m, "focus"), None, "not known yet");
    assert_eq!(tiles(&m).len(), 8);
}

/// The day under the pointer takes the total's place.
#[test]
fn activity_says_the_day_under_the_pointer() {
    let mut m = fixture("heatmap", temp("activity"));
    let mut ui = Ui::new().unwrap();
    let mut words = |m: &Model, size| {
        let frame = view::Frame { size, scale: 1.0, now: now(), instant: Instant::now(), editing: false };
        let list = view::view(m, &tokens(&m.placed.appearance), frame, &mut ui.text);
        let today = time::date_label(now().date, false);
        let id = list.hits.iter().find(|h| h.label.starts_with(&today)).map(|h| h.id);
        let words = list.ops.iter().filter_map(|op| match op {
            Op::Text { text, .. } => Some(text.to_string()),
            _ => None,
        });
        (id, words.collect::<Vec<_>>())
    };
    for (variant, size) in [("weeks", (412, 210)), ("month", (300, 300)), ("streak", (412, 210))] {
        m.placed.settings.insert("variant".into(), json!(variant));
        m.hover = None;
        let (today, quiet) = words(&m, size);
        m.hover = Some(today.unwrap_or_else(|| panic!("{variant}: today")));
        let (_, told) = words(&m, size);
        assert_ne!(quiet, told, "{variant}");
    }
}
