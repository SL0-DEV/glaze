use crate::panel::tokens::radius;
use glaze_ui::controls::{Align, Behavior, Palette, key};
use glaze_ui::{Rect, Rgba, Role};
use serde_json::{Value, json};

use super::controls::{
    self as ui, action_row, button, group, height, icon_button, notice, row, setting, text, title,
};
use super::{Command, Page};
use crate::actions::{Action, Bar, Edit};
use crate::app::App;
use crate::docs::DocId;
use crate::theme::glyph;
use crate::ui::{B, Col};

fn open(page: Page) -> Action {
    Action::Panel(Command::Open(page))
}

pub fn header(app: &App, b: &mut B, r: Rect, page: Page) {
    // Creation has one exit in its footer. First run has no header chrome.
    if page == Page::FirstRun {
        return;
    }
    let committing = matches!(page, Page::AddWidget | Page::AddModule | Page::AddWallpaper);
    if !app.system.running() {
        if !committing {
            button(
                b,
                Rect::new(r.right - b.px(68.0), b.px(10.0), b.px(60.0), b.px(28.0)),
                "Done",
                None,
                true,
                true,
                Action::Panel(Command::Done),
            );
        }
        if page != Page::Root {
            icon_button(
                b,
                Rect::new(b.px(8.0), b.px(10.0), b.px(28.0), b.px(28.0)),
                glyph::CHEVRON_LEFT,
                "Back",
                true,
                Action::Panel(Command::Back),
            );
        }
        return;
    }
    let done_label = "Done";
    let done_style = ui::font(b, 13.0, 500);
    let done_width = (b.measure(done_label, &done_style).0 + b.px(20.0)).max(b.px(52.0));
    let done = Rect::new(
        r.right - done_width - b.px(8.0),
        b.px(10.0),
        done_width,
        b.px(28.0),
    );
    if !committing {
        button(
            b,
            done,
            "Done",
            None,
            true,
            true,
            Action::Panel(Command::Done),
        );
    }
    let mut x = if committing {
        r.right - b.px(8.0)
    } else {
        done.left - b.px(6.0)
    };
    let editing = app.system.running();
    let compact = r.width() <= b.px(360.0) || b.t.text_scale > 1.0;
    for (icon, label, enabled, action) in [
        (
            glyph::REDO,
            "Redo (Ctrl Y)",
            app.docs.can_redo(),
            Action::Redo,
        ),
        (
            glyph::UNDO,
            "Undo (Ctrl Z)",
            app.docs.can_undo(),
            Action::Undo,
        ),
    ] {
        if !editing || compact && icon == glyph::REDO {
            continue;
        }
        x -= b.px(26.0);
        icon_button(
            b,
            Rect::new(x, b.px(10.0), b.px(24.0), b.px(28.0)),
            icon,
            label,
            enabled,
            action,
        );
    }
    if editing {
        let issue = super::controls::relevant_docs(page)
            .iter()
            .find_map(|id| app.docs.doc(*id).issue);
        let status = if let Some(issue) = issue {
            match issue {
                crate::docs::ReadIssue::Newer => "Newer",
                crate::docs::ReadIssue::Unavailable => "Can't read",
                crate::docs::ReadIssue::Malformed { .. } => "Read only",
            }
        } else if !app.panel.as_ref().unwrap().save_errors.borrow().is_empty()
            || !app.panel.as_ref().unwrap().theme_errors.borrow().is_empty()
        {
            ""
        } else if app.drag.is_some() {
            "Saving…"
        } else {
            match &app.docs.saved {
                crate::docs::Saved::Failed(_) => "",
                _ => "Saved",
            }
        };
        let announcement = super::controls::relevant_docs(page)
            .iter()
            .find_map(|id| app.docs.error(*id))
            .unwrap_or(status);
        b.announce(
            announcement,
            if app.drag.is_some() {
                0
            } else {
                app.docs.version
            },
        );
        let alert = matches!(status, "Read only" | "Can't read" | "Couldn't save");
        let size = if alert { 12.0 } else { 10.0 };
        let style = ui::font(b, size, if alert { 600 } else { 400 });
        let glyph_width = if alert { b.px(18.0) } else { 0.0 };
        let width = b.measure(status, &style).0 + b.px(8.0) + glyph_width;
        x -= width;
        if alert {
            b.icon(
                Rect::new(x, b.px(10.0), b.px(16.0), b.px(28.0)),
                glaze_ui::icons::Icon::Warning,
                14.0,
                b.p.ink1,
            );
        }
        text(
            b,
            Rect::new(x + glyph_width, b.px(10.0), width - glyph_width, b.px(28.0)),
            status,
            size,
            if alert { 600 } else { 400 },
            if alert { b.p.ink1 } else { b.p.ink3 },
            Align::Center,
        );
    }
    x -= b.px(8.0);
    if editing {
        b.vline(x + b.px(2.0), b.px(15.0), b.px(33.0), b.p.line);
    }
    x -= b.px(4.0);
    if compact && editing {
        x -= b.px(26.0);
        let mut options = vec![(json!("history"), "History (Ctrl H)".into())];
        if app.docs.can_undo() {
            options.push((json!("undo"), "Undo (Ctrl Z)".into()));
        }
        if app.docs.can_redo() {
            options.push((json!("redo"), "Redo (Ctrl Y)".into()));
        }
        icon_button(
            b,
            Rect::new(x, b.px(10.0), b.px(24.0), b.px(28.0)),
            glyph::CHEVRON_DOWN,
            "More actions",
            true,
            Action::Choose(crate::actions::Choices {
                edit: Edit::new(DocId::Studio, "/panel/header", "Header action"),
                options,
                current: None,
            }),
        );
    }
    for (icon, label) in [
        (glyph::EYE, "Hold to peek (Ctrl D)"),
        (glyph::CLOCK, "History (Ctrl H)"),
    ] {
        if !editing || compact {
            continue;
        }
        x -= b.px(26.0);
        icon_button(
            b,
            Rect::new(x, b.px(10.0), b.px(24.0), b.px(28.0)),
            icon,
            label,
            true,
            if icon == glyph::CLOCK {
                open(Page::History)
            } else {
                Action::Panel(Command::Peek)
            },
        );
        if icon == glyph::EYE
            && let Some(target) = b.targets.last_mut()
        {
            target.behavior = Behavior::Drag;
        }
    }
    let left = b.px(12.0);
    let parent = if page == Page::FirstRun {
        None
    } else if page == Page::BarDesign {
        Some(match app.nav.bar {
            Some(Bar::Top) => Page::Top,
            Some(Bar::Dock) => Page::Dock,
            None => Page::Bars,
        })
    } else if matches!(page, Page::Module | Page::AddModule) && app.nav.bar == Some(Bar::Dock) {
        Some(Page::Dock)
    } else {
        page.parent()
    };
    let end = if let Some(parent) = parent {
        let parent_title = if parent == Page::Wallpapers {
            "Wallpapers"
        } else {
            parent.title()
        };
        let style = ui::font(b, 13.0, 500);
        let width = (b.measure(parent_title, &style).0 + b.px(24.0))
            .min((x - left - b.px(8.0)).max(b.px(40.0)));
        let back = Rect::new(left - b.px(4.0), b.px(10.0), width, b.px(28.0));
        b.icon(
            Rect::new(back.left, back.top, b.px(16.0), back.height()),
            glyph::CHEVRON_LEFT,
            16.0,
            b.p.ink2,
        );
        text(
            b,
            Rect::new(
                back.left + b.px(18.0),
                back.top,
                back.width() - b.px(18.0),
                back.height(),
            ),
            parent_title,
            13.0,
            500,
            b.p.ink2,
            Align::Start,
        );
        let k = key("panel-back");
        b.hit(
            k,
            back,
            Role::Button,
            &format!("Back to {parent_title}"),
            Action::Panel(Command::Back),
            Behavior::Click,
        );
        b.focus_ring(k, back, b.px(radius::SMALL));
        back.right
    } else {
        let mark = Rect::new(left, b.px(16.0), b.px(16.0), b.px(16.0));
        b.fill(mark, b.px(radius::XS), b.p.ink1);
        b.icon(mark, glyph::WALLPAPERS, 12.0, b.p.chrome);
        let style = ui::font(b, 13.0, 600);
        let name_width = b.measure("Studio", &style).0 + b.px(4.0);
        text(
            b,
            Rect::new(mark.right + b.px(8.0), 0.0, name_width, r.height()),
            "Studio",
            13.0,
            600,
            b.p.ink1,
            Align::Start,
        );
        mark.right + b.px(8.0) + name_width
    };
    let caption_x = end + b.px(8.0);
    // The caption yields to the fixed icon actions on a 360-DIP panel.
    let style = ui::font(b, 12.0, 400);
    let caption = if editing { "" } else { "Off" };
    if !editing {
        b.announce(
            "Glaze is off. Changes apply when it starts.",
            app.docs.version,
        );
    }
    if x - caption_x >= b.measure(caption, &style).0 {
        text(
            b,
            Rect::new(caption_x, 0.0, x - caption_x, r.height()),
            caption,
            12.0,
            400,
            b.p.ink3,
            Align::Start,
        );
    }
}

