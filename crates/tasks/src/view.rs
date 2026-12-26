use crate::{
    action::{Action, PRIORITIES},
    app::{App, Prompt},
    performance::{self, percent, percent_int, rate},
    rows::{self, Column, Filter, Page, Row, scope, status},
    sample::Kind,
    services::Verb,
};
use glaze_app::{
    files::size,
    glaze_ui::{
        Role, TextRole,
        el::{
            self, Align, El, Handled, Justify, KeyCode, Overlay, Paint, TextAlign, Tx, col, icon,
            row, text, token,
        },
        icons::{Icon, IconPath},
    },
    icons as app_icons,
    kit::{
        Button, ButtonKind, Checkbox, Dialog, Menu, MenuItem, SearchField, Segmented,
        TextField,
    },
    parts::{self, TitleBar},
};
use std::{
    sync::Arc,
    time::{Duration, UNIX_EPOCH},
};

type View = El<App>;

const ICON_MENU: Icon = Icon::Path(&IconPath {
    name: "tasks-menu",
    d: "M4 6h16M4 12h16M4 18h16",
});
const ICON_PROCESSES: Icon = Icon::Path(&IconPath {
    name: "tasks-processes",
    d: "M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2ZM2 8h20M6 14h2.5l1.5-3 2 5 1.5-2H18",
});
const ICON_HISTORY: Icon = Icon::Path(&IconPath {
    name: "tasks-history",
    d: "M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8M3 3v5h5M12 7v5l3.5 2",
});
const ICON_MINI_GRAPHS: Icon = Icon::Path(&IconPath {
    name: "tasks-mini-graphs",
    d: "M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2ZM6 16l4-5 3 3 5-6",
});

fn line() -> View {
    row().align(Align::Center)
}
fn quiet(label: impl Into<Arc<str>>) -> View {
    text(label).font(TextRole::Footnote).color(token::SECONDARY)
}
fn button(label: &str, key: &str, press: impl Fn(&mut App) + 'static) -> View {
    Button::new(label.to_owned())
        .key(key.to_owned())
        .kind(ButtonKind::Gray)
        .on_press(press)
        .build()
}
fn new_task(m: &mut App) {
    m.prompt = Some(Prompt::Run);
}

fn page_icon(page: Page) -> Icon {
    match page {
        Page::Processes => ICON_PROCESSES,
        Page::Performance => Icon::Activity,
        Page::AppHistory => ICON_HISTORY,
        Page::Startup => Icon::Gauge,
        Page::Users => Icon::User,
        Page::Details => app_icons::LIST,
        Page::Services => Icon::Settings,
        Page::Glaze => Icon::Layers,
        Page::Slow => Icon::Warning,
    }
}

pub fn page(m: &App) -> View {
    let win_w = m.window.size().0;
    let compact = win_w < 920.;
    let narrow = win_w < 640.;

    let mut title = TitleBar::new(if m.small {
        "Performance"
    } else {
        "Task Manager"
    });
    if m.page.searches() && !m.small && !narrow {
        title = title.centre(
            SearchField::new("")
                .key("search")
                .placeholder(if m.page.process() {
                    "Name, path or :port"
                } else {
                    "Search"
                })
                .on_submit(App::lookup)
                .value(m.table.query.clone())
                .on_input(App::filter)
                .build()
                .w(if compact { 186. } else { 276. }),
        );
    }
    title = title
        .trailing(parts::chosen(
            parts::tool(Icon::Pin, "Always on top", |m: &mut App| {
                m.window.set_topmost(!m.window.is_topmost())
            })
            .key("topmost"),
            m.window.is_topmost(),
        ))
        .trailing(parts::chosen(
            parts::tool(
                ICON_MINI_GRAPHS,
                if m.small {
                    "Full view (Ctrl+M)"
                } else {
                    "Small graphs view (Ctrl+M)"
                },
                App::toggle_small,
            )
            .key("small"),
            m.small,
        ))
        .trailing(parts::chosen(
            parts::tool(
                if m.paused { Icon::Play } else { Icon::Pause },
                if m.paused {
                    "Resume updates (Ctrl+P)"
                } else {
                    "Pause updates (Ctrl+P)"
                },
                App::pause,
            )
            .key("pause"),
            m.paused,
        ));
    if !m.small {
        title = title.trailing(
            parts::tool(Icon::Refresh, "Refresh (F5)", App::refresh).key("refresh"),
        );
    }

    let body = if m.small {
        performance::small_graphs(m)
    } else {
        let wide_rail = m.rail_wide && !narrow;
        row()
            .w_full()
            .h_full()
            .child(rail(m, wide_rail))
            .child(parts::sheet(main_content(m, compact, narrow), true))
    };

    let mut page = parts::page(&m.window, title, body);
    if m.interval().is_some() {
        page = page.child(
            el::el()
                .key(format!("tick/{}", m.tick))
                .absolute(0., 0.)
                .size(0.)
                .on_timeout(
                    m.due.saturating_duration_since(std::time::Instant::now()),
                    App::timer,
                ),
        );
    }
    page.on_key(keys)
        .on_char(|m, c, tx| {
            if c.is_control()
                || tx.modifiers().ctrl
                || tx.modifiers().alt
                || m.prompt.is_some()
                || m.menu.is_some()
                || m.small
                || !m.page.searches()
            {
                return Handled::No;
            }
            if let Some(key) = m.jump_char(c) {
                tx.focus(key);
                Handled::Yes
            } else {
                Handled::No
            }
        })
        .overlay(m.menu.and_then(|(x, y)| {
            m.table.selected().map(|r| {
                el::menu(
                    menu(m, r)
                        .build()
                        .max_h(m.window.size().1 - 18.)
                        .scroll(el::Axis::Vertical),
                )
                .on_dismiss(|m: &mut App| m.menu = None)
                .at(x, y)
            })
        }))
        .overlay(m.prompt.as_ref().map(|p| prompt(m, p)))
}

