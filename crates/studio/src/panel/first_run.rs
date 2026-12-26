//! Onboarding: welcome, privacy, taskbar, starter look, top bar, dock, wallpaper, extras, done. Every pick
//! applies to the real desktop at once (and undoes); everything after the taskbar is optional,
//! and Skip keeps whatever is already set. `whats_new` shows an update's news on the same screens.

use crate::panel::tokens::radius;
use super::{
    controls::{button, group, notice, text, title},
    editors::toggle,
    welcome, whats_new,
};
use crate::{
    actions::Action,
    app::{App, Overlay},
    theme::glyph,
    ui::{B, Col},
};
use glaze_ui::controls::{ButtonKind, Glyph, key};
use glaze_ui::{Rect, controls::Align};

pub const WELCOME: u8 = 0;
/// Before anything can go wrong, so that a report of it can arrive.
const PRIVACY: u8 = 1;
pub const TASKBAR: u8 = 2;
pub const LOOK: u8 = 3;
pub const TOP: u8 = 4;
pub const DOCK: u8 = 5;
pub const WALLPAPER: u8 = 6;
pub const EXTRAS: u8 = 7;
pub const DONE: u8 = 8;

/// Whether `step` applies to this taskbar choice: bar steps need Glaze's bars, and the look
/// step needs bars or widgets to style.
fn shown(step: u8, taskbar: usize, prompt: bool) -> bool {
    match step {
        PRIVACY => prompt,
        LOOK => taskbar != 2,
        TOP | DOCK => taskbar == 0,
        _ => true,
    }
}

/// The steps after the welcome, in order, for this taskbar choice.
fn steps(taskbar: usize, prompt: bool) -> Vec<u8> {
    (PRIVACY..=DONE).filter(|&step| shown(step, taskbar, prompt)).collect()
}

#[derive(Debug, Clone)]
pub struct Baseline {
    /// The settings, bars and widgets just before the first pick was written; every pick
    /// starts from these. Not taken any earlier: on a first start the shell still writes its
    /// own widgets while the welcome is on screen.
    before: Option<[serde_json::Value; 3]>,
    prompt: bool,
    /// This run has the privacy step. It stays in the count once it is answered.
    privacy_step: bool,
    expanded: bool,
    pub scene: welcome::Scene,
}

/// Once, when this first-run session opens.
pub fn begin(app: &App) {
    let mut baseline = app.panel.as_ref().unwrap().first_run.borrow_mut();
    baseline.get_or_insert_with(|| {
        let prompt = glaze_telemetry::available() && app.docs.doc(crate::docs::DocId::Config).issue.is_none()
            && glaze_telemetry::prompt_due(privacy(app));
        Baseline {
            before: None,
            prompt,
            privacy_step: prompt,
            expanded: false,
            scene: Default::default(),
        }
    });
}

fn privacy(app: &App) -> glaze_config::PrivacyConfig {
    app.get(crate::docs::DocId::Config, "/privacy").cloned()
        .and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
}

fn prompt(app: &App) -> bool {
    app.panel.as_ref().unwrap().first_run.borrow().as_ref().is_some_and(|s| s.prompt)
        && privacy(app).unanswered()
}

/// The steps this run counts.
fn counted(app: &App) -> Vec<u8> {
    if current(app).0 >= whats_new::OPENING { return whats_new::STEPS.into(); }
    let privacy = app.panel.as_ref().unwrap().first_run.borrow().as_ref().is_some_and(|s| s.privacy_step);
    steps(current(app).2, privacy)
}

pub fn back(app: &mut App) {
    let prompt = prompt(app);
    if let Some(Overlay::FirstRun { step, taskbar, .. }) = &mut app.overlay {
        if *step > whats_new::OPENING { *step -= 1; return; }
        *step = (WELCOME..*step).rev().find(|&s| shown(s, *taskbar, prompt)).unwrap_or(WELCOME);
    }
}

pub(super) fn consent(app: &mut App, choice: Option<bool>) {
    if current(app).0 != PRIVACY || !prompt(app) { return; }
    let Some(share) = choice else {
        let mut baseline = app.panel.as_ref().unwrap().first_run.borrow_mut();
        if let Some(state) = baseline.as_mut() { state.expanded = !state.expanded; }
        return;
    };
    let ops = ["/privacy/usage", "/privacy/errors"].into_iter().map(|path| crate::docs::Op {
        doc: crate::docs::DocId::Config, path: path.into(), value: Some(share.into()),
    }).collect();
    app.apply("Privacy", ops);
    if !privacy(app).unanswered() { run(app, Action::FirstRunNext); }
}

