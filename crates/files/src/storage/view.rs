use super::*;
use Action::*;
pub const KINDS: [&str; 9] = [
    "Pictures", "Video", "Music", "Docs", "Code", "Archives", "Apps", "System", "Other",
];
const AGES: [&str; 5] = ["This week", "Month", "Year", "Over a year", "Unknown"];

/// A kind or an age keeps its color whatever the theme's own is: mixed from an orange one, half
/// of them were the same brown. Those the sidebar shows too have the color they have there.
fn tint(f: &Frame<'_>, k: usize, age: bool) -> Rgba {
    const PURPLE: ([u8; 3], [u8; 3]) = ([197, 160, 255], [120, 64, 193]);
    const PINK: ([u8; 3], [u8; 3]) = ([255, 128, 158], [196, 42, 88]);
    const ORANGE: ([u8; 3], [u8; 3]) = ([255, 163, 92], [190, 88, 0]);
    const BLUE: ([u8; 3], [u8; 3]) = ([104, 178, 255], [22, 107, 195]);
    const TEAL: ([u8; 3], [u8; 3]) = ([72, 214, 208], [0, 122, 128]);
    const YELLOW: ([u8; 3], [u8; 3]) = ([250, 214, 92], [150, 112, 0]);
    const GREEN: ([u8; 3], [u8; 3]) = ([124, 216, 122], [38, 132, 52]);
    let (dark, light) = match (age, k) {
        (false, 0) => PURPLE,
        (false, 1) => PINK,
        (false, 2) => ORANGE,
        (false, 3) => BLUE,
        (false, 4) => TEAL,
        (false, 5) => YELLOW,
        (false, 6) => GREEN,
        (false, 7) => return f.theme.color.secondary,
        (true, 0) => GREEN,
        (true, 1) => TEAL,
        (true, 2) => YELLOW,
        (true, 3) => PINK,
        _ => return f.theme.color.tertiary,
    };
    Rgba::rgb8(if f.theme.dark() { dark } else { light }, 1.)
}
fn date(h: &Hit) -> String {
    if h.modified == 0 {
        return "Date unknown".into();
    }
    let time = glaze_app::when::local(
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(h.modified.into()),
    );
    glaze_app::when::date(&time)
}
fn id(actions: &mut Vec<Action>, a: Action) -> u32 {
    let i = actions.len();
    actions.push(a);
    BASE + i as u32
}
fn button(
    f: &mut Frame<'_>,
    actions: &mut Vec<Action>,
    r: Rect,
    a: Action,
    title: &str,
    style: ButtonKind,
) {
    f.button(id(actions, a), r, title, None, style, true);
}
fn text(f: &mut Frame<'_>, r: Rect, t: &str, role: TextRole, c: Rgba) {
    f.text_in(r, t, role, c, Align::Start);
}