fn rail(m: &App, wide: bool) -> View {
    let width = if wide { 204. } else { 52. };
    let toggle_label = if wide {
        "Collapse navigation (Ctrl+B)"
    } else {
        "Expand navigation (Ctrl+B)"
    };
    let mut toggle = line()
        .key("rail-toggle")
        .w_full()
        .h(parts::ROW)
        .pad_x(if wide { 10. } else { 0. })
        .gap(12.)
        .radius(8.)
        .role(Role::Button)
        .label(toggle_label)
        .tooltip(toggle_label)
        .justify(if wide { Justify::Start } else { Justify::Center })
        .hovered(|e| e.fill(parts::HOVER))
        .on_press(App::toggle_rail)
        .child(icon(ICON_MENU).size(16.).color(token::LABEL));
    if wide {
        toggle = toggle.child(
            text("Navigation")
                .font(TextRole::Footnote)
                .color(token::SECONDARY),
        );
    }

    let mut side = col()
        .w(width)
        .h_full()
        .pad_x(if wide { 10. } else { 6. })
        .pad_y(10.)
        .gap(3.)
        .scroll(el::Axis::Vertical)
        .child(toggle)
        .child(el::el().h(4.));

    for (idx, to) in Page::ALL.into_iter().enumerate() {
        let active = m.page == to;
        let hint = format!("{} (Ctrl+{})", to.title(), idx + 1);
        let bar = if active {
            el::el().w(3.).h(16.).radius(1.5).fill(token::ACCENT)
        } else {
            el::el().w(3.).h(16.)
        };
        let glyph = icon(page_icon(to))
            .size(16.)
            .color(if active { token::ACCENT } else { token::SECONDARY });
        let mut item = line()
            .key(format!("nav/{}", to.slug()))
            .w_full()
            .h(parts::ROW)
            .radius(8.)
            .role(Role::Button)
            .label(to.title())
            .tooltip(hint)
            .selected(active)
            .on_press(move |m: &mut App| m.go(to));
        if wide {
            item = item
                .pad_x(4.)
                .gap(10.)
                .child(bar)
                .child(glyph)
                .child(
                    text(to.title())
                        .font(TextRole::Callout)
                        .color(if active { token::LABEL } else { token::SECONDARY })
                        .grow(1.)
                        .min_w(0.),
                );
        } else {
            item = item
                .pad_x(2.)
                .child(bar)
                .child(
                    line()
                        .w(0.)
                        .grow(1.)
                        .justify(Justify::Center)
                        .child(glyph),
                )
                .child(el::el().w(3.));
        }
        item = if active {
            item.fill(Paint::Theme(|t| {
                t.color.accent_wash.with_alpha(t.color.accent_wash.a * 0.9)
            }))
        } else {
            item.hovered(|e| e.fill(parts::HOVER))
        };
        side = side.child(item);
    }
    side
}

/// Which programs the list shows. With little room the row scrolls sideways.
fn filters(m: &App) -> View {
    let mut chips = line().w(0.).grow(1.).h(32.).gap(4.).scroll(el::Axis::Horizontal);
    for (filter, label) in [
        (Filter::All, "All"),
        (Filter::Apps, "Apps"),
        (Filter::Background, "Background"),
        (Filter::Windows, "Windows"),
        (Filter::Gpu, "Using GPU"),
        (Filter::Hung, "Not responding"),
    ] {
        chips = chips.child(parts::chosen(
            line()
                .pad_x(11.)
                .h(32.)
                .radius(8.)
                .key(format!("filter/{label}"))
                .label(label)
                .role(Role::Button)
                .hovered(|e| e.fill(parts::HOVER))
                .child(text(label).font(TextRole::Footnote))
                .on_press(move |m: &mut App| {
                    m.table.filter = filter;
                    m.arrange(false);
                }),
            m.table.filter == filter,
        ));
    }
    chips
}

