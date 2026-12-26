use crate::{
    app::{App, Page, Prompt},
    devices, disks, registry as reg,
    system::{self, Action},
};
use glaze_app::{
    files::size,
    glaze_ui::{
        Role, TextRole,
        el::{self, Align, Axis, El, Handled, Justify, KeyCode, Tx, col, icon, row, text, token},
        icons::{Icon, IconPath},
    },
    kit::{Button, ButtonKind, SearchField, Switch, TextField},
    parts::{self, TitleBar},
};
use std::sync::Arc;
type View = El<App>;
const DISK: Icon = Icon::Path(&IconPath {
    name: "drive",
    d: "M2 14L5 5h14l3 9v5H2zM2 14h20M6 16v1M10 16v1",
});
fn glyph(p: Page) -> Icon {
    match p {
        Page::Registry => Icon::Layers,
        Page::Events => Icon::Activity,
        Page::Devices => Icon::Cpu,
        Page::Disks => DISK,
        Page::Variables => Icon::Controls,
        Page::Hosts => Icon::Globe,
        Page::Scheduled => Icon::Calendar,
        Page::Connections => Icon::Ethernet,
        Page::Startup => Icon::Power,
        Page::Fonts => Icon::Notes,
    }
}
fn line() -> View {
    row().align(Align::Center).gap(8.)
}
fn quiet(s: impl Into<Arc<str>>) -> View {
    text(s).color(token::SECONDARY).font(TextRole::Footnote)
}
fn flex() -> View {
    el::el().w(0.).grow(1.)
}
fn button(label: &str, f: impl Fn(&mut App) + 'static) -> View {
    Button::new(label.to_string())
        .key(label.to_string())
        .kind(ButtonKind::Gray)
        .on_press(f)
        .build()
}
fn tool(g: Icon, label: &str, f: impl Fn(&mut App) + 'static) -> View {
    parts::tool(g, label.to_owned(), f)
}
fn field(label: &str, key: &str, value: &str, f: impl Fn(&mut App, &str) + 'static) -> View {
    TextField::new(label.to_string())
        .key(key.to_string())
        .value(value.to_string())
        .on_input(f)
        .build()
}
fn choose(label: impl Into<Arc<str>>, active: bool, f: impl Fn(&mut App) + 'static) -> View {
    let label = label.into();
    let item = line()
        .h(38.)
        .pad_x(12.)
        .radius(8.)
        .role(Role::ListItem)
        .label(label.clone())
        .selected(active)
        .on_press(f);
    if active {
        item.fill(parts::CHOSEN)
    } else {
        item.hovered(|e| e.fill(parts::HOVER))
    }
}
fn heading(s: impl Into<Arc<str>>) -> View {
    text(s).font(TextRole::Title2).role(Role::Heading)
}
fn compact(m: &App) -> bool {
    m.window.size().0 < 930.
}
fn empty(m: &App) -> View {
    let (title, hint) = if !m.error.is_empty() {
        ("Couldn’t load this page", m.error.as_str())
    } else if m.loading {
        (
            "Reading from Windows…",
            "The first results will appear here.",
        )
    } else {
        match m.page {
            Page::Registry if m.searching => (
                "No matches",
                "Try a shorter name or search a different branch.",
            ),
            Page::Registry => ("No values", "Use New value to add one."),
            Page::Events => (
                "No matching events",
                "Try a longer time range or a different log.",
            ),
            Page::Devices => (
                "No devices found",
                "Clear the search or show hidden devices.",
            ),
            Page::Disks => ("No disks found", "Connect a drive and refresh."),
            _ if !m.query.is_empty() => ("No matches", "Try another name or clear the search."),
            Page::Variables => (
                "No variables",
                "Choose New for me or New for PC to add one.",
            ),
            Page::Hosts => ("No entries", "Choose Add to give an address a name."),
            Page::Scheduled => ("No scheduled tasks", "Refresh to check again."),
            Page::Connections => ("No connections", "New connections will appear here."),
            Page::Startup => (
                "No start-up records",
                "Windows hasn’t reported a recent start.",
            ),
            Page::Fonts => ("No fonts", "Drop a font file here to install it."),
        }
    };
    parts::empty(
        glyph(m.page),
        title,
        hint.to_owned(),
        (!m.error.is_empty()).then(|| button("Try again", App::refresh)),
    )
    .h(0.)
    .grow(1.)
}
pub fn page(m: &App) -> View {
    let narrow = compact(m);
    let mut title =
        TitleBar::new("System Tools").trailing(tool(Icon::Refresh, "Refresh (F5)", App::refresh));
    if matches!(m.page, Page::Registry | Page::Devices) {
        title = title.trailing(parts::enabled(
            tool(Icon::Undo, "Undo (Ctrl+Z)", App::undo),
            if m.page == Page::Registry {
                !m.history.is_empty()
            } else {
                m.device_undo.is_some()
            },
        ));
    }
    if m.page == Page::Registry {
        title = title.trailing(tool(Icon::Clock, "Change history", |m| {
            m.ask(Prompt::History)
        }))
    }
    let mut side = parts::sidebar(if narrow { 56. } else { 204. })
        .gap(if m.window.size().1 < 510. { 1. } else { 3. });
    for (i, p) in Page::ALL.into_iter().enumerate() {
        let hint = format!("{} (Ctrl+{})", p.title(), (i + 1) % 10);
        let g = glyph(p);
        side = side.child(
            if narrow {
                parts::chosen(tool(g, p.title(), move |m: &mut App| m.go(p)), p == m.page)
            } else {
                parts::place(g, p.title(), None, p == m.page, move |m: &mut App| m.go(p))
            }
            .tooltip(hint),
        )
    }
    // The registry's path stands where other pages have their name: the sidebar says which page
    // this is.
    let mut head = if m.page == Page::Registry {
        address(m)
    } else {
        line().h(36.).child(text(m.page.title()).font(TextRole::Title1).role(Role::Heading))
    };
    let detail = match m.page {
        Page::Registry if m.searching => format!("{} matches", m.hits.len()),
        Page::Registry => format!(
            "{} keys   ·   {} values",
            m.key.keys.len(),
            m.key.values.len()
        ),
        Page::Events => format!(
            "{} events",
            m.groups.rows.iter().map(|e| e.count).sum::<usize>()
        ),
        Page::Devices => format!(
            "{} devices   ·   {} need attention",
            m.devices.len(),
            m.devices.iter().filter(|d| d.code > 0).count()
        ),
        Page::Disks => format!("{} disks", m.disks.len()),
        _ => format!("{}", m.len()),
    };
    if (!narrow || m.page == Page::Disks) && (m.page != Page::Registry || m.window.size().0 >= 1180.) {
        head = head.child(quiet(if m.loading {
            "Reading…".into()
        } else {
            detail
        }))
    }
    if m.page != Page::Registry {
        head = head.child(flex());
    }
    head = match m.page {
        Page::Registry => head
            .children(roomy(m).then(new).into_iter().flatten())
            .child(tool(Icon::Search, "Find in branch (Ctrl+F)", |m| {
                m.ask(Prompt::Search)
            }))
            .child(tool(Icon::More, "Registry actions", |m| {
                m.ask(Prompt::Menu)
            })),
        Page::Events => head
            .child(
                SearchField::new("")
                    .key("search")
                    .placeholder("Words or event ID")
                    .value(m.filter.words.clone())
                    .on_input(|m: &mut App, s| m.filter.words = s.into())
                    .on_submit(|m, _| m.refresh())
                    .build()
                    .w(if narrow { 205. } else { 275. }),
            )
            .child(button("Filters", App::filters)),
        Page::Devices => head
            .child(quiet("Show hidden"))
            .child(
                Switch::new("Show hidden devices", m.hidden)
                    .key("hidden")
                    .on_toggle(|m: &mut App| {
                        m.hidden = !m.hidden;
                        m.refresh()
                    })
                    .build(),
            )
            .child(button("Look for changes", |m| {
                m.device(devices::Action::Scan)
            })),
        Page::Variables => head
            .child(button("New for me", |m| m.edit_entry(true, false)))
            .child(button("New for PC", |m| m.edit_entry(true, true))),
        Page::Hosts => head.child(button("Add", |m| m.edit_entry(true, false))),
        Page::Fonts => head
            .child(quiet("Drop a .ttf or .otf file"))
            .child(button("Install…", |m| m.edit_entry(true, false))),
        Page::Connections => head.child(quiet("Live  ·  Every 5 seconds")),
        _ => head,
    };
    let mut body = col()
        .w(0.)
        .grow(1.)
        .h_full()
        .pad_x(if narrow { 14. } else { 24. })
        .pad_y(16.)
        .gap(16.)
        .child(head);
    body = body.child(match m.page {
        Page::Registry => registry(m),
        Page::Events => events(m),
        Page::Devices => devices_page(m),
        Page::Disks => disks_page(m),
        _ => system_page(m),
    });
    if !m.notice.is_empty() || m.busy {
        body = body.child(
            line()
                .child(
                    text(if m.busy {
                        "Waiting for Windows…".into()
                    } else {
                        m.notice.clone()
                    })
                    .wrap(2)
                    .min_w(0.)
                    .grow(1.)
                    .tooltip(m.notice.clone()),
                )
                .child(tool(Icon::Close, "Dismiss", |m| m.notice.clear())),
        )
    }
    let mut page = parts::page(&m.window, title, row().h_full().child(side).child(parts::sheet(body, true)));
    if m.plug != 0 && m.prompt.is_none() && !m.busy {
        page = page.child(
            el::el()
                .key(format!("plug/{}", m.plug))
                .absolute(0., 0.)
                .size(0.)
                .on_timeout(std::time::Duration::from_millis(450), |m: &mut App| {
                    m.plug = 0;
                    if m.prompt.is_none() && !m.busy {
                        m.refresh()
                    }
                }),
        )
    }
    if m.page == Page::Connections
        && !m.loading
        && !m.updating
        && m.preview.is_empty()
        && !m.window.is_headless()
        && m.error.is_empty()
    {
        page = page.child(
            el::el()
                .key(format!("live/{}", m.tick))
                .absolute(0., 0.)
                .size(0.)
                .on_timeout(std::time::Duration::from_secs(5), App::poll),
        )
    }
    if m.page == Page::Fonts && m.prompt.is_none() {
        page = page.on_drop_files(|m, files| {
            if let Some(file) = files.first() {
                m.edit_entry(true, false);
                m.input = file.display().to_string();
                m.confirm()
            }
        })
    }
    page.on_key(keys)
        .overlay(m.prompt.as_ref().map(|p| prompt(m, p)))
}
// Use fixed rows while results arrive. Once complete, keyed measurements support jumping to either end.
fn results(m: &App, key: &'static str, height: f32, make: impl Fn(usize) -> View) -> View {
    if m.loading {
        el::virtual_list(key, m.len(), height, |r| r.map(make).collect())
    } else {
        el::variable_list(key, &m.rows, make)
    }
}
/// Whether the registry's row has room for the buttons that are otherwise among its actions.
fn roomy(m: &App) -> bool {
    m.window.size().0 >= 880.
}
fn new() -> [View; 2] {
    [button("New key", |m| m.ask(Prompt::Key(false))), button("New value", |m| m.edit(None))]
}
/// Back, forward, the path to type or paste, and what to do with it.
fn address(m: &App) -> View {
    line()
        .h(36.)
        .gap(3.)
        .child(parts::enabled(
            tool(Icon::ChevronLeft, "Back", |m| m.step(false)),
            !m.back.is_empty(),
        ))
        .child(parts::enabled(
            tool(Icon::ChevronRight, "Forward", |m| m.step(true)),
            !m.forward.is_empty(),
        ))
        .child(
            TextField::new("")
                .key("address")
                .placeholder("Registry path")
                .value(m.address.clone())
                .on_input(App::suggest)
                .on_submit(App::navigate)
                .build()
                .label("Registry path")
                .select_all_on_focus()
                .w(0.)
                .grow(1.),
        )
        .child(parts::chosen(
            tool(Icon::Star, "Save or remove favourite", App::star),
            m.favourites.contains(&m.path),
        ))
        .child(tool(Icon::ChevronDown, "Favourites", |m| {
            m.ask(Prompt::Favourites)
        }))
        .child(tool(Icon::Copy, "Copy path", |m| m.copy(m.path.clone())))
}
fn registry(m: &App) -> View {
    let mut body = col().h(0.).grow(1.).gap(6.);
    for path in &m.completion {
        let p = path.clone();
        body = body.child(
            choose(p.clone(), false, move |m| m.navigate(&p))
                .h(27.)
                .child(quiet(path.clone())),
        )
    }
    if m.searching {
        body = body.child(
            line()
                .child(
                    text(format!("“{}” · {} matches", m.find, m.hits.len()))
                        .min_w(0.)
                        .grow(1.),
                )
                .child(if m.loading {
                    button("Stop", App::stop)
                } else {
                    button("Back to key", |m| {
                        m.searching = false;
                        m.refresh()
                    })
                }),
        );
        return body.child(if m.hits.is_empty() {
            empty(m)
        } else {
            results(m, "matches", 52., |i| {
                let (p, n) = &m.hits[i];
                choose(p.clone(), i == m.selected, move |m| m.hit(i))
                    .key(format!("item/{i}"))
                    .h(52.)
                    .child(
                        col()
                            .min_w(0.)
                            .child(text(if n.is_empty() {
                                "Key".into()
                            } else {
                                n.clone()
                            }))
                            .child(quiet(p.clone()).tooltip(p.clone())),
                    )
            })
            .h(0.)
            .grow(1.)
        });
    }
    // Only the active branch is expanded. Ancestors and child keys share one scroll range.
    let mut ancestors = Vec::new();
    let mut prefix = String::new();
    for part in m.path.split('\\') {
        if !prefix.is_empty() {
            prefix.push('\\');
        }
        prefix.push_str(part);
        ancestors.push((prefix.clone(), part.to_string()));
    }
    let roots = reg::ROOTS
        .iter()
        .filter(|r| Some(r.1) != m.path.split('\\').next())
        .collect::<Vec<_>>();
    let count = ancestors.len() + m.key.keys.len() + roots.len();
    let tree = col()
        .w(if compact(m) { 186. } else { 252. })
        .h_full()
        .fill(parts::SIDE)
        .radius(10.)
        .pad(8.)
        .child(
            el::virtual_list(format!("keys/{}", m.path), count, 34., |range| {
                range
                    .map(|i| {
                        let (path, label, depth, g) = if let Some((path, label)) = ancestors.get(i)
                        {
                            (path.clone(), label.clone(), i, Icon::ChevronDown)
                        } else if let Some(n) = m.key.keys.get(i - ancestors.len()) {
                            (
                                format!("{}\\{n}", m.path),
                                n.clone(),
                                ancestors.len(),
                                Icon::Folder,
                            )
                        } else {
                            let root = roots[i - ancestors.len() - m.key.keys.len()];
                            (root.1.to_owned(), root.1.to_owned(), 0, Icon::ChevronRight)
                        };
                        let tip = path.clone();
                        choose(path.clone(), m.path == path, move |m| m.navigate(&path))
                            .key(format!("key/{i}"))
                            .h(34.)
                            .pad_x(9. + (depth as f32 * 10.).min(32.))
                            .child(icon(g).size(15.).color(token::SECONDARY))
                            .child(text(label).font(TextRole::Callout).min_w(0.).tooltip(tip))
                            .on_key(move |_, k, tx| {
                                match k {
                                    KeyCode::UP if i > 0 => tx.focus(format!("key/{}", i - 1)),
                                    KeyCode::DOWN if i + 1 < count => {
                                        tx.focus(format!("key/{}", i + 1))
                                    }
                                    _ => return Handled::No,
                                }
                                Handled::Yes
                            })
                    })
                    .collect()
            })
            .h(0.)
            .grow(1.),
        );
    let mut values = col().w(0.).grow(1.).h_full().gap(5.);
    if m.key.admin {
        values = values.child(
            line()
                .child(icon(Icon::Lock).size(15.))
                .child(quiet("Changes need administrator approval.").wrap(2)),
        )
    }
    if m.key.values.is_empty() {
        values = values.child(empty(m))
    } else {
        let wide = !compact(m);
        values = values.child(
            line()
                .pad_x(10.)
                .h(30.)
                .child(quiet("Name").w(0.).grow(1.))
                .children(wide.then(|| quiet("Type").w(104.)))
                .child(quiet("Data").w(0.).grow(1.)),
        );
        values = values.child(
            el::variable_list("values", &m.rows, |i| {
                let v = &m.key.values[i];
                let name = if v.name.is_empty() {
                    "(Default)".to_owned()
                } else {
                    v.name.clone()
                };
                let data = v.display().replace('\n', " · ");
                let mut title = col()
                    .w(0.)
                    .grow(1.)
                    .child(text(name.clone()).tooltip(name.clone()));
                if !wide {
                    title = title.child(quiet(v.kind()))
                }
                choose(name, i == m.selected, move |m| {
                    if m.selected == i {
                        m.edit(Some(i))
                    } else {
                        m.selected = i
                    }
                })
                .h(if wide { 38. } else { 48. })
                .child(title)
                .children(wide.then(|| quiet(v.kind()).w(104.)))
                .child(
                    text(data.clone())
                        .color(token::SECONDARY)
                        .w(0.)
                        .grow(1.)
                        .tooltip(data),
                )
            })
            .h(0.)
            .grow(1.),
        );
        values = values.child(
            line()
                .child(button("Edit", |m| m.edit(Some(m.selected))))
                .child(tool(Icon::Copy, "Copy name", |m| {
                    m.copy(m.key.values[m.selected].name.clone())
                }))
                .child(tool(Icon::Delete, "Delete value", |m| {
                    m.ask(Prompt::Delete(Some(m.key.values[m.selected].clone())))
                })),
        )
    }
    body.child(row().h(0.).grow(1.).gap(12.).child(tree).child(values))
}
fn detail() -> View {
    col()
        .h_full()
        .w(0.)
        .grow(1.)
        .gap(11.)
        .radius(10.)
        .fill(parts::SIDE)
        .pad(16.)
        .scroll(Axis::Vertical)
}
fn events(m: &App) -> View {
    let f = &m.filter;
    let log = if f.log.is_empty() {
        "System and Application"
    } else {
        &f.log
    };
    let level = if f.level == "problems" {
        "errors and warnings"
    } else {
        &f.level
    };
    let mut body = col().h(0.).grow(1.).gap(10.).child(
        line()
            .child(
                quiet(format!(
                    "{log}   ·   Last {} hours   ·   {level}   {}",
                    f.hours, f.source
                ))
                .min_w(0.)
                .grow(1.),
            )
            .children(m.loading.then(|| button("Stop", App::stop))),
    );
    let Some(e) = m.groups.rows.get(m.selected) else {
        return body.child(empty(m));
    };
    let list = results(m, "events", 68., |i| {
        let e = &m.groups.rows[i];
        let t = e.time.split_whitespace().last().unwrap_or_default();
        choose(e.details(), i == m.selected, move |m| m.selected = i)
            .key(format!("item/{i}"))
            .h(68.)
            .child(
                icon(if e.level <= 3 {
                    Icon::Warning
                } else {
                    Icon::Info
                })
                .size(17.)
                .color(if e.level <= 2 {
                    parts::DANGER
                } else {
                    token::SECONDARY
                }),
            )
            .child(
                col()
                    .w(0.)
                    .grow(1.)
                    .gap(4.)
                    .child(
                        line()
                            .child(
                                text(e.source.clone())
                                    .font(TextRole::Headline)
                                    .min_w(0.)
                                    .grow(1.),
                            )
                            .child(quiet(t.to_string())),
                    )
                    .child(
                        line()
                            .child(quiet(format!("{}  ·  {}", e.severity(), e.id)))
                            .child(flex())
                            .children((e.count > 1).then(|| quiet(format!("× {}", e.count)))),
                    ),
            )
    })
    .w(0.)
    .grow(0.9)
    .h_full();
    let mut info = detail()
        .child(
            line()
                .child(quiet(format!("{}  ·  {}", e.log, e.id)).min_w(0.).grow(1.))
                .child(tool(Icon::Copy, "Copy event", |m| {
                    m.copy(m.groups.rows[m.selected].details())
                })),
        )
        .child(heading(e.source.clone()).wrap(6))
        .child(quiet(e.time.clone()).wrap(3));
    if e.summary() != e.message {
        info = info.child(
            text(e.summary().to_string())
                .font(TextRole::Headline)
                .wrap(12),
        )
    }
    info = info.child(text(e.message.clone()).wrap(10000).selectable());
    if e.count > 1 {
        info = info.child(quiet(format!("Reported {} times", e.count)))
    }
    body = body.child(row().h(0.).grow(1.).gap(12.).child(list).child(info));
    body
}
fn device_icon(kind: &str) -> Icon {
    match kind {
        "Bluetooth" => Icon::Bluetooth,
        "Monitor" | "Display" => Icon::Desktop,
        "Camera" | "Image" => Icon::Camera,
        "Audio" | "MEDIA" | "AudioEndpoint" => Icon::Speaker,
        "Keyboard" => Icon::Keyboard,
        "Mouse" => Icon::Pointer,
        "Net" => Icon::Ethernet,
        "DiskDrive" => DISK,
        "USB" => Icon::Plug,
        "Processor" => Icon::Cpu,
        _ => Icon::Settings,
    }
}
fn devices_page(m: &App) -> View {
    let mut body = col().h(0.).grow(1.).gap(10.).child(
        SearchField::new("")
            .key("search")
            .placeholder("Device, maker or hardware ID")
            .value(m.query.clone())
            .on_input(|m: &mut App, s| m.query = s.into())
            .on_submit(|m, _| m.refresh())
            .build(),
    );
    let Some(d) = m.devices.get(m.selected) else {
        return body.child(empty(m));
    };
    let list = el::variable_list("devices", &m.rows, |i| {
        let d = &m.devices[i];
        choose(d.name.clone(), i == m.selected, move |m| m.selected = i)
            .h(56.)
            .child(icon(device_icon(&d.kind)).size(21.).color(token::SECONDARY))
            .child(
                col()
                    .gap(3.)
                    .w(0.)
                    .grow(1.)
                    .child(text(d.name.clone()).tooltip(d.name.clone()))
                    .child(quiet(d.kind.clone())),
            )
            .children((d.code != 0).then(|| icon(Icon::Warning).color(parts::DANGER).size(16.)))
    })
    .h_full()
    .w(0.)
    .grow(0.88);
    let mut info = detail()
        .child(
            line()
                .child(
                    quiet(if d.code == 0 {
                        d.kind.clone()
                    } else {
                        format!("{}   ·   Code {}", d.kind, d.code)
                    })
                    .min_w(0.)
                    .grow(1.),
                )
                .child(tool(Icon::Copy, "Copy device ID", |m| {
                    m.copy(m.devices[m.selected].id.clone())
                })),
        )
        .child(heading(d.name.clone()).wrap(8))
        .child(text(d.advice).wrap(10));
    use devices::Action::*;
    let mut buttons = line().flow_wrap();
    for a in [
        if d.code == 22 { Enable } else { Disable },
        Update,
        Uninstall,
    ] {
        buttons = buttons.child(button(a.label(), move |m| m.device(a)))
    }
    info = info.child(buttons);
    for (label, value) in [
        ("Maker", &d.maker),
        ("Driver version", &d.driver),
        ("Driver date", &d.date),
        ("Location", &d.location),
        ("Hardware IDs", &d.hardware),
        ("Device instance", &d.id),
    ] {
        info = info.child(
            col().gap(3.).child(quiet(label)).child(
                text(if value.is_empty() {
                    "Unavailable".into()
                } else {
                    value.clone()
                })
                .wrap(100)
                .selectable(),
            ),
        )
    }
    body = body.child(row().h(0.).grow(1.).gap(12.).child(list).child(info));
    body
}
fn disks_page(m: &App) -> View {
    if m.disks.is_empty() {
        return empty(m);
    }
    let mut body = col().h(0.).grow(1.).gap(22.).scroll(Axis::Vertical);
    for (i, d) in m.disks.iter().enumerate() {
        let mut disk = col().gap(8.).child(
            line()
                .child(icon(DISK).size(21.))
                .child(
                    text(format!("Disk {}   ·   {}", d.number, d.name))
                        .font(TextRole::Headline)
                        .min_w(0.)
                        .grow(1.)
                        .tooltip(d.name.clone()),
                )
                .child(quiet(format!(
                    "{}   ·   {}   ·   {}   ·   {}",
                    size(d.size),
                    d.bus,
                    d.style,
                    if d.offline { "Offline" } else { &d.health }
                ))),
        );
        let mut bar = row().w_full().h(20.).gap(2.);
        let layout = if d.offline {
            vec![disks::Volume::default()]
        } else {
            d.layout()
        };
        for v in &layout {
            let used = v.capacity.saturating_sub(v.free) as f32 / v.capacity.max(1) as f32;
            let mut seg = row()
                .h_full()
                .w(0.)
                .grow(v.size as f32 / d.size.max(1) as f32)
                .radius(4.)
                .fill(if v.part == 0 {
                    parts::HOVER
                } else {
                    parts::CHOSEN
                })
                .tooltip(format!("{} · {}", v.title(), size(v.size)));
            if v.part != 0 {
                seg = seg
                    .child(
                        el::el()
                            .w(0.)
                            .grow(used)
                            .h_full()
                            .radius(4.)
                            .fill(token::ACCENT)
                            .opacity(0.75),
                    )
                    .child(el::el().w(0.).grow(1. - used))
            }
            bar = bar.child(seg)
        }
        if !d.offline {
            disk = disk.child(bar)
        }
        for v in layout {
            let title = if d.offline {
                "Disk offline".into()
            } else {
                v.title()
            };
            let space = if v.capacity > 0 {
                format!(
                    "{} used   ·   {} free",
                    size(v.capacity.saturating_sub(v.free)),
                    size(v.free)
                )
            } else {
                size(v.size)
            };
            let actions = d.actions(&v);
            let mut entry = line()
                .h(42.)
                .child(
                    col()
                        .w(0.)
                        .grow(1.)
                        .child(text(title.clone()).tooltip(title))
                        .child(quiet(format!("{}   {}", v.fs, v.health))),
                )
                .child(quiet(space));
            if actions.is_empty() {
                entry = entry.child(if v.protected {
                    icon(Icon::Lock)
                        .size(16.)
                        .color(token::SECONDARY)
                        .tooltip("Protected partition")
                } else {
                    el::el().w(16.)
                })
            } else {
                let vol = v.clone();
                entry = entry.child(
                    tool(Icon::More, "Volume actions", move |m| {
                        m.ask(Prompt::Disk(actions[0], m.disks[i].clone(), vol.clone()))
                    })
                    .key(format!("volume/{i}/{}", v.offset)),
                )
            }
            disk = disk.child(entry)
        }
        body = body.child(disk)
    }
    body
}
fn cancel(m: &mut App) {
    m.prompt = None;
    if m.plug > 0 {
        m.plug = 0;
        m.refresh()
    }
}
fn prompt(m: &App, p: &Prompt) -> el::Overlay<App> {
    let mut submit = "Continue";
    let mut extra = col().gap(12.);
    let input = |label: &str| field(label, "input", &m.input, |m, s| m.input = s.into());
    let title = match p {
        Prompt::Edit(i) => {
            if m.page == Page::Fonts {
                extra = extra.child(input("Path to a .ttf or .otf file"));
                "Install a personal font"
            } else {
                if m.page == Page::Variables && !i.id.is_empty() {
                    extra = extra.child(text(i.name.clone()))
                } else {
                    extra = extra.child(field("Name", "name", &m.name, |m, s| m.name = s.into()))
                }
                extra = extra.child(input(if m.page == Page::Hosts {
                    "Address"
                } else {
                    "Value"
                }));
                if m.page == Page::Hosts {
                    "Hosts entry"
                } else if i.summary == "PC" {
                    "Variable for this PC"
                } else {
                    "Personal variable"
                }
            }
        }
        Prompt::Menu => {
            submit = "";
            let menu = quiet(m.path.clone()).wrap(6);
            let root = !m.path.contains('\\');
            extra = extra
                .child(menu)
                .children((!roomy(m)).then(|| line().children(new())))
                .child(
                    line()
                        .flow_wrap()
                        .child(parts::enabled(
                            button("Rename key", |m| {
                                m.ask(Prompt::Key(true));
                                m.input = m.path.rsplit('\\').next().unwrap_or_default().into()
                            }),
                            !root,
                        ))
                        .child(parts::enabled(
                            button("Delete key", |m| m.ask(Prompt::Delete(None))),
                            !root,
                        )),
                )
                .child(
                    line()
                        .child(button("Import…", |m| m.browse(true)))
                        .child(button("Export branch…", |m| m.browse(false))),
                );
            "Registry actions"
        }
        Prompt::History => {
            submit = if m.history.is_empty() {
                extra = extra.child(quiet("Changes you make in this window appear here."));
                ""
            } else {
                "Undo last change"
            };
            for (name, _) in m.history.iter().rev() {
                extra = extra.child(text(name.clone()).wrap(6))
            }
            "Change history"
        }
        Prompt::Favourites => {
            submit = "";
            if m.favourites.is_empty() {
                extra = extra.child(quiet("Use the star to save the current key."))
            }
            for path in &m.favourites {
                let target = path.clone();
                extra = extra.child(
                    choose(path.clone(), false, move |m| {
                        cancel(m);
                        m.navigate(&target)
                    })
                    .child(text(path.clone()).min_w(0.).tooltip(path.clone())),
                )
            }
            "Favourites"
        }
        Prompt::Search => {
            submit = "Find";
            extra = extra
                .child(quiet(m.path.clone()).wrap(5))
                .child(input("Key name, value name or data"));
            "Find in this branch"
        }
        Prompt::Value(old) => {
            submit = "Save";
            extra = extra.child(quiet(m.path.clone()).wrap(4)).child(field(
                "Name (blank for default)",
                "name",
                &m.name,
                |m, s| m.name = s.into(),
            ));
            let mut types = line().flow_wrap();
            for (ty, label) in reg::TYPES {
                types = types.child(parts::chosen(button(label, move |m| m.ty = ty), m.ty == ty))
            }
            extra = extra.child(types);
            if matches!(m.ty, 7 | 3) {
                extra = extra
                    .child(quiet(if m.ty == 7 {
                        "One string per line"
                    } else {
                        "Bytes in hexadecimal"
                    }))
                    .child(
                        el::text_area("input")
                            .label("Value data")
                            .value(m.input.clone())
                            .h(94.)
                            .on_input(|m: &mut App, s| m.input = s.into()),
                    )
            } else {
                extra = extra.child(input(if matches!(m.ty, 4 | 11) {
                    "Data (decimal or 0x hexadecimal)"
                } else {
                    "Data"
                }))
            }
            if old.is_some() {
                "Edit value"
            } else {
                "New value"
            }
        }
        Prompt::Key(rename) => {
            extra = extra
                .child(quiet(m.path.clone()).wrap(4))
                .child(input("Key name"));
            submit = "Save";
            if *rename { "Rename key" } else { "New key" }
        }
        Prompt::Delete(v) => {
            extra = extra.child(text(m.path.clone()).wrap(10)).child(
                quiet(
                    v.as_ref()
                        .map_or("All values and child keys will be removed.".into(), |v| {
                            format!("Remove ‘{}’ and its data.", v.name)
                        }),
                )
                .wrap(4),
            );
            submit = "Delete";
            if v.is_some() {
                "Delete value?"
            } else {
                "Delete key?"
            }
        }
        Prompt::Filters => {
            submit = "Apply";
            let f = &m.draft;
            extra = extra
                .child(
                    line()
                        .child(
                            field(
                                "Log (blank for System and Application)",
                                "log",
                                &f.log,
                                |m, s| m.draft.log = s.into(),
                            )
                            .w(0.)
                            .grow(1.),
                        )
                        .child(button("Choose…", |m| m.ask(Prompt::Logs))),
                )
                .child(field("Source", "source", &f.source, |m, s| {
                    m.draft.source = s.into()
                }))
                .child(field("Words or number", "words", &f.words, |m, s| {
                    m.draft.words = s.into()
                }));
            let mut levels = line().flow_wrap();
            for &level in &crate::events::LEVELS {
                levels = levels.child(parts::chosen(
                    button(
                        match level {
                            "problems" => "Errors and warnings",
                            "all" => "All",
                            "critical" => "Critical",
                            "error" => "Error",
                            "warning" => "Warning",
                            "information" => "Information",
                            _ => "Verbose",
                        },
                        move |m| m.draft.level = level.into(),
                    ),
                    f.level == level,
                ))
            }
            let mut times = line().flow_wrap();
            for (h, label) in [
                (1, "Hour"),
                (24, "Day"),
                (168, "Week"),
                (720, "30 days"),
                (8760, "Year"),
            ] {
                times = times.child(parts::chosen(
                    button(label, move |m| m.draft.hours = h),
                    f.hours == h,
                ))
            }
            extra = extra
                .child(quiet("Level"))
                .child(levels)
                .child(quiet("Look back"))
                .child(times);
            "Filter events"
        }
        Prompt::Logs => {
            submit = "";
            extra = extra
                .child(button("System and Application", |m| {
                    m.draft.log.clear();
                    m.ask(Prompt::Filters)
                }))
                .child(
                    el::virtual_list("channels", m.channels.len(), 38., |r| {
                        r.map(|i| {
                            let n = &m.channels[i];
                            choose(n.clone(), m.draft.log == *n, move |m| {
                                m.draft.log = m.channels[i].clone();
                                m.ask(Prompt::Filters)
                            })
                            .h(38.)
                            .child(text(n.clone()).min_w(0.).tooltip(n.clone()))
                        })
                        .collect()
                    })
                    .h(240.),
                );
            "Choose a log"
        }
        Prompt::Device(a, d) => {
            use devices::Action::*;
            if *a != Scan {
                extra = extra
                    .child(text(d.name.clone()).wrap(5))
                    .child(quiet(d.id.clone()).wrap(7))
            }
            extra=extra.child(text(match a{Scan=>"Windows will look for new or changed hardware.",Enable=>"Windows will start this device.",Disable=>"The device and anything connected through it will stop working.",Uninstall=>"Windows will remove this device. You may need to reconnect it and reinstall its driver.",Update=>"Install a compatible driver from this folder. Use only drivers you trust.",Rollback=>"Restore the previous driver, if available."}).wrap(6));
            if *a == Update {
                extra = extra
                    .child(input("Driver folder"))
                    .child(button("Choose folder…", App::folder))
            }
            a.label()
        }
        Prompt::Disk(a, d, v) => {
            let mut actions = line().flow_wrap();
            for action in d.actions(v) {
                let disk = d.clone();
                let vol = v.clone();
                actions = actions.child(parts::chosen(
                    button(action.label(), move |m| {
                        m.ask(Prompt::Disk(action, disk.clone(), vol.clone()))
                    }),
                    action == *a,
                ))
            }
            extra = extra
                .child(
                    quiet(format!(
                        "Disk {}  ·  {}  ·  {}  ·  {}",
                        d.number,
                        d.name,
                        v.title(),
                        size(v.size)
                    ))
                    .wrap(4),
                )
                .child(actions)
                .child(text(a.prompt()).wrap(6));
            use disks::Action::*;
            if !matches!(a, Online | Eject) {
                extra = extra.child(input(match a {
                    Format | Delete => "Type the volume name",
                    Resize | Create => "Size in MiB",
                    Letter => "Drive letter",
                    _ => "New name",
                }))
            }
            "Disk actions"
        }
        Prompt::Confirm(title, detail, task, _) => {
            submit = if let crate::admin::Task::System(c) = task {
                c.action.label()
            } else {
                "Apply"
            };
            if matches!(task, crate::admin::Task::System(_)) {
                for line in detail.lines() {
                    extra = extra.child(text(line.to_string()).wrap(60).tooltip(line.to_string()))
                }
            } else {
                extra = extra.child(text(detail.clone()).wrap(24))
            }

            if let crate::admin::Task::Registry(plan) = task {
                for change in plan.iter().take(6) {
                    use reg::Change::*;
                    extra = extra.child(
                        quiet(match change {
                            Set(k, n, _, after) => format!(
                                "{} ‘{n}’ in {k}",
                                if after.is_some() { "Save" } else { "Remove" }
                            ),
                            Create(k) => format!("Create {k}"),
                            RemoveEmpty(k) => format!("Delete {k}"),
                            Rename(a, b) => format!("{a} → {b}"),
                        })
                        .wrap(4),
                    )
                }
            } else if !matches!(task,crate::admin::Task::System(c) if !c.admin()) {
                extra = extra.child(quiet("Windows may ask for administrator approval.").wrap(2))
            }
            title
        }
    };
    let mut footer = line().justify(Justify::End).child(button(
        if submit.is_empty() { "Done" } else { "Cancel" },
        cancel,
    ));
    if !submit.is_empty() {
        footer = footer.child(
            Button::new(submit)
                .key("confirm")
                .disabled(m.busy)
                .on_press(|m: &mut App| {
                    if matches!(m.prompt, Some(Prompt::History)) {
                        m.undo()
                    } else {
                        m.confirm()
                    }
                })
                .build(),
        )
    }
    let mut panel = col()
        .w(490.)
        .max_h(m.window.size().1 - 28.)
        .pad(20.)
        .gap(14.)
        .radius(14.)
        .fill(token::SURFACE)
        .shadow_level(glaze_app::glaze_ui::ShadowLevel::Dialog)
        .role(Role::Dialog)
        .label(title.to_string())
        .child(heading(title.to_string()).wrap(3))
        .child(extra.max_h(m.window.size().1 - 195.).scroll(Axis::Vertical));
    if !m.invalid.is_empty() {
        panel = panel.child(text(m.invalid.clone()).color(parts::DANGER).wrap(3))
    }
    el::dialog(panel.child(footer)).on_dismiss(cancel)
}
fn keys(m: &mut App, k: KeyCode, tx: &mut Tx) -> Handled {
    if m.prompt.is_some() {
        return Handled::No;
    }
    let mods = tx.modifiers();
    let ctrl = mods.ctrl;
    if ctrl && (48..=57).contains(&k.0) {
        m.go(Page::ALL[((k.0 - 48 + 9) % 10) as usize])
    } else if ctrl && k == KeyCode::TAB {
        m.go(Page::ALL[(m.page as usize + 1) % Page::ALL.len()])
    } else if k == KeyCode(0x74) {
        m.refresh()
    } else if k == KeyCode::ESCAPE {
        m.completion.clear();
        m.notice.clear();
        tx.blur();
        if m.searching {
            m.searching = false;
            m.refresh()
        }
    } else if ctrl && k == KeyCode::of('F') {
        match m.page {
            Page::Registry => m.ask(Prompt::Search),
            Page::Disks => return Handled::No,
            _ => tx.focus("search"),
        }
    } else if ctrl && k == KeyCode::of('Z') && matches!(m.page, Page::Registry | Page::Devices) {
        m.undo()
    } else if m.page == Page::Registry && m.searching && k == KeyCode::ENTER {
        m.hit(m.selected)
    } else if m.page == Page::Registry && k == KeyCode(0x72) {
        if m.searching && m.len() > 0 {
            m.selected = (m.selected + 1) % m.len();
            m.rows.reveal(format!("item/{}", m.selected))
        } else {
            m.ask(Prompt::Search)
        }
    } else if m.page == Page::Registry && ctrl && k == KeyCode::of('L') {
        tx.focus("address")
    } else if m.page == Page::Registry && mods.alt && matches!(k, KeyCode::LEFT | KeyCode::RIGHT) {
        m.step(k == KeyCode::RIGHT)
    } else if m.page == Page::Registry && ctrl && k == KeyCode::of('N') {
        m.ask(Prompt::Key(false))
    } else if m.len() > 0
        && matches!(
            k,
            KeyCode::UP | KeyCode::DOWN | KeyCode::HOME | KeyCode::END
        )
    {
        m.selected = match k {
            KeyCode::UP => m.selected.saturating_sub(1),
            KeyCode::DOWN => (m.selected + 1).min(m.len() - 1),
            KeyCode::HOME => 0,
            _ => m.len() - 1,
        };
        let name = format!("item/{}", m.selected);
        m.rows.reveal(name.clone());
        tx.focus(name)
    } else if m.page == Page::Registry
        && !m.searching
        && m.len() > 0
        && matches!(k, KeyCode::ENTER | KeyCode(0x71))
    {
        m.edit(Some(m.selected))
    } else if m.page == Page::Registry && !m.searching && m.len() > 0 && k == KeyCode::DELETE {
        m.ask(Prompt::Delete(Some(m.key.values[m.selected].clone())))
    } else if k == KeyCode::ENTER && m.selected_entry().is_some() {
        match m.page {
            Page::Variables | Page::Hosts => m.edit_entry(false, false),
            Page::Connections if m.selected_entry().is_some_and(|e| !e.original.is_empty()) => {
                m.lookup()
            }
            Page::Scheduled => m.act(
                if m.selected_entry().is_some_and(|i| i.kind == 4) {
                    Action::Stop
                } else {
                    Action::Run
                },
                0,
            ),
            Page::Startup if m.selected_entry().is_some_and(|e| e.enabled.is_some()) => m.act(
                if m.selected_entry().is_some_and(|i| i.enabled == Some(true)) {
                    Action::Disable
                } else {
                    Action::Enable
                },
                0,
            ),
            _ => return Handled::No,
        }
    } else if ctrl && k == KeyCode::of('C') {
        match m.page {
            Page::Registry => m.copy(m.path.clone()),
            Page::Events if m.len() > 0 => m.copy(m.groups.rows[m.selected].details()),
            Page::Devices if m.len() > 0 => m.copy(m.devices[m.selected].id.clone()),
            _ => return Handled::No,
        }
    } else {
        return Handled::No;
    }
    Handled::Yes
}