fn finish(app: &mut App) {
    use crate::docs::{DocId, Op};
    app.overlay = None;
    let state = app.panel.as_mut().unwrap();
    state.first_run.borrow_mut().take();
    state.intro = None;
    app.apply(
        "First run",
        vec![
            Op { doc: DocId::Studio, path: "/first_run_done".into(), value: Some(true.into()) },
            Op {
                doc: DocId::Studio, path: "/onboarding_revision".into(),
                value: Some(glaze_config::ONBOARDING_REVISION.into()),
            },
            // The first run shows everything there is, so none of it is news afterwards.
            Op { doc: DocId::Studio, path: "/whats_new_revision".into(), value: Some(whats_new::REVISION.into()) },
        ],
    );
}

pub fn run(app: &mut App, action: Action) {
    let Some(Overlay::FirstRun {
        step,
        starter,
        taskbar,
    }) = app.overlay
    else {
        app.panel.as_ref().unwrap().first_run.borrow_mut().take();
        app.overlay = Some(Overlay::FirstRun {
            step: WELCOME,
            starter: None,
            taskbar: 0,
        });
        begin(app);
        return;
    };
    begin(app);
    let apply = match action {
        Action::FirstRunPick(index) if crate::editing::first_run::panel_starter(index).is_some() => {
            app.overlay = Some(Overlay::FirstRun {
                step,
                starter: Some(index),
                taskbar,
            });
            Some((Some(index), taskbar))
        }
        Action::FirstRunTaskbar(choice) if choice < 3 => {
            app.overlay = Some(Overlay::FirstRun {
                step,
                starter,
                taskbar: choice,
            });
            Some((starter, choice))
        }
        Action::FirstRunNext if matches!(step, DONE | whats_new::LAST) => return finish(app),
        Action::FirstRunNext if step >= whats_new::OPENING => {
            app.overlay = Some(Overlay::FirstRun { step: step + 1, starter, taskbar });
            None
        }
        Action::FirstRunNext => {
            let ask = prompt(app);
            let next = (step + 1..=DONE).find(|&s| shown(s, taskbar, ask)).unwrap_or(DONE);
            if next == PRIVACY && !app.fixture {
                // Closing the window without choosing must also count as a dismissal.
                let _ = glaze_telemetry::dismiss_prompt();
            }
            if step == PRIVACY {
                app.panel.as_ref().unwrap().first_run.borrow_mut().as_mut().unwrap().prompt = false;
            }
            app.overlay = Some(Overlay::FirstRun {
                step: next,
                starter,
                taskbar,
            });
            // The taskbar is the one choice that always applies: leaving its step unpicked
            // applies the highlighted one. Look and wallpaper change nothing unless picked.
            let applied = app.panel.as_ref().unwrap().first_run.borrow().as_ref().unwrap().before.is_some();
            (step == TASKBAR && !applied).then_some((starter, taskbar))
        }
        Action::FirstRunSkip => {
            if step < whats_new::OPENING && prompt(app) && !app.fixture { let _ = glaze_telemetry::dismiss_prompt(); }
            return finish(app);
        }
        _ => None,
    };
    if let Some((starter, taskbar)) = apply {
        write_choice(app, starter, taskbar);
    }
}

/// Writes the taskbar choice and, if one is picked, the starter's style, bars and widgets. Every
/// write starts from the documents as onboarding found them, so picks never pile up.
fn write_choice(app: &mut App, starter: Option<usize>, taskbar: usize) {
    use crate::docs::{DocId, Op};
    use serde_json::json;
    let mut docs = app.panel.as_ref().unwrap().first_run.borrow_mut().as_mut().unwrap().before
        .get_or_insert_with(|| [DocId::Config, DocId::Bars, DocId::Widgets].map(|doc| app.docs.doc(doc).raw.clone()))
        .clone();
    let op = |doc, path: String, value| Op { doc, path, value };
    let mut edits = vec![op(
        DocId::Bars,
        "/taskbar/mode".into(),
        Some(json!(if taskbar == 0 { "hide" } else { "keep" })),
    )];
    let picked = starter.and_then(|index| Some((index, crate::editing::first_run::panel_starter(index)?)));
    if let Some((index, (preset, widgets))) = picked {
        edits.push(op(DocId::Config, "/look/style".into(), Some(json!(["liquid", "fluent", "oneui", "mono"][index]))));
        edits.push(op(DocId::Bars, "/preset".into(), Some(json!(preset))));
        for bar in ["top", "dock"] {
            edits.push(op(DocId::Bars, format!("/{bar}/design"), None));
        }
        // Only replace an untouched starter. A returning user's custom placements stay put.
        use glaze_widgets::layout::Layout;
        if taskbar != 2
            && let Some(monitor) = app.monitors.iter().find(|m| m.primary).or_else(|| app.display())
            && let Ok(existing) = Layout::parse(&docs[2].to_string())
        {
            let grid = crate::stage::grid_for(&existing, monitor);
            let starter = |items: &[(&str, [u32; 2])]| Layout::starter(&monitor.device, grid.cols, grid.rows, items);
            if existing.instances.is_empty() || existing == starter(Layout::WELCOME) {
                edits.push(op(DocId::Widgets, "/instances".into(), Some(json!(starter(widgets).instances))));
            }
        }
    }
    if taskbar == 2 {
        edits.push(op(DocId::Widgets, "/instances".into(), Some(json!([]))));
    }
    let preset = picked.map(|(_, (preset, _))| preset);
    for bar in ["top", "dock"] {
        let enabled = if taskbar != 0 {
            Some(json!(false))
        } else if bar == "dock" && matches!(preset, None | Some("macos" | "islands")) {
            Some(json!(true))
        } else {
            None
        };
        edits.push(op(DocId::Bars, format!("/{bar}/enabled"), enabled));
    }
    for edit in &edits {
        crate::docs::apply_op(
            &mut docs[match edit.doc {
                DocId::Config => 0,
                DocId::Bars => 1,
                _ => 2,
            }],
            edit,
        );
    }
    // Write only the fields onboarding controls, preserving unrelated settings changed elsewhere.
    let mut ops = Vec::new();
    for (doc, document, paths) in [
        (DocId::Config, &docs[0], &["/look/style"][..]),
        (
            DocId::Bars,
            &docs[1],
            &["/preset", "/taskbar/mode", "/top/design", "/top/enabled", "/dock/design", "/dock/enabled"][..],
        ),
        (DocId::Widgets, &docs[2], &["/instances"][..]),
    ] {
        ops.extend(paths.iter().map(|path| Op {
            doc,
            path: (*path).into(),
            value: document.pointer(path).cloned(),
        }));
    }
    app.apply("First-run choice", ops);
}