fn main_content(m: &App, compact: bool, narrow: bool) -> View {
    let mut content = col()
        .w(0.)
        .grow(1.)
        .h_full()
        .pad_x(if compact { 12. } else { 20. })
        .pad_y(14.)
        .gap(10.);

    // Page heading + page-specific tools at the right
    let mut head = line().h(34.).gap(8.).child(
        text(m.page.title())
            .font(TextRole::Title2)
            .role(Role::Heading),
    );
    if !matches!(m.page, Page::Performance | Page::Slow) {
        let count_text = if m.loading {
            "Loading…".into()
        } else if m.paused {
            "Paused".into()
        } else {
            m.table
                .rows
                .iter()
                .filter(|r| r.selectable() && !r.child)
                .count()
                .to_string()
        };
        head = head.child(quiet(count_text));
    }
    // What the page shows sits beside its name, not in a row of its own.
    head = match m.page {
        Page::Processes => head.child(filters(m)),
        Page::Performance => head.child(
            quiet(performance::device_name(m)).w(0.).grow(1.).tooltip(performance::device_name(m)),
        ),
        _ => head.child(el::el().grow(1.)),
    };

    match m.page {
        Page::Processes => {
            let end_label = if m.ending() { "Force quit…" } else { "End task" };
            head = head
                .child(parts::enabled(
                    button(end_label, "head-end", |m| m.end(false)),
                    m.can_end_selected(),
                ))
                .child(if m.window.size().0 < 1180. {
                    parts::tool(Icon::Add, "Run new task (Ctrl+N)", new_task).key("run")
                } else {
                    Button::new("Run new task")
                        .key("run")
                        .kind(ButtonKind::Gray)
                        .icon(Icon::Add)
                        .on_press(new_task)
                        .build()
                        .tooltip("Run new task (Ctrl+N)")
                })
                .child(parts::chosen(
                    parts::tool(Icon::Layers, "Process tree (Ctrl+T)", |m: &mut App| {
                        m.table.tree = !m.table.tree;
                        m.arrange(false)
                    })
                    .key("tree"),
                    m.table.tree,
                ))
                .child(
                    parts::tool(Icon::Controls, "Choose columns", |m: &mut App| {
                        m.prompt = Some(Prompt::Columns)
                    })
                    .key("columns"),
                );
        }
        Page::Performance => {
            if m.device == "CPU" && !m.sample.cores.is_empty() {
                head = head.child(
                    Segmented::new("CPU graphs", ["Overall", "Cores"], m.cores as usize)
                        .key("cores")
                        .on_change(|m: &mut App, i| m.cores = i == 1)
                        .build()
                        .w(156.),
                );
            }
            head = head.child(
                Segmented::new("History", crate::performance::RANGES, m.history.range)
                    .key("range")
                    .on_change(|m: &mut App, i| {
                        m.history.range = i;
                        m.history.reset()
                    })
                    .build()
                    .w(270.),
            );
        }
        Page::AppHistory => {
            head = head.child(button(
                "Clear history",
                "clear-history",
                App::clear_app_history,
            ));
        }
        Page::Startup => {
            if let Some(ms) = m.boot_report.as_ref().and_then(|b| b.bios_ms) {
                head = head.child(quiet(format!("Last BIOS time: {:.1} s", ms as f64 / 1000.)));
            }
        }
        Page::Users => {
            head = head.child(parts::enabled(
                button("Show processes", "head-drill", App::drill),
                m.table.selected().is_some(),
            ));
        }
        Page::Details => {
            if m.table.owner.is_some() {
                head = head.child(button("All users", "all-users", |m| {
                    m.table.owner = None;
                    m.arrange(false);
                }));
            }
            let end_label = if m.ending() { "Force quit…" } else { "End task" };
            head = head
                .child(parts::enabled(
                    button(end_label, "head-end", |m| m.end(false)),
                    m.can_end_selected(),
                ))
                .child(if compact {
                    parts::tool(Icon::Add, "Run new task (Ctrl+N)", new_task).key("run")
                } else {
                    Button::new("Run new task")
                        .key("run")
                        .kind(ButtonKind::Gray)
                        .icon(Icon::Add)
                        .on_press(new_task)
                        .build()
                        .tooltip("Run new task (Ctrl+N)")
                })
                .child(
                    parts::tool(Icon::Controls, "Choose columns", |m: &mut App| {
                        m.prompt = Some(Prompt::Columns)
                    })
                    .key("columns"),
                );
        }
        Page::Services => {
            if let Some(row) = m.table.selected() {
                let svc = &m.services[row.index()];
                head = head.child(parts::enabled(
                    button("Show host", "head-host", App::drill),
                    svc.pid != 0,
                ));
                for verb in [Verb::Start, Verb::Stop, Verb::Restart] {
                    if (svc.state == "Stopped") == (verb == Verb::Start) {
                        head = head.child(button(verb.label(), verb.label(), move |m| {
                            m.change_service(verb)
                        }));
                    }
                }
            }
        }
        Page::Slow => {
            head = head.child(button("Check again", "slow-refresh", |m| {
                m.load_boot_report();
                m.refresh();
            }));
        }
        Page::Glaze => {}
    }
    content = content.child(head);

    if narrow && m.page.searches() {
        content = content.child(
            SearchField::new("")
                .key("search")
                .placeholder("Search")
                .on_submit(App::lookup)
                .value(m.table.query.clone())
                .on_input(App::filter)
                .build(),
        );
    }

    if m.page == Page::Glaze {
        content = content.child(performance::glaze(m));
    }

    if m.page == Page::Performance {
        content = content.child(performance::performance(m));
    } else if m.page == Page::Slow {
        content = content.child(performance::slow_page(m));
    } else if m.table.rows.is_empty() {
        let empty = if m.loading {
            el::el()
        } else if m.table.filter != Filter::All {
            parts::empty(
                Icon::Search,
                "No matches",
                "Try showing all processes.",
                Some(button("Show all", "all", |m| {
                    m.table.filter = Filter::All;
                    m.arrange(false)
                })),
            )
        } else if !m.table.query.is_empty() {
            parts::empty(
                Icon::Search,
                "No matches",
                "Try a different name or clear the search.",
                Some(button("Clear search", "clear", |m| m.filter(""))),
            )
        } else {
            parts::empty(
                Icon::Apps,
                "Nothing to show",
                "Refresh to check for changes.",
                Some(button("Refresh", "retry", App::refresh)),
            )
        };
        content = content.child(empty.h(0.).grow(1.));
    } else {
        let fields = columns(m);
        content = content
            .child(header(m, &fields))
            .child(
                el::variable_list("items", &m.rows, |i| entry(m, i, &fields))
                    .on_key(keys)
                    .h(0.)
                    .grow(1.)
                    .w_full(),
            );
        if let Some(r) = m.table.selected() {
            content = content.child(inspector(m, r));
        }
    }

    if m.page == Page::AppHistory {
        content = content.child(
            quiet("Totals include apps closed since Task Manager opened.")
                .wrap(2),
        );
    }
    if m.page == Page::Startup {
        content = content.child(
            quiet("Changes for all users may need administrator access.")
                .wrap(2),
        );
    }
    if m.busy || !m.notice.is_empty() {
        content = content.child(
            line()
                .gap(8.)
                .child(
                    text(if m.busy {
                        "Working…".into()
                    } else {
                        m.notice.clone()
                    })
                    .tooltip(m.notice.clone())
                    .wrap(2)
                    .min_w(0.)
                    .grow(1.)
                    .font(TextRole::Footnote),
                )
                .child(parts::tool(Icon::Close, "Dismiss", |m: &mut App| {
                    m.notice.clear()
                })),
        );
    }
    content
}

fn columns(m: &App) -> Vec<(Column, f32)> {
    use Column::*;
    let win_w = m.window.size().0;
    let rail_w = if m.rail_wide && win_w >= 640. { 184. } else { 46. };
    let wide = (win_w - rail_w) >= 880.;
    let mut fields = vec![(Name, 0.)];
    match m.page {
        Page::AppHistory => {
            fields.extend([
                (CpuTime, 92.),
                (IoTotal, 96.),
                (PeakMemory, 102.),
                (Status, 82.),
            ]);
        }
        Page::Details => {
            fields.extend([
                (Pid, 64.),
                (Status, 110.),
                (User, if wide { 142. } else { 100. }),
                (Threads, 66.),
                (Handles, 72.),
            ]);
            if wide {
                fields.extend([(Cpu, 66.), (Memory, 86.)]);
            }
        }
        Page::Services => {
            fields.extend([(Status, 92.), (Mode, 96.), (Pid, 66.)]);
            if wide {
                fields.push((User, 152.));
            }
        }
        Page::Startup => fields.extend([
            (Publisher, if wide { 210. } else { 136. }),
            (Scope, 112.),
            (Enabled, 64.),
        ]),
        Page::Users => {
            fields.extend([(Count, 84.), (Cpu, 68.), (Memory, 88.), (Disk, 86.)]);
        }
        _ => {
            // Processes & Glaze: CPU, Memory, Disk, Network, GPU
            fields.extend([
                (Cpu, 66.),
                (Memory, 82.),
                (Disk, 82.),
                (Network, 76.),
                (Gpu, 64.),
            ]);
        }
    }
    if matches!(m.page, Page::Processes | Page::Details) {
        if let Some(selected) = &m.columns[usize::from(m.page == Page::Details)] {
            fields.truncate(1);
            fields.extend(selected.iter().map(|&c| {
                (
                    c,
                    match c {
                        Memory | Disk => 84.,
                        Network => 76.,
                        User | Status => 112.,
                        _ => 68.,
                    },
                )
            }));
        }
        let mut room = (win_w - rail_w - 20. - 180.).max(140.);
        fields.retain(|&(c, w)| {
            if c == Name {
                return true;
            }
            if w > room {
                return false;
            }
            room -= w;
            true
        });
    }
    fields
}

fn cell(c: Column, w: f32) -> View {
    let cell = line().pad_x(8.).w(w).min_w(0.).justify(if c.numeric() {
        Justify::End
    } else {
        Justify::Start
    });
    if c == Column::Name {
        cell.grow(1.)
    } else {
        cell
    }
}