pub fn view(app: &App, b: &mut B, c: &mut Col, page: Page) {
    let first_op = b.list.ops.len();
    let first_target = b.targets.len();
    ui::first_use_hint(app, b, c, page);
    if app.system.running()
        && !app.system.parts[2].running
        && matches!(page, Page::Bars | Page::Top | Page::Dock | Page::BarDesign)
    {
        ui::feedback(
            b,
            c,
            "Bars aren't running; edits apply when the bars start.",
            vec![("Start bars", Action::StartBars)],
        );
    }
    match page {
        Page::Root => root(app, b, c),
        Page::Widgets => widgets(app, b, c),
        Page::Bars => bars(app, b, c),
        Page::Settings => settings(app, b, c),
        Page::Performance => performance(app, b, c),
        Page::Top | Page::Dock => super::editors::view(app, b, c, page),
        _ => super::editors::view(app, b, c, page),
    }
    super::editors::reveal_search(app, b, page, first_target);
    super::saving::finish_page(app, b, page, first_op, first_target);
}

fn wallpaper_name(app: &App) -> &str {
    app.library
        .active()
        .map_or("No wallpaper", |i| app.library.items[i].name.as_str())
}

fn image(app: &App, b: &mut B, r: Rect, index: usize) {
    let wallpaper = &app.library.items[index];
    b.fill(r, b.px(radius::SMALL), b.p.fill);
    let still = wallpaper.preview.as_ref().or(wallpaper.video.as_ref());
    if let Some(still) = still
        && let Some(image) = app
            .images
            .borrow_mut()
            .get(still, (r.width() as u32, r.height() as u32))
    {
        // The renderer clips cover images to the rounded thumbnail's own geometry.
        crate::stage::image_round(b, r, &image, 1.0, b.px(6.0));
    } else {
        b.icon(r, glyph::WALLPAPERS, 16.0, b.p.ink3);
    }
}

fn metrics(app: &App) -> String {
    let (cpu, memory) = app.system.total();
    let gpu = app
        .get(DocId::Config, "/engine/gpu")
        .and_then(Value::as_str)
        .unwrap_or("auto");
    let gpu = match gpu {
        "integrated" => "Integrated",
        "high-performance" => "High performance",
        _ => "Windows' choice",
    };
    let fps = app
        .get(DocId::Config, "/engine/fps")
        .and_then(Value::as_u64)
        .map_or("Wallpaper's fps".into(), |n| format!("{n} fps cap"));
    format!("{gpu} · {fps} · {cpu:.1}% CPU · Glaze uses {memory:.0} MB")
}

/// Reconciles the wallpaper engine's authoritative status with Studio's current config edits
/// so toggling a pause switch gives immediate feedback during the engine's 100 ms config debounce.
fn effective_wallpaper_status(app: &App) -> Option<glaze_desktop::hold::WallpaperStatus> {
    use glaze_desktop::hold::Reason;
    let status = app.system.wallpaper?;
    let user_paused = app
        .get(DocId::Config, "/paused")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let pause_on_battery = app
        .get(DocId::Config, "/pause_on_battery")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let pause_on_fullscreen = app
        .get(DocId::Config, "/pause_on_fullscreen")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let pause_during_games = app
        .get(DocId::Config, "/engine/during_games")
        .and_then(Value::as_str)
        != Some("keep");
    Some(
        status
            .with_reason(
                Reason::User,
                user_paused && status.reasons.contains(Reason::User),
            )
            .with_reason(
                Reason::Battery,
                pause_on_battery && status.reasons.contains(Reason::Battery),
            )
            .with_reason(
                Reason::Fullscreen,
                pause_on_fullscreen && status.reasons.contains(Reason::Fullscreen),
            )
            .with_reason(
                Reason::Game,
                pause_during_games && status.reasons.contains(Reason::Game),
            ),
    )
}