pub fn draw(
    f: &mut Frame<'_>,
    st: &mut Storage,
    scroll: &Scroll,
    area: Rect,
    nav: Rect,
    status: Rect,
    bounds: Rect,
    error: Option<&str>,
) {
    let s = f.s;
    let px = |n: f32| (n * s).round();
    let c = f.theme.color;
    let narrow = bounds.width() < px(915.);
    let mut actions = Vec::new();
    st.boxes.clear();
    st.area = Rect::default();
    let mut inner = area.inset(Insets::xy(px(18.), px(12.)));
    if st.review || st.explanation.is_some() {
        f.list.hits.clear();
        let (head, body) = inner.take_top(px(36.), px(12.));
        let (close, title) = head.take_right(px(36.), px(8.));
        f.quiet_icon_button(
            id(&mut actions, Cancel),
            close,
            Icon::Close,
            "Close (Esc)",
            true,
            false,
        );
        if let Some(answer) = &st.explanation {
            text(f, title, "What is this?", TextRole::Title2, c.label);
            let mut line = String::new();
            let mut y = body.top;
            for word in answer.split_whitespace() {
                if f.text
                    .measure(&format!("{line} {word}"), &f.font(TextRole::Body))
                    .0
                    > body.width()
                {
                    text(
                        f,
                        Rect::new(body.left, y, body.width(), px(26.)),
                        &line,
                        TextRole::Body,
                        c.label,
                    );
                    y += px(26.);
                    line.clear();
                }
                if !line.is_empty() {
                    line.push(' ');
                }
                line.push_str(word);
            }
            text(
                f,
                Rect::new(body.left, y, body.width(), px(26.)),
                &line,
                TextRole::Body,
                c.label,
            );
        } else {
            text(
                f,
                title,
                "Review before recycling",
                TextRole::Title2,
                c.label,
            );
            let (subtitle, body) = body.take_top(px(24.), px(8.));
            text(
                f,
                subtitle,
                "Items go to the Recycle Bin. Remove anything you want to keep.",
                TextRole::Callout,
                c.secondary,
            );
            let (footer, body) = body.take_bottom(px(40.), px(8.));
            let apply_w = f.button_size("Move to Recycle Bin", false).0.max(px(194.));
            let (apply, info) = footer.take_right(apply_w, px(10.));
            button(
                f,
                &mut actions,
                apply,
                Recycle,
                "Move to Recycle Bin",
                ButtonKind::Filled,
            );
            text(f, info, &basket(st), TextRole::Headline, c.label);
            let row = px(66.);
            f.scroll(body, scroll, Instant::now(), |f, o| {
                for (i, h) in st.basket.iter().enumerate() {
                    let r = Rect::new(o.x, o.y + i as f32 * row, body.width(), row);
                    if !r.intersects(&body) {
                        continue;
                    }
                    let (sym, r) = r.take_left(px(28.), px(8.));
                    let color = if h.directory {
                        c.secondary
                    } else {
                        tint(f, data::kind(&h.name), false)
                    };
                    f.icon(
                        sym,
                        if h.directory {
                            Icon::Folder
                        } else {
                            Icon::File
                        },
                        16.,
                        color,
                    );
                    let (remove, r) = r.take_right(px(34.), px(12.));
                    let (bytes, r) = r.take_right(px(90.), px(8.));
                    f.quiet_icon_button(
                        id(&mut actions, Remove(i)),
                        remove.place(px(34.), px(34.), Align::Center, Align::Center),
                        Icon::Close,
                        &format!("Remove {}", h.path),
                        true,
                        false,
                    );
                    f.text_in(
                        bytes,
                        &size_label(h.size),
                        TextRole::Body,
                        c.secondary,
                        Align::End,
                    );
                    let (name, warning) = r.take_top(px(34.), 0.);
                    text(f, name, &h.path, TextRole::Body, c.label);
                    text(
                        f,
                        warning,
                        if h.directory {
                            "Includes everything inside, even hidden files"
                        } else {
                            "Check that you have another copy"
                        },
                        TextRole::Callout,
                        c.secondary,
                    );
                }
                st.basket.len() as f32 * row
            });
        }
    } else {
        let nav = nav.inset(Insets::xy(0., px(3.)));
        let nav = if narrow {
            let (switch, rest) = nav.take_right(px(57.), px(6.));
            button(
                f,
                &mut actions,
                switch,
                Toggle,
                if st.show_list { "Map" } else { "List" },
                ButtonKind::Gray,
            );
            rest
        } else {
            nav
        };
        let base = id(&mut actions, Age(false));
        id(&mut actions, Age(true));
        f.segmented(base, nav, &["Kind", "Age"], st.age as usize);
        if !st.basket.is_empty() || !st.receipts.is_empty() {
            let (foot, rest) = inner.take_bottom(px(36.), px(10.));
            inner = rest;
            if !st.basket.is_empty() {
                let recycle_w = f.button_size("Move to Recycle Bin…", false).0.max(px(184.));
                let review_w = f.button_size("Review", false).0.max(px(82.));
                let (recycle, rest) = foot.take_right(recycle_w, px(8.));
                let (review, rest) = rest.take_right(review_w, px(12.));
                button(f, &mut actions, review, Review, "Review", ButtonKind::Gray);
                // Opening Review is mandatory before recycling anything.
                button(
                    f,
                    &mut actions,
                    recycle,
                    Review,
                    "Move to Recycle Bin…",
                    ButtonKind::Filled,
                );
                text(f, rest, &basket(st), TextRole::Headline, c.label);
            } else {
                let (empty, rest) = foot.take_right(px(94.), px(6.));
                let (undo, rest) = rest.take_right(px(78.), px(8.));
                button(f, &mut actions, empty, Empty, "Empty…", ButtonKind::Gray);
                button(f, &mut actions, undo, Undo, "Undo", ButtonKind::Plain);
                text(
                    f,
                    rest,
                    &format!(
                        "{} moved · {} is in the Recycle Bin",
                        st.receipts.len(),
                        size_label(st.receipts.iter().map(|r| r.size).sum())
                    ),
                    TextRole::Body,
                    c.label,
                );
            }
        }
        let (header, body) = inner.take_top(px(48.), px(12.));
        let stoppable = st.measuring && !st.quiet;
        let (tools, header) = if stoppable || !st.excluded.is_empty() {
            header.take_right(px(94.), px(12.))
        } else {
            (Rect::default(), header)
        };
        if stoppable {
            button(f, &mut actions, tools, Cancel, "Stop", ButtonKind::Gray);
        } else if !st.excluded.is_empty() {
            button(f, &mut actions, tools, Reset, "Show all", ButtonKind::Gray);
        }
        let (line, bar) = header.take_top(px(32.), px(6.));
        // What is measured, and the way to another drive or folder.
        let name = if shell::drive_root(&st.root) {
            let drive = st.drives.iter().find(|d| d.path.eq_ignore_ascii_case(&st.root));
            drive.and_then(|d| Some(d.label.split_once("  ·  ")?.0.to_owned()))
                .unwrap_or_else(|| format!("Drive ({})", st.root.trim_end_matches('\\')))
        } else {
            let folder = Path::new(&st.root).file_name();
            folder.map_or_else(|| st.root.clone(), |n| n.to_string_lossy().into_owned())
        };
        let font = f.font(TextRole::Headline);
        let wide = (f.text.measure(&name, &font).0.ceil() + px(65.)).min(line.width() * 0.4);
        let (place, line) = line.take_left(wide, px(12.));
        st.places = place;
        let hit = id(&mut actions, Places);
        f.fill(place, px(8.), c.fill);
        f.wash(hit, place, px(8.), true);
        let (symbol, label) = place.inset(Insets::xy(px(10.), 0.)).take_left(px(17.), px(8.));
        let symbol_icon = if shell::drive_root(&st.root) { crate::tabs::DRIVE } else { Icon::Folder };
        f.icon(symbol, symbol_icon, 16., c.secondary);
        let (chevron, label) = label.take_right(px(14.), px(4.));
        f.icon(chevron, Icon::ChevronDown, 14., c.secondary);
        text(f, label, &name, TextRole::Headline, c.label);
        f.hit(hit, place, Role::Button, "Choose another drive or folder", true, None);
        let total = st.report.tree.as_ref().map_or(0, |t| t.entry.size);
        let mut summary = st.report.space.map(|d| d.label()).unwrap_or_default();
        if let Some(d) = st.report.space {
            let missing = d.total.saturating_sub(d.free).saturating_sub(total);
            if shell::drive_root(&st.root) && missing > 0 && !st.partial {
                summary.push_str(&format!("  ·  Can’t see {}", size_label(missing)));
            }
            f.progress(bar.take_top(px(5.), 0.).0, d.used(), None);
        }
        let (info, name) = line.take_right(
            (f.text.measure(&summary, &f.font(TextRole::Callout)).0 + px(3.))
                .min(line.width() * 0.69),
            px(10.),
        );
        f.text_in(info, &summary, TextRole::Callout, c.secondary, Align::End);
        let title = if st.report.tree.is_none() {
            st.notice.clone()
        } else if st.partial {
            format!("{} so far", size_label(total))
        } else {
            size_label(total)
        };
        text(f, name, &title, TextRole::Title3, c.label);
        // Whose numbers these are: a map kept from earlier looks just like a new one.
        if st.report.measured > 0 && !st.partial {
            let after = name.take_left(f.text.measure(&title, &f.font(TextRole::Title3)).0, px(9.)).1;
            let when = format!("measured {}", saved::ago(st.report.measured));
            if f.text.measure(&when, &f.font(TextRole::Callout)).0 <= after.width() {
                text(f, after, &when, TextRole::Callout, c.secondary);
            }
        }
        let (list, map) = if narrow {
            if st.show_list {
                (body, Rect::default())
            } else {
                (Rect::default(), body)
            }
        } else {
            body.take_right(px(277.), px(20.))
        };
        if !map.is_empty() {
            let labels = if st.age { &AGES[..] } else { &KINDS[..] };
            let widths: Vec<_> = labels
                .iter()
                .map(|l| f.text.measure(l, &f.font(TextRole::Footnote)).0 + px(19.))
                .collect();
            let total_w: f32 =
                widths.iter().sum::<f32>() + px(10.) * (labels.len().saturating_sub(1)) as f32;
            let rows = if total_w <= map.width() {
                1
            } else if map.width() < px(360.) && labels.len() > 6 {
                3
            } else {
                2
            };
            let (legend, canvas) = map.take_bottom(px(26.) * rows as f32, px(9.));
            st.area = canvas;
            let cols = labels.len().div_ceil(rows);
            for (row, chunk) in labels.chunks(cols).enumerate() {
                let row_widths = &widths[row * cols..row * cols + chunk.len()];
                let sum: f32 = row_widths.iter().sum();
                let denom = chunk.len().saturating_sub(1).max(1) as f32;
                let gap = ((legend.width() - sum) / denom).clamp(px(4.), px(22.));
                let mut x = legend.left;
                for (j, label) in chunk.iter().enumerate() {
                    let k = row * cols + j;
                    let w = row_widths[j].min((legend.right - x).max(px(24.)));
                    let r = Rect::new(x, legend.top + row as f32 * px(26.), w, px(26.));
                    let hit = id(&mut actions, Filter(k));
                    f.wash(hit, r, px(5.), true);
                    let (dot, name) = r.take_left(px(10.), px(5.));
                    let on = st.filter.is_none_or(|v| v == k);
                    f.fill(
                        dot.place(px(9.), px(9.), Align::Center, Align::Center),
                        px(3.),
                        tint(f, k, st.age).with_alpha(if on { 0.86 } else { 0.2 }),
                    );
                    text(
                        f,
                        name,
                        label,
                        TextRole::Footnote,
                        if on { c.label } else { c.tertiary },
                    );
                    f.hit(
                        hit,
                        r,
                        Role::Button,
                        label,
                        true,
                        Some(st.filter == Some(k)),
                    );
                    x += w + gap;
                }
            }
            if let Some(tree) = &st.report.tree
                && total > 0
            {
                if st
                    .tiles
                    .as_ref()
                    .is_none_or(|(r, scale, _)| *r != canvas || *scale != s)
                {
                    st.tiles = Some((canvas, s, map::layout(st, tree, canvas, s)));
                }
                let tiles = &st.tiles.as_ref().unwrap().2;
                if let Some(path) = &st.zoom_out
                    && st.zoom.is_none()
                    && let Some(tile) = tiles.iter().find(|t| {
                        t.index
                            .is_some_and(|i| st.items[i].path.eq_ignore_ascii_case(path))
                    })
                {
                    st.zoom = Some((tile.rect, Instant::now()));
                }
                if tiles.is_empty() {
                    let center =
                        canvas.place(canvas.width(), px(112.), Align::Center, Align::Center);
                    f.empty(
                        center,
                        Some(SYMBOL),
                        "Everything is excluded",
                        Some("Choose Show all to bring items back."),
                    );
                }
                let now = data::seconds(std::time::SystemTime::now());
                for tile in tiles {
                    let mut r = tile.rect;
                    if st.animating()
                        && let Some((from, t)) = st.zoom
                    {
                        let p = (1. - t.elapsed().as_secs_f32() / 0.18).max(0.).powi(3);
                        let (from, canvas) = if st.zoom_out.is_some() {
                            (canvas, from)
                        } else {
                            (from, canvas)
                        };
                        let x = |v: f32| {
                            v * (1. - p)
                                + (from.left + (v - canvas.left) * from.width() / canvas.width())
                                    * p
                        };
                        let y = |v: f32| {
                            v * (1. - p)
                                + (from.top + (v - canvas.top) * from.height() / canvas.height())
                                    * p
                        };
                        r = Rect {
                            left: x(r.left),
                            right: x(r.right),
                            top: y(r.top),
                            bottom: y(r.bottom),
                        }
                        .intersect(st.area);
                        if r.is_empty() {
                            continue;
                        }
                    }
                    let Some(i) = tile.index else {
                        f.fill(r, px(5.), c.fill);
                        // The longest label that fits: a narrow box still says how many it holds.
                        let labels = match tile.count.max(1) {
                            1 => ["1 smaller item".into(), "1 more".into(), "+1".into()],
                            n => [
                                format!("{n} smaller items"),
                                format!("{n} more"),
                                format!("+{n}"),
                            ],
                        };
                        let font = f.font(TextRole::Footnote);
                        let mut fits =
                            |t: &String| r.width() > f.text.measure(t, &font).0 + px(10.);
                        if r.height() > px(20.)
                            && let Some(t) = labels.iter().find(|t| fits(t))
                        {
                            f.text_in(r, t, TextRole::Footnote, c.secondary, Align::Center);
                        }
                        continue;
                    };
                    let h = &st.items[i];
                    let blocked = st.blocked(h);
                    let system = st.blocked_paths.contains_key(&h.path);
                    let k = if st.age {
                        st.report.accessed.get(&h.path).map_or(4, |t| {
                            match now.saturating_sub(*t) / data::DAY {
                                0..=7 => 0,
                                8..=30 => 1,
                                31..=365 => 2,
                                _ => 3,
                            }
                        })
                    } else if system {
                        7
                    } else if h.directory {
                        8
                    } else {
                        data::kind(&h.name)
                    };
                    let hit = id(&mut actions, Select(i));
                    let add = id(&mut actions, Add(i));
                    let hover = f.input.hover.is_some_and(|v| v == hit || v == add);
                    let on = st.selected.items.contains(&i);
                    let dim = !tile.header && st.filter.is_some_and(|v| v != k);
                    let shade = if tile.header {
                        0.085
                    } else if dim {
                        0.045
                    } else if f.theme.dark() {
                        0.34
                    } else {
                        0.24
                    };
                    let color = if tile.header {
                        c.tertiary
                    } else {
                        tint(f, k, st.age)
                    };
                    if on {
                        f.fill(r, px(6.), c.accent);
                        f.fill(r.inflate(-px(2.)), px(4.), c.surface.with_alpha(1.));
                    }
                    f.fill(
                        r,
                        px(5.),
                        color.with_alpha(shade + if hover { 0.13 } else { 0. }),
                    );
                    let mut label = if tile.header {
                        r.take_top(px(25.), 0.).0
                    } else {
                        r
                    };
                    st.boxes.push((i, label));
                    let tip = if hover {
                        format!(
                            "{}  ·  {}  ·  {:.1}% of parent  ·  {}{}",
                            h.path,
                            size_label(tile.size),
                            tile.size as f64 * 100. / tile.parent.max(1) as f64,
                            date(h),
                            blocked.map(|t| format!("  ·  {t}")).unwrap_or_default()
                        )
                    } else {
                        h.name.clone()
                    };
                    f.hit(hit, r, Role::ListBoxOption, &tip, true, Some(on));
                    if hover
                        && blocked.is_none()
                        && label.width() > px(55.)
                        && label.height() >= px(24.)
                    {
                        let (plus, rest) = label.take_right(px(26.), 0.);
                        if tile.header {
                            label = rest;
                        }
                        f.quiet_icon_button(
                            add,
                            plus.take_top(px(25.), 0.).0,
                            Icon::Add,
                            "Add to basket (Space)",
                            true,
                            false,
                        );
                    }
                    let inner = label.inset(Insets::xy(px(7.), 0.));
                    let role = if tile.header {
                        TextRole::Subheadline
                    } else {
                        TextRole::Callout
                    };
                    if inner.height() < f.line(role) || inner.width() < px(48.) {
                        continue;
                    }
                    let bytes = if system {
                        format!("System · {}", size_label(tile.size))
                    } else {
                        size_label(tile.size)
                    };
                    let name = &h.name;
                    let ink = if dim { c.tertiary } else { c.label };
                    let width = f.text.measure(&bytes, &f.font(TextRole::Footnote)).0;
                    if tile.header && inner.width() > width + px(60.) {
                        let (size, left) = inner.take_right(width + px(2.), px(6.));
                        text(f, left, name, role, ink);
                        f.text_in(size, &bytes, TextRole::Footnote, c.secondary, Align::End);
                    } else if !tile.header && inner.height() > px(48.) {
                        let sub = if inner.width() >= width {
                            bytes.as_str()
                        } else if system {
                            "System"
                        } else {
                            ""
                        };
                        if !sub.is_empty() {
                            let (top, bottom) = inner.take_top(inner.height() / 2., 0.);
                            f.text_in(
                                top.take_bottom(px(21.), 0.).0,
                                name,
                                role,
                                ink,
                                Align::Center,
                            );
                            f.text_in(
                                bottom.take_top(px(19.), 0.).0,
                                sub,
                                TextRole::Footnote,
                                if dim { c.tertiary } else { c.secondary },
                                Align::Center,
                            );
                        } else {
                            f.text_in(inner, name, role, ink, Align::Center);
                        }
                    } else {
                        f.text_in(inner, name, role, ink, Align::Center);
                    }
                }
            } else if st.measuring {
                let center = canvas.place(canvas.width(), px(112.), Align::Center, Align::Center);
                f.empty(
                    center,
                    Some(SYMBOL),
                    "Measuring space…",
                    Some("You can stop at any time."),
                );
            } else {
                let center = canvas.place(canvas.width(), px(112.), Align::Center, Align::Center);
                f.empty(
                    center,
                    Some(SYMBOL),
                    "No measured files",
                    Some("Try another folder or refresh."),
                );
            }
        }
        if !list.is_empty() {
            side(f, st, scroll, list, &mut actions);
        }
    }
    let focus = st.selected.focus.and_then(|i| st.items.get(i));
    let message = error
        .map(str::to_owned)
        .or_else(|| (!st.notice.is_empty()).then(|| st.notice.clone()))
        .or_else(|| {
            focus.map(|h| {
                st.blocked(h).map(str::to_owned).unwrap_or_else(|| {
                    format!(
                        "{} selected · Space to add to basket",
                        st.selected.items.len()
                    )
                })
            })
        })
        .unwrap_or_else(|| {
            if st.age {
                "Age uses last access when recorded by Windows".into()
            } else {
                "Double-click a folder to zoom in   ·   Space to add to basket".into()
            }
        });
    text(
        f,
        status.inset(Insets::xy(px(18.), 0.)),
        &message,
        TextRole::Footnote,
        c.secondary,
    );
    st.actions = actions;
    if st.working {
        f.list.hits.retain(|h| h.id < BASE);
    }
    if let Some(h) = f
        .input
        .hover
        .and_then(|id| f.list.hits.iter().find(|h| h.id == id))
        .cloned()
    {
        let tip = f.text.fit(
            &h.label,
            &f.font(TextRole::Footnote),
            bounds.width() - px(52.),
        );
        f.tooltip(h.rect, &tip, bounds.inflate(-px(6.)));
    }
    if f.input.focus_visible
        && let Some(h) = f
            .input
            .focus
            .and_then(|id| f.list.hits.iter().find(|h| h.id == id))
            .cloned()
    {
        f.focus_ring(h.id, h.rect, px(5.));
        f.list.focus = Some(h.id);
    }
}