fn header(m: &App, fields: &[(Column, f32)]) -> View {
    use Column::*;
    let s = &m.sample;
    let summary = m.page == Page::Processes;
    let height = if summary { 38. } else { 28. };
    line().h(height).children(fields.iter().map(|&(c, w)| {
        if c == End {
            return el::el().w(w);
        }
        let value = match c {
            Name if summary => {
                let rows = m.table.rows.iter().filter(|r| r.selectable() && !r.child);
                let apps = rows.clone().filter(|r| r.app).count();
                let other = rows.count().saturating_sub(apps);
                format!(
                    "{apps} {} · {other} background",
                    if apps == 1 { "app" } else { "apps" }
                )
            }
            Cpu => percent_int(s.cpu),
            Memory if s.physical > 0 => {
                format!("{:.0}%", 100. - 100. * s.free as f64 / s.physical as f64)
            }
            Disk => {
                let active = s
                    .devices
                    .iter()
                    .filter(|d| d.kind == Kind::Disk)
                    .filter_map(|d| d.active)
                    .reduce(f64::max);
                if active.is_some() {
                    percent_int(active)
                } else {
                    rate(
                        s.devices
                            .iter()
                            .filter(|d| d.kind == Kind::Disk)
                            .map(|d| d.value)
                            .reduce(|a, b| a + b),
                    )
                }
            }
            Network => rate(
                s.devices
                    .iter()
                    .filter(|d| d.kind == Kind::Network)
                    .map(|d| d.value)
                    .reduce(|a, b| a + b),
            ),
            Gpu => percent_int(
                s.devices
                    .iter()
                    .filter(|d| d.kind == Kind::Gpu)
                    .map(|d| d.value)
                    .reduce(f64::max),
            ),
            _ => String::new(),
        };
        let mut label = line().gap(3.);
        if m.table.column == c {
            label = label.child(
                icon(if m.table.desc {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronUp
                })
                .size(12.)
                .color(token::ACCENT),
            );
        }
        label = label.child(
            text(c.label())
                .font(TextRole::Caption)
                .color(token::SECONDARY),
        );
        let mut group = col().gap(1.).align(if c.numeric() {
            Align::End
        } else {
            Align::Start
        });
        if summary && !value.is_empty() {
            group = group.child(
                text(value)
                    .font(if c == Name {
                        TextRole::Footnote
                    } else {
                        TextRole::Headline
                    })
                    .color(if c == Name {
                        token::SECONDARY
                    } else {
                        token::LABEL
                    }),
            );
        }
        let hint = match c {
            Disk => "Physical disk active time above. Process rows show read/write I/O rate.",
            Network => "Total network adapter rate above. Per-process network speed needs administrator rights.",
            _ => c.label(),
        };
        cell(c, w)
            .key(format!("sort/{}", c.label()))
            .radius(5.)
            .h(height)
            .role(Role::Button)
            .label(c.label())
            .tooltip(hint)
            .hovered(|e| e.fill(parts::HOVER))
            .on_press(move |m: &mut App| {
                m.table.sort(c);
                m.arrange(false);
            })
            .child(group.child(label))
    }))
}

fn name(m: &App, r: &Row) -> View {
    let i = r.index();
    let mut leading = line().gap(6.).w_full().min_w(0.);
    let title = r.title.clone();
    if m.page.process() {
        let p = &m.sample.tasks[i];
        if m.page == Page::Processes {
            let id = p.id;
            leading = leading.child(if m.table.tree && r.depth > 0 {
                let deep = 16. + (r.depth.min(6) as f32) * 14.;
                line()
                    .w(deep)
                    .min_w(deep)
                    .justify(Justify::End)
                    .child(icon(Icon::ChevronRight).size(11.).color(token::TERTIARY))
            } else if r.members.len() > 1 {
                let open = m.table.expanded.contains(&id);
                line()
                    .size(28.)
                    .min_w(28.)
                    .justify(Justify::Center)
                    .key(format!("expand/{}", id.0))
                    .role(Role::Button)
                    .label(if open { "Collapse" } else { "Expand" })
                    .expanded(open)
                    .on_press(move |m: &mut App| m.toggle(id))
                    .child(
                        icon(if open {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronRight
                        })
                        .size(14.)
                        .color(token::SECONDARY),
                    )
            } else {
                let deep = if r.child { 42. } else { 28. };
                el::el().w(deep).min_w(deep)
            });
        }
        let glyph = if p.info.glaze {
            Icon::Layers
        } else if r.app {
            Icon::Window
        } else {
            Icon::Settings
        };
        leading = leading.child(m.icon(&p.info.path).map_or_else(
            || icon(glyph).size(16.).min_w(16.).color(token::SECONDARY),
            |img| el::image(img).size(16.).min_w(16.),
        ));
    } else if m.page == Page::Users {
        leading = leading.child(icon(Icon::User).size(16.).color(token::SECONDARY));
    } else if m.page == Page::AppHistory {
        leading = leading.child(m.icon(&r.detail).map_or_else(
            || icon(Icon::Apps).size(15.).color(token::SECONDARY),
            |img| el::image(img).size(16.),
        ));
    }

    let name_el = text(title.clone())
        .font(TextRole::Callout)
        .tooltip(if m.page == Page::Details && !m.sample.tasks[i].info.command.is_empty() {
            m.sample.tasks[i].info.command.clone()
        } else if m.page == Page::Services && m.services[i].name != title {
            format!("{} ({})", title, m.services[i].name)
        } else if m.page == Page::Processes && m.sample.tasks[i].info.name != title {
            format!("{} ({})", title, m.sample.tasks[i].info.name)
        } else {
            title
        })
        .min_w(0.);
    leading = leading.child(name_el);

    if m.page == Page::Processes && r.members.len() > 1 {
        let count_str = format!("({})", r.members.len());
        let w = (count_str.len() as f32 * 6.5 + 4.).max(22.);
        leading = leading.child(
            text(count_str)
                .font(TextRole::Caption)
                .color(token::SECONDARY)
                .w(w)
                .min_w(w),
        );
    }
    if m.page == Page::Processes {
        let p = &m.sample.tasks[i];
        if p.hung {
            leading = leading.child(
                text("Not responding")
                    .font(TextRole::Caption)
                    .color(Paint::Theme(|t| t.color.warning))
                    .w(92.),
            );
        } else if p.suspended {
            leading = leading.child(
                text("Frozen")
                    .font(TextRole::Caption)
                    .color(token::SECONDARY)
                    .w(44.),
            );
        }
    }
    if r.child || (m.table.tree && m.window.size().0 > 960.) {
        leading = leading.child(
            text(m.sample.tasks[i].id.0.to_string())
                .font(TextRole::Caption)
                .color(token::TERTIARY),
        );
    }
    leading
}