/// Human-readable explanation for an automatic wallpaper pause reported by the engine.
fn pause_detail(status: glaze_desktop::hold::WallpaperStatus) -> String {
    use glaze_desktop::hold::Reason;
    match status.reasons.single() {
        Some(Reason::Battery) => "Paused on battery.".into(),
        Some(Reason::Fullscreen) => "Paused behind a fullscreen app.".into(),
        Some(Reason::Game) => "Paused while a game is running.".into(),
        Some(Reason::DisplayOff) => "Paused while the display is off.".into(),
        Some(Reason::Locked) => "Paused while Windows is locked.".into(),
        Some(Reason::NoGraphicsCard) => "Holds still: this PC has no graphics card.".into(),
        Some(Reason::User) => "Paused.".into(),
        None if !status.reasons.is_empty() => format!("Paused: {}.", status.reasons),
        None if status.is_covered() => "Paused while hidden behind windows.".into(),
        None => "Paused.".into(),
    }
}

fn enable_wallpaper() -> Action {
    Action::Set(Edit::new(DocId::Config, "/wallpaper_enabled", "Enable wallpaper"), json!(true))
}

fn playback_status(app: &App) -> String {
    if !app.system.running() {
        return "Glaze is off".into();
    }
    if !app.wallpaper_enabled() {
        return "Glaze wallpaper is off".into();
    }
    if !app.system.parts[1].running {
        return "Wallpaper stopped".into();
    }
    let status = effective_wallpaper_status(app);
    if let Some(status) = status {
        if status.is_stopped() {
            return "Wallpaper stopped".into();
        }
        if status.is_recovering_gpu() {
            return "Wallpaper stopped · recovering GPU".into();
        }
        if status.is_waiting_desktop() {
            return "Wallpaper stopped · waiting for desktop".into();
        }
        if status.is_display_unavailable() {
            return "Wallpaper stopped · no active display".into();
        }
        if status.is_not_loaded() {
            return "Can't be opened".into();
        }
    }
    if app
        .get(DocId::Config, "/paused")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return "Paused".into();
    }
    if let Some(reason) = status.and_then(glaze_desktop::hold::WallpaperStatus::pause_reason_text) {
        return format!("Paused · {reason}");
    }
    let Some(wallpaper) = app.library.active().map(|i| &app.library.items[i]) else {
        return "No wallpaper selected".into();
    };
    let loaded: Option<glaze_theme::Theme> =
        serde_json::from_value(super::saving::theme_value(app, wallpaper).as_ref().clone()).ok();
    let engine: glaze_config::EngineConfig = app
        .get(DocId::Config, "/engine")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let resolved = engine.resolve(
        &wallpaper.id,
        loaded.as_ref().map_or_default(|theme| theme.engine),
    );
    let cap = resolved.fps;
    let source = loaded.as_ref().and_then(|theme| match &theme.wallpaper {
        glaze_theme::Wallpaper::Shader(source) => Some(source.fps),
        glaze_theme::Wallpaper::Video(source) => Some(source.fps),
        glaze_theme::Wallpaper::Scene(source) => Some(source.fps),
        _ => None,
    });
    let rate: String = match (source, cap, wallpaper.kind) {
        (_, _, Some(crate::library::Kind::Image)) => "Still picture".into(),
        (Some(source), cap, _) => format!("{} fps", cap.map_or(source, |cap| cap.min(source))),
        (_, Some(cap), _) => format!("Up to {cap} fps"),
        (_, _, Some(crate::library::Kind::Web)) => "Frame rate set by the page".into(),
        (_, _, Some(crate::library::Kind::App)) => "Frame rate set by the app".into(),
        _ => "At the wallpaper's frame rate".into(),
    };
    let gpu = match resolved.gpu {
        glaze_config::GpuPreference::Integrated => app
            .system
            .gpus
            .as_ref()
            .and_then(|gpus| gpus.iter().find(|(_, integrated)| *integrated))
            .map(|(name, _)| name.as_str()),
        glaze_config::GpuPreference::HighPerformance => app
            .system
            .gpus
            .as_ref()
            .and_then(|gpus| gpus.iter().find(|(_, integrated)| !*integrated))
            .map(|(name, _)| name.as_str()),
        glaze_config::GpuPreference::Auto => app.system.display_gpu.as_deref(),
    }
    .unwrap_or("Windows' choice");
    format!("{rate} · {gpu}")
}

/// How Glaze is doing, in one place: the sidebar, the page bar and Home all read it, so a
/// paused wallpaper or a stopped part can't go unnoticed.
pub struct Health {
    /// "Playing", "Paused", "Glaze is off", "Shell stopped"…
    pub state: &'static str,
    /// What the state means, in a sentence.
    pub detail: String,
    /// The one action that changes it, and its label.
    pub action: Action,
    pub label: &'static str,
    /// Anything other than playing: shown on every page until it's resolved.
    pub attention: bool,
}

impl Health {
    /// The dot beside the state. Off is a choice like any other: it has no colour.
    pub fn color(&self, p: &Palette) -> Rgba {
        match self.state {
            "Playing" => super::tokens::status_ok(p.dark),
            "Paused" => super::tokens::status_warn(p.dark),
            _ if self.attention => super::tokens::status_err(p.dark),
            _ => p.ink3,
        }
    }
    /// The frame of a card that shows it, where something needs attention.
    pub fn edge(&self, b: &mut B, card: Rect, radius: f32) {
        if self.attention {
            b.stroke(card, b.px(radius), b.px(1.0), self.color(b.p).with_alpha(0.65));
        }
    }
}

pub fn health(app: &App) -> Health {
    use glaze_desktop::hold::Reason;
    let paused = app.get(DocId::Config, "/paused").and_then(Value::as_bool).unwrap_or(false);
    let parts = &app.system.parts;
    let status = effective_wallpaper_status(app);
    let (state, detail, action, label, attention) = if !app.system.running() {
        ("Glaze is off", "Windows' own desktop is showing.".into(), Action::StartGlaze, "Start Glaze", true)
    } else if !parts[2].running {
        ("Shell stopped", "Bars, widgets and menus aren't running.".into(), Action::Restart("shell"), "Restart", true)
    } else if !app.wallpaper_enabled() {
        ("Wallpaper off", "Your existing background is in use.".into(), enable_wallpaper(), "Turn on", false)
    } else if !parts[1].running || status.is_some_and(glaze_desktop::hold::WallpaperStatus::is_stopped) {
        ("Wallpaper stopped", "The wallpaper isn't drawing.".into(), Action::Restart("engine"), "Restart", true)
    } else if status.is_some_and(glaze_desktop::hold::WallpaperStatus::is_recovering_gpu) {
        ("Wallpaper stopped", "Waiting for the graphics card to recover.".into(), Action::Restart("engine"), "Restart", true)
    } else if status.is_some_and(glaze_desktop::hold::WallpaperStatus::is_waiting_desktop) {
        ("Wallpaper stopped", "Waiting for the Windows desktop to return.".into(), Action::Restart("engine"), "Restart", true)
    } else if status.is_some_and(glaze_desktop::hold::WallpaperStatus::is_display_unavailable) {
        ("Wallpaper stopped", "Waiting for an active display.".into(), Action::Restart("engine"), "Restart", true)
    } else if status.is_some_and(glaze_desktop::hold::WallpaperStatus::is_not_loaded) {
        (
            "Can't open",
            "Its file may have been moved or deleted.".into(),
            Action::Restart("engine"),
            "Try again",
            true,
        )
    } else if paused {
        let extra = status
            .map(|s| s.with_reason(Reason::User, false))
            .filter(|s| !s.reasons.is_empty())
            .map(|s| s.reasons.to_string());
        let detail = match extra {
            Some(reason) => format!("{} is paused until you resume it ({reason}).", wallpaper_name(app)),
            None => format!("{} is paused until you resume it.", wallpaper_name(app)),
        };
        ("Paused", detail, Action::Pause, "Resume", true)
    } else if let Some(status) = status.filter(|s| s.is_paused()) {
        // Automatic pause (battery, fullscreen, game, covered, display off/locked):
        // show the amber Paused state and exact reason without flashing a Resume alert pill.
        ("Paused", pause_detail(status), Action::Pause, "Pause", false)
    } else {
        ("Playing", playback_status(app), Action::Pause, "Pause", false)
    };
    Health { state, detail, action, label, attention }
}