fn contents(index: usize, taskbar: usize) -> String {
    let (_, widgets) = crate::editing::first_run::panel_starter(index).unwrap();
    let style = ["Liquid", "Fluent", "One UI", "Mono"][index];
    if taskbar == 2 {
        return style.into();
    }
    let bars = if taskbar == 1 {
        "Windows"
    } else {
        ["Dock + top", "Taskbar", "Islands", "Top bar"][index]
    };
    let widgets = match widgets.len() {
        0 => "no widgets".to_owned(),
        1 => "1 widget".to_owned(),
        count => format!("{count} widgets"),
    };
    format!("{bars} · {widgets} · {style}")
}

fn starter_preview(app: &App, b: &mut B, index: usize, rect: Rect) {
    use glaze_config::look::Style;
    let Some((preset, widgets)) = crate::editing::first_run::panel_starter(index) else { return };
    let style = [Style::Liquid, Style::Fluent, Style::Oneui, Style::Mono][index];
    super::specimens::desktop_card(app, b, rect, preset, widgets, style, current(app).2 == 0);
}

pub(super) fn current(app: &App) -> (u8, Option<usize>, usize) {
    match app.overlay {
        Some(Overlay::FirstRun {
            step,
            starter,
            taskbar,
        }) => (step, starter, taskbar),
        _ => (WELCOME, None, 0),
    }
}

/// The primary button's label: optional steps read "Skip" until something is picked.
pub fn next_label(app: &App) -> &'static str {
    match current(app) {
        (step, ..) if step >= whats_new::OPENING => whats_new::next_label(step),
        (WELCOME, ..) => "Get started",
        (DONE, ..) => "Open Studio",
        (PRIVACY, ..) => "Maybe later",
        (LOOK, None, _) => "Skip",
        _ => "Continue",
    }
}

/// Each step's heading and the sentence under it.
pub(super) fn copy(step: u8) -> (&'static str, &'static str) {
    match step {
        step if step >= whats_new::OPENING => whats_new::copy(step),
        WELCOME => (
            "Welcome to Glaze",
            "Live wallpapers, bars and widgets on glass, and apps to match.",
        ),
        PRIVACY => (
            "Help improve Glaze?",
            "Share usage and error reports with the Glaze team through PostHog? You can change either choice in Privacy at any time.",
        ),
        TASKBAR => (
            "Your taskbar",
            "Glaze can replace Windows' taskbar with its own top bar and dock, or work \
             alongside it. You can switch any time.",
        ),
        LOOK => (
            "Pick a look",
            "Optional. A starting style for bars, menus and widgets. Skip it to keep things \
             as they are.",
        ),
        TOP => (
            "Your top bar",
            "Optional. Pick how the bar across the top of your screen looks, or turn it off. Its modules and panels are in Studio.",
        ),
        DOCK => (
            "Your dock",
            "Optional. Pick a dock, or turn it off. Pinned apps and magnification are in Studio.",
        ),
        EXTRAS => (
            "Extras",
            "Optional. Glaze does more than looks. Keep on what you like and switch off what you don't; everything here is in Studio too.",
        ),
        WALLPAPER => (
            "Choose a wallpaper",
            "Leave Glaze wallpaper off to keep your current background. Selecting a wallpaper turns it on. Bars and widgets work either way.",
        ),
        _ => (
            "You're all set",
            "Everything you picked is already on your desktop. Change any of it later in Studio.",
        ),
    }
}

