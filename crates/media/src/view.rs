//! Calm, macOS/Linear-inspired views for Glaze Media:
//! - Start screen (0, 1, or many recent files + drop target)
//! - Video stage (edge-to-edge on pure black, fading title band & floating control bar, subtitles)
//! - Music screen (large cover art, title/artist/album, calm editorial layout)
//! - Picture-in-Picture compact view
//! - Queue side panel (virtualized rows, drag reordering, remove, context menu)
use crate::{
    app::{
        Media, OpenMenu, QUEUE_ROW_H, QueueDrag, SPEEDS, format_speed, format_time, handle_keys,
    },
    icons,
    probe::Kind,
    queue::RepeatMode,
};
use glaze_app::{
    Model,
    glaze_ui::{
        Cursor, Rgba, Role, TextRole,
        el::{
            self, Align, El, Justify, Paint, PointerEvent, PointerPhase, Side, TextAlign,
            Transition, Tx, WheelEvent, col, el, icon, row, text, token,
        },
        icons::Icon,
    },
    icons as app_icons,
    kit::{Button, ButtonKind, Menu, MenuItem, Toast, Toaster},
    parts::{self, TITLE, TitleBar},
    when,
};
use std::time::{Duration, UNIX_EPOCH};

const QUEUE_WIDE: f32 = 350.0;
const QUEUE_NARROW: f32 = 324.0;
const HUD_HIDE_DELAY: Duration = Duration::from_millis(2500);

/// Translucent floating surface over video (adapts to owner's light/dark theme tokens).
const HUD_SURFACE: Paint = Paint::Theme(|t| t.color.surface.with_alpha(0.88));
const PURE_BLACK: Rgba = Rgba::new(0.0, 0.0, 0.0, 1.0);
const PURE_WHITE: Rgba = Rgba::new(1.0, 1.0, 1.0, 1.0);

pub fn view(m: &Media) -> El<Media> {
    let page = if m.window.size().1 < 175. && !m.queue.is_empty() {
        crate::mini::view(m)
    } else if m.library.open {
        crate::library::view(m)
    } else if m.queue.is_empty() {
        start_screen(m)
    } else if m.error.is_some() {
        error_screen(m)
    } else if m.pip {
        pip_screen(m)
    } else if m.is_video_view() {
        video_screen(m)
    } else {
        music_screen(m)
    };

    // Wrap in an outer container so glaze_app's root `.fill(base)` never overwrites a child's
    // pure-black video stage fill.
    let mut root = el();
    if let Some((key, id, fast)) = m.video.held {
        root = root.child(el().key(format!("hold/{id}")).absolute(0., 0.).on_timeout(
            Duration::from_millis(40),
            move |m: &mut Media| {
                // SAFETY: only the transport key received by our own focused window is queried.
                let down = unsafe {
                    windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(key.into())
                } < 0;
                if down {
                    let boost = fast || id >= 6;
                    if boost
                        && !fast
                        && let Some(e) = &m.engine
                    {
                        e.set_rate(2.);
                    }
                    m.video.held = Some((key, id.wrapping_add(1), boost));
                } else {
                    m.video.held = None;
                    if fast {
                        if let Some(e) = &m.engine {
                            e.set_rate(m.speed);
                        }
                    } else if key == 32 {
                        m.toggle_play();
                    } else {
                        m.seek_by(5.);
                    }
                }
            },
        ));
    }
    root.w_full()
        .h_full()
        .child(page.w_full().h_full())
        .children(floating_row(m))
        .on_key(handle_keys)
        .on_drop_files(|m: &mut Media, paths| {
            m.open_paths(paths.to_vec(), false);
        })
        .dropping(|e| e.border(2.0, token::ACCENT))
        .overlay(active_menu(m))
        .overlay(
            m.shortcuts
                .then(|| el::dialog(shortcuts(m)).on_dismiss(|m: &mut Media| m.shortcuts = false)),
        )
        .overlay(toasts(m).build())
}

// ---- Start screen -------------------------------------------------------------------------

fn start_screen(m: &Media) -> El<Media> {
    let title = TitleBar::new("Media")
        .trailing(crate::library::entry())
        .trailing(parts::tool(
            Icon::Folder,
            "Open files… (Ctrl+O)",
            |m: &mut Media| m.pick_files(false),
        ));

    let body = if m.store.recent.is_empty() {
        parts::empty(
            Icon::Video,
            "Open a video or song",
            "Drop it on the window, choose files or browse your music.",
            Some(row().gap(8.0).child(open_files()).child(your_music())),
        )
    } else {
        recent_body(m)
    };

    parts::page(&m.window, title, parts::sheet(body, false))
}

fn open_files() -> El<Media> {
    Button::new("Open files…")
        .key("open-files")
        .kind(ButtonKind::Filled)
        .icon(Icon::Folder)
        .on_press(|m: &mut Media| m.pick_files(false))
        .build()
}

/// The way to the library in words; the title bar has it as an icon.
fn your_music() -> El<Media> {
    Button::new("Your music")
        .key("your-music")
        .kind(ButtonKind::Gray)
        .icon(Icon::Music)
        .on_press(Media::library_toggle)
        .build()
}

fn recent_body(m: &Media) -> El<Media> {
    let header = row()
        .w_full()
        .align(Align::Center)
        .gap(16.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text("Recent")
                        .font(TextRole::Title1)
                        .color(token::LABEL)
                        .role(Role::Heading)
                        .label("Recent"),
                )
                .child(
                    text("Drop files anywhere on the window to play")
                        .font(TextRole::Footnote)
                        .color(token::SECONDARY),
                ),
        )
        .child(
            Button::new("Clear")
                .key("clear-recent")
                .kind(ButtonKind::Plain)
                .on_press(|m: &mut Media| {
                    m.store.clear_recent();
                    if !m.fixture_mode {
                        m.save_settings();
                    }
                })
                .build(),
        )
        .child(your_music())
        .child(open_files());

    let count = m.store.recent.len();
    let list = el::virtual_list("recent-list", count, 62.0, |range| {
        range.map(|idx| recent_row(m, idx)).collect()
    })
    .w_full()
    .h(0.0)
    .grow(1.0);

    col()
        .w_full()
        .h_full()
        .align(Align::Center)
        .pad_x(28.0)
        .pad_y(20.0)
        .child(
            col()
                .w_full()
                .max_w(780.0)
                .h_full()
                .gap(16.0)
                .child(header)
                .child(list),
        )
}

fn recent_row(m: &Media, index: usize) -> El<Media> {
    let entry = &m.store.recent[index];
    let glyph = if entry.is_video {
        Icon::Video
    } else {
        Icon::Music
    };
    let resume = m.store.saved_position(&entry.path);
    let mut meta_parts = Vec::new();
    if !entry.artist.is_empty() {
        meta_parts.push(entry.artist.clone());
    } else if let Some(folder) = entry.path.parent().and_then(|p| p.file_name()) {
        meta_parts.push(folder.to_string_lossy().into_owned());
    }
    if let Some(pos) = resume {
        meta_parts.push(format!("Resume at {}", format_time(pos)));
    } else if let Some(dur) = entry.duration
        && dur > 0.0
    {
        meta_parts.push(format_time(dur));
    }
    let subtitle = meta_parts.join(" · ");

    let date_text = if entry.opened_at > 0 {
        let st = UNIX_EPOCH + Duration::from_secs(entry.opened_at);
        when::date(&when::local(st))
    } else {
        String::new()
    };

    let remove_path = entry.path.clone();
    row()
        .key(format!("recent/{index}"))
        .w_full()
        .h(56.0)
        .pad_x(12.0)
        .gap(12.0)
        .align(Align::Center)
        .radius(10.0)
        .role(Role::Button)
        .label(entry.title.clone())
        .hovered(|e| e.fill(parts::HOVER))
        .on_press(move |m: &mut Media| m.open_recent(index))
        .on_context_menu(move |m: &mut Media, x, y| {
            m.menu = Some(OpenMenu::RecentItem(index, x, y));
        })
        .child(
            row()
                .size(38.0)
                .radius(8.0)
                .fill(token::FILL)
                .align(Align::Center)
                .justify(Justify::Center)
                .child(icon(glyph).size(18.0).color(token::SECONDARY)),
        )
        .child(
            col()
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(entry.title.clone())
                        .font(TextRole::Headline)
                        .color(token::LABEL)
                        .w_full()
                        .min_w(0.0),
                )
                .children((!subtitle.is_empty()).then(|| {
                    text(subtitle)
                        .font(TextRole::Footnote)
                        .color(if resume.is_some() {
                            token::ACCENT
                        } else {
                            token::SECONDARY
                        })
                        .w_full()
                        .min_w(0.0)
                })),
        )
        .children((!date_text.is_empty()).then(|| {
            text(date_text)
                .font(TextRole::Footnote)
                .color(token::TERTIARY)
        }))
        .child(
            parts::tool(Icon::Close, "Remove from recent", move |m: &mut Media| {
                m.store.remove_recent(&remove_path);
                if !m.fixture_mode {
                    m.save_settings();
                }
            })
            .key(format!("recent-remove/{index}"))
            .size(28.0)
            .opacity(0.65)
            .hovered(|e| e.opacity(1.0).fill(token::FILL)),
        )
}