/// Paused, off or a stopped part, as the window's page-bar pill: "Paused · Resume" runs the fix.
/// Draws nothing while all is well.
pub fn attention(app: &App, b: &mut B, c: &mut Col) {
    let health = health(app);
    if !health.attention {
        return;
    }
    let label = format!("{} · {}", health.state, health.label);
    let h = height(b, 32.0);
    let w = (b.measure(&label, &ui::font(b, 13.0, 500)).0 + b.px(44.0)).min(c.w);
    button(b, Rect::new(c.x, c.y, w, h), &label, Some(glyph::ALERT), true, true, health.action);
    c.y += h + b.px(12.0);
}

/// Glaze's own cost right now, for Home.
fn usage(app: &App) -> String {
    let (cpu, memory) = app.system.total();
    format!("Glaze uses {cpu:.1}% CPU and {memory:.0} MB")
}

/// Compact status card for the standalone Home inspector: colored health dot, live metrics,
/// and quick Pause/Resume + Change wallpaper controls.
fn compact_status_card(app: &App, b: &mut B, c: &mut Col) {
    let p = *b.p;
    let health = health(app);
    let pad = b.px(12.0);
    let h = height(b, if app.system.running() { 120.0 } else { 102.0 });
    let card = Rect::new(c.x, c.y, c.w, h);
    b.fill(card, b.px(radius::CARD), p.panel);
    health.edge(b, card, radius::CARD);

    let x = card.left + pad;
    let w = (card.width() - pad * 2.0).max(0.0);
    let mut y = card.top + pad;

    let dot = b.px(8.0);
    let head_h = height(b, 20.0);
    b.fill(Rect::new(x, y + (head_h - dot) / 2.0, dot, dot), dot / 2.0, health.color(&p));
    text(
        b,
        Rect::new(x + dot + b.px(8.0), y, (w - dot - b.px(8.0)).max(0.0), head_h),
        &if app.wallpaper_enabled() {
            format!("{} · {}", health.state, wallpaper_name(app))
        } else {
            health.state.to_owned()
        },
        13.5,
        600,
        p.ink1,
        Align::Start,
    );
    y += head_h + b.px(2.0);
    text(
        b,
        Rect::new(x, y, w, height(b, 17.0)),
        &health.detail,
        12.0,
        400,
        p.ink2,
        Align::Start,
    );
    y += height(b, 17.0);
    if app.system.running() {
        text(
            b,
            Rect::new(x, y, w, height(b, 16.0)),
            &usage(app),
            11.5,
            400,
            p.ink3,
            Align::Start,
        );
    }

    let bh = height(b, 30.0);
    let by = card.bottom - pad - bh;
    let gap = b.px(8.0);
    let primary_w = (b.measure(health.label, &ui::font(b, 12.5, 500)).0 + b.px(40.0))
        .min((w - gap) * 0.52);
    let second_w = (w - primary_w - gap).max(0.0);
    let icon = match health.action {
        Action::Restart(_) => glyph::RESET,
        Action::Pause if !health.attention => glyph::PAUSE,
        _ => glyph::PLAY,
    };
    button(
        b,
        Rect::new(x, by, primary_w, bh),
        health.label,
        Some(icon),
        health.attention,
        true,
        health.action.clone(),
    );
    if second_w >= b.px(80.0) {
        button(
            b,
            Rect::new(x + primary_w + gap, by, second_w, bh),
            "Change wallpaper",
            None,
            false,
            true,
            open(Page::Wallpapers),
        );
    }
    c.y = card.bottom + b.px(6.0);
}

/// Programs that draw what Glaze draws now, and the way to keep only one of the two.
fn others(app: &App, b: &mut B, c: &mut Col) {
    use glaze_desktop::others::Part;
    let bars = || {
        ["/top/enabled", "/dock/enabled"].iter().any(|path| {
            super::editors::bar_value(app, path).and_then(|v| v.as_bool()).unwrap_or(true)
        })
    };
    let twice: Vec<_> = app.system.others.iter()
        .filter(|other| match other.part {
            Part::Wallpaper => app.wallpaper_enabled(),
            Part::Bars => bars(),
            Part::Widgets => true,
        })
        .collect();
    if twice.is_empty() {
        return;
    }
    group(b, c, "Also changing your desktop", |b, c| {
        for other in twice {
            let (says, label, action) = match other.part {
                Part::Wallpaper => ("Draws a wallpaper too", "Turn off Glaze's",
                    Action::Toggle(Edit::new(DocId::Config, "/wallpaper_enabled", "Glaze wallpaper"), true)),
                Part::Bars => ("Has a bar or dock too", "Glaze's bars", open(Page::Bars)),
                Part::Widgets => ("Shows widgets too", "Glaze's widgets", open(Page::Widgets)),
            };
            action_row(b, c, other.name, says, label, true, action);
        }
        action_row(b, c, "Or quit it", "And take it out of startup", "Startup apps", true,
            Action::Open("ms-settings:startupapps".into()));
        c.y += b.px(6.0);
        notice(b, c, "Two at once use twice as much and can fight over what's on top.");
    });
}