/// A label on the left and its value on the right, for the summary. Not interactive.
fn fact(b: &mut B, c: &mut Col, icon: Glyph, label: &str, value: &str) {
    let h = super::controls::height(b, 44.0);
    b.icon(Rect::new(c.x, c.y, b.px(18.0), h), icon, 15.0, b.p.ink3);
    let x = c.x + b.px(28.0);
    let style = super::controls::font(b, 13.0, 500);
    let value_w = (b.measure(value, &style).0 + b.px(4.0)).min((c.right() - x) * 0.6);
    text(b, Rect::new(x, c.y, c.right() - x - value_w, h), label, 13.0, 400, b.p.ink2, Align::Start);
    text(b, Rect::new(c.right() - value_w, c.y, value_w, h), value, 13.0, 500, b.p.ink1, Align::End);
    c.y += h;
}

/// Shown wallpapers: the bundled ones that load, plus whatever is active.
pub(super) fn wallpapers(app: &App) -> Vec<usize> {
    let items = &app.library.items;
    let mut shown: Vec<usize> = (0..items.len())
        .filter(|&i| items[i].active || (!items[i].hidden && items[i].error.is_none() && items[i].origin != crate::library::Origin::Workshop))
        .collect();
    // Your own active wallpaper leads; the bundled ones keep their curated order.
    shown.sort_by_key(|&i| {
        (
            !(items[i].active && items[i].editable()),
            items[i].origin != crate::library::Origin::Bundled,
        )
    });
    shown
}

pub(super) fn photo(app: &App, b: &mut B, r: Rect, i: usize) {
    let item = &app.library.items[i];
    let image = item
        .preview
        .as_ref()
        .or(item.video.as_ref())
        .and_then(|path| app.images.borrow_mut().get(path, (r.width().ceil() as u32, r.height().ceil() as u32)));
    match image {
        Some(image) => crate::stage::image_cover(b, r, &image, 1.0),
        None => b.icon(r, glyph::WALLPAPERS, 22.0, b.p.ink3),
    }
}

/// The step's choices: rows, starter looks, wallpapers or the summary.
fn choices(app: &App, b: &mut B, c: &mut Col) {
    let (step, starter, taskbar) = current(app);
    match step {
        WELCOME => {}
        step if step >= whats_new::OPENING => whats_new::choices(app, b, c, step),
        TASKBAR => {
            use glaze_config::look::Style;
            let picks = ["Use Glaze's bars", "Keep Windows' taskbar", "Just the wallpaper"];
            let picks: Vec<_> = (0..3).map(|i| (picks[i], taskbar == i, Action::FirstRunTaskbar(i))).collect();
            let details = ["A top bar and a dock, on all displays", "With widgets on your desktop", "No widgets, and Windows' own taskbar"];
            super::choosers::tiles(app, b, c, key("panel-taskbar"), 2, &picks, &details.map(str::to_owned), |b, i, r| {
                let widgets: &[(&str, [u32; 2])] = if i == 2 { &[] } else { &[("clock", [2, 1])] };
                // Glaze's Windows 11 design stands for Windows' own taskbar.
                super::specimens::desktop_card(app, b, r, if i == 0 { "macos" } else { "windows11" }, widgets, Style::Liquid, true);
            });
        }
        LOOK => {
            let starters = crate::editing::first_run::panel_starters();
            let picks: Vec<_> = starters
                .iter()
                .enumerate()
                .map(|(i, (name, _))| (*name, starter == Some(i), Action::FirstRunPick(i)))
                .collect();
            let details: Vec<_> = (0..starters.len()).map(|index| contents(index, taskbar)).collect();
            super::choosers::tiles(app, b, c, key("panel-starters"), 2, &picks, &details, |b, i, r| {
                starter_preview(app, b, i, r)
            });
        }
        WALLPAPER => {
            group(b, c, "", |b, c| {
                super::controls::setting(
                    app, b, c, "wallpaper_enabled", "Glaze wallpaper",
                    if app.wallpaper_enabled() { "Glaze manages your background" } else { "Keep my current background" },
                );
            });
            c.y += b.px(8.0);
            let shown = wallpapers(app);
            let picks: Vec<_> = shown
                .iter()
                .map(|&i| {
                    let item = &app.library.items[i];
                    (item.name.as_str(), item.active && app.wallpaper_enabled(), Action::UseWallpaper(i))
                })
                .collect();
            super::choosers::draw(app, b, c, key("first-run-wallpapers"), 0.0, &picks, |b, index, r| {
                if let Some(&i) = index.and_then(|index| shown.get(index)) {
                    photo(app, b, r, i);
                }
            });
        }
        TOP | DOCK => {
            let (bar, id) = if step == TOP { (crate::actions::Bar::Top, "top_enabled") } else { (crate::actions::Bar::Dock, "dock_enabled") };
            group(b, c, "", |b, c| {
                let s = crate::settings::Setting::get(id).unwrap();
                super::controls::setting(app, b, c, id, s.label, "");
                super::editors::full_window(app, b, c, bar);
            });
            c.y += b.px(8.0);
            super::editors::bar_design_cards(app, b, c, Some(bar));
        }
        EXTRAS => extras(app, b, c),
        PRIVACY => {
            let expanded = app.panel.as_ref().unwrap().first_run.borrow().as_ref().is_some_and(|s| s.expanded);
            let action = |value| Action::Panel(super::Command::FirstRunConsent(value));
            let h = super::controls::height(b, 40.0);
            let label = if expanded { "Hide details" } else { "What's included" };
            b.button(key("reports-details"), Rect::new(c.x, c.y, c.w, h), label, None, ButtonKind::Ghost, true, action(None));
            c.y += h + b.px(12.0);
            if expanded {
                let style = super::controls::font(b, 14.0, 400);
                for line in glaze_telemetry::INCLUDED {
                    c.y += b.paragraph(c.x, c.y, c.w, line, &style, b.px(21.0), b.p.ink2) + b.px(14.0);
                }
            }
            let gap = b.px(10.0);
            let stacked = c.w < b.button_width("Don't share", false, true) * 2.0 + gap;
            let width = if stacked { c.w } else { (c.w - gap) / 2.0 };
            for (share, label) in [(true, "Share"), (false, "Don't share")] {
                let x = if share || stacked { c.x } else { c.x + width + gap };
                button(b, Rect::new(x, c.y, width, h), label, None, false, prompt(app), action(Some(share)));
                if stacked || !share { c.y += h + gap; }
            }
        }
        _ => summary(app, b, c, starter, taskbar),
    }
}

