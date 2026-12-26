use crate::{
    app::{App, PAGES, Page::*},
    state::{Item, Kind},
    time,
};
use chrono::Timelike;
use glaze_app::{
    glaze_ui::{
        Role, TextRole,
        el::{self, Align, Axis, El, Handled, Justify, Orientation, col, icon, row, text, token},
        icons::Icon,
    },
    kit::{Slider, Switch},
    parts::{self, TitleBar},
    when,
};

type V = El<App>;
const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
/// Minutes of the day as this person writes a time.
pub fn hm(minute: u16) -> String {
    when::of_day((minute / 60).into(), (minute % 60).into(), None)
}
fn duration(s: i64) -> String {
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}
pub fn watch(ms: i64) -> String {
    format!("{}.{:02}", duration(ms / 1000), ms / 10 % 100)
}
fn line() -> V {
    row().align(Align::Center).gap(8.)
}
fn note(s: impl Into<String>) -> V {
    text(s.into())
        .font(TextRole::Callout)
        .color(token::SECONDARY)
}
fn digits(s: String, size: f32) -> V {
    text(s).text_size(size).family("Segoe UI")
}
/// A time of day in large digits, its AM or PM small after them.
fn time_of_day(said: String, size: f32) -> V {
    let Some((time, half)) = said.split_once(' ') else { return digits(said, size) };
    line()
        .align(Align::End)
        .gap(size / 10.)
        .child(digits(time.into(), size))
        .child(row().pad_y(size / 8.).child(digits(half.into(), (size * 0.42).max(12.)).color(token::SECONDARY)))
}
fn button(label: &str, action: impl Fn(&mut App) + 'static) -> V {
    row()
        .align(Align::Center)
        .justify(Justify::Center)
        .radius(8.)
        .pad_x(13.)
        .h(34.)
        .role(Role::Button)
        .key(label.to_owned())
        .label(label.to_owned())
        .fill(token::WELL)
        .on_press(action)
        .child(text(label.to_owned()).font(TextRole::Callout).min_w(0.))
}
fn primary(label: &str, action: impl Fn(&mut App) + 'static) -> V {
    button(label, action)
        .fill(token::ACCENT)
        .color(token::ON_ACCENT)
        .cascade_ink()
}
fn field(m: &App, hint: &str) -> V {
    el::text_input("input")
        .label(hint.to_owned())
        .placeholder(hint.to_owned())
        .value(m.input.clone())
        .max_len(96)
        .h(38.)
        .fill(token::WELL)
        .radius(8.)
        .pad_x(10.)
        .on_input(|m: &mut App, s| {
            m.input = s.to_owned();
            m.error.clear();
            m.now = time::now()
        })
        .on_submit(|m, _| m.submit())
}
fn section(s: &str) -> V {
    text(s.to_owned()).font(TextRole::Title3)
}
fn tile() -> V {
    line().fill(token::CARD).radius(14.).pad(14.)
}
fn editing(m: &App, i: &Item, days: u8) -> V {
    let mut days_row = line().gap(3.).focus_group(Orientation::Horizontal);
    for (d, name) in DAYS.iter().enumerate() {
        let bit = 1 << d;
        let on = days & bit != 0;
        let press = move |m: &mut App| {
            if let Some(Item {
                kind: Kind::Alarm { days, .. },
                ..
            }) = &mut m.edit
            {
                *days ^= bit
            }
        };
        days_row = days_row.child(parts::chosen(
            button(name, press).pad_x(0.).w(0.).grow(1.),
            on,
        ));
    }
    let mut sounds = line().child(text("Sound").grow(1.));
    for n in 1..=4 {
        sounds = sounds.child(parts::chosen(
            button(&format!("0{n}"), move |m| {
                if let Some(i) = &mut m.edit {
                    i.sound = n
                }
            })
            .key(format!("sound/{n}"))
            .label(format!("Alarm sound {n}")),
            i.sound == n,
        ));
    }
    let mut snooze = line().child(text("Snooze").grow(1.));
    for n in [5, 10, 15] {
        snooze = snooze.child(parts::chosen(
            button(&format!("{n} min"), move |m| {
                if let Some(i) = &mut m.edit {
                    i.snooze = n
                }
            }),
            i.snooze == n,
        ));
    }
    col()
        .gap(16.)
        .max_w(520.)
        .child(section(if i.id == 0 { "New alarm" } else { "Edit alarm" }))
        .child(
            line()
                .child(
                    field(m, "Time")
                        .w(if when::whole_day() { 105. } else { 132. })
                        .text_size(21.)
                        .select_all_on_focus(),
                )
                .child(
                    el::text_input("name")
                        .label("Alarm name")
                        .placeholder("Name")
                        .value(i.name.clone())
                        .max_len(64)
                        .h(38.)
                        .grow(1.)
                        .min_w(0.)
                        .fill(token::WELL)
                        .pad_x(10.)
                        .radius(8.)
                        .on_input(|m: &mut App, s| {
                            if let Some(i) = &mut m.edit {
                                i.name = s.to_owned()
                            }
                        })
                        .on_submit(|m, _| m.submit()),
                ),
        )
        .child(note(if days == 0 {
            "Once  ·  Choose days to repeat"
        } else {
            "Repeat on"
        }))
        .child(days_row)
        .child(sounds)
        .child(snooze)
        .child(
            line()
                .justify(Justify::End)
                .child(button("Cancel", |m| m.switch(Alarms)))
                .child(primary("Save", App::submit)),
        )
}
fn alarm(m: &App, i: &Item, minute: u16, days: u8) -> V {
    let id = i.id;
    let copy = i.clone();
    let repeat = match days {
        0 => String::from("Once"),
        31 => "Weekdays".into(),
        127 => "Every day".into(),
        _ => DAYS
            .iter()
            .enumerate()
            .filter_map(|(j, &s)| (days & (1 << j) != 0).then_some(s))
            .collect::<Vec<_>>()
            .join(" "),
    };
    let left = i.due.map(|at| {
        let min = ((at - m.now + 59999) / 60000).max(0);
        match min {
            0 => "due now".into(),
            1..60 => format!("in {min} min"),
            _ => format!("in {} h {} min", min / 60, min % 60),
        }
    });
    let when = left.map_or(repeat.clone(), |left: String| format!("{repeat}  ·  {left}"));
    let body = line()
        .w(0.)
        .grow(1.)
        .gap(14.)
        .child(time_of_day(hm(minute), 30.).min_w(if when::whole_day() { 0. } else { 98. }))
        .child(col().w(0.).grow(1.).child(text(i.name.clone())).child(note(when)));
    tile()
        .key(format!("alarm/{id}"))
        .gap(4.)
        .child(body)
        .child(
            parts::tool(
                Icon::Edit,
                format!("Edit {}", i.name),
                move |m: &mut App| m.editor(copy.clone()),
            )
            .key(format!("edit/{id}")),
        )
        .child(
            parts::tool(
                Icon::Delete,
                format!("Delete {}", i.name),
                move |m: &mut App| m.remove(id),
            )
            .key(format!("delete/{id}")),
        )
        .child(
            Switch::new(format!("{} at {}", i.name, hm(minute)), i.due.is_some())
                .key(format!("switch/{id}"))
                .on_toggle(move |m: &mut App| m.toggle(id))
                .build()
                .w(44.),
        )
}
fn alarms(m: &App) -> V {
    let here = time::local(m.now, &time::here()).ok();
    let mut list = col().gap(10.).child(
        line()
            .child(
                line()
                    .grow(1.)
                    .gap(14.)
                    .flow_wrap()
                    .child(time_of_day(
                        here.map(|t| when::of_day(t.hour(), t.minute(), Some(t.second())))
                            .unwrap_or_default(),
                        if m.window.size().0 < 660. { 36. } else { 56. },
                    ))
                    .child(note(
                        here.map(|t| t.format("%A, %d %B").to_string())
                            .unwrap_or_default(),
                    )),
            )
            .child(primary("Add alarm", |m| m.editor(Item::alarm(420)))),
    );
    let mut alarms: Vec<_> = m
        .clock
        .items
        .iter()
        .filter_map(|i| {
            if let Kind::Alarm { minute, days } = i.kind {
                Some((minute, days, i))
            } else {
                None
            }
        })
        .collect();
    alarms.sort_by_key(|a| a.0);
    if alarms.is_empty() {
        return list.child(note("No alarms yet. Add a time and choose days to repeat.").wrap(2));
    }
    for (minute, days, i) in alarms {
        list = list.child(alarm(m, i, minute, days))
    }
    list
}
fn timer(m: &App, i: &Item, length: i64, left: i64) -> V {
    let id = i.id;
    let left = i.due.map_or(left, |at| (at - m.now).max(0));
    let running = i.due.is_some();
    let pinned = m.pinned.is_some();
    let mut tools = line()
        .gap(2.)
        .child(
            parts::tool(
                if running { Icon::Pause } else { Icon::Play },
                format!("{} {}", if running { "Pause" } else { "Start" }, i.name),
                move |m: &mut App| m.toggle(id),
            )
            .key(format!("play/{id}")),
        )
        .child(
            parts::tool(
                Icon::Restart,
                format!("Reset {}", i.name),
                move |m: &mut App| {
                    m.update(move |c| {
                        let item = c.item(id)?;
                        item.due = None;
                        if let Kind::Timer {
                            ref mut left,
                            length,
                            ..
                        } = item.kind
                        {
                            *left = length
                        }
                        Ok(())
                    })
                },
            )
            .key(format!("reset/{id}")),
        );
    if !pinned {
        tools = tools
            .child(
                parts::tool(Icon::Pin, format!("Pin {}", i.name), move |m: &mut App| {
                    m.pin(id)
                })
                .key(format!("pin/{id}")),
            )
            .child(
                parts::tool(
                    Icon::Delete,
                    format!("Delete {}", i.name),
                    move |m: &mut App| m.remove(id),
                )
                .key(format!("delete/{id}")),
            )
    }
    let small = m.window.size().0 < 660.;
    let shown = duration((left + 999) / 1000);
    if small && !pinned && m.window.size().1 < 360. {
        return tile()
            .pad(8.)
            .key(format!("timer/{id}"))
            .child(el::arc(left as f32 / length as f32).size(54.).stroke(5.))
            .child(
                col()
                    .w(0.)
                    .grow(1.)
                    .child(text(i.name.clone()).font(TextRole::Headline))
                    .child(digits(
                        shown.clone(),
                        if shown.len() > 6 { 19. } else { 25. },
                    )),
            )
            .child(tools);
    }
    let size = if small && shown.len() > 6 {
        23.
    } else if small {
        32.
    } else {
        40.
    };
    let mut body = col()
        .w(0.)
        .grow(1.)
        .gap(3.)
        .child(text(i.name.clone()).font(TextRole::Headline))
        .child(digits(shown, size))
        .child(note(if left == 0 {
            "Finished".into()
        } else if running {
            format!("{} total", duration(length / 1000))
        } else {
            "Paused".into()
        }));
    let card = tile()
        .gap(if small { 12. } else { 22. })
        .key(format!("timer/{id}"))
        .child(
            el::arc(left as f32 / length as f32)
                .size(if small { 76. } else { 94. })
                .stroke(7.),
        );
    if small && !pinned {
        body = body.child(tools);
        card.child(body)
    } else {
        card.child(body).child(tools)
    }
}
fn timers(m: &App) -> V {
    let mut list = col().gap(if m.window.size().1 < 360. { 6. } else { 12. });
    if m.pinned.is_none() {
        list = list.child(
            line()
                .child(field(m, "10m, 1:30:00 or tea 4 min").grow(1.).min_w(0.))
                .child(primary("Start", App::submit)),
        );
        let mut presets = line().gap(5.);
        for n in [1, 5, 10, 15, 30] {
            presets = presets.child(
                button(&format!("{n}m"), move |m| {
                    m.add(Item::timer("Timer".into(), n * 60000))
                })
                .pad_x(8.)
                .grow(1.),
            )
        }
        list = list.child(
            presets.child(
                button("Focus", |m| m.add(Item::focus(0)))
                    .tooltip("25 min work, 5 min break, 15 min after four rounds"),
            ),
        )
    }
    let mut count = 0;
    for i in &m.clock.items {
        if let Kind::Timer { length, left, .. } = i.kind
            && m.pinned.is_none_or(|id| id == i.id)
        {
            list = list.child(timer(m, i, length, left));
            count += 1;
        }
    }
    if count == 0 {
        list = list.child(note("Pick a length above or type a name and time.").wrap(2))
    }
    list
}
fn stopwatch(m: &App) -> V {
    let w = &m.clock.watch;
    let running = w.started.is_some();
    let compact = m.window.size().0 < 660. || m.window.size().1 < 420.;
    let elapsed = watch(w.at(m.now));
    let size = if compact {
        (505. / elapsed.len() as f32).min(52.)
    } else {
        (650. / elapsed.len() as f32).min(94.)
    };
    let mut list = col().gap(14.).child(
        col()
            .pad_y(if compact { 0. } else { 24. })
            .gap(14.)
            .align(Align::Center)
            .child(digits(elapsed, size))
            .child(
                line()
                    .child(primary(if running { "Pause" } else { "Start" }, App::start).w(96.))
                    .child(parts::enabled(button("Lap", App::lap).w(74.), running))
                    .child(parts::enabled(
                        button("Reset", |m| {
                            m.update(|c| {
                                c.watch = Default::default();
                                Ok(())
                            })
                        }),
                        !running,
                    ))
                    .child(parts::tool(Icon::Copy, "Copy times", |m: &mut App| {
                        m.copy()
                    })),
            ),
    );
    if m.pinned.is_some() {
        return list;
    }
    let splits = w.splits();
    let (best, worst) = (splits.iter().min(), splits.iter().max());
    if splits.is_empty() {
        return list.child(note("Start the stopwatch, then press L to mark a lap."));
    }
    list = list.child(
        line()
            .child(note("Lap").w(40.))
            .child(note("Split").grow(1.))
            .child(note("Total")),
    );
    for (j, split) in splits.iter().enumerate().rev() {
        let mark = if best == worst {
            ""
        } else if Some(split) == best {
            "Fastest"
        } else if Some(split) == worst {
            "Slowest"
        } else {
            ""
        };
        list = list.child(
            line()
                .h(32.)
                .child(text((j + 1).to_string()).w(40.))
                .child(digits(watch(*split), 16.))
                .child(note(mark).grow(1.).min_w(0.))
                .child(digits(watch(w.laps[j]), 16.)),
        )
    }
    list
}
fn world(m: &App) -> V {
    let mut list = col().gap(10.).child(field(m, "Find a city or time zone"));
    if !m.input.trim().is_empty() {
        let mut found = false;
        for (j, c) in m.matches().enumerate() {
            found = true;
            let city = (c.name.clone(), c.id.clone());
            list = list.child(
                button(&format!("{}  ·  {}", c.name, c.id), move |m| {
                    m.city(city.clone())
                })
                .key(format!("city/{j}"))
                .justify(Justify::Start),
            )
        }
        if !found {
            list = list.child(note("No matches. Try a nearby city or a Windows time zone.").wrap(2))
        }
        return list;
    }
    let ms = m.now + i64::from(m.shift) * 60000;
    let Ok(here) = time::local(ms, &time::here()) else {
        return list.child(note("Windows could not read the time."));
    };
    list = list.child(
        line()
            .child(
                Slider::new("Move all clocks", (m.shift + 720) as f32 / 1440.)
                    .step(1. / 96.)
                    .key("shift")
                    .on_change(|m: &mut App, t| m.shift = (t * 96.).round() as i32 * 15 - 720)
                    .build()
                    .w(0.)
                    .grow(1.),
            )
            .child(button("Now", |m| m.shift = 0)),
    );
    for (j, (name, id)) in std::iter::once(("Local time".to_owned(), String::new()))
        .chain(m.clock.cities.iter().cloned())
        .enumerate()
    {
        let at = if j == 0 {
            here
        } else {
            let Some(c) = m.cities.iter().find(|c| c.id == id) else {
                continue;
            };
            let Ok(t) = time::local(ms, &c.zone) else {
                continue;
            };
            t
        };
        let d = (at - here).num_minutes();
        let delta = if j == 0 {
            if m.shift == 0 {
                "Here".into()
            } else {
                "Preview".into()
            }
        } else if d == 0 {
            "Same time".into()
        } else {
            format!(
                "{}{}:{:02}",
                if d < 0 { "−" } else { "+" },
                d.abs() / 60,
                d.abs() % 60
            )
        };
        let day = (6..18).contains(&at.hour());
        let mut row = tile()
            .child(
                icon(if day { Icon::Sun } else { Icon::Moon })
                    .size(24.)
                    .color(token::SECONDARY),
            )
            .child(
                col()
                    .gap(4.)
                    .w(0.)
                    .grow(1.)
                    .child(text(name.clone()).font(TextRole::Headline))
                    .child(note(format!("{}  ·  {delta}", at.format("%a %d")))),
            )
            .child(time_of_day(
                when::of_day(at.hour(), at.minute(), Some(at.second())),
                if m.window.size().0 < 660. { 23. } else { 35. },
            ));
        if j != 0 {
            row = row.child(
                parts::tool(Icon::Close, format!("Remove {name}"), move |m: &mut App| {
                    let city = (name.clone(), id.clone());
                    m.update(move |c| {
                        c.cities.retain(|p| p != &city);
                        Ok(())
                    })
                })
                .key(format!("remove/{j}")),
            )
        }
        list = list.child(row)
    }
    if m.clock.cities.is_empty() {
        list = list.child(note("Add a city, then slide to compare times.").wrap(2))
    }
    list
}
fn ring(m: &App) -> V {
    let mut body = col()
        .align(Align::Center)
        .justify(Justify::Center)
        .gap(14.)
        .pad(18.);
    if !m.error.is_empty() {
        body = body.child(note(m.error.clone()).wrap(3))
    }
    if let Some(i) = &m.ring {
        let mut buttons = line().child(primary("Stop", |m| m.finish(false, false)).w(110.));
        if !matches!(i.kind, Kind::Timer { focus: Some(_), .. }) {
            buttons = buttons.child(button(&format!("Snooze {} min", i.snooze), |m| {
                m.finish(true, false)
            }))
        }
        body = body.child(icon(Icon::Bell).size(34.).color(token::ACCENT));
        if let Kind::Alarm { minute, .. } = i.kind {
            body = body.child(time_of_day(hm(minute), 34.));
        }
        body = body.child(section(&i.name).min_w(0.).max_w(315.)).child(buttons)
    } else if m.busy {
        body = body.child(note("Checking reminder…"))
    }
    parts::page(&m.window, TitleBar::new("Clock"), body)
}