fn root(app: &App, b: &mut B, c: &mut Col) {
    let windowed = app.panel.as_ref().is_some_and(|state| state.windowed);
    if windowed {
        compact_status_card(app, b, c);
        others(app, b, c);
        group(b, c, "Quick switches", |b, c| {
            let top_on = super::editors::bar_value(app, "/top/enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            super::editors::toggle(
                b,
                c,
                "Top bar",
                "",
                top_on,
                Action::Toggle(
                    Edit::new(DocId::Bars, super::editors::bar_path(app, "/top/enabled"), "Top bar"),
                    top_on,
                ),
            );
            let dock_on = super::editors::bar_value(app, "/dock/enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            super::editors::toggle(
                b,
                c,
                "Dock",
                "",
                dock_on,
                Action::Toggle(
                    Edit::new(DocId::Bars, super::editors::bar_path(app, "/dock/enabled"), "Dock"),
                    dock_on,
                ),
            );
            setting(app, b, c, "always_on_top", "Widgets on top", "");
            setting(app, b, c, "desktop_menu", "Glaze desktop menu", "");
        });
        super::themes::strip(app, b, c);
        return;
    }
    // The window's status card already says when the shell stopped.
    if app.system.running() && !app.system.parts[2].running {
        ui::feedback(
            b,
            c,
            "Bars aren't running; edits apply when the bars start.",
            vec![("Start bars", Action::StartBars)],
        );
    }
    // Docked panel mode keeps its compact playing card, display switcher, search, and full rows.
    playing_card(app, b, c);
    others(app, b, c);
    ui::displays(app, b, c);
    ui::search(app, b, c);
    desktop_rows(app, b, c, false);
}

/// What's playing, with its one control (Pause, Resume, Start or Restart).
fn playing_card(app: &App, b: &mut B, c: &mut Col) {
    let h = height(b, 80.0);
    let status = Rect::new(c.x, c.y, c.w, h);
    b.fill(status, b.px(b.kit.radius.card), b.p.panel);
    let thumb = Rect::new(
        c.x + b.px(8.0),
        c.y + (h - b.px(32.0)) / 2.0,
        b.px(32.0),
        b.px(32.0),
    );
    if app.wallpaper_enabled() && let Some(i) = app.library.active() {
        image(app, b, thumb, i);
    } else {
        b.icon(thumb, glyph::WALLPAPERS, 20.0, b.p.ink3);
    }
    let paused = app
        .get(DocId::Config, "/paused")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let (label, action, icon) = if !app.system.running() {
        ("Start Glaze", Action::StartGlaze, glyph::PLAY)
    } else if !app.wallpaper_enabled() {
        ("Turn on", enable_wallpaper(), glyph::PLAY)
    } else if !app.system.parts[1].running {
        ("Restart", Action::Restart("engine"), glyph::REDO)
    } else if paused {
        ("Resume", Action::Pause, glyph::PLAY)
    } else {
        ("Pause", Action::Pause, glyph::PAUSE)
    };
    let x = thumb.right + b.px(10.0);
    let playing = app.wallpaper_enabled() && app.system.running() && app.system.parts[1].running && !paused;
    let control_w = b.measure(label, &ui::font(b, 13.0, 500)).0 + b.px(44.0);
    let available = c.right() - x - control_w - b.px(16.0);
    text(
        b,
        Rect::new(x, c.y + b.px(18.0), available, height(b, 21.0)),
        &if playing {
            format!("Playing · {}", wallpaper_name(app))
        } else {
            playback_status(app)
        },
        13.0,
        600,
        b.p.ink1,
        Align::Start,
    );
    text(
        b,
        Rect::new(
            x,
            c.y + b.px(18.0) + height(b, 24.0),
            available,
            height(b, 18.0),
        ),
        &if !app.wallpaper_enabled() {
            "Your existing background is in use".into()
        } else if playing { playback_status(app) } else { wallpaper_name(app).into() },
        12.0,
        400,
        b.p.ink3,
        Align::Start,
    );
    button(
        b,
        Rect::new(
            c.right() - control_w - b.px(8.0),
            c.y + (h - height(b, 28.0)) / 2.0,
            control_w,
            height(b, 28.0),
        ),
        label,
        Some(icon),
        false,
        true,
        action,
    );
    c.y += h + b.px(12.0);
}

/// Everything on the desktop, one row each.
fn desktop_rows(app: &App, b: &mut B, c: &mut Col, windowed: bool) {
    group(b, c, if windowed { "On your desktop" } else { "Your desktop" }, |b, c| {
        row(
            b,
            c,
            Some(glyph::WALLPAPERS),
            "Wallpaper",
            wallpaper_name(app),
            "",
            None,
            open(Page::Wallpapers),
        );
        let recent = crate::editing::home::recent(app);
        if !recent.is_empty() {
            // The thumbnails belong to the Wallpaper row, above its separator.
            if matches!(b.list.ops.last(), Some(glaze_ui::Op::Line { .. })) {
                b.list.ops.pop();
            }
            let gap = b.px(8.0);
            let start = c.x;
            let width = ((c.right() - start - gap * 4.0) / 5.0).min(b.px(72.0));
            for (n, &i) in recent.iter().take(5).enumerate() {
                let r = Rect::new(
                    start + n as f32 * (width + gap),
                    c.y + b.px(4.0),
                    width,
                    b.px(42.0),
                );
                image(app, b, r, i);
                if app.library.items[i].active {
                    ui::applied_badge(b, r);
                }
                // Wallpaper trying is deferred: the strip opens its panel editor.
                let k = key(("panel-recent", i));
                b.hit(
                    k,
                    r,
                    Role::Button,
                    &app.library.items[i].name,
                    Action::UseWallpaper(i),
                    Behavior::Click,
                );
                b.focus_ring(k, r, b.px(radius::SMALL));
            }
            c.y += b.px(58.0);
        }
        let look = crate::editing::look::summary(app)
            .split(" · ")
            .take(2)
            .collect::<Vec<_>>()
            .join(" · ");
        row(
            b,
            c,
            Some(glyph::LOOK),
            "Look",
            &look,
            "",
            None,
            open(Page::Look),
        );
        let preset = super::editors::bar_design_name(app, None);
        row(
            b,
            c,
            Some(glyph::BARS),
            "Bars",
            &preset,
            "",
            None,
            open(Page::Bars),
        );
        row(
            b,
            c,
            Some(glyph::WIDGETS),
            "Widgets",
            &format!(
                "{} widgets · {}",
                crate::editing::widgets::count_here(app),
                ui::display_label(app, app.nav.display)
            ),
            "",
            None,
            open(Page::Widgets),
        );
        let own_menu = app
            .get(DocId::Config, "/desktop_menu/enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        row(
            b,
            c,
            Some(glyph::NOTES),
            "Desktop menu",
            if own_menu { "Glaze's menu" } else { "Windows' menu" },
            "",
            None,
            open(Page::DesktopMenu),
        );
    });
    if windowed {
        return;
    }
    group(b, c, "Around it", |b, c| {
        let windows = super::editors::windows_summary(app);
        row(
            b,
            c,
            Some(glyph::APP),
            "Windows",
            windows,
            "",
            None,
            open(Page::Windows),
        );
        let connections = super::editors::connections_summary(app);
        row(
            b,
            c,
            Some(glyph::INTEGRATIONS),
            "Connections",
            &connections,
            "",
            None,
            open(Page::Connections),
        );
        row(
            b,
            c,
            Some(glyph::SETTINGS),
            "Settings",
            "",
            "",
            None,
            open(Page::Settings),
        );
    });
}