// ---- Video screen (edge-to-edge on pure black, fading title band + floating bar) ----------

fn video_screen(m: &Media) -> El<Media> {
    let (win_w, win_h) = m.window.size();
    let queue_open = m.show_queue;
    if queue_open && win_w < 660. {
        return col()
            .child(video_title_bar(m, win_w).h(TITLE))
            .child(crate::panel::build(m, win_w).h(0.).grow(1.));
    }
    if queue_open {
        // With the queue panel open, keep a full-width title bar so window caption buttons stay
        // anchored at the top-right corner of the window above the queue panel.
        let queue_w = queue_width(win_w);
        let stage_w = (win_w - queue_w).max(260.0);
        let stage_h = (win_h - TITLE).max(200.0);
        let stage = video_stage(m, stage_w, stage_h, false);
        return col()
            .w_full()
            .h_full()
            .child(video_title_bar(m, win_w).w_full().h(TITLE))
            .child(
                row()
                    .w_full()
                    .h(0.0)
                    .grow(1.0)
                    .child(stage.w(stage_w).h_full())
                    .child(crate::panel::build(m, queue_w)),
            );
    }

    video_stage(m, win_w.max(260.0), win_h.max(200.0), true)
        .w_full()
        .h_full()
}

fn video_stage(m: &Media, stage_w: f32, stage_h: f32, floating_title: bool) -> El<Media> {
    let hud_shown = m.hud_visible();
    let mut stage = if m.uses_live_underlay() {
        // Live mode: punch a transparent hole for the DirectComposition video underlay below.
        el::native("video").key("video-stage").clip()
    } else {
        // Headless / fixture mode: pure black stage with the still frame centered to fit.
        let mut s = el().key("video-stage").clip().fill(PURE_BLACK);
        if let Some(frame) = &m.fixture_frame {
            let (fw, fh) = (frame.width as f32, frame.height as f32);
            let (dw, dh) = m.video.framing.size((stage_w, stage_h), (fw, fh));
            let (dx, dy) = (
                ((stage_w - dw) / 2.0).round(),
                ((stage_h - dh) / 2.0).round(),
            );
            s = s.child(
                el::image(frame.clone())
                    .key("fixture-frame")
                    .rotate(m.video.framing.turns as f32 * std::f32::consts::FRAC_PI_2)
                    .absolute(dx, dy)
                    .w(dw)
                    .h(dh),
            );
        }
        s
    };

    stage = stage
        .on_pointer(stage_pointer)
        .on_wheel(stage_wheel)
        .on_context_menu(|m: &mut Media, x, y| {
            m.menu = Some(OpenMenu::StageContext(x, y));
            m.wake_hud();
        });

    // Bottom overlay column: guarantees subtitles ALWAYS sit cleanly above the floating control
    // bar (or bottom margin when HUD fades out) without ever overlapping or clipping.
    let bar_w = (stage_w - 32.0).clamp(240.0, 820.0);
    let sub_max_w = (stage_w - 64.0).clamp(220.0, 760.0);
    let mut bottom_stack = col()
        .key("video-bottom-stack")
        .absolute(0.0, 0.0)
        .w(stage_w)
        .h(stage_h)
        .justify(Justify::End)
        .align(Align::Center)
        .gap(22.0)
        .pad_x(16.0)
        .pad_y(if hud_shown { 16.0 } else { 28.0 });

    if let Some(sub_text) = m.active_subtitle_text()
        && m.seek_hover.is_none()
    {
        let mut pill = col()
            .key("subtitles")
            .pad_x(16.0)
            .pad_y(8.0)
            .gap(2.0)
            .radius(8.0)
            .max_w(sub_max_w)
            .align(Align::Center)
            .fill(PURE_BLACK.with_alpha((m.store.prefs.background as f32 / 100.).clamp(0., 1.)))
            .translate(0., -stage_h * m.store.prefs.lift.clamp(0, 50) as f32 / 100.);
        for line in sub_text.lines().take(3) {
            pill = pill.child(
                text(line.to_owned())
                    .font(TextRole::Headline)
                    .text_size(m.store.prefs.size.clamp(12, 36) as f32)
                    .color(match m.store.prefs.colour {
                        1 => Rgba::new(1., 0.92, 0.4, 1.),
                        2 => Rgba::new(0.6, 1., 1., 1.),
                        _ => PURE_WHITE,
                    })
                    .text_align(TextAlign::Center)
                    .wrap(2)
                    .max_w(sub_max_w - 32.0),
            );
        }
        bottom_stack = bottom_stack.child(pill);
    }

    if hud_shown {
        let bottom_bar = floating_controls(m, bar_w)
            .key("video-bottom-hud")
            .w(bar_w)
            .fill(HUD_SURFACE)
            .radius(14.0)
            .shadow()
            .transition(Transition::fade())
            .on_pointer(hud_pointer);
        bottom_stack = bottom_stack.child(bottom_bar);
    }

    if m.active_subtitle_text().is_some() || hud_shown {
        stage = stage.child(bottom_stack);
    }

    if !hud_shown && m.duration > 0. {
        stage = stage.child(
            row()
                .absolute(0., stage_h - 2.)
                .w(stage_w)
                .h(2.)
                .fill(token::FILL)
                .child(
                    el().w(stage_w * (m.position / m.duration).clamp(0., 1.) as f32)
                        .h(2.)
                        .fill(token::ACCENT),
                ),
        );
    }
    if m.video.held.is_some_and(|x| x.2) {
        stage = stage.child(
            text("2×")
                .absolute(stage_w / 2. - 22., 56.)
                .pad(10.)
                .fill(HUD_SURFACE)
                .radius(12.),
        );
    }
    if hud_shown && floating_title {
        // It keeps the title band's own key: the window is dragged by what has it.
        let top_bar = video_title_bar(m, stage_w)
            .absolute(0.0, 0.0)
            .w(stage_w)
            .h(TITLE)
            .fill(HUD_SURFACE)
            .transition(Transition::fade())
            .on_pointer(hud_pointer);
        stage = stage.child(top_bar);
    }

    // One-shot 2.5 s auto-hide timer (armed only while playing with HUD awake and untouched).
    if m.should_auto_hide_hud() {
        stage = stage.child(
            el().key(format!("hud-rest/{}", m.hud_gen))
                .absolute(0.0, 0.0)
                .on_timeout(HUD_HIDE_DELAY, |m: &mut Media| m.hide_hud()),
        );
    }

    stage
}