/// Windows preferences Glaze can manage. Off removes the setting, so Windows' own value
/// (journaled when Glaze took over) comes back.
const TWEAKS: [(&str, &str, &str); 3] = [
    ("show_extensions", "Show file extensions", "report.pdf, not just report"),
    ("show_hidden", "Show hidden files", "Leaves protected system files hidden"),
    ("game_mode", "Game Mode", "Windows puts the game first while you play"),
];

/// Studio's own switches among the extras: the file index, then the desktop's menus.
const SWITCHES: [&str; 3] = ["experimental_file_index", "desktop_menu", "classic_menu"];

fn extras(app: &App, b: &mut B, c: &mut Col) {
    use crate::actions::Edit;
    use crate::docs::DocId;
    group(b, c, "Apps and search", |b, c| {
        super::editors::replace_switch(app, b, c, "Files, Settings, Task Manager, Notes and more, instead of Windows' own");
        let s = crate::settings::Setting::get(SWITCHES[0]).unwrap();
        super::controls::setting(app, b, c, s.id, s.label, s.hint);
    });
    group(b, c, "Desktop", |b, c| {
        for &id in &SWITCHES[1..] {
            let s = crate::settings::Setting::get(id).unwrap();
            super::controls::setting(app, b, c, id, s.label, s.hint);
        }
    });
    group(b, c, "Windows", |b, c| {
        for (field, label, caption) in TWEAKS {
            let path = format!("/system/{field}");
            let on = app.get(DocId::Config, &path).and_then(serde_json::Value::as_bool) == Some(true);
            let edit = Edit::new(DocId::Config, path, label);
            let action = if on { Action::Unset(edit) } else { Action::Set(edit, serde_json::json!(true)) };
            toggle(b, c, label, caption, on, action);
        }
    });
}

/// How many extras are on, for the summary.
fn extras_on(app: &App) -> usize {
    let settings = SWITCHES.iter().filter(|id| app.value(crate::settings::Setting::get(id).unwrap()).as_bool() == Some(true));
    let tweaks = TWEAKS.iter().filter(|(field, ..)| {
        app.get(crate::docs::DocId::Config, &format!("/system/{field}")).and_then(serde_json::Value::as_bool) == Some(true)
    });
    usize::from(super::editors::replaces_all(app)) + settings.count() + tweaks.count()
}

fn summary(app: &App, b: &mut B, c: &mut Col, starter: Option<usize>, taskbar: usize) {
    group(b, c, "Your desktop", |b, c| {
        let bars = match taskbar {
            1 => "Windows taskbar".to_owned(),
            2 => "None".to_owned(),
            _ => super::editors::bar_design_name(app, None),
        };
        let look = starter
            .and_then(|index| crate::editing::first_run::panel_starters().get(index).map(|(name, _)| *name))
            .unwrap_or("Unchanged");
        let wallpaper = if app.wallpaper_enabled() {
            app.library.active().map_or("None", |i| app.library.items[i].name.as_str())
        } else {
            "Keep current background"
        };
        fact(b, c, glyph::BARS, "Bars", &bars);
        fact(b, c, glyph::LOOK, "Look", look);
        fact(b, c, glyph::WALLPAPERS, "Wallpaper", wallpaper);
        let extras = match extras_on(app) {
            0 => "None".to_owned(),
            n => format!("{n} on"),
        };
        fact(b, c, glyph::SETTINGS, "Extras", &extras);
    });
    group(b, c, "Startup", |b, c| {
        let on = app.system.autostart.as_ref().is_some_and(|a| a.enabled);
        toggle(b, c, "Start with Windows", "Your desktop is ready when you sign in", on, Action::ToggleAutostart(!on));
    });
    group(b, c, "If something goes wrong", |b, c| {
        let style = super::controls::font(b, 12.0, 500);
        let mut x = c.x;
        for label in ["Ctrl", "Alt", "Shift", "Backspace"] {
            let width = b.measure(label, &style).0 + b.px(16.0);
            if x + width > c.right() {
                x = c.x;
                c.y += b.px(32.0);
            }
            let r = Rect::new(x, c.y + b.px(4.0), width, b.px(26.0));
            b.fill(r, b.px(radius::SMALL), b.p.fill);
            text(b, r, label, 12.0, 500, b.p.ink1, Align::Center);
            x += width + b.px(6.0);
        }
        c.y += b.px(36.0);
        notice(b, c, "Puts the Windows desktop back, from anywhere.");
    });
}