fn widgets(app: &App, b: &mut B, c: &mut Col) {
    let windowed = app.panel.as_ref().is_some_and(|state| state.windowed);
    let layout = crate::editing::widgets::layout(app);
    let items = crate::editing::widgets::here(app, &layout);
    if !windowed {
        let add_width = b.measure("Add", &ui::font(b, 13.0, 500)).0 + b.px(44.0);
        let add = Rect::new(
            c.right() - add_width,
            c.y + b.px(2.0),
            add_width,
            height(b, 28.0),
        );
        button(
            b,
            add,
            "Add",
            Some(glyph::ADD),
            false,
            true,
            open(Page::AddWidget),
        );
    }
    ui::page_title(
        app,
        b,
        c,
        "Widgets",
        &format!("{} · {} widgets", crate::panel::controls::display_name(app, app.nav.display), items.len()),
    );
    super::controls::displays(app, b, c);
    if !windowed {
        notice(b, c, "Drag a widget on your desktop to move it. Widgets snap to empty grid cells.");
    }
    group(b, c, "On this display", |b, c| {
        if items.is_empty() {
            notice(b, c, "No widgets on this display yet.");
            super::editors::action_button(b, c, "Add a widget", open(Page::AddWidget));
        }
        for instance in &items {
            let name = app
                .registry
                .get(&instance.widget)
                .map_or(instance.widget.as_str(), |w| w.manifest.name.as_str());
            let caption = super::options::summary(app, &layout, instance);
            row(
                b,
                c,
                Some(crate::editing::widgets::glyph_of(&instance.widget)),
                name,
                "",
                &caption,
                None,
                Action::SelectWidget(Some(instance.instance.clone())),
            );
            if let Some(hit) = b.list.hits.last_mut() {
                hit.label = format!(
                    "{name}, {caption}, column {}, row {}",
                    instance.cell[0] + 1,
                    instance.cell[1] + 1
                )
                .into();
            }
        }
    });
    group(b, c, "", |b, c| {
        setting(
            app,
            b,
            c,
            "always_on_top",
            "Always on top",
            "Keeps widgets above your windows",
        )
    });
    {
        group(b, c, "Look", |b, c| {
            row(
                b,
                c,
                Some(glyph::LOOK),
                "How widgets look",
                super::editors::style_name(super::widget_look::inherited_style(app)),
                "",
                None,
                open(Page::Look),
            )
        });
    }
}

fn bars(app: &App, b: &mut B, c: &mut Col) {
    super::editors::bars_overview(app, b, c);
}

/// The docked panel's list of settings pages; the window has them in its sidebar.
fn settings(_app: &App, b: &mut B, c: &mut Col) {
    title(b, c, "Settings", "Glaze and Studio");
    group(b, c, "", |b, c| {
        for section in crate::actions::Section::ALL {
            row(b, c, Some(section.glyph()), section.title(), "", section.hint(), None, open(super::editors::section_page(section)));
        }
    });
}

fn performance(app: &App, b: &mut B, c: &mut Col) {
    super::controls::page_title(app, b, c, "Performance", "");
    // This is the existing Studio process sampler and configured frame cap, not measured GPU
    // utilization or measured fps (neither is exposed by its current model).
    let summary = if !app.system.running() {
        "Now: Glaze is off".into()
    } else if health(app).state != "Playing" {
        format!("Now: {} · {}", playback_status(app), metrics(app))
    } else {
        format!("Now: {}", metrics(app))
    };
    notice(b, c, &summary);
    group(b, c, "When to rest", |b, c| {
        setting(app, b, c, "pause_on_battery", "On battery", "Pause the wallpaper");
        setting(app, b, c, "pause_on_fullscreen", "Behind fullscreen", "Off keeps visible screens animating");
        crate::ui::anchor(app, "during_games", c.view, c.y);
        let pause_during_games = app.get(DocId::Config, "/engine/during_games").and_then(Value::as_str) != Some("keep");
        let games_edit = Edit::new(DocId::Config, "/engine/during_games", "During games");
        super::editors::toggle(b, c, "During games", "Off keeps visible screens animating", pause_during_games,
            if pause_during_games {
                Action::Set(games_edit, json!("keep"))
            } else {
                Action::Unset(games_edit)
            });
        setting(app, b, c, "save_power", "Save power", "");
        setting(app, b, c, "reduce_motion", "Reduce motion", "");
    });
    group(b, c, "Frame rate", |b, c| {
        crate::ui::anchor(app, "fps", c.view, c.y);
        super::editors::frame_cap(app, b, c, "/engine/fps", "Wallpaper's frame rate");
        setting(app, b, c, "idle_fps", "After 1 minute idle", "");
    });
    group(b, c, "Graphics card", |b, c| {
        crate::ui::anchor(app, "gpu", c.view, c.y);
        let current = app.get(DocId::Config, "/engine/gpu").cloned().unwrap_or(json!("auto"));
        super::editors::segments(b, c, "Draw with", current, Edit::new(DocId::Config, "/engine/gpu", "Graphics card"), vec![
            (json!("integrated"), "Integrated".into()),
            (json!("high-performance"), "High performance".into()),
            (json!("auto"), "Windows' choice".into()),
        ]);
        if let Some(card) = &app.system.display_gpu {
            notice(b, c, &format!("Your screens use {card}"));
        }
    });
    group(b, c, "Windows", |b, c| {
        setting(app, b, c, "power_mode", "Power mode", "");
        setting(app, b, c, "foreground_first", "Front app first", "");
        setting(app, b, c, "game_mode", "Game Mode", "");
    });
}