fn video_title_bar(m: &Media, stage_w: f32) -> El<Media> {
    let track = m.queue.current_track();
    let title_str = track
        .map(|t| t.title.clone())
        .unwrap_or_else(|| "Media".into());
    let detail = if stage_w >= 620.0 {
        let mut bits = Vec::new();
        if m.queue.len() > 1 {
            bits.push(format!("{} of {}", m.queue.current + 1, m.queue.len()));
        }
        if let Some(t) = track {
            if let Some((w, h)) = t.dimensions {
                bits.push(format!("{w}×{h}"));
            }
            if t.hdr {
                bits.push("HDR".into());
            }
        }
        (!bits.is_empty()).then(|| bits.join(" · "))
    } else {
        None
    };

    if m.window.is_fullscreen() {
        let mut bar = row()
            .pad_x(12.0)
            .gap(8.0)
            .align(Align::Center)
            .child(
                parts::tool(Icon::ChevronLeft, "Back to start", Media::stop_to_start)
                    .key("back-start"),
            )
            .child(
                row()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(10.0)
                    .align(Align::Center)
                    .child(text(title_str).font(TextRole::Headline).color(token::LABEL))
                    .children(detail.map(|d| {
                        text(d)
                            .font(TextRole::Footnote)
                            .color(token::SECONDARY)
                            .min_w(0.0)
                    })),
            );
        bar = bar.child(parts::tool(
            app_icons::LEAVE_FULL_SCREEN,
            "Leave full screen (Esc)",
            Media::toggle_fullscreen,
        ));
        return bar;
    }

    let mut bar = TitleBar::new(title_str).leading(
        parts::tool(Icon::ChevronLeft, "Back to start", Media::stop_to_start).key("back-start"),
    );
    if let Some(d) = detail {
        bar = bar.detail(d);
    }
    bar = bar
        .trailing(parts::tool(
            Icon::Folder,
            "Open files… (Ctrl+O)",
            |m: &mut Media| m.pick_files(false),
        ))
        .trailing(parts::tool(
            icons::PIP,
            "Picture-in-picture (I)",
            Media::toggle_pip,
        ))
        .trailing(parts::chosen(
            parts::tool(icons::QUEUE, "Queue (Q)", Media::toggle_queue),
            m.show_queue,
        ))
        .trailing(parts::tool(
            app_icons::FULL_SCREEN,
            "Full screen (F)",
            Media::toggle_fullscreen,
        ));
    bar.build(m.window.is_maximized())
}

fn floating_controls(m: &Media, bar_w: f32) -> El<Media> {
    col()
        .pad_x(16.0)
        .pad_y(10.0)
        .gap(6.0)
        .child(seek_bar(m, (bar_w - 32.0).max(120.0)))
        .child(transport_row(m, bar_w - 32.0, true))
}

// ---- Music screen (calm editorial cover-art layout) ---------------------------------------

fn music_screen(m: &Media) -> El<Media> {
    let (win_w, win_h) = m.window.size();
    let queue_w = queue_width(win_w);
    let stage_w = if m.show_queue {
        (win_w - queue_w).max(320.0)
    } else {
        win_w
    };
    let stage_h = (win_h - TITLE).max(260.0);

    let mut title = TitleBar::new("Media").leading(
        parts::tool(Icon::ChevronLeft, "Back to start", Media::stop_to_start).key("back-start"),
    );
    if m.queue.len() > 1 {
        title = title.detail(format!("{} of {}", m.queue.current + 1, m.queue.len()));
    }
    title = title
        .trailing(crate::library::entry())
        .trailing(parts::tool(
            Icon::Folder,
            "Open files… (Ctrl+O)",
            |m: &mut Media| m.pick_files(false),
        ))
        .trailing(parts::tool(
            icons::PIP,
            "Mini player (I)",
            Media::toggle_pip,
        ))
        .trailing(parts::chosen(
            parts::tool(icons::QUEUE, "Queue (Q)", Media::toggle_queue),
            m.show_queue,
        ));

    if m.show_queue && win_w < 660. {
        return parts::page(&m.window, title, crate::panel::build(m, win_w));
    }
    if !m.music.lyrics.is_empty() && win_w >= 540. {
        title = title.trailing(parts::chosen(
            parts::tool(icons::CAPTIONS, "Lyrics (Y)", |m: &mut Media| {
                m.music.show_lyrics ^= true
            }),
            m.music.show_lyrics,
        ));
    }
    let body_content = music_body(m, stage_w, stage_h);
    let body = if m.show_queue {
        row()
            .w_full()
            .h_full()
            .child(body_content.grow(1.0).min_w(0.0).h_full())
            .child(crate::panel::build(m, queue_w))
    } else {
        body_content.w_full().h_full()
    };

    parts::page(&m.window, title, body)
}

fn music_body(m: &Media, stage_w: f32, stage_h: f32) -> El<Media> {
    let Some(track) = m.queue.current_track() else {
        return el();
    };
    let art_side = (stage_h - 250.0)
        .clamp(72.0, 320.0)
        .min(stage_w - 64.0)
        .max(64.0);
    let tinted = m.music.backdrop.is_some();
    let primary = if tinted {
        Paint::from(PURE_WHITE)
    } else {
        token::LABEL
    };
    let secondary = if tinted {
        Paint::from(PURE_WHITE.with_alpha(0.8))
    } else {
        token::SECONDARY
    };
    let controls_w = (stage_w - 64.0).clamp(260.0, 580.0);

    let artwork = match &track.cover {
        Some(img) => el()
            .key("cover-art")
            .size(art_side)
            .radius(16.0)
            .shadow()
            .child(
                el::image(img.clone())
                    .size(art_side)
                    .radius(16.0)
                    .role(Role::Image)
                    .label(format!("Cover art for {}", track.title)),
            ),
        None => row()
            .key("cover-placeholder")
            .size(art_side)
            .radius(16.0)
            .fill(token::WELL)
            .align(Align::Center)
            .justify(Justify::Center)
            .child(
                icon(Icon::Music)
                    .size((art_side * 0.28).clamp(36.0, 68.0))
                    .color(token::TERTIARY),
            ),
    };

    let sub = track.subtitle();
    let meta = col()
        .w_full()
        .max_w(controls_w)
        .align(Align::Center)
        .gap(4.0)
        .child(
            text(track.title.clone())
                .font(TextRole::Title2)
                .color(primary)
                .text_align(TextAlign::Center)
                .max_w(controls_w),
        )
        .children((!sub.is_empty()).then(|| {
            text(sub)
                .font(TextRole::Body)
                .color(secondary)
                .text_align(TextAlign::Center)
                .max_w(controls_w)
        }))
        .children(track.format_detail.as_ref().map(|fmt| {
            text(fmt.clone())
                .font(TextRole::Caption)
                .color(secondary)
                .text_align(TextAlign::Center)
                .pad_y(2.0)
        }));

    let mut controls = col()
        .w(controls_w)
        .gap(4.)
        .pad_x(14.)
        .pad_y(10.)
        .on_pointer(hud_pointer)
        .child(seek_bar(m, controls_w - 28.))
        .child(transport_row(m, controls_w - 28., false));
    if tinted {
        controls = controls.fill(HUD_SURFACE).radius(16.);
    }
    let mut stage = col()
        .key("music-stage")
        .on_pointer(stage_pointer)
        .align(Align::Center)
        .justify(Justify::Center)
        .clip()
        .pad_y(12.)
        .gap(if stage_h < 450. { 8. } else { 16. })
        .on_context_menu(|m: &mut Media, x, y| m.menu = Some(OpenMenu::StageContext(x, y)));
    if let Some(im) = &m.music.backdrop {
        stage = stage.child(el::image(im.clone()).absolute(0., 0.).w(stage_w).h(stage_h));
    }
    if m.music.show_lyrics && !m.music.lyrics.is_empty() {
        let timed = m.music.lyrics[0].0 >= 0.;
        let idx = m
            .music
            .lyrics
            .partition_point(|(t, _)| *t <= m.position)
            .saturating_sub(1);
        let line = |i: usize| {
            let (at, lyric) = &m.music.lyrics[i];
            let at = *at;
            let active = timed && i == idx;
            let t = text(lyric.clone())
                .font(if active {
                    TextRole::Title2
                } else {
                    TextRole::Headline
                })
                .text_align(TextAlign::Center)
                .color(if active { primary } else { secondary })
                .wrap(2)
                .w(controls_w);
            if timed {
                t.key(format!("line-{i}"))
                    .on_press(move |m: &mut Media| m.seek(at))
            } else {
                t
            }
        };
        if timed {
            let r = if art_side > 200. { 2 } else { 1 };
            stage = stage.child(
                col()
                    .w(controls_w)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .h(art_side)
                    .gap(14.)
                    .clip()
                    .children(
                        (idx.saturating_sub(r)..(idx + r + 1).min(m.music.lyrics.len())).map(line),
                    ),
            );
        } else {
            stage = stage.child(
                el::virtual_list("lyrics", m.music.lyrics.len(), 44., |range| {
                    range
                        .map(|i| row().h(44.).justify(Justify::Center).child(line(i)))
                        .collect()
                })
                .w(controls_w)
                .h(art_side),
            );
        }
    } else if stage_h >= 330. {
        stage = stage.child(artwork);
    }
    if m.store.prefs.sound.meter {
        let peaks = m
            .engine
            .as_ref()
            .map(|e| e.audio.lock().unwrap().peaks)
            .unwrap_or([0.; 12]);
        stage = stage.child(row().gap(4.).h(16.).align(Align::Center).children(
            peaks.into_iter().map(|v| {
                el().w(2.)
                    .h(2. + 14. * v.min(1.))
                    .radius(1.)
                    .fill(secondary)
                    .animate()
            }),
        ));
    }
    stage.child(meta).child(controls)
}