fn system_page(m: &App) -> View {
    let mut page = col().h(0.).grow(1.).gap(10.);
    let mut search = line().child(
        SearchField::new("")
            .key("search")
            .placeholder(match m.page {
                Page::Connections => "Program, address or port",
                Page::Variables => "Name or value",
                Page::Hosts => "Name or address",
                _ => "Search",
            })
            .value(m.query.clone())
            .on_input(App::filter_entries)
            .build()
            .w(0.)
            .grow(1.),
    );
    if m.page == Page::Fonts {
        search = search.child(
            el::text_input("sentence")
                .label("Preview text")
                .placeholder("Type a sentence")
                .value(m.sentence.clone())
                .on_input(|m: &mut App, s| m.sentence = s.into())
                .w(0.)
                .grow(1.5)
                .h(34.)
                .pad_x(10.)
                .fill(token::WELL)
                .radius(7.),
        )
    }
    page = page.child(search);
    let Some(item) = m.selected_entry() else {
        return page.child(empty(m));
    };
    let list = el::variable_list("system", &m.rows, |n| {
        let e = &m.all[m.shown[n]];
        let mut value = col()
            .gap(4.)
            .w(0.)
            .grow(1.)
            .child(text(e.name.clone()).tooltip(e.name.clone()));
        if m.page == Page::Fonts {
            let sample = if m.sentence.is_empty() {
                "The quick brown fox".to_owned()
            } else {
                m.sentence.clone()
            };
            value = value.child(
                text(sample.clone())
                    .tooltip(sample)
                    .family(e.name.clone())
                    .text_size(20.),
            )
        } else {
            value = value.child(quiet(e.summary.clone()).tooltip(e.summary.clone()))
        }
        let mut row = choose(e.name.clone(), n == m.selected, move |m| m.selected = n)
            .key(format!("item/{n}"))
            .h(if m.page == Page::Fonts { 72. } else { 56. })
            .child(value);
        if let Some(on) = e.enabled {
            row = row.child(
                Switch::new(format!("{} on", e.name), on)
                    .key(format!("switch/{n}"))
                    .on_toggle(move |m: &mut App| {
                        m.selected = n;
                        m.act(if on { Action::Disable } else { Action::Enable }, 0)
                    })
                    .build(),
            );
        }
        if m.page == Page::Hosts && !e.detail.is_empty()
            || e.folders.iter().any(|f| !f.issue.is_empty())
        {
            row = row.child(icon(Icon::Warning).size(15.).color(parts::DANGER))
        }
        row
    })
    .w(0.)
    .grow(if m.page == Page::Fonts { 1.25 } else { 0.84 })
    .h_full();
    let short = m.window.size().1 < 540.;
    let mut info = detail()
        .gap(if short { 6. } else { 12. })
        .pad(if short { 12. } else { 18. })
        .child(heading(item.name.clone()).wrap(5))
        .child(quiet(item.summary.clone()).wrap(5));
    if !item.timings.is_empty() {
        let longest = item.timings.iter().map(|t| t.seconds).fold(1., f32::max);
        for t in &item.timings {
            let fraction = t.seconds / longest;
            info = info.child(
                line()
                    .child(quiet(t.date.clone()).tooltip(t.date.clone()).w(126.))
                    .child(
                        row()
                            .w(0.)
                            .grow(1.)
                            .h(6.)
                            .child(
                                el::el()
                                    .w(0.)
                                    .grow(fraction)
                                    .h_full()
                                    .radius(3.)
                                    .fill(token::ACCENT),
                            )
                            .child(el::el().w(0.).grow(1. - fraction)),
                    )
                    .child(text(format!("{} s", t.seconds)).w(48.)),
            );
        }
    }
    if item.folders.is_empty() && !item.detail.is_empty() {
        for line in item.detail.lines().filter(|s| !s.trim().is_empty()) {
            info = info.child(text(line.to_owned()).wrap(12).tooltip(line.to_owned()))
        }
    }
    let mut actions = line().flow_wrap();
    let edit = button("Edit", |m| m.edit_entry(false, false));
    let remove = button("Remove", |m| m.act(Action::Remove, 0));
    match m.page {
        Page::Variables | Page::Hosts => {
            actions = actions.child(edit).child(remove);
            if !item.folders.is_empty() {
                actions = actions.child(parts::enabled(
                    button("Clean up", |m| m.act(Action::Clean, 0)),
                    !system::removed(&item.folders).is_empty(),
                ));
                info = info.child(actions);
                actions = line();
                for (i, folder) in item.folders.iter().enumerate() {
                    let mut path = col().w(0.).grow(1.).child(
                        text(folder.path.clone())
                            .tooltip(folder.path.clone())
                            .wrap(6),
                    );
                    if !folder.issue.is_empty() {
                        path = path.child(quiet(folder.issue.clone()))
                    }
                    info = info.child(
                        line()
                            .child(path)
                            .child(parts::enabled(
                                tool(Icon::ArrowUp, "Move up", move |m| m.act(Action::Up, i))
                                    .key(format!("up/{i}")),
                                i != 0,
                            ))
                            .child(parts::enabled(
                                tool(Icon::ArrowDown, "Move down", move |m| {
                                    m.act(Action::Down, i)
                                })
                                .key(format!("down/{i}")),
                                i + 1 < item.folders.len(),
                            )),
                    )
                }
            }
        }
        Page::Connections if !item.original.is_empty() => {
            if let Some(name) = m.names.get(&item.original) {
                info = info.child(text(name.clone()).wrap(6))
            }
            actions = actions.child(button("Look up name", App::lookup))
        }
        Page::Scheduled => {
            actions = actions.child(if item.kind == 4 {
                button("Stop", |m| m.act(Action::Stop, 0))
            } else {
                parts::enabled(
                    button("Run now", |m| m.act(Action::Run, 0)),
                    item.enabled == Some(true),
                )
            })
        }
        Page::Fonts => {
            info = info.child(
                text(if m.sentence.is_empty() {
                    "The quick brown fox jumps over the lazy dog. 0123456789".into()
                } else {
                    m.sentence.clone()
                })
                .family(item.name.clone())
                .text_size(if compact(m) { 23. } else { 30. })
                .wrap(24),
            );
            if !item.original.is_empty() {
                actions = actions.child(remove)
            }
        }
        _ => {}
    }
    page.child(line().h(0.).grow(1.).child(list).child(info.child(actions)))
}