fn entry(m: &App, index: usize, fields: &[(Column, f32)]) -> View {
    use Column::*;
    let r = &m.table.rows[index];

    // Collapsible group header row (Apps, Background processes, Windows processes)
    if r.header
        && let Some(group) = r.group
    {
        let open = !m.table.collapsed_groups.contains(&group);
        return line()
            .key(r.key.clone())
            .h(super::app::ROW_HEIGHT)
            .pad_x(8.)
            .gap(8.)
            .radius(7.)
            .role(Role::Button)
            .label(format!("{} ({})", r.title, r.count))
            .expanded(open)
            .hovered(|e| e.fill(parts::HOVER))
            .on_press(move |m: &mut App| m.toggle_group(group))
            .child(
                icon(if open {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                })
                .size(13.)
                .color(token::SECONDARY),
            )
            .child(
                text(format!("{} ({})", r.title, r.count))
                    .font(TextRole::Subheadline)
                    .color(token::SECONDARY),
            );
    }

    let i = r.index();
    let selected = m.table.selected.as_ref() == Some(&r.key);
    let height = super::app::ROW_HEIGHT;
    let mut item = line()
        .key(r.key.clone())
        .h(height)
        .radius(5.)
        .role(Role::ListItem)
        .label(r.title.clone())
        .selected(selected)
        .on_key(move |m: &mut App, key, _| {
            if key != KeyCode::ENTER {
                return Handled::No;
            }
            let row = &m.table.rows[index];
            if !row.selectable() {
                return Handled::No;
            }
            m.table.selected = Some(row.key.clone());
            match m.page {
                Page::Users => m.drill(),
                Page::Services if m.services[row.index()].pid != 0 => m.drill(),
                Page::Startup => m.toggle_startup(row.index()),
                _ if m.page.process() && row.app => m.act(Action::Switch),
                _ => {}
            }
            Handled::Yes
        })
        .on_press(move |m: &mut App| {
            let key = m.table.rows[index].key.clone();
            m.table.selected = if m.table.selected.as_ref() == Some(&key) {
                None
            } else {
                Some(key)
            };
        })
        .on_context_menu(move |m: &mut App, x, y| {
            m.table.selected = Some(m.table.rows[index].key.clone());
            m.menu = Some((x, y));
        });
    item = if selected {
        item.fill(parts::CHOSEN)
    } else {
        item.hovered(|e| e.fill(parts::HOVER))
    };

    for &(c, w) in fields {
        let mut area = cell(c, w).h(height);
        let s = &m.sample;
        let t = || &s.tasks[i];
        let body = match c {
            Name => name(m, r),
            End => el::el(),
            Enabled => {
                let a = &m.startup[i];
                let on = a.enabled.unwrap_or_default();
                let track = el::el().w(40.).h(24.).radius(12.)
                    .fill(if on { token::ACCENT } else { token::FILL })
                    .child(el::el().size(20.).radius(10.).fill(token::KNOB).absolute(if on { 18. } else { 2. }, 2.));
                let switch = line().w(40.).h(28.)
                    .key(format!("switch/{}", r.key))
                    .role(Role::Switch).label(a.name.clone()).checked(on)
                    .on_press(move |m: &mut App| m.toggle_startup(i))
                    .child(track);
                parts::enabled(switch, a.enabled.is_some() && !m.busy)
            }
            _ => {
                let value = match c {
                    Cpu => percent(r.usage.cpu),
                    Memory => size(r.usage.memory),
                    Disk => rate(r.usage.io),
                    Network => rate(r.usage.network),
                    Gpu => percent(r.usage.gpu),
                    CpuTime => rows::cpu_time(r.cpu_ticks),
                    IoTotal => size(r.io_bytes),
                    PeakMemory => size(r.peak_memory),
                    Count => r.members.len().to_string(),
                    Pid if m.page == Page::Services => match m.services[i].pid {
                        0 => "—".into(),
                        pid => pid.to_string(),
                    },
                    Mode => m.services[i].mode.into(),
                    User if m.page == Page::Services => m.services[i].user.clone(),
                    Status if m.page == Page::Services => m.services[i].state.into(),
                    Status if m.page == Page::AppHistory => {
                        if r.running { "Running" } else { "Ended" }.into()
                    }
                    Pid => t().id.0.to_string(),
                    Status => status(t()).into(),
                    User => t().info.user.clone(),
                    Threads => t().threads.to_string(),
                    Handles => t().handles.to_string(),
                    Publisher => m.startup[i].publisher.clone(),
                    Scope => scope(&m.startup[i]).into(),
                    _ => unreachable!(),
                };
                // Heat shading proportional to resource share (calm and readable in dark & light)
                let share = match c {
                    Cpu => r.usage.cpu.unwrap_or(0.) / 100.,
                    Gpu => r.usage.gpu.unwrap_or(0.) / 100.,
                    Memory => r.usage.memory as f64 / s.physical.max(1) as f64,
                    Disk => (r.usage.io.unwrap_or(0.) / 25e6).min(1.),
                    Network => (r.usage.network.unwrap_or(0.) / 25e6).min(1.),
                    _ => 0.,
                };
                if share > 0.005 && !selected {
                    let level = (share.sqrt() as f32 * 0.24).clamp(0.05, 0.24);
                    area = area.child(
                        el::el()
                            .absolute(1., 1.)
                            .w(w - 2.)
                            .h(height - 4.)
                            .radius(4.)
                            .fill(Paint::Theme(|t| {
                                if t.color.monochrome {
                                    t.color.label
                                } else {
                                    t.color.warning
                                }
                            }))
                            .opacity(level),
                    );
                }
                let label = text(value.clone())
                    .font(TextRole::Footnote)
                    .min_w(0.)
                    .w_full();
                if c.numeric() {
                    let styled = label.text_align(TextAlign::End);
                    if c == Network && r.usage.network.is_none() {
                        styled
                            .color(token::TERTIARY)
                            .tooltip("Per-process network speed requires administrator rights.")
                    } else {
                        styled.color(token::LABEL)
                    }
                } else if c == Status && value == "Not responding" {
                    label
                        .tooltip(value)
                        .color(Paint::Theme(|t| t.color.warning))
                } else {
                    label.tooltip(value).color(token::SECONDARY)
                }
            }
        };
        item = item.child(area.child(body));
    }
    item
}