// ---- Picture-in-Picture compact view ------------------------------------------------------

fn pip_screen(m: &Media) -> El<Media> {
    let (w, h) = m.window.size();
    if !m.is_video_view() || m.store.mini.size != 1 {
        return crate::mini::view(m);
    }
    let mut stage = {
        if m.uses_live_underlay() {
            el::native("video").key("video-stage").clip()
        } else {
            let mut s = el().key("video-stage").clip().fill(PURE_BLACK);
            if let Some(frame) = &m.fixture_frame {
                let (fw, fh) = (frame.width as f32, frame.height as f32);
                let k = (w / fw).min(h / fh);
                let (dw, dh) = ((fw * k).round(), (fh * k).round());
                s = s.child(
                    el::image(frame.clone())
                        .absolute(((w - dw) / 2.0).round(), ((h - dh) / 2.0).round())
                        .w(dw)
                        .h(dh),
                );
            }
            s
        }
    };

    stage = stage
        .w_full()
        .h_full()
        .on_pointer(stage_pointer)
        .on_wheel(stage_wheel);

    if m.hud_visible() || !m.is_video_view() {
        let title_str = m
            .queue
            .current_track()
            .map(|t| t.title.clone())
            .unwrap_or_else(|| "Media".into());
        let top = row()
            .key("pip-top")
            .absolute(0.0, 0.0)
            .w(w)
            .h(38.0)
            .pad_x(10.0)
            .gap(6.0)
            .align(Align::Center)
            .fill(HUD_SURFACE)
            .on_pointer(hud_pointer)
            .child(
                crate::mini::drag().child(
                    text(title_str)
                        .font(TextRole::Footnote)
                        .color(token::LABEL)
                        .grow(1.0)
                        .min_w(0.0),
                ),
            )
            .child(crate::mini::resize())
            .child(
                parts::tool(icons::PIP, "Return to full window (Esc)", Media::toggle_pip)
                    .size(28.0),
            )
            .child(
                parts::tool(Icon::Close, "Close", |m: &mut Media| {
                    if m.may_close() {
                        m.window.close();
                    }
                })
                .key(parts::CLOSE)
                .size(28.0),
            );

        let bottom = row()
            .key("pip-controls")
            .absolute(10.0, (h - 46.0).max(40.0))
            .w((w - 20.0).max(160.0))
            .h(36.0)
            .pad_x(10.0)
            .gap(6.0)
            .align(Align::Center)
            .radius(10.0)
            .fill(HUD_SURFACE)
            .on_pointer(hud_pointer)
            .child(parts::enabled(
                parts::tool(Icon::Previous, "Previous (P)", Media::prev_track).size(28.0),
                m.queue.has_prev() || m.position > 3.0,
            ))
            .child(
                parts::tool(
                    if m.playing { Icon::Pause } else { Icon::Play },
                    if m.playing {
                        "Pause (Space)"
                    } else {
                        "Play (Space)"
                    },
                    Media::toggle_play,
                )
                .size(30.0)
                .radius(15.0)
                .fill(token::ACCENT)
                .color(token::ON_ACCENT),
            )
            .child(parts::enabled(
                parts::tool(Icon::Next, "Next (N)", |m: &mut Media| m.next_track(true)).size(28.0),
                m.queue.has_next(),
            ))
            .child(el().grow(1.0).min_w(0.0).child(seek_track_only(m)))
            .child(
                parts::tool(
                    volume_icon(m.volume, m.muted),
                    if m.muted { "Unmute (M)" } else { "Mute (M)" },
                    Media::toggle_mute,
                )
                .size(28.0),
            );

        stage = stage.child(top).child(bottom);
    }

    if m.should_auto_hide_hud() {
        stage = stage.child(
            el().key(format!("hud-rest/{}", m.hud_gen))
                .absolute(0.0, 0.0)
                .on_timeout(HUD_HIDE_DELAY, |m: &mut Media| m.hide_hud()),
        );
    }

    stage
}

// ---- Error screen -------------------------------------------------------------------------

fn error_screen(m: &Media) -> El<Media> {
    let title_str = m
        .queue
        .current_track()
        .map(|t| t.title.clone())
        .unwrap_or_else(|| "Media".into());
    let title = TitleBar::new(title_str)
        .leading(
            parts::tool(Icon::ChevronLeft, "Back to start", Media::stop_to_start).key("back-start"),
        )
        .trailing(parts::tool(
            Icon::Folder,
            "Open files… (Ctrl+O)",
            |m: &mut Media| m.pick_files(false),
        ))
        .trailing(parts::chosen(
            parts::tool(icons::QUEUE, "Queue (Q)", Media::toggle_queue),
            m.show_queue,
        ));

    let err = m.error.as_ref().unwrap();
    let mut actions = row().gap(8.0).child(
        Button::new("Open another file…")
            .key("error-open")
            .kind(ButtonKind::Filled)
            .icon(Icon::Folder)
            .on_press(|m: &mut Media| m.pick_files(false))
            .build(),
    );
    if m.queue.len() > 1 {
        actions = actions.child(
            Button::new("Next in queue")
                .key("error-next")
                .kind(ButtonKind::Gray)
                .on_press(|m: &mut Media| m.next_track(true))
                .build(),
        );
    }
    let body = parts::empty(
        Icon::Warning,
        err.title.clone(),
        err.detail.clone(),
        Some(actions),
    );
    parts::page(&m.window, title, body)
}

// ---- Shared seek bar & transport controls -------------------------------------------------

fn seek_bar(m: &Media, total_w: f32) -> El<Media> {
    let left_label = format_time(m.position);
    let right_label = if m.show_remaining && m.duration > 0.0 {
        format!("-{}", format_time((m.duration - m.position).max(0.0)))
    } else {
        format_time(m.duration)
    };
    let time_w = if m.duration >= 3600.0 { 56.0 } else { 44.0 };
    let track_w = (total_w - time_w * 2.0 - 20.0).max(80.0);

    let mut track_box = el()
        .key("seek-bar")
        .w(track_w)
        .h(26.0)
        .role(Role::Slider)
        .label("Playback position")
        .value(left_label.clone())
        .range(0.0, m.duration.max(1.0), 5.0, m.position)
        .cursor(Cursor::Hand)
        .on_step(|m: &mut Media, delta| m.seek_by(delta))
        .on_pointer(seek_pointer)
        .child(seek_track_visual(m, track_w));

    // Floating timestamp pill at pointer hover / scrub position.
    if let Some((frac, _)) = m.seek_hover
        && m.duration > 0.0
    {
        let t = frac * m.duration;
        let chapter = m.video.chapters.iter().rev().find(|(at, _)| *at <= t);
        let tip = chapter.map_or_else(
            || format_time(t),
            |(_, label)| format!("{}  ·  {}", format_time(t), label),
        );
        let pw = if m.has_video { track_w.min(176.) } else { 68. };
        let px = (frac as f32 * track_w - pw / 2.).clamp(0., (track_w - pw).max(0.));
        let mut card = col()
            .key("seek-preview")
            .w(pw)
            .pad(4.)
            .gap(3.)
            .fill(token::ELEVATED)
            .radius(9.)
            .shadow()
            .align(Align::Center);
        let mut height = 28.;
        if m.has_video
            && m.window.size().1 > 330.
            && let Some(img) = m.video.preview(t).or_else(|| m.fixture_frame.clone())
        {
            let h = (pw - 8.) * img.height as f32 / img.width.max(1) as f32;
            let k = (110. / h).min(1.);
            card = card.child(el::image(img).w((pw - 8.) * k).h(h * k).radius(6.));
            height += h * k + 3.;
        }
        track_box = track_box.child(
            card.absolute(px, -height - 10.)
                .child(text(tip).max_w(pw - 10.).font(TextRole::Footnote)),
        );
    }

    row()
        .w_full()
        .h(26.0)
        .gap(10.0)
        .align(Align::Center)
        .child(
            row().w(time_w).justify(Justify::End).child(
                text(left_label)
                    .font(TextRole::Footnote)
                    .color(token::SECONDARY),
            ),
        )
        .child(track_box)
        .child(
            row()
                .key("time-right")
                .w(time_w)
                .h(24.0)
                .radius(6.0)
                .align(Align::Center)
                .justify(Justify::Start)
                .role(Role::Button)
                .label("Toggle time remaining or total duration")
                .tooltip("Switch between time left and total duration")
                .on_press(|m: &mut Media| m.show_remaining = !m.show_remaining)
                .child(
                    text(right_label)
                        .font(TextRole::Footnote)
                        .color(token::SECONDARY),
                ),
        )
}