pub fn page(m: &App) -> V {
    if m.card {
        return ring(m);
    }
    let small = m.window.size().0 < 660.;
    let pinned = m.pinned.is_some();
    let short = small && m.window.size().1 < 360.;
    let names = ["Alarms", "Timers", "Stopwatch", "World clock"];
    let name = names[m.page as usize];
    let mut title = TitleBar::new(if small || pinned { name } else { "Clock" });
    if pinned || m.page == Stopwatch {
        title = title.trailing(parts::chosen(
            parts::tool(
                Icon::Pin,
                if pinned { "Unpin" } else { "Pin stopwatch" },
                |m: &mut App| m.pin(0),
            ),
            pinned,
        ));
    }
    let mut nav = if small {
        line()
            .justify(Justify::Center)
            .gap(if short { 3. } else { 8. })
            .h(40.)
            .focus_group(Orientation::Horizontal)
    } else {
        parts::sidebar(186.).focus_group(Orientation::Vertical)
    };
    for ((page, name), glyph) in
        PAGES
            .into_iter()
            .zip(names)
            .zip([Icon::Bell, Icon::Timer, Icon::Clock, Icon::Globe])
    {
        let action = move |m: &mut App| m.switch(page);
        nav = nav.child(if small {
            parts::chosen(
                parts::tool(glyph, name, action).w(if short { 34. } else { 66. }),
                m.page == page,
            )
        } else {
            parts::place(glyph, name, None, m.page == page, action)
        })
    }
    let mut main = col()
        .h_full()
        .scroll(Axis::Vertical)
        .pad(if short {
            8.
        } else if small {
            12.
        } else {
            24.
        })
        .gap(16.);
    if m.busy && m.clock.items.is_empty() && m.page == Alarms {
        main = main.child(note("Checking alarms…"))
    }
    if !m.error.is_empty() {
        main = main.child(note(m.error.clone()).wrap(3))
    }
    if !m.clock.missed.is_empty() && !pinned {
        main = main.child(
            line()
                .child(
                    text(format!("Missed  ·  {}", m.clock.missed.join(", ")))
                        .grow(1.)
                        .min_w(0.)
                        .wrap(2),
                )
                .child(button("Dismiss", |m| {
                    m.update(|c| {
                        c.missed.clear();
                        Ok(())
                    })
                })),
        )
    }
    let content = if let Some(i) = &m.edit
        && let Kind::Alarm { days, .. } = i.kind
    {
        editing(m, i, days)
    } else {
        match m.page {
            Alarms => alarms(m),
            Timers => timers(m),
            Stopwatch => stopwatch(m),
            World => world(m),
        }
    };
    main = main.child(content);
    let body = if pinned {
        main
    } else if short {
        title = title.strip(nav);
        parts::sheet(main, false)
    } else if small {
        col().child(nav).child(row().h(0.).grow(1.).child(parts::sheet(main, false)))
    } else {
        row().child(nav).child(parts::sheet(main, true))
    };
    parts::page(&m.window, title, body).on_key(move |m, key, tx| {
        match key.0 {
            49..=52 if tx.modifiers().alt && !pinned => m.switch(PAGES[key.0 as usize - 49]),
            27 if m.pinned.is_some() => m.pin(0),
            27 => m.switch(m.page),
            116 => {
                m.refresh();
                if m.page == World {
                    m.load_cities()
                }
            }
            78 if tx.modifiers().ctrl && !pinned => {
                if m.page == Alarms {
                    m.editor(Item::alarm(420))
                } else {
                    m.window.focus("input")
                }
            }
            32 if m.page == Stopwatch => m.start(),
            76 if m.page == Stopwatch => m.lap(),
            67 if m.page == Stopwatch && tx.modifiers().ctrl => m.copy(),
            _ => return Handled::No,
        }
        Handled::Yes
    })
}