fn inspector(m: &App, r: &Row) -> View {
    let i = r.index();
    let mut bar = line().gap(6.);
    let detail = match m.page {
        Page::AppHistory => {
            if r.detail.is_empty() {
                format!("{} · {} active", r.title, r.count)
            } else {
                format!("{} · {}", r.title, r.detail)
            }
        }
        Page::Services => {
            let svc = &m.services[i];
            format!(
                "{} · {} · Depends on {}",
                svc.name,
                svc.user,
                if svc.dependencies.is_empty() {
                    "none"
                } else {
                    &svc.dependencies
                }
            )
        }
        Page::Users => r.title.clone(),
        Page::Startup => {
            let a = &m.startup[i];
            format!(
                "{} · {} · {}",
                a.source.replace("StartupFolder", "Startup folder"),
                if a.added.is_empty() {
                    "Date unavailable".into()
                } else {
                    format!("Added {}", a.added)
                },
                a.location
            )
        }
        _ => {
            let t = &m.sample.tasks[i];
            if t.window.is_some() {
                bar = bar.child(parts::tool(
                    Icon::External,
                    "Switch to window",
                    |m: &mut App| m.act(Action::Switch),
                ));
            }
            bar = bar.child(parts::tool(Icon::More, "More actions", |m: &mut App| {
                let (w, h) = m.window.size();
                m.menu = Some((w - 260., h - 56.));
            }));
            let place = if m.page == Page::Details {
                &t.info.command
            } else {
                &t.info.path
            };
            // Windows keeps some of these from other programs: leave out what is unknown.
            [
                t.info.name.clone(),
                format!("PID {}", t.id.0),
                t.info.user.to_string(),
                format!("{} committed", size(t.private)),
                place.to_string(),
            ]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
        }
    };
    let tooltip = if m.page.process() {
        let p = &m.sample.tasks[i];
        let started = UNIX_EPOCH
            + Duration::from_nanos(
                p.id.1
                    .saturating_sub(116444736000000000)
                    .saturating_mul(100),
            );
        let at = glaze_app::when::local(started);
        format!(
            "{} threads · {} handles · Started {} {}\n{}",
            p.threads,
            p.handles,
            glaze_app::when::date(&at),
            glaze_app::when::time(&at),
            if p.info.command.is_empty() {
                &p.info.path
            } else {
                &p.info.command
            }
        )
    } else {
        detail.clone()
    };
    line()
        .h(42.)
        .pad_x(14.)
        .gap(10.)
        .radius(9.)
        .fill(parts::SIDE)
        .child(
            text(detail)
                .tooltip(tooltip)
                .font(TextRole::Footnote)
                .color(token::SECONDARY)
                .w(0.)
                .grow(1.)
                .min_w(0.),
        )
        .child(bar)
}

fn menu(m: &App, r: &Row) -> Menu<App> {
    let mut menu = Menu::new().on_dismiss(|m: &mut App| m.menu = None);
    let i = r.index();
    match m.page {
        Page::AppHistory => menu.item(
            MenuItem::new("Clear history")
                .on_press(App::clear_app_history),
        ),
        Page::Users => menu.item(MenuItem::new("Show processes").on_press(App::drill)),
        Page::Services => {
            let svc = &m.services[i];
            for v in [Verb::Start, Verb::Stop, Verb::Restart] {
                menu = menu.item(
                    MenuItem::new(v.label())
                        .disabled((v == Verb::Start) != (svc.state == "Stopped"))
                        .on_press(move |m: &mut App| m.change_service(v)),
                );
            }
            menu = menu.section("Start type");
            for v in [Verb::Automatic, Verb::Manual, Verb::Disabled] {
                menu = menu.item(
                    MenuItem::new(v.label())
                        .radio(svc.mode == v.label())
                        .disabled(svc.mode == v.label() || svc.mode == "—")
                        .on_press(move |m: &mut App| m.change_service(v)),
                );
            }
            menu.separator().item(
                MenuItem::new("Show host process")
                    .disabled(svc.pid == 0)
                    .on_press(App::drill),
            )
        }
        Page::Startup => menu.item(
            MenuItem::new(if m.startup[i].enabled == Some(true) {
                "Disable"
            } else {
                "Enable"
            })
            .disabled(m.startup[i].enabled.is_none())
            .on_press(move |m: &mut App| m.toggle_startup(i)),
        ),
        _ => {
            let task = &m.sample.tasks[i];
            let item = |label: &'static str, a| {
                MenuItem::new(label).on_press(move |m: &mut App| m.act(a))
            };
            if task.window.is_some() {
                menu = menu.item(item("Switch to window", Action::Switch).icon(Icon::External));
            }
            if !task.info.protected {
                menu = menu.item(
                    MenuItem::new(if m.ending() {
                        "Force quit…"
                    } else {
                        "End task"
                    })
                    .shortcut("Del")
                    .on_press(|m: &mut App| m.end(false)),
                );
                menu = menu.item(
                    MenuItem::new("End process tree…").on_press(App::end_tree),
                );
                if r.members.len() > 1 {
                    menu = menu.item(
                        MenuItem::new(if m.ending() {
                            "Force quit whole app…"
                        } else {
                            "End whole app"
                        })
                        .on_press(|m: &mut App| m.end(true)),
                    );
                }
                if (task.window.is_some() || task.info.name.eq_ignore_ascii_case("explorer.exe"))
                    && !task.info.command.is_empty()
                {
                    let t = task.clone();
                    menu = menu.item(MenuItem::new("Restart…").on_press(move |m: &mut App| {
                        m.prompt = Some(Prompt::Restart(t.clone()))
                    }));
                }
                if !task.info.windows {
                    let t = task.clone();
                    menu = menu.item(if task.suspended {
                        item("Continue", Action::Freeze(false))
                    } else {
                        MenuItem::new("Freeze…")
                            .on_press(move |m: &mut App| m.prompt = Some(Prompt::Freeze(t.clone())))
                    });
                }
                menu = menu
                    .separator()
                    .item(item("Enable efficiency mode", Action::Efficiency(true)))
                    .item(item("Disable efficiency mode", Action::Efficiency(false)))
                    .item(
                        MenuItem::new("Set priority…")
                            .on_press(|m: &mut App| m.prompt = Some(Prompt::Priority)),
                    )
                    .item(MenuItem::new("Set affinity…").on_press(App::affinity));
                // Only while the desktop makes busy programs wait at all.
                if let Some(never) = m.never_waits(&task.info.name) {
                    menu = menu.item(
                        MenuItem::new("Never make it wait")
                            .checked(never)
                            .on_press(App::toggle_never_waits),
                    );
                }
                menu = menu
                    .item(MenuItem::new("Save diagnostic dump…").on_press(App::dump));
            }
            let no_path = task.info.path.is_empty();
            menu = menu.separator();
            if m.page == Page::Processes {
                menu = menu.item(MenuItem::new("Go to details").on_press(App::go_to_details));
            }
            menu.item(
                item("Open file location", Action::Reveal)
                    .icon(Icon::Folder)
                    .disabled(no_path),
            )
            .item(item("Search online", Action::Search).icon(Icon::Globe))
            .item(item("Properties", Action::Properties).disabled(no_path))
            .item(
                item("Copy details", Action::Copy)
                    .icon(Icon::Copy)
                    .shortcut("Ctrl+C"),
            )
            .item(
                MenuItem::new("What is this?")
                    .key("about")
                    .icon(Icon::Info)
                    .on_press(App::about),
            )
        }
    }
}