/// One step in the docked panel: Back, the heading and its sentence, then the choices.
pub fn view(app: &App, b: &mut B, c: &mut Col) {
    begin(app);
    let step = current(app).0;
    if !opening(step) {
        let rect = Rect::new(c.x, c.y, b.button_width("Back", true, true).min(c.w), super::controls::height(b, 30.0));
        b.button(
            key("first-run-back"),
            rect,
            "Back",
            Some(glyph::CHEVRON_LEFT),
            ButtonKind::Ghost,
            true,
            Action::Panel(super::Command::FirstRunBack),
        );
        c.y = rect.bottom + b.px(4.0);
    }
    let (heading, sentence) = copy(step);
    title(b, c, heading, "");
    notice(b, c, sentence);
    choices(app, b, c);
}

// Full screen -------------------------------------------------------------------------------

/// The two screens that build themselves: the welcome, and the start of what's new.
fn opening(step: u8) -> bool {
    matches!(step, WELCOME | whats_new::OPENING)
}

/// How long an opening takes to build itself, in seconds.
const INTRO: f32 = 3.0;

/// Seconds since the full-screen onboarding opened; infinite (everything shown) in fixtures.
fn elapsed(app: &App) -> f32 {
    app.panel
        .as_ref()
        .and_then(|state| state.intro)
        .map_or(f32::INFINITY, |at| at.elapsed().as_secs_f32())
}

/// 0 before `start`, 1 after `start + length`, eased out in between.
pub(super) fn ease(t: f32, start: f32, length: f32) -> f32 {
    let x = ((t - start) / length).clamp(0.0, 1.0);
    1.0 - (1.0 - x).powi(3)
}

/// The next frame the full-screen onboarding wants: only while an opening builds itself.
/// Afterwards every screen is still, so onboarding costs nothing while you read.
pub fn deadline(app: &App) -> Option<std::time::Instant> {
    app.panel.as_ref()?.intro?;
    Some(std::time::Instant::now() + std::time::Duration::from_millis(16))
}

/// Draws an opening's next frame, and all of it once its time is over: however late that is
/// noticed on a busy PC, the words and buttons are there without anyone touching the mouse.
pub fn tick(app: &mut App) {
    let over = elapsed(app) >= INTRO || !opening(current(app).0) || !matches!(app.overlay, Some(Overlay::FirstRun { .. }));
    let Some(state) = app.panel.as_mut().filter(|state| state.intro.is_some()) else { return };
    if over {
        state.intro = None;
    }
    app.dirty = true;
}

pub(super) fn centered(b: &mut B, r: Rect, label: &str, size: f32, weight: u16, ink: glaze_ui::Rgba) {
    text(b, r, label, size, weight, ink, Align::Center);
}

/// Step dots: one per step after the welcome, filled up to the current one.
fn progress(b: &mut B, r: Rect, step: u8, all: &[u8]) {
    let count = all.len();
    let step = all.iter().position(|&s| s == step).map_or(count, |i| i + 1);
    let (gap, h) = (b.px(6.0), b.px(4.0));
    let w = b.px(28.0).min(((r.width() - b.px(90.0)) / count as f32 - gap).max(h));
    let top = r.top + (r.height() - h) / 2.0;
    for i in 0..count {
        let on = i < step;
        b.fill(Rect::new(r.left + i as f32 * (w + gap), top, w, h), h / 2.0, if on { b.p.ink1 } else { b.p.selected });
    }
    let x = r.left + count as f32 * (w + gap) + b.px(6.0);
    text(b, Rect::new(x, r.top, r.right - x, r.height()), &format!("Step {step} of {count}"), 12.0, 500, b.p.ink3, Align::Start);
}