pub fn seek_track_only(m: &Media) -> El<Media> {
    let frac = if m.duration > 0.0 {
        (m.position / m.duration).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    row()
        .key("pip-seek")
        .w_full()
        .h(22.0)
        .align(Align::Center)
        .cursor(Cursor::Hand)
        .on_pointer(seek_pointer)
        .child(
            row()
                .w_full()
                .h(4.0)
                .radius(2.0)
                .fill(token::FILL)
                .child(
                    el().h(4.0)
                        .w(0.0)
                        .grow(frac)
                        .radius(2.0)
                        .fill(token::ACCENT),
                )
                .child(el().h(4.0).w(0.0).grow(1.0 - frac)),
        )
}

fn seek_track_visual(m: &Media, track_w: f32) -> El<Media> {
    let frac = if m.duration > 0.0 {
        (m.position / m.duration).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let active = m.seek_hover.is_some() || m.seeking;
    let bar_h = if active { 6.0 } else { 4.0 };
    let bar_y = (26.0 - bar_h) / 2.0;
    let fill_w = (frac * track_w).round();

    let mut vis = el().w(track_w).h(26.0).child(
        el().absolute(0.0, bar_y)
            .w(track_w)
            .h(bar_h)
            .radius(bar_h / 2.0)
            .fill(token::FILL),
    );

    if let Some((hover_frac, _)) = m.seek_hover {
        let hw = (hover_frac as f32 * track_w).round();
        vis = vis.child(
            el().absolute(0.0, bar_y)
                .w(hw)
                .h(bar_h)
                .radius(bar_h / 2.0)
                .fill(parts::HOVER),
        );
    }

    vis = vis.child(
        el().absolute(0.0, bar_y)
            .w(fill_w)
            .h(bar_h)
            .radius(bar_h / 2.0)
            .fill(token::ACCENT),
    );

    if m.duration > 0. {
        for (t, _) in m
            .video
            .chapters
            .iter()
            .filter(|(t, _)| *t > 0. && *t < m.duration)
        {
            vis = vis.child(
                el().absolute((*t / m.duration) as f32 * track_w, bar_y)
                    .w(2.)
                    .h(bar_h)
                    .fill(token::ELEVATED),
            );
        }
        for t in [m.video.a, m.video.b].into_iter().flatten() {
            vis = vis.child(
                el().absolute((t / m.duration) as f32 * track_w, 5.)
                    .w(2.)
                    .h(16.)
                    .fill(token::LABEL),
            );
        }
    }
    let knob = if active { 14.0 } else { 10.0 };
    let kx = (fill_w - knob / 2.0).clamp(0.0, (track_w - knob).max(0.0));
    vis.child(
        el().absolute(kx, (26.0 - knob) / 2.0)
            .size(knob)
            .radius(knob / 2.0)
            .fill(token::KNOB)
            .shadow(),
    )
}

fn transport_row(m: &Media, avail_w: f32, is_video: bool) -> El<Media> {
    let compact = avail_w < 540.0;
    let show_vol_slider = avail_w >= 430.0;
    let vol_slider_w = if compact { 60.0 } else { 88.0 };

    // Left: Mute + Volume slider.
    let mut left = row().w(0.0).grow(1.0).align(Align::Center).gap(6.0).child(
        parts::tool(
            volume_icon(m.volume, m.muted),
            if m.muted { "Unmute (M)" } else { "Mute (M)" },
            Media::toggle_mute,
        )
        .key("mute"),
    );
    if show_vol_slider {
        left = left.child(volume_slider(m, vol_slider_w));
    }

    // Center: Shuffle, Previous, Play/Pause, Next, Repeat.
    let play_glyph = if m.ended {
        icons::REPLAY
    } else if m.playing {
        Icon::Pause
    } else {
        Icon::Play
    };
    let play_label = if m.ended {
        "Replay (Space)"
    } else if m.playing {
        "Pause (Space)"
    } else {
        "Play (Space)"
    };
    let play_btn = row()
        .key("play-pause")
        .size(40.0)
        .radius(20.0)
        .fill(token::ACCENT)
        .color(token::ON_ACCENT)
        .cascade_ink()
        .align(Align::Center)
        .justify(Justify::Center)
        .role(Role::Button)
        .label(play_label)
        .tooltip(play_label)
        .on_press(Media::toggle_play)
        .child(icon(play_glyph).size(19.0));

    let repeat_glyph = if m.queue.repeat == RepeatMode::One {
        icons::REPEAT_ONE
    } else {
        Icon::Repeat
    };

    let mut center = row()
        .align(Align::Center)
        .gap(if compact { 2.0 } else { 6.0 });
    if !compact {
        center = center.child(parts::chosen(
            parts::tool(Icon::Shuffle, "Shuffle", |m: &mut Media| {
                m.queue.toggle_shuffle();
            })
            .key("shuffle"),
            m.queue.shuffle,
        ));
    }
    center = center
        .child(parts::enabled(
            parts::tool(Icon::Previous, "Previous (P)", Media::prev_track).key("prev"),
            m.queue.has_prev() || m.position > 3.0,
        ))
        .child(play_btn)
        .child(parts::enabled(
            parts::tool(Icon::Next, "Next (N)", |m: &mut Media| m.next_track(true)).key("next"),
            m.queue.has_next(),
        ));
    if !compact {
        center = center.child(parts::chosen(
            parts::tool(repeat_glyph, m.queue.repeat.tooltip(), |m: &mut Media| {
                m.queue.cycle_repeat();
            })
            .key("repeat"),
            m.queue.repeat != RepeatMode::Off,
        ));
    }

    // Right: Speed, Subtitles (video), Audio tracks (when >1).
    let speed_btn = row()
        .key("speed-btn")
        .h(32.0)
        .pad_x(8.0)
        .radius(8.0)
        .align(Align::Center)
        .justify(Justify::Center)
        .role(Role::Button)
        .label(format!("Playback speed {}", format_speed(m.speed)))
        .tooltip("Playback speed ([ and ])")
        .color(if (m.speed - 1.0).abs() > 0.05 {
            token::ACCENT
        } else {
            token::LABEL
        })
        .cascade_ink()
        .on_press(|m: &mut Media| {
            m.menu = match m.menu {
                Some(OpenMenu::Speed) => None,
                _ => Some(OpenMenu::Speed),
            };
        })
        .child(text(format_speed(m.speed)).font(TextRole::Callout));

    let speed_btn = if (m.speed - 1.0).abs() > 0.05 {
        speed_btn.fill(parts::CHOSEN)
    } else {
        speed_btn
    };

    let mut right = row()
        .w(0.0)
        .grow(1.0)
        .justify(Justify::End)
        .align(Align::Center)
        .gap(4.0)
        .child(speed_btn);

    if is_video {
        right = right.child(parts::chosen(
            parts::tool(icons::CAPTIONS, "Subtitles (C)", |m: &mut Media| {
                m.menu = match m.menu {
                    Some(OpenMenu::Subtitles) => None,
                    _ => Some(OpenMenu::Subtitles),
                };
            })
            .key("subtitles-btn"),
            m.active_subtitle.is_some(),
        ));
    }

    if m.audio_tracks.len() > 1 {
        right = right.child(
            parts::tool(icons::AUDIO_TRACK, "Audio track (V)", |m: &mut Media| {
                m.menu = match m.menu {
                    Some(OpenMenu::AudioTracks) => None,
                    _ => Some(OpenMenu::AudioTracks),
                };
            })
            .key("audio-tracks-btn"),
        );
    }

    row()
        .w_full()
        .h(42.0)
        .align(Align::Center)
        .gap(8.0)
        .child(left)
        .child(center)
        .child(right)
}

fn volume_slider(m: &Media, width: f32) -> El<Media> {
    let level = if m.muted { 0.0 } else { m.volume };
    let fill_w = (level * width).round();
    el().key("volume-slider")
        .w(width)
        .h(26.0)
        .role(Role::Slider)
        .label(format!("Volume {:.0}%", level * 100.0))
        .range(0.0, 1.0, 0.05, f64::from(level))
        .cursor(Cursor::Hand)
        .on_step(|m: &mut Media, delta| m.step_volume(delta as f32))
        .on_drag(|m: &mut Media, x, _| m.set_volume(x))
        .child(
            el().absolute(0.0, 11.0)
                .w(width)
                .h(4.0)
                .radius(2.0)
                .fill(token::FILL),
        )
        .child(
            el().absolute(0.0, 11.0)
                .w(fill_w)
                .h(4.0)
                .radius(2.0)
                .fill(token::ACCENT),
        )
        .child(
            el().absolute((fill_w - 6.0).clamp(0.0, (width - 12.0).max(0.0)), 7.0)
                .size(12.0)
                .radius(6.0)
                .fill(token::KNOB),
        )
}

fn volume_icon(volume: f32, muted: bool) -> Icon {
    if muted || volume <= 0.005 {
        Icon::Mute
    } else if volume < 0.34 {
        Icon::Volume(0)
    } else if volume < 0.68 {
        Icon::Volume(1)
    } else {
        Icon::Volume(2)
    }
}

// ---- Queue side panel (virtual rows, drag reorder, remove) --------------------------------

fn queue_width(win_w: f32) -> f32 {
    if win_w < 900.0 {
        QUEUE_NARROW
    } else {
        QUEUE_WIDE
    }
}

pub fn queue_panel(m: &Media, width: f32) -> El<Media> {
    let header = row()
        .w_full()
        .h(TITLE)
        .pad_x(14.0)
        .gap(8.0)
        .align(Align::Center)
        // The panel's tab already says "Queue"; the small player has no tabs.
        .children(m.pip.then(|| {
            text("Queue")
                .font(TextRole::Headline)
                .color(token::LABEL)
                .role(Role::Heading)
                .label("Queue")
        }))
        .child(
            text(match m.queue.len() {
                1 => "1 item".to_owned(),
                n => format!("{n} items"),
            })
            .font(TextRole::Footnote)
            .color(token::SECONDARY)
            .grow(1.0),
        )
        .child(parts::tool(Icon::Folder, "Save queue as playlist", Media::save_playlist).size(30.))
        .child(
            parts::tool(Icon::Add, "Add files to queue", |m: &mut Media| {
                m.pick_files(true);
            })
            .size(30.0),
        )
        .children((m.queue.len() > 1).then(|| {
            parts::tool(
                Icon::Delete,
                "Keep only current item",
                Media::clear_queue_others,
            )
            .size(30.0)
        }))
        .children(
            (!m.pip).then(|| {
                parts::tool(Icon::Close, "Close queue (Q)", Media::toggle_queue).size(30.0)
            }),
        );

    let list = el::virtual_list("queue-list", m.queue.len(), QUEUE_ROW_H, |range| {
        range.map(|idx| queue_row(m, idx)).collect()
    })
    .w_full()
    .h(0.0)
    .grow(1.0)
    .pad_x(8.0)
    .pad_y(4.0);

    col()
        .key("queue-panel")
        .w(width)
        .h_full()
        .on_drop_files(|m: &mut Media, paths| m.open_paths(paths.to_vec(), true))
        .dropping(|e| e.border(2.0, token::ACCENT))
        .child(header)
        .child(list)
}

fn queue_content(m: &Media, index: usize) -> El<Media> {
    let track = &m.queue.items[index];
    let current = index == m.queue.current;
    let sub = track.subtitle();
    let dur = track.duration.filter(|&d| d > 0.0).map(format_time);

    let glyph = if current {
        if m.playing { Icon::Play } else { Icon::Pause }
    } else if track.kind == Kind::Video {
        Icon::Video
    } else {
        Icon::Music
    };

    row()
        .h(QUEUE_ROW_H - 4.)
        .pad_x(8.)
        .gap(8.)
        .align(Align::Center)
        .radius(8.)
        .child(
            icon(Icon::Grip)
                .size(14.0)
                .color(token::TERTIARY)
                .cursor(Cursor::Grab),
        )
        .child(icon(glyph).size(15.0).color(if current {
            token::ACCENT
        } else {
            token::SECONDARY
        }))
        .child(
            col()
                .w(0.0)
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(track.title.clone())
                        .font(if current {
                            TextRole::Headline
                        } else {
                            TextRole::Body
                        })
                        .color(token::LABEL)
                        .w_full()
                        .min_w(0.0),
                )
                .children((!sub.is_empty()).then(|| {
                    text(sub)
                        .font(TextRole::Caption)
                        .color(token::SECONDARY)
                        .w_full()
                        .min_w(0.0)
                })),
        )
        .children(dur.map(|d| text(d).font(TextRole::Caption).color(token::TERTIARY)))
}

// Paint last, above even those neighbours that occur later in the virtual list.
// The original row keeps pointer capture and its place in the scroll extent.
fn floating_row(m: &Media) -> Option<El<Media>> {
    let d = m
        .queue_drag
        .filter(|d| d.active && d.from < m.queue.len())?;
    let (left, top, width) = d.bounds;
    Some(
        queue_content(m, d.from)
            .key("moving-item")
            .child(el().size(26.))
            .w(width)
            .absolute(left, top + d.dy)
            .fill(token::ELEVATED)
            .shadow()
            .instant(),
    )
}

fn queue_row(m: &Media, index: usize) -> El<Media> {
    let track = &m.queue.items[index];
    let current = index == m.queue.current;
    let dragging = m.queue_drag.filter(|d| d.active);
    let is_dragged = dragging.is_some_and(|d| d.from == index);

    let mut item = queue_content(m, index)
        .key(format!("queue-row/{index}"))
        .w_full()
        .role(Role::ListItem)
        .label(track.title.clone())
        .selected(current)
        .focusable()
        .on_key(move |m: &mut Media, k, tx| {
            use el::{Handled, KeyCode};
            let target = match k {
                KeyCode::ENTER => {
                    m.play_index(index);
                    return Handled::Yes;
                }
                KeyCode::UP if tx.modifiers().alt => index.saturating_sub(1),
                KeyCode::DOWN if tx.modifiers().alt => {
                    (index + 1).min(m.queue.len().saturating_sub(1))
                }
                KeyCode::DELETE => {
                    m.remove_queue_item(index);
                    return Handled::Yes;
                }
                _ => return Handled::No,
            };
            m.move_queue_item(index, target);
            tx.focus(format!("queue-row/{target}"));
            Handled::Yes
        })
        .on_drop_files(move |m: &mut Media, paths| m.load_paths(paths.to_vec(), Some(index)))
        .dropping(|e| {
            e.fill(parts::CHOSEN)
                .edges(token::ACCENT, Rgba::TRANSPARENT)
        })
        .cursor(if dragging.is_some() {
            Cursor::Grabbing
        } else {
            Cursor::Arrow
        })
        .on_pointer(move |m: &mut Media, e: &PointerEvent, tx: &mut Tx| {
            queue_row_pointer(m, index, e, tx)
        })
        .on_context_menu(move |m: &mut Media, x, y| {
            m.menu = Some(OpenMenu::QueueItem(index, x, y));
        })
        .child(
            parts::tool(Icon::Close, "Remove from queue", move |m: &mut Media| {
                m.remove_queue_item(index);
            })
            .key(format!("queue-remove/{index}"))
            .size(26.0)
            .opacity(0.6)
            .hovered(|e| e.opacity(1.0).fill(token::FILL)),
        );

    if current {
        item = item.fill(parts::CHOSEN);
    } else if dragging.is_none() {
        item = item.hovered(|e| e.fill(parts::HOVER));
    }

    if is_dragged {
        item = item.opacity(0.).instant();
    } else {
        let shift = match dragging {
            Some(d) if d.from < index && index <= d.over => -QUEUE_ROW_H,
            Some(d) if d.from > index && index >= d.over => QUEUE_ROW_H,
            _ => 0.,
        };
        item = item.translate(0., shift).motion(token::MOTION_INTERACTIVE);
    }
    col()
        .w_full()
        .h(QUEUE_ROW_H)
        .justify(Justify::Center)
        .child(item)
}

// ---- Pointer & wheel handlers -------------------------------------------------------------

fn stage_pointer(m: &mut Media, e: &PointerEvent, _tx: &mut Tx) -> bool {
    match e.phase {
        PointerPhase::Hover => {
            let old = m.hud_visible();
            let hover = m.seek_hover.take().is_some();
            m.video.cancel();
            let near = if m.pip {
                e.local.y < 48. || e.local.y > e.size.1 - 62.
            } else {
                e.local.y < 68. || e.local.y > e.size.1 - 134.
            };
            m.hud_hovered = near;
            if m.is_video_view() {
                m.hud_awake = near;
                if old != m.hud_visible() {
                    m.sync_time_gate();
                }
            }
            hover || old != m.hud_visible()
        }
        PointerPhase::Down if e.clicks == 2 => {
            if m.is_video_view() {
                m.toggle_fullscreen();
                return true;
            }
            false
        }
        PointerPhase::Down if e.clicks == 1 => {
            m.hud_focused = false;
            if m.menu.is_some() {
                m.menu = None;
                return true;
            }
            m.wake_hud();
            true
        }
        _ => false,
    }
}

fn hud_pointer(m: &mut Media, e: &PointerEvent, _tx: &mut Tx) -> bool {
    if e.phase == PointerPhase::Hover {
        let was = m.seek_hover.take().is_none() && m.hud_hovered;
        m.video.cancel();
        m.hud_hovered = true;
        m.hud_awake = true;
        return !was;
    }
    false
}

fn stage_wheel(m: &mut Media, w: &WheelEvent, _tx: &mut Tx) -> bool {
    if m.queue.is_empty() {
        return false;
    }
    let notches = (w.delta / 120.0).clamp(-3.0, 3.0);
    if notches.abs() > 0.01 {
        m.step_volume(notches * 0.05);
        return true;
    }
    false
}

fn seek_pointer(m: &mut Media, e: &PointerEvent, tx: &mut Tx) -> bool {
    let w = e.size.0.max(1.0);
    let frac = (e.local.x / w).clamp(0.0, 1.0) as f64;
    if m.has_video
        && !m.fixture_mode
        && !m.pip
        && m.duration > 0.
        && let Some(t) = m.queue.current_track()
    {
        m.video.request(
            t.path.clone(),
            m.engine_gen,
            frac * m.duration,
            m.handle.clone(),
        );
    }
    match e.phase {
        PointerPhase::Hover => {
            m.hud_hovered = true;
            m.seek_hover = Some((frac, e.local.x));
            true
        }
        PointerPhase::Down | PointerPhase::Move => {
            tx.instant();
            m.hud_hovered = true;
            m.seeking = true;
            m.seek_hover = Some((frac, e.local.x));
            if m.duration > 0.0 {
                m.seek(frac * m.duration);
            }
            true
        }
        PointerPhase::Up | PointerPhase::Cancel => {
            m.seeking = false;
            m.seek_hover = None;
            m.video.cancel();
            if m.duration > 0.0 && e.phase == PointerPhase::Up {
                m.seek(frac * m.duration);
            }
            true
        }
    }
}

fn queue_row_pointer(m: &mut Media, index: usize, e: &PointerEvent, _tx: &mut Tx) -> bool {
    match e.phase {
        PointerPhase::Down => {
            m.queue_drag = Some(QueueDrag {
                from: index,
                over: index,
                start_y: e.at.y,
                bounds: (e.at.x - e.local.x, e.at.y - e.local.y, e.size.0),
                dy: 0.,
                active: false,
            });
            false
        }
        PointerPhase::Move => {
            let Some(mut drag) = m.queue_drag else {
                return false;
            };
            let dy = e.at.y - drag.start_y;
            if !drag.active && dy.abs() < 6.0 {
                return false;
            }
            drag.dy = dy;
            drag.active = true;
            let shift = (dy / QUEUE_ROW_H).round() as isize;
            let last = m.queue.len().saturating_sub(1) as isize;
            drag.over = (drag.from as isize + shift).clamp(0, last) as usize;
            let changed = m.queue_drag.is_none_or(|old| !old.active || old.dy != dy);
            m.queue_drag = Some(drag);
            changed
        }
        PointerPhase::Up => {
            let Some(drag) = m.queue_drag.take() else {
                return false;
            };
            if drag.active {
                if drag.from != drag.over {
                    m.move_queue_item(drag.from, drag.over);
                }
            } else {
                m.play_index(index);
            }
            true
        }
        PointerPhase::Cancel => m.queue_drag.take().is_some(),
        PointerPhase::Hover => false,
    }
}

// ---- Menus & toasts -----------------------------------------------------------------------

fn active_menu(m: &Media) -> Option<el::Overlay<Media>> {
    let menu = m.menu.as_ref()?;
    Some(match *menu {
        OpenMenu::Speed => {
            let mut build = Menu::new().section("Playback speed");
            for &s in SPEEDS {
                let selected = (m.speed - s).abs() < 0.05;
                let label = if (s - 1.0).abs() < 0.05 {
                    "Normal (1×)".into()
                } else {
                    format_speed(s)
                };
                build = build.item(
                    MenuItem::new(label)
                        .radio(selected)
                        .on_press(move |m: &mut Media| m.set_speed(s)),
                );
            }
            build
                .on_dismiss(|m| m.menu = None)
                .overlay()
                .anchor("speed-btn")
                .side(Side::Top)
        }
        OpenMenu::Subtitles => {
            let mut build = Menu::new().section("Subtitles").item(
                MenuItem::new("Off")
                    .radio(m.active_subtitle.is_none())
                    .on_press(|m: &mut Media| m.select_subtitle(None)),
            );
            for (i, sub) in m.subtitles.iter().enumerate() {
                build = build.item(
                    MenuItem::new(sub.label.clone())
                        .radio(m.active_subtitle == Some(i))
                        .on_press(move |m: &mut Media| m.select_subtitle(Some(i))),
                );
            }
            build = build
                .separator()
                .item(MenuItem::new("Subtitle settings").on_press(|m: &mut Media| m.show_tab(1)))
                .item(
                    MenuItem::new("Load subtitle file…")
                        .icon(Icon::Folder)
                        .on_press(Media::pick_subtitle),
                );
            build
                .on_dismiss(|m| m.menu = None)
                .overlay()
                .anchor("subtitles-btn")
                .side(Side::Top)
        }
        OpenMenu::AudioTracks => {
            let mut build = Menu::new().section("Audio track");
            for track in &m.audio_tracks {
                let idx = track.stream_index;
                build = build.item(
                    MenuItem::new(track.label.clone())
                        .radio(track.selected)
                        .on_press(move |m: &mut Media| m.select_audio_track(idx)),
                );
            }
            build
                .on_dismiss(|m| m.menu = None)
                .overlay()
                .anchor("audio-tracks-btn")
                .side(Side::Top)
        }
        OpenMenu::Song(id, at) => {
            let menu = Menu::new()
                .item(
                    MenuItem::new("Play next")
                        .icon(Icon::Next)
                        .on_press(move |m: &mut Media| m.enqueue(id, true)),
                )
                .item(
                    MenuItem::new("Add to the end of the queue")
                        .icon(Icon::Add)
                        .on_press(move |m: &mut Media| m.enqueue(id, false)),
                )
                .on_dismiss(|m| m.menu = None)
                .overlay();
            match at {
                Some((x, y)) => menu.at(x, y),
                None => menu.anchor(format!("song-more/{id}")),
            }
        }
        OpenMenu::StageContext(x, y) => {
            let path = m.queue.current_track().map(|t| t.path.clone());
            let mut build = Menu::new()
                .item(
                    MenuItem::new(if m.playing { "Pause" } else { "Play" })
                        .icon(if m.playing { Icon::Pause } else { Icon::Play })
                        .shortcut("Space")
                        .on_press(Media::toggle_play),
                )
                .item(
                    MenuItem::new("Previous")
                        .icon(Icon::Previous)
                        .shortcut("P")
                        .disabled(!m.queue.has_prev() && m.position <= 3.0)
                        .on_press(Media::prev_track),
                )
                .item(
                    MenuItem::new("Next")
                        .icon(Icon::Next)
                        .shortcut("N")
                        .disabled(!m.queue.has_next())
                        .on_press(|m: &mut Media| m.next_track(true)),
                )
                .separator();
            if m.is_video_view() {
                build = build
                    .item(
                        MenuItem::new("Save frame")
                            .shortcut("S")
                            .on_press(Media::capture),
                    )
                    .item(
                        MenuItem::new(if m.video.b.is_some() {
                            "Stop repeating"
                        } else if m.video.a.is_some() {
                            "Set repeat end"
                        } else {
                            "Set repeat start"
                        })
                        .shortcut("L")
                        .on_press(Media::mark),
                    )
                    .item(
                        MenuItem::new(if m.window.is_fullscreen() {
                            "Leave full screen"
                        } else {
                            "Full screen"
                        })
                        .icon(app_icons::FULL_SCREEN)
                        .shortcut("F")
                        .on_press(Media::toggle_fullscreen),
                    )
                    .item(
                        MenuItem::new("Load subtitle file…")
                            .icon(icons::CAPTIONS)
                            .on_press(Media::pick_subtitle),
                    );
            }
            build = build
                .item(
                    MenuItem::new(if m.pip {
                        "Exit picture-in-picture"
                    } else {
                        "Picture-in-picture"
                    })
                    .icon(icons::PIP)
                    .shortcut("I")
                    .on_press(Media::toggle_pip),
                )
                .item(
                    MenuItem::new(if m.show_queue {
                        "Hide queue"
                    } else {
                        "Show queue"
                    })
                    .icon(icons::QUEUE)
                    .shortcut("Q")
                    .on_press(Media::toggle_queue),
                )
                .separator()
                .item(
                    MenuItem::new("Keyboard shortcuts")
                        .shortcut("?")
                        .on_press(|m: &mut Media| m.shortcuts = true),
                )
                .item(
                    MenuItem::new("Open files…")
                        .icon(Icon::Folder)
                        .shortcut("Ctrl+O")
                        .on_press(|m: &mut Media| m.pick_files(false)),
                );
            if let Some(path) = path {
                build = build.item(
                    MenuItem::new("Show in folder")
                        .icon(Icon::External)
                        .on_press(move |m: &mut Media| m.reveal(path.clone())),
                );
            }
            build.on_dismiss(|m| m.menu = None).overlay().at(x, y)
        }
        OpenMenu::QueueItem(index, x, y) => {
            let path = m.queue.items.get(index).map(|t| t.path.clone());
            let len = m.queue.len();
            let mut build = Menu::new()
                .item(
                    MenuItem::new("Play")
                        .icon(Icon::Play)
                        .on_press(move |m: &mut Media| m.play_index(index)),
                )
                .item(
                    MenuItem::new("Move up")
                        .icon(Icon::ArrowUp)
                        .disabled(index == 0)
                        .on_press(move |m: &mut Media| {
                            if index > 0 {
                                m.move_queue_item(index, index - 1);
                            }
                        }),
                )
                .item(
                    MenuItem::new("Move down")
                        .icon(Icon::ArrowDown)
                        .disabled(index + 1 >= len)
                        .on_press(move |m: &mut Media| m.move_queue_item(index, index + 1)),
                )
                .separator();
            if let Some(path) = path {
                build = build.item(
                    MenuItem::new("Show in folder")
                        .icon(Icon::Folder)
                        .on_press(move |m: &mut Media| m.reveal(path.clone())),
                );
            }
            build = build.item(
                MenuItem::new("Remove from queue")
                    .icon(Icon::Delete)
                    .on_press(move |m: &mut Media| m.remove_queue_item(index)),
            );
            build.on_dismiss(|m| m.menu = None).overlay().at(x, y)
        }
        OpenMenu::RecentItem(index, x, y) => {
            let path = m.store.recent.get(index).map(|r| r.path.clone());
            let mut build = Menu::new().item(
                MenuItem::new("Play")
                    .icon(Icon::Play)
                    .on_press(move |m: &mut Media| m.open_recent(index)),
            );
            if let Some(path) = path {
                let del_path = path.clone();
                build = build
                    .item(
                        MenuItem::new("Show in folder")
                            .icon(Icon::Folder)
                            .on_press(move |m: &mut Media| m.reveal(path.clone())),
                    )
                    .separator()
                    .item(
                        MenuItem::new("Remove from recent")
                            .icon(Icon::Delete)
                            .on_press(move |m: &mut Media| {
                                m.store.remove_recent(&del_path);
                                if !m.fixture_mode {
                                    m.save_settings();
                                }
                            }),
                    );
            }
            build.on_dismiss(|m| m.menu = None).overlay().at(x, y)
        }
    })
}

fn toasts(m: &Media) -> Toaster<Media> {
    m.notes.iter().fold(Toaster::new(), |stack, note| {
        let id = note.id;
        stack.child(
            Toast::new(format!("toast/{id}"), note.text.clone())
                .icon(note.icon)
                .timeout(Duration::from_secs(3), move |m: &mut Media| {
                    m.dismiss_toast(id);
                }),
        )
    })
}

fn shortcuts(m: &Media) -> El<Media> {
    let mut list = col().scroll(el::Axis::Vertical).h(0.).grow(1.);
    for (action, keys) in [
        ("Open files · Music library", "Ctrl+O · Ctrl+L"),
        ("Play or pause", "Space"),
        ("Temporary 2×", "Hold Space / →"),
        ("Skip 5 · 10 · 30 seconds", "← → · Shift · Ctrl"),
        ("Jump by tenths", "0 – 9"),
        ("Volume · Mute", "↑ ↓ · M"),
        ("Previous · Next", "P · N"),
        ("Playback speed · Reset", "[ ] · Backspace"),
        ("Step a frame", ", ."),
        ("Loop start · End · Clear", "L"),
        ("Subtitles · Audio track", "C · V"),
        ("Subtitles earlier · Later", "G · H"),
        ("Lyrics", "Y"),
        ("Rotate · Aspect · Fill", "R · A · Z"),
        ("Save frame", "S"),
        ("Full screen", "F / F11"),
        ("Side panel", "Q"),
        ("Move queue item", "Alt+↑ ↓"),
        ("Play · Remove item", "Enter · Delete"),
        ("Small player · Size", "I · Shift+I"),
        ("Next screen corner", "D"),
        ("Close · Shortcuts", "Esc · ?"),
    ] {
        list = list.child(
            row()
                .h(29.)
                .gap(8.)
                .align(Align::Center)
                .child(text(action).grow(1.).min_w(0.))
                .child(text(keys).font(TextRole::Callout).color(token::SECONDARY)),
        );
    }
    col()
        .w((m.window.size().0 - 24.).min(438.))
        .h((m.window.size().1 - 32.).min(688.))
        .fill(token::ELEVATED)
        .radius(16.)
        .pad(18.)
        .gap(10.)
        .child(
            row()
                .align(Align::Center)
                .child(text("Keyboard shortcuts").font(TextRole::Title2).grow(1.))
                .child(parts::tool(Icon::Close, "Close (Esc)", |m: &mut Media| {
                    m.shortcuts = false
                })),
        )
        .child(list)
}

/// A deterministic local benchmark, including stillkit event dispatch, layout, springs and paint.
pub fn measure_queue(handle: glaze_app::Handle<crate::app::Message>) -> anyhow::Result<()> {
    use std::time::Instant;
    let model = Media::new(&["--fixture".into(), "queue-5000".into()], handle)?;
    let mut rt = el::Runtime::new(
        model,
        |m| {
            el().w_full()
                .h_full()
                .child(queue_panel(m, 350.))
                .children(floating_row(m))
        },
        glaze_app::look::load(None),
        (350, 680),
        1.,
    )?;
    let dt = Duration::from_millis(16);
    rt.frame(dt);
    let r = rt
        .find("queue-row/0")
        .ok_or_else(|| anyhow::anyhow!("Missing queue origin"))?;
    let y = r.top + 20.;
    rt.pointer_down(90., y);
    rt.frame(dt);
    let mut samples = vec![];
    for i in 0..240 {
        let dy = if i < 120 { i } else { 240 - i };
        let start = Instant::now();
        rt.pointer_move(90., y + dy as f32 * 3. + 12.);
        rt.frame(dt);
        samples.push(start.elapsed());
    }
    anyhow::ensure!(
        rt.state().queue_drag.is_some_and(|d| d.active),
        "Drag did not start"
    );
    rt.pointer_move(90., y + 162.);
    rt.frame(dt);
    rt.pointer_up(90., y + 162.);
    rt.frame(dt);
    anyhow::ensure!(
        rt.state().queue.items[3].title == "First Light",
        "Reorder did not land"
    );
    samples.sort();
    eprintln!(
        "5,000 rows · 240 pointer moves + frames · median {:?} · p95 {:?} · max {:?}",
        samples[120], samples[227], samples[239]
    );
    Ok(())
}