fn prompt(m: &App, p: &Prompt) -> Overlay<App> {
    let cancel = |m: &mut App| m.prompt = None;
    let dialog = |title: &str, body: String, label: &str| {
        Dialog::new(title.to_string(), body, cancel).confirm(label.to_string(), App::confirm)
    };
    match p {
        Prompt::About(info) => {
            let mut body = panel(&info.name)
                .child(text(crate::about::description(&info.name)).wrap(5))
                .child(
                    quiet(format!(
                        "Publisher · {}\nSignature · {}\n{}",
                        info.publisher, info.signature, info.folder
                    ))
                    .wrap(5),
                );
            if !info.answer.is_empty() {
                body = body.child(text(info.answer.clone()).selectable());
            }
            if let Some(provider) = info.provider {
                body = body.child(button("Ask", "ask", App::ask).tooltip(format!(
                    "Send program name, publisher and redacted folder to {provider}"
                )));
            }
            el::dialog(
                body.child(button("Done", "done", cancel))
                    .max_h(m.window.size().1 - 32.)
                    .scroll(el::Axis::Vertical),
            )
            .on_dismiss(cancel)
        }
        Prompt::Mode(verb, name) => dialog(
            "Change start type?",
            format!(
                "Set {name} to {}? Services that depend on it may be affected.",
                verb.label()
            ),
            "Change",
        )
        .build(),
        Prompt::Freeze(t) => dialog(
            "Freeze process?",
            format!(
                "{} will stop responding until you choose Continue. Other apps may have to wait.",
                t.info.name
            ),
            "Freeze",
        )
        .build(),
        Prompt::Adapter(a, false) => dialog(
            "Turn off this display adapter?",
            format!(
                "{} is turned off in Device Manager. No screen uses it now, and one that is connected to it later stays dark until it is turned on again here. The memory comes back when Windows restarts.",
                a.name
            ),
            "Turn off",
        )
        .build(),
        Prompt::Adapter(a, true) => dialog(
            "Turn on this display adapter?",
            format!("Windows uses {} again. Screens may flicker for a moment.", a.name),
            "Turn on",
        )
        .build(),
        Prompt::Restart(t) => dialog(
            "Restart app?",
            format!(
                "Save your work first. {} will be asked to close and then reopened with its original arguments.",
                t.info.name
            ),
            "Restart",
        )
        .build(),
        Prompt::Close(tasks) => dialog(
            "Unsaved changes?",
            format!(
                "{} may have unsaved work. Ask the app to close?",
                tasks[0].info.name
            ),
            "Ask to close",
        )
        .build(),
        Prompt::Affinity(t, current, all) => {
            let mut grid = el::grid(4).gap(8.);
            for i in 0..usize::BITS {
                let bit = 1usize << i;
                if all & bit == 0 {
                    continue;
                }
                grid = grid.child(
                    Checkbox::new(format!("CPU {i}"), current & bit != 0)
                        .on_toggle(move |m: &mut App| {
                            if let Some(Prompt::Affinity(_, mask, _)) = &mut m.prompt {
                                *mask ^= bit
                            }
                        })
                        .build(),
                );
            }
            el::dialog(
                panel("Set affinity")
                    .child(quiet(t.info.name.clone()))
                    .child(grid.max_h(210.).scroll(el::Axis::Vertical))
                    .child(
                        line()
                            .gap(8.)
                            .child(button("Cancel", "cancel", cancel))
                            .child(parts::enabled(
                                button("Apply", "apply", App::confirm),
                                *current != 0,
                            )),
                    ),
            )
            .on_dismiss(cancel)
        }
        Prompt::Columns => {
            use Column::*;
            let index = usize::from(m.page == Page::Details);
            let chosen = m.columns[index]
                .clone()
                .unwrap_or_else(|| columns(m).into_iter().skip(1).map(|v| v.0).collect());
            let mut choices = el::grid(2).gap(12.);
            for c in [
                Cpu, Memory, Disk, Network, Gpu, Pid, Status, User, Threads, Handles,
            ] {
                let initial = chosen.clone();
                choices = choices.child(
                    Checkbox::new(c.label(), chosen.contains(&c))
                        .key(format!("column/{}", c.label()))
                        .on_toggle(move |m: &mut App| {
                            let selected = m.columns[index].get_or_insert_with(|| initial.clone());
                            if selected.contains(&c) {
                                selected.retain(|&v| v != c)
                            } else {
                                selected.insert(0, c)
                            }
                            m.rows.invalidate();
                        })
                        .build(),
                );
            }
            el::dialog(
                panel("Columns")
                    .child(
                        quiet("New choices come first. Widen the window for more columns.")
                            .wrap(2),
                    )
                    .child(choices)
                    .child(
                        line()
                            .gap(8.)
                            .child(button("Defaults", "defaults", move |m| {
                                m.columns[index] = None
                            }))
                            .child(button("Done", "done", cancel)),
                    ),
            )
            .on_dismiss(cancel)
        }
        Prompt::Ended(name, detail) => dialog(
            name,
            format!("{detail}\n{}", crate::about::description(name)),
            "Done",
        )
        .build(),
        Prompt::End(tasks) => {
            let count = if tasks.len() > 1 {
                format!(" and {} more", tasks.len() - 1)
            } else {
                String::new()
            };
            let warning = if tasks[0].info.windows {
                "This is a part of Windows, which may misbehave until you sign in again."
            } else {
                "Unsaved work will be lost."
            };
            dialog(
                "Force quit?",
                format!(
                    "{warning} End {} (PID {}){count}?",
                    tasks[0].info.name, tasks[0].id.0
                ),
                "Force quit",
            )
            .destructive(true)
            .build()
        }
        Prompt::EndTree(tasks) => {
            let extra = tasks.len().saturating_sub(1);
            let children = if extra == 0 {
                String::new()
            } else if extra == 1 {
                " and 1 child process".into()
            } else {
                format!(" and {extra} child processes")
            };
            dialog(
                "End process tree?",
                format!(
                    "Unsaved work will be lost. End {} (PID {}){children}?",
                    tasks[0].info.name, tasks[0].id.0
                ),
                "End tree",
            )
            .destructive(true)
            .build()
        }
        Prompt::Index(plan) => {
            let (title, hint) = if plan.restoring() {
                (
                    "Restore indexing?",
                    "Only matching items will be restored. Replaced files are skipped.",
                )
            } else {
                (
                    "Reduce indexing?",
                    "File contents may disappear from search. Subfolders are unchanged. You can restore this here.",
                )
            };
            dialog(
                title,
                format!(
                    "{hint}\n{} items · {}\n{}",
                    plan.ids.len(),
                    size(plan.bytes),
                    plan.folder.display()
                ),
                "Apply",
            )
            .build()
        }
        Prompt::Efficiency(edit) => {
            if edit.undo.is_some() {
                dialog(
                    "Undo efficiency mode?",
                    "Restore the settings from before this edit.".into(),
                    "Undo",
                )
                .build()
            } else {
                dialog(
                    "Use efficiency mode?",
                    "Set Glaze to 24 FPS and efficient power mode. Pause on battery, during games and in full screen.".into(),
                    "Apply",
                )
                .build()
            }
        }
        Prompt::Priority => {
            let mut content = panel("Set priority");
            for (i, (label, _)) in PRIORITIES.iter().enumerate() {
                content = content.child(button(label, label, move |m| {
                    m.prompt = None;
                    m.act(Action::Priority(i));
                }));
            }
            el::dialog(content.child(button("Cancel", "cancel", cancel))).on_dismiss(cancel)
        }
        Prompt::Run => run(m),
    }
}