/// A step, the way Windows' own setup lays it out: the words on the left, the choices on the
/// right as One UI cards on the page, Back and Continue beneath. Narrow screens stack the two.
fn step_screen(app: &App, b: &mut B, full: Rect, step: u8) {
    let width = (full.width() - b.px(128.0)).min(b.px(1180.0));
    let height = (full.height() - b.px(200.0)).min(b.px(720.0));
    let left = full.left + (full.width() - width) / 2.0;
    let top = full.top + (full.height() - height) / 2.0 - b.px(24.0);
    let stacked = width < b.px(860.0);
    let copy_w = if stacked { width } else { width * 0.36 };
    progress(b, Rect::new(left, top, copy_w, b.px(20.0)), step, &counted(app));
    let (heading, sentence) = copy(step);
    let mut y = top + b.px(44.0);
    let title_style = super::controls::font(b, 40.0, 700);
    y += b.paragraph(left, y, copy_w, heading, &title_style, b.px(50.0), b.p.ink1) + b.px(14.0);
    let style = super::controls::font(b, 15.0, 400);
    y += b.paragraph(left, y, copy_w, sentence, &style, b.px(24.0), b.p.ink2) + b.px(16.0);
    let mut banners = Col { x: left, y, w: copy_w, view: key("first-run-feedback"), mark: 0.0 };
    super::saving::write_banners(app, b, &mut banners);
    let pane = if stacked {
        Rect::new(left, banners.y + b.px(8.0), width, (top + height - banners.y - b.px(8.0)).max(b.px(120.0)))
    } else {
        let x = left + copy_w + b.px(56.0);
        Rect::new(x, top, left + width - x, height)
    };
    let view = key(("first-run-step", step));
    b.scroll(view, pane, app.nav.scroll(view), Action::None, |b, y| {
        // Leave room for selection rings and focus outlines inside the clip.
        let mut c = Col { x: pane.left + b.px(6.0), y: y + b.px(6.0), w: pane.width() - b.px(16.0), view, mark: 0.0 };
        super::controls::save_banner(app, b, &mut c, super::Page::FirstRun);
        choices(app, b, &mut c);
        c.y + b.px(24.0)
    });
    let h = b.px(42.0);
    let y = pane.bottom + b.px(28.0);
    let label = next_label(app);
    let style = super::controls::font(b, 13.0, 500);
    let next_w = (b.measure(label, &style).0 + b.px(56.0)).max(b.px(156.0));
    let enabled = !super::controls::relevant_docs(super::Page::FirstRun)
        .iter()
        .any(|id| app.docs.doc(*id).issue.is_some());
    let next = Rect::new(left + width - next_w, y, next_w, h);
    if step == PRIVACY {
        b.button(key("reports-later"), next, label, None, ButtonKind::Ghost, enabled, Action::FirstRunNext);
    } else {
        button(b, next, label, None, true, enabled, Action::FirstRunNext);
    }
    let back = Rect::new(left - b.px(8.0), y, b.button_width("Back", true, true), h);
    b.button(
        key("first-run-back"),
        back,
        "Back",
        Some(glyph::CHEVRON_LEFT),
        ButtonKind::Ghost,
        true,
        Action::Panel(super::Command::FirstRunBack),
    );
}

/// Whether the page puts a question that only a click or a chosen button may answer.
pub fn asks(app: &App) -> bool {
    current(app).0 == PRIVACY
}