/// The folder something is in, without the parts that every app's folder starts with.
fn place(path: &str, profile: Option<&str>) -> String {
    let folder = Path::new(path).parent().unwrap_or(Path::new(path));
    let mut parts: Vec<_> = folder.iter().map(|p| p.to_string_lossy()).collect();
    if let Some(profile) = profile.filter(|p| shell::is_same_or_descendant(p, path)) {
        let own = Path::new(profile).iter().count();
        let data = parts.get(own);
        let own = own + 2 * data.is_some_and(|p| p.eq_ignore_ascii_case("AppData")) as usize;
        if parts.len() > own {
            parts.drain(..own);
            return parts.join(r"\");
        }
    }
    folder.display().to_string()
}

#[cfg(test)]
#[test]
fn a_suggestion_says_whose_it_is() {
    let place = |path| place(path, Some(r"C:\Users\me"));
    let cache = r"C:\Users\Me\AppData\Local\Zen\Profiles\one\cache2";
    assert_eq!(place(cache), r"Zen\Profiles\one");
    assert_eq!(place(r"C:\Users\me\.nuget\packages"), ".nuget");
    assert_eq!(place(r"C:\Users\me\old.zip"), r"C:\Users\me");
    assert_eq!(place(r"D:\Games\film.mp4"), r"D:\Games");
}

fn basket(st: &Storage) -> String {
    let n = st.basket.len();
    format!(
        "{} item{} · {} in basket",
        n,
        if n == 1 { "" } else { "s" },
        size_label(st.basket.iter().map(|h| h.size).sum())
    )
}

fn side(f: &mut Frame<'_>, st: &Storage, scroll: &Scroll, r: Rect, actions: &mut Vec<Action>) {
    let c = f.theme.color;
    let s = f.s;
    let px = |n: f32| (n * s).round();
    let (control, mut body) = r.take_top(px(33.), px(9.));
    let base = id(actions, List(0));
    id(actions, List(1));
    id(actions, List(2));
    f.segmented(base, control, &["Largest", "Suggested", "Kinds"], st.list);
    if st.list == 1 {
        let (dup, rest) = body.take_bottom(px(32.), px(8.));
        body = rest;
        if !st.measuring {
            button(
                f,
                actions,
                dup,
                Duplicates,
                "Find duplicates",
                ButtonKind::Gray,
            );
        }
        if st.report.bin > 0 {
            let (bin, rest) = body.take_top(px(36.), px(6.));
            body = rest;
            let (clear, title) = bin.take_right(px(82.), 0.);
            button(f, actions, clear, Empty, "Empty…", ButtonKind::Plain);
            text(
                f,
                title,
                &format!("Recycle Bin · {}", size_label(st.report.bin)),
                TextRole::Callout,
                c.label,
            );
        }
    }
    if st.list == 2 {
        let mut totals: Vec<_> = st.report.kinds.iter().copied().enumerate().collect();
        totals.sort_by_key(|(_, b)| std::cmp::Reverse(*b));
        f.scroll(body, scroll, Instant::now(), |f, o| {
            let mut y = o.y;
            for (k, bytes) in totals {
                let r = Rect::new(o.x, y, body.width(), px(42.));
                let hit = id(actions, Filter(k));
                f.wash(hit, r, px(6.), true);
                let (dot, label) = r.take_left(px(15.), px(6.));
                f.fill(
                    dot.place(px(10.), px(10.), Align::Center, Align::Center),
                    px(3.),
                    tint(f, k, false),
                );
                text(f, label, KINDS[k], TextRole::Body, c.label);
                f.text_in(
                    label,
                    &size_label(bytes),
                    TextRole::Callout,
                    c.secondary,
                    Align::End,
                );
                f.hit(
                    hit,
                    r,
                    Role::Button,
                    KINDS[k],
                    true,
                    Some(st.filter == Some(k)),
                );
                y += r.height();
            }
            y - o.y
        });
        return;
    }
    if st.list == 1 && !st.suggestions.is_empty() {
        suggested(f, st, scroll, body, actions);
        return;
    }
    if st.list == 1 || st.largest.is_empty() {
        let center = body.place(body.width(), px(96.), Align::Center, Align::Center);
        f.empty(
            center,
            None,
            match (st.measuring, st.list == 1) {
                (true, true) => "Looking for things to clear…",
                (true, false) => "Measuring…",
                (false, true) => "Nothing to clear here",
                (false, false) => "Nothing here",
            },
            Some(if st.measuring && st.list == 1 {
                "They show up here as they’re found."
            } else {
                "Choose another folder or refresh."
            }),
        );
        return;
    }
    let basket = st.held();
    let max = st.largest.first().map_or(1, |i| st.items[*i].size.max(1));
    f.scroll(body, scroll, Instant::now(), |f, o| {
        let mut y = o.y;
        for &i in &st.largest {
            let h = &st.items[i];
            if st.hidden(&h.path) {
                continue;
            }
            let r = Rect::new(o.x, y, body.width(), px(46.));
            y += r.height();
            if !r.intersects(&body) {
                continue;
            }
            let rest = item(f, st, actions, &basket, i, r, None);
            let color = item_tint(f, h);
            let bar = rest.take_top(px(4.), 0.).0;
            f.fill(bar, px(2.), c.fill);
            f.fill(
                bar.take_left(bar.width() * (h.size as f64 / max as f64) as f32, 0.)
                    .0,
                px(2.),
                color.with_alpha(0.64),
            );
        }
        y - o.y
    });
}

fn item_tint(f: &Frame<'_>, h: &Hit) -> Rgba {
    if h.directory {
        f.theme.color.secondary
    } else {
        tint(f, data::kind(&h.name), false)
    }
}

/// One file or folder in the list beside the map: its name, size and basket button. What is left
/// below the name.
fn item(
    f: &mut Frame<'_>,
    st: &Storage,
    actions: &mut Vec<Action>,
    basket: &HashMap<String, usize>,
    i: usize,
    r: Rect,
    why: Option<&str>,
) -> Rect {
    let c = f.theme.color;
    let s = f.s;
    let px = |n: f32| (n * s).round();
    let h = &st.items[i];
    let hit = id(actions, ListItem(i));
    let held = around(&h.path, |p| basket.get(p).copied());
    let folder = held
        .map(|b| &st.basket[b])
        .filter(|b| !b.path.eq_ignore_ascii_case(&h.path));
    let add = id(actions, held.map_or(Add(i), Remove));
    let on = st.selected.items.contains(&i);
    if on {
        f.fill(r, px(6.), c.accent_wash);
    }
    f.wash(hit, r, px(6.), true);
    let why = why.or_else(|| st.blocked(h));
    f.hit(
        hit,
        r,
        Role::ListBoxOption,
        &format!(
            "{}  ·  {}  ·  {}{}",
            h.path,
            size_label(h.size),
            date(h),
            why.map(|why| format!("  ·  {why}")).unwrap_or_default()
        ),
        true,
        Some(on),
    );
    let mut inner = r.inset(Insets::xy(px(7.), 0.));
    let hover = f.input.hover.is_some_and(|v| v == hit || v == add);
    if held.is_some() || hover && st.blocked(h).is_none() {
        let (plus, rest) = inner.take_right(px(26.), px(3.));
        inner = rest;
        let label = match (held, folder) {
            (_, Some(folder)) => format!("In the basket with {}", folder.name),
            (Some(_), _) => "Remove from basket".into(),
            _ => "Add to basket (Space)".into(),
        };
        basket_button(f, add, plus, held.is_some(), &label, folder.is_none());
    }
    let (name, rest) = inner.take_top(px(30.), 0.);
    let (bytes, name) = name.take_right(px(74.), px(4.));
    let (sym, name) = name.take_left(px(17.), px(6.));
    let icon = if h.directory {
        Icon::Folder
    } else {
        Icon::File
    };
    f.icon(sym, icon, 15., item_tint(f, h));
    text(f, name, &h.name, TextRole::Callout, c.label);
    f.text_in(
        bytes,
        &size_label(h.size),
        TextRole::Footnote,
        c.secondary,
        Align::End,
    );
    rest
}

/// A plus, or a check mark for what is in the basket.
fn basket_button(f: &mut Frame<'_>, id: u32, at: Rect, held: bool, label: &str, enabled: bool) {
    let side = (25. * f.s).round();
    let icon = if held { Icon::Check } else { Icon::Add };
    let at = at.place(side, side, Align::Center, Align::Center);
    f.quiet_icon_button(id, at, icon, label, enabled, false);
}

/// What could be cleared, by kind: a kind opens to its items, and goes in the basket whole.
fn suggested(
    f: &mut Frame<'_>,
    st: &Storage,
    scroll: &Scroll,
    body: Rect,
    actions: &mut Vec<Action>,
) {
    let c = f.theme.color;
    let s = f.s;
    let px = |n: f32| (n * s).round();
    let profile = std::env::var("USERPROFILE").ok();
    let basket = st.held();
    f.scroll(body, scroll, Instant::now(), |f, o| {
        let mut y = o.y;
        for row in st.rows() {
            let height = match row {
                Row::Section(_) => 34.,
                Row::Group { .. } => 54.,
                Row::Item { nested: true, .. } => 52.,
                Row::Item { .. } => 74.,
            };
            let r = Rect::new(o.x, y, body.width(), px(height));
            y += r.height();
            if !r.intersects(&body) {
                continue;
            }
            match row {
                Row::Section(safe) => {
                    let mut head = r;
                    if safe && !st.addable(|r| r.safe).is_empty() {
                        let w = f.button_size("Add all", false).0;
                        let (all, rest) = head.take_right(w, px(6.));
                        head = rest;
                        let all = all.place(w, px(28.), Align::Center, Align::Center);
                        button(f, actions, all, AddSafe, "Add all", ButtonKind::Gray);
                    }
                    let title = if safe { "Safe to clear" } else { "Check first" };
                    let bytes = size_label(st.clearable(|r| r.safe == safe));
                    let title = format!("{title} · {bytes}");
                    text(f, head, &title, TextRole::Headline, c.label);
                }
                Row::Group {
                    reason,
                    bytes,
                    count,
                    open,
                } => {
                    let hit = id(actions, Expand(reason.title));
                    let held = st.addable(|r| *r == reason).is_empty();
                    let add = id(actions, Group(reason.title, !held));
                    let detail = format!("{count} items · {}", reason.note);
                    f.wash(hit, r, px(6.), true);
                    f.hit(
                        hit,
                        r,
                        Role::Button,
                        &format!("{}, {}, {detail}", reason.title, size_label(bytes)),
                        true,
                        Some(open),
                    );
                    let (plus, inner) = r.inset(Insets::xy(px(7.), 0.)).take_right(px(26.), px(3.));
                    let label = if held {
                        format!("Remove {} from the basket", reason.title)
                    } else {
                        format!("Add {} to the basket", reason.title)
                    };
                    basket_button(f, add, plus, held, &label, true);
                    let (sym, inner) = inner.take_left(px(17.), px(6.));
                    let chevron = if open {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    };
                    f.icon(sym, chevron, 13., c.secondary);
                    let (name, detail_row) = inner
                        .place(inner.width(), px(40.), Align::Start, Align::Center)
                        .take_top(px(22.), 0.);
                    let (size, name) = name.take_right(px(74.), px(4.));
                    text(f, name, reason.title, TextRole::Callout, c.label);
                    let size_text = size_label(bytes);
                    f.text_in(
                        size,
                        &size_text,
                        TextRole::Footnote,
                        c.secondary,
                        Align::End,
                    );
                    text(f, detail_row, &detail, TextRole::Footnote, c.secondary);
                }
                Row::Item { at, nested } => {
                    let (i, suggestion) = (st.suggestions[at], &st.report.suggestions[at]);
                    let (h, reason) = (&st.items[i], &suggestion.reason);
                    let why = match &suggestion.like {
                        Some(name) => format!("Same contents as {name}"),
                        None => format!("{} · {}", reason.one, reason.note),
                    };
                    let r = Rect {
                        left: r.left + if nested { px(16.) } else { 0. },
                        ..r
                    };
                    let rest = item(f, st, actions, &basket, i, r, Some(&why));
                    // Under the name, not the icon.
                    let mut rest = rest.take_left(px(23.), 0.).1;
                    // Dozens of folders are just called Cache, so say whose it is.
                    let mut place = place(&h.path, profile.as_deref());
                    if !h.directory {
                        place = format!("{} · {place}", date(h));
                    }
                    if !nested {
                        let (line, below) = rest.take_top(px(18.), 0.);
                        text(f, line, &why, TextRole::Footnote, c.secondary);
                        rest = below;
                    } else if suggestion.like.is_some() {
                        place = format!("{why} · {place}");
                    }
                    let line = rest.take_top(px(18.), 0.).0;
                    text(f, line, &place, TextRole::Footnote, c.tertiary);
                }
            }
        }
        y - o.y
    });
}