fn panel(title: &str) -> View {
    col()
        .w(420.)
        .pad(20.)
        .gap(12.)
        .radius(14.)
        .fill(token::SURFACE)
        .shadow_level(glaze_app::glaze_ui::ShadowLevel::Dialog)
        .role(Role::Dialog)
        .label(title.to_string())
        .child(text(title.to_string()).font(TextRole::Title2))
}

fn run(m: &App) -> Overlay<App> {
    let cancel = |m: &mut App| m.prompt = None;
    let content = panel("Run new task")
        .child(
            line()
                .gap(8.)
                .align(Align::End)
                .child(
                    TextField::new("Program")
                        .key("program")
                        .value(m.run.exe.clone())
                        .placeholder("Program name or path")
                        .on_input(|m: &mut App, t| m.run.exe = t.into())
                        .build()
                        .w(0.)
                        .grow(1.),
                )
                .child(button("Browse…", "browse", App::browse)),
        )
        .child(
            TextField::new("Arguments (optional)")
                .key("arguments")
                .value(m.run.args.clone())
                .on_input(|m: &mut App, t| m.run.args = t.into())
                .build(),
        )
        .child(
            Checkbox::new("Run as administrator", m.run.admin)
                .key("admin")
                .on_toggle(|m: &mut App| m.run.admin = !m.run.admin)
                .build(),
        )
        .child(
            line()
                .justify(Justify::End)
                .gap(8.)
                .child(button("Cancel", "cancel", cancel))
                .child(
                    Button::new("Run")
                        .key("launch")
                        .disabled(m.run.exe.trim().is_empty())
                        .on_press(App::confirm)
                        .build(),
                ),
        );
    el::dialog(content).on_dismiss(cancel)
}

fn keys(m: &mut App, key: KeyCode, tx: &mut Tx) -> Handled {
    if m.prompt.is_some() || m.menu.is_some() {
        return Handled::No;
    }
    let mods = tx.modifiers();
    let ctrl = mods.ctrl;
    if ctrl && key == KeyCode::of('M') {
        m.toggle_small();
    } else if ctrl && key == KeyCode::of('B') && !m.small {
        m.toggle_rail();
    } else if m.page == Page::Performance && !m.small && matches!(key, KeyCode::LEFT | KeyCode::RIGHT)
    {
        m.history.step(key == KeyCode::RIGHT);
    } else if !m.small && m.page == Page::Processes && ctrl && key == KeyCode::of('T') {
        m.table.tree = !m.table.tree;
        m.arrange(false);
    } else if ctrl && (49..=57).contains(&key.0) {
        let idx = (key.0 - 49) as usize;
        if let Some(&page) = Page::ALL.get(idx) {
            m.go(page);
        }
    } else if ctrl && key == KeyCode::TAB {
        let len = Page::ALL.len();
        let next = if mods.shift {
            (m.page as usize + len - 1) % len
        } else {
            (m.page as usize + 1) % len
        };
        m.go(Page::ALL[next]);
    } else if ctrl && key == KeyCode::of('N') {
        new_task(m);
    } else if ctrl && key == KeyCode::of('P') {
        m.pause();
    } else if key == KeyCode(0x74) {
        m.refresh();
    } else if (ctrl || mods.alt) && key == KeyCode::of('F') && m.page.searches() && !m.small {
        tx.focus("search");
    } else if key == KeyCode::ESCAPE {
        m.history.reset();
        m.table.selected = None;
        m.notice.clear();
        tx.blur();
    } else if matches!(
        key,
        KeyCode::UP | KeyCode::DOWN | KeyCode::HOME | KeyCode::END | KeyCode::PAGE_UP | KeyCode::PAGE_DOWN
    ) && !m.table.rows.is_empty()
    {
        let selectable: Vec<usize> = m
            .table
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, r)| r.selectable().then_some(i))
            .collect();
        if selectable.is_empty() {
            return Handled::No;
        }
        let pos = m.table.selected.as_ref().and_then(|sel| {
            selectable
                .iter()
                .position(|&idx| &m.table.rows[idx].key == sel)
        });
        let last = selectable.len() - 1;
        let to = match key {
            KeyCode::HOME => 0,
            KeyCode::END => last,
            KeyCode::UP => pos.unwrap_or(0).saturating_sub(1),
            KeyCode::PAGE_UP => pos.unwrap_or(0).saturating_sub(10),
            KeyCode::PAGE_DOWN => pos.map_or(0, |i| (i + 10).min(last)),
            _ => pos.map_or(0, |i| (i + 1).min(last)),
        };
        let k = m.table.rows[selectable[to]].key.clone();
        m.rows.reveal(k.clone());
        m.table.selected = Some(k.clone());
        tx.focus(k);
    } else if m.table.selected().is_some() {
        if key == KeyCode::DELETE && m.page.process() {
            m.end(false);
        } else if ctrl && key == KeyCode::of('C') && m.page.process() {
            m.act(Action::Copy);
        } else if matches!(key, KeyCode::RIGHT | KeyCode::LEFT) && m.page == Page::Processes {
            let t = &m.sample.tasks[m.table.selected().unwrap().index()];
            if m.table.expanded.contains(&t.id) == (key == KeyCode::LEFT) {
                m.toggle(t.id);
            }
        } else {
            return Handled::No;
        }
    } else {
        return Handled::No;
    }
    Handled::Yes
}