/// The whole-screen onboarding: the welcome, or a step on the desktop's blurred picture, in One
/// UI: large rounded cards and pill controls.
pub fn fullscreen(app: &App, b: &mut B, full: Rect) {
    begin(app);
    b.kit.radius.control = None;
    b.kit.radius.card = 24.0;
    let step = current(app).0;
    let t = elapsed(app);
    if step == WELCOME {
        return welcome::draw(app, b, full, t);
    }
    welcome::behind(app, b, full);
    if !matches!(step, DONE | whats_new::LAST) && (!opening(step) || t >= 2.0) {
        let label = if step < whats_new::OPENING { "Skip setup" } else { "Skip" };
        let width = b.button_width(label, false, true);
        let r = Rect::new(full.right - width - b.px(24.0), full.top + b.px(20.0), width, b.px(32.0));
        b.button(key("first-run-skip"), r, label, None, ButtonKind::Ghost, true, Action::FirstRunSkip);
    }
    if step == whats_new::OPENING {
        whats_new::opening(app, b, full, t);
    } else {
        step_screen(app, b, full, step);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docs::DocId;

    #[test]
    fn an_opening_draws_itself_to_its_end_without_any_input() {
        use std::time::{Duration, Instant};
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::window_app(true, &ui, (1280, 800));
        app.overlay = Some(Overlay::FirstRun { step: WELCOME, starter: None, taskbar: 0 });
        app.panel.as_mut().unwrap().intro = Some(Instant::now());
        app.dirty = false;
        assert!(deadline(&app).is_some());
        app.tick();
        assert!(app.dirty && deadline(&app).is_some(), "the next frame has to be drawn");
        // The next look comes long after the end, as on a busy PC.
        app.panel.as_mut().unwrap().intro = Instant::now().checked_sub(Duration::from_secs(60));
        app.dirty = false;
        app.tick();
        assert!(app.dirty && elapsed(&app).is_infinite(), "everything is drawn once more, finished");
        app.dirty = false;
        app.tick();
        assert!(!app.dirty && deadline(&app).is_none(), "and nothing after that");
    }

    #[test]
    fn consent_requires_an_explicit_choice() {
        use crate::panel::{Command, Page};
        let mut ui = glaze_ui::Ui::new().unwrap();
        for (name, size, choice) in [
            ("wide", (1280, 800), Some(true)),
            ("stacked", (800, 900), Some(false)),
            ("later", (1280, 800), None),
        ] {
            let mut app = crate::goldens::window_app(choice != Some(false), &ui, size);
            app.run(Action::Panel(Command::Open(Page::FirstRun)));
            // Simulate an available project key only in this in-memory fixture.
            {
                let mut run = app.panel.as_ref().unwrap().first_run.borrow_mut();
                let run = run.as_mut().unwrap();
                (run.prompt, run.privacy_step) = (true, true);
            }
            app.overlay = Some(Overlay::FirstRun { step: WELCOME, starter: None, taskbar: 0 });
            run(&mut app, Action::FirstRunNext);
            assert_eq!(current(&app).0, PRIVACY, "before anything can go wrong");
            let steps = counted(&app);
            if choice.is_some() { app.run(Action::Panel(Command::FirstRunConsent(None))); }
            assert!(privacy(&app).unanswered());
            if let Some(dir) = std::env::var_os("GLAZE_CONSENT_SHOTS") {
                let image = crate::goldens::shot(&mut app, &mut ui);
                glaze_ui::golden::write(&image, &std::path::PathBuf::from(dir).join(format!("setup-{name}.png"))).unwrap();
            }
            if choice.is_some() { app.run(Action::Panel(Command::FirstRunConsent(choice))); }
            else { run(&mut app, Action::FirstRunNext); }
            assert_eq!(current(&app).0, TASKBAR);
            assert_eq!(counted(&app), steps, "answering changed the number of steps");
            assert_eq!(privacy(&app), glaze_config::PrivacyConfig { usage: choice, errors: choice });
        }
    }

    #[test]
    fn taskbar_precedes_starters_and_every_pick_respects_that_choice() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(super::super::State {
            page: super::super::Page::FirstRun,
            ..Default::default()
        });
        app.size = (480, 800);
        run(&mut app, Action::FirstRunPick(0));
        // The welcome applies nothing; Continue reaches the taskbar.
        let version = app.docs.version;
        run(&mut app, Action::FirstRunNext);
        assert_eq!(app.docs.version, version);
        let frame = crate::panel::build(&app, &mut ui.text);
        assert!(
            frame
                .targets
                .iter()
                .any(|target| target.action == Action::FirstRunTaskbar(0))
        );
        assert!(
            !frame
                .targets
                .iter()
                .any(|target| matches!(target.action, Action::FirstRunPick(_)))
        );
        run(&mut app, Action::FirstRunTaskbar(1));
        run(&mut app, Action::FirstRunNext);
        let frame = crate::panel::build(&app, &mut ui.text);
        assert_eq!(
            frame
                .targets
                .iter()
                .filter(|target| matches!(target.action, Action::FirstRunPick(_)))
                .count(),
            4
        );
        for starter in 0..4 {
            run(&mut app, Action::FirstRunPick(starter));
            assert_eq!(
                app.get(DocId::Bars, "/taskbar/mode"),
                Some(&serde_json::json!("keep"))
            );
            for bar in ["top", "dock"] {
                assert_eq!(
                    app.get(DocId::Bars, &format!("/{bar}/enabled")),
                    Some(&serde_json::json!(false))
                );
            }
        }
        run(&mut app, Action::FirstRunTaskbar(2));
        run(&mut app, Action::FirstRunPick(2));
        assert_eq!(
            app.get(DocId::Widgets, "/instances"),
            Some(&serde_json::json!([]))
        );
        assert_eq!(contents(2, 2), "One UI");
        run(&mut app, Action::FirstRunNext);
        let docs =
            [DocId::Config, DocId::Bars, DocId::Widgets].map(|doc| app.docs.doc(doc).raw.clone());
        // With no bars or widgets the look step is skipped both ways.
        for step in [TASKBAR, WELCOME] {
            let frame = crate::panel::build(&app, &mut ui.text);
            assert!(
                frame
                    .targets
                    .iter()
                    .any(|target| target.action
                        == Action::Panel(super::super::Command::FirstRunBack))
            );
            back(&mut app);
            assert!(
                matches!(app.overlay, Some(Overlay::FirstRun { step: current, .. }) if current == step)
            );
            assert_eq!(
                docs,
                [DocId::Config, DocId::Bars, DocId::Widgets].map(|doc| app
                    .docs
                    .doc(doc)
                    .raw
                    .clone())
            );
        }
    }
}