pub fn toast(app: &App, b: &mut B, window: Rect) {
    let Some(toast) = app.toast.as_ref() else {
        return;
    };
    let r = Rect::new(
        window.left + b.px(16.0),
        window.bottom - b.px(60.0 + super::editors::footer_height(app)),
        window.width() - b.px(32.0),
        b.px(44.0),
    );
    b.fill(r, b.px(radius::MEDIUM), b.p.fill);
    let action_width = if toast.action.is_some() {
        b.px(68.0)
    } else {
        0.0
    };
    text(
        b,
        Rect::new(
            r.left + b.px(12.0),
            r.top,
            r.width() - b.px(24.0) - action_width,
            r.height(),
        ),
        &toast.text,
        12.0,
        400,
        b.p.ink1,
        Align::Start,
    );
    if let Some((label, action)) = &toast.action {
        button(
            b,
            Rect::new(
                r.right - action_width,
                r.top + b.px(8.0),
                action_width - b.px(8.0),
                b.px(28.0),
            ),
            label,
            None,
            false,
            true,
            action.clone(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(ui: &glaze_ui::Ui) -> App {
        let mut app = crate::goldens::app(true, ui);
        app.panel = Some(super::super::State::default());
        app.size = (480, 760);
        app
    }

    #[test]
    fn turning_off_wallpaper_is_not_a_crash_and_preserves_the_choice() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = fixture(&ui);
        let active = app.library.active().unwrap();
        app.set(&Edit::new(DocId::Config, "/wallpaper_enabled", "Wallpaper"), json!(false));
        app.system.parts[1].running = false;
        assert!(!app.wallpaper_enabled());
        assert!(!health(&app).attention);
        assert_eq!(health(&app).action, enable_wallpaper());
        assert_eq!(playback_status(&app), "Glaze wallpaper is off");
        assert_eq!(app.library.active(), Some(active));
        crate::editing::wallpapers::use_wallpaper(&mut app, active);
        assert!(app.wallpaper_enabled());
        assert_eq!(app.library.active(), Some(active));
    }

    #[test]
    fn playback_states_offer_the_action_they_can_perform_without_stale_fps() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        for (running, engine, paused, status, action) in [
            (false, false, true, "Glaze is off", Action::StartGlaze),
            (
                true,
                false,
                false,
                "Wallpaper stopped",
                Action::Restart("engine"),
            ),
            (true, true, true, "Paused", Action::Pause),
        ] {
            let mut app = fixture(&ui);
            app.system.parts[0].running = running;
            app.system.parts[1].running = engine;
            app.set(&Edit::new(DocId::Config, "/paused", "Pause"), json!(paused));
            assert_eq!(playback_status(&app), status);
            let built = super::super::build(&app, &mut ui.text);
            assert!(built.targets.iter().any(|target| target.action == action));
            assert!(
                !built
                    .list
                    .hits
                    .iter()
                    .any(|hit| hit.label.starts_with("Back"))
            );
            assert!(
                !built.list.ops.iter().any(
                    |op| matches!(op, glaze_ui::Op::Text { text, .. } if text.contains("fps"))
                )
            );
        }
    }

    #[test]
    fn creation_exits_live_in_the_footer_and_history_keeps_done() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let mut app = fixture(&ui);
        for page in [
            Page::AddWidget,
            Page::AddModule,
            Page::AddWallpaper,
            Page::FirstRun,
        ] {
            app.panel.as_mut().unwrap().page = page;
            let built = super::super::build(&app, &mut ui.text);
            assert!(
                !built
                    .list
                    .hits
                    .iter()
                    .any(|hit| hit.label.as_ref() == "Done"),
                "{page:?}"
            );
            assert!(
                built.list.hits.iter().any(|hit| hit.label.as_ref()
                    == if page == Page::FirstRun {
                        "Skip setup"
                    } else {
                        "Cancel"
                    }
                    && hit.rect.top >= app.size.1 as f32 - 64.0),
                "{page:?}"
            );
            if page == Page::FirstRun {
                assert!(
                    !built
                        .list
                        .hits
                        .iter()
                        .any(|hit| hit.label.starts_with("Back to "))
                );
            }
            app.system.parts[0].running = false;
            let off = super::super::build(&app, &mut ui.text);
            assert!(
                !off.list.hits.iter().any(|hit| hit.label.as_ref() == "Done"),
                "{page:?} while off"
            );
            app.system.parts[0].running = true;
        }
        app.panel.as_mut().unwrap().page = Page::Root;
        super::super::history::observe(&app);
        app.run(Action::Preset("islands"));
        let last = app.panel.as_ref().unwrap().history.borrow().entries.len() - 1;
        app.panel.as_mut().unwrap().page = Page::History;
        app.panel.as_ref().unwrap().history.borrow_mut().selected = Some(last);
        assert_eq!(super::super::editors::footer_height(&app), 0.0);
        app.panel.as_ref().unwrap().history.borrow_mut().selected = Some(0);
        assert_eq!(super::super::editors::footer_height(&app), 64.0);
        let built = super::super::build(&app, &mut ui.text);
        let cancel = built
            .targets
            .iter()
            .find(|target| target.action == Action::Panel(Command::Done))
            .unwrap()
            .action
            .clone();
        app.run(cancel);
        assert!(app.quit);
    }

    #[test]
    fn unreadable_files_have_readable_status_and_inert_editors_while_newer_stays_newer() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        for (source, label) in [
            ("{broken", "Read only"),
            ("{\"future_setting\":true}", "Newer"),
        ] {
            let mut app = fixture(&ui);
            app.docs = crate::docs::Docs::fixture([source, "{}", "{}", "{}"]);
            app.panel.as_mut().unwrap().page = Page::Look;
            let built = super::super::build(&app, &mut ui.text);
            assert!(built.list.ops.iter().any(|op| matches!(op, glaze_ui::Op::Text { text, style, color, .. } if text.as_ref() == label && (label == "Newer" || style.size >= 12.0 && *color == super::super::palette_for(&app).ink1))));
            assert!(
                !built
                    .targets
                    .iter()
                    .any(|target| matches!(target.action, Action::SetStyle(_) | Action::Slider(_)))
            );
            assert!(built.list.hits.iter().any(|hit| !hit.enabled));
        }
    }

    #[test]
    fn widget_switcher_reports_only_the_selected_display_and_positions_keep_grid_details_accessible()
     {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let mut app = fixture(&ui);
        app.panel.as_mut().unwrap().page = Page::Widgets;
        let first = super::super::build(&app, &mut ui.text);
        let rows: Vec<_> = first
            .list
            .hits
            .iter()
            .filter(|hit| hit.label.contains("column "))
            .collect();
        assert!(!rows.is_empty());
        assert!(rows.iter().all(|hit| hit.label.contains("row ")));
        assert!(
            !first.list.ops.iter().any(
                |op| matches!(op, glaze_ui::Op::Text { text, .. } if text.contains("column "))
            )
        );
        let version = app.docs.version;
        super::super::run(&mut app, Command::Display(1));
        let second = super::super::build(&app, &mut ui.text);
        assert!(
            !second
                .list
                .hits
                .iter()
                .any(|hit| hit.label.contains("column "))
        );
        assert_eq!(app.docs.version, version);
    }

    #[test]
    fn home_uses_the_windows_pages_preset_match_including_custom() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let mut app = fixture(&ui);
        let edit = Edit::new(DocId::Config, "/look/windows", "Windows look");
        for (value, summary) in [
            (json!({"apps":"match","accent":"auto","border":"auto","corners":"square","backdrop":"none"}), "Sharp"),
            (json!({"apps":"match","corners":"square"}), "Custom"),
        ] {
            app.set(&edit, value);
            let built = super::super::build(&app, &mut ui.text);
            assert!(built.list.hits.iter().any(|hit| hit.label.starts_with(&format!("Windows {summary} "))));
        }
    }

    #[test]
    fn home_uses_the_wallpapers_frame_rate_and_honors_a_lower_user_cap() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = fixture(&ui);
        for wallpaper in &mut app.library.items {
            wallpaper.active = wallpaper.id == "rain-city";
        }
        assert!(playback_status(&app).starts_with("30 fps · "));
        app.set(&Edit::new(DocId::Config, "/engine/fps", "Cap"), json!(12));
        assert!(playback_status(&app).starts_with("12 fps · "));
    }

    #[test]
    fn health_and_playback_status_report_actual_pause_and_stopped_reasons() {
        use glaze_desktop::hold::{HoldReasons, Reason, StatusFlags, WallpaperStatus};
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = fixture(&ui);

        // Partial coverage keeps Playing when at least one screen is uncovered.
        app.system.wallpaper = Some(WallpaperStatus {
            pid: 1,
            screens_total: 2,
            screens_visible: 1,
            ..Default::default()
        });
        assert_eq!(health(&app).state, "Playing");

        for (reasons, flags, expected_state, expected_detail, expected_status, attention) in [
            (
                HoldReasons::default().with(Reason::Battery, true),
                StatusFlags::default(),
                "Paused",
                "Paused on battery.",
                "Paused · on battery",
                false,
            ),
            (
                HoldReasons::default().with(Reason::Fullscreen, true),
                StatusFlags::default(),
                "Paused",
                "Paused behind a fullscreen app.",
                "Paused · fullscreen app in front",
                false,
            ),
            (
                HoldReasons::default().with(Reason::Game, true),
                StatusFlags::default(),
                "Paused",
                "Paused while a game is running.",
                "Paused · game running",
                false,
            ),
            (
                HoldReasons::default().with(Reason::DisplayOff, true),
                StatusFlags::default(),
                "Paused",
                "Paused while the display is off.",
                "Paused · display off",
                false,
            ),
            (
                HoldReasons::default().with(Reason::Locked, true),
                StatusFlags::default(),
                "Paused",
                "Paused while Windows is locked.",
                "Paused · session locked",
                false,
            ),
            (
                HoldReasons::default(),
                StatusFlags::COVERED,
                "Paused",
                "Paused while hidden behind windows.",
                "Paused · hidden behind windows",
                false,
            ),
            (
                HoldReasons::default()
                    .with(Reason::Battery, true)
                    .with(Reason::Game, true),
                StatusFlags::COVERED,
                "Paused",
                "Paused: on battery, game running.",
                "Paused · on battery, game running",
                false,
            ),
            (
                HoldReasons::default(),
                StatusFlags::GPU_LOST,
                "Wallpaper stopped",
                "Waiting for the graphics card to recover.",
                "Wallpaper stopped · recovering GPU",
                true,
            ),
            (
                HoldReasons::default(),
                StatusFlags::DESKTOP_LOST,
                "Wallpaper stopped",
                "Waiting for the Windows desktop to return.",
                "Wallpaper stopped · waiting for desktop",
                true,
            ),
            (
                HoldReasons::default(),
                StatusFlags::DISPLAY_UNAVAILABLE,
                "Wallpaper stopped",
                "Waiting for an active display.",
                "Wallpaper stopped · no active display",
                true,
            ),
            (
                HoldReasons::default(),
                StatusFlags::STOPPED,
                "Wallpaper stopped",
                "The wallpaper isn't drawing.",
                "Wallpaper stopped",
                true,
            ),
        ] {
            app.system.wallpaper = Some(WallpaperStatus {
                pid: 1,
                reasons,
                flags,
                screens_total: 2,
                screens_visible: if flags.contains(StatusFlags::COVERED) { 0 } else { 1 },
            });
            let h = health(&app);
            assert_eq!(h.state, expected_state, "{reasons:?} {flags:?}");
            assert_eq!(h.detail, expected_detail, "{reasons:?} {flags:?}");
            assert_eq!(h.attention, attention, "{reasons:?} {flags:?}");
            assert_eq!(playback_status(&app), expected_status, "{reasons:?} {flags:?}");
            assert!(!playback_status(&app).contains("fps"));
        }

        // A video that was moved away: another wallpaper stands in, and Studio says so.
        app.system.wallpaper = Some(WallpaperStatus {
            pid: 1,
            reasons: HoldReasons::default(),
            flags: StatusFlags::NOT_LOADED,
            screens_total: 2,
            screens_visible: 1,
        });
        let h = health(&app);
        assert_eq!((h.state, h.label, h.attention), ("Can't open", "Try again", true));
        assert_eq!(playback_status(&app), "Can't be opened");

        // Disabling a hold setting in Studio clears that cached pause reason immediately.
        app.system.wallpaper = Some(WallpaperStatus {
            pid: 1,
            reasons: HoldReasons::default().with(Reason::Game, true),
            flags: StatusFlags::default(),
            screens_total: 2,
            screens_visible: 1,
        });
        assert_eq!(health(&app).state, "Paused");
        app.set(
            &Edit::new(DocId::Config, "/engine/during_games", "During games"),
            json!("keep"),
        );
        assert_eq!(health(&app).state, "Playing");
    }

    #[test]
    fn performance_page_exposes_during_games_toggle_and_preserves_default() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let mut app = fixture(&ui);
        app.panel.as_mut().unwrap().page = Page::Performance;
        // Default is paused (key absent from config.json).
        assert_eq!(app.get(DocId::Config, "/engine/during_games"), None);

        let built = super::super::build(&app, &mut ui.text);
        let toggle_keep = built
            .targets
            .iter()
            .find(|t| matches!(&t.action, Action::Set(edit, val) if edit.path.as_ref() == "/engine/during_games" && val == "keep"))
            .expect("During games toggle must offer keep")
            .action
            .clone();
        app.run(toggle_keep);
        assert_eq!(
            app.get(DocId::Config, "/engine/during_games"),
            Some(&json!("keep"))
        );

        let built = super::super::build(&app, &mut ui.text);
        let toggle_pause = built
            .targets
            .iter()
            .find(|t| matches!(&t.action, Action::Unset(edit) if edit.path.as_ref() == "/engine/during_games"))
            .expect("During games toggle must return to default pause")
            .action
            .clone();
        app.run(toggle_pause);
        assert_eq!(app.get(DocId::Config, "/engine/during_games"), None);

        app.run(Action::Undo);
        assert_eq!(
            app.get(DocId::Config, "/engine/during_games"),
            Some(&json!("keep"))
        );
    }
}
