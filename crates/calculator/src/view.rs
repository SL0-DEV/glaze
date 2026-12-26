use crate::{
    app::{
        App,
        Mode::{self, *},
    },
    engine, programmer as bits,
};
use glaze_app::{
    glaze_ui::{
        Role, TextRole,
        el::{self, Align, Axis, El, Handled, Justify, KeyCode, TextAlign, col, row, text, token},
        icons::Icon,
    },
    kit::{Menu, MenuItem},
    parts::{self, TitleBar},
};
type View = El<App>;
const MODES: [Mode; 8] = [
    Standard, Scientific, Programmer, Units, Currency, Dates, Sheet, Graph,
];

/// From these widths on, the title bar has room for the history and the pin.
const HISTORY_FITS: f32 = 350.;
const PIN_FITS: f32 = 420.;

fn control(label: &str, key: &str, press: impl Fn(&mut App) + 'static) -> View {
    row()
        .align(Align::Center)
        .justify(Justify::Center)
        .radius(8.)
        .role(Role::Button)
        .label(label.to_owned())
        .key(key.to_owned())
        .on_press(press)
}
pub(crate) fn small(label: &str, press: impl Fn(&mut App) + 'static) -> View {
    control(label, label, press)
        .child(text(label.to_owned()).font(TextRole::Callout))
        .h(30.)
        .pad_x(8.)
}
fn keys(m: &App, labels: &str) -> View {
    row()
        .gap(5.)
        .h(0.)
        .grow(1.)
        .children(labels.split_whitespace().map(|k| {
            let key = if k == "." {
                m.format.decimal.clone()
            } else {
                k.into()
            };
            let operator = matches!(
                k,
                "+" | "−" | "×" | "÷" | "=" | ">>" | "<<" | "AND" | "OR" | "XOR" | "NOT"
            );
            let (bg, ink) = if k == "=" {
                (token::ACCENT, token::ON_ACCENT)
            } else if operator {
                (parts::CHOSEN, token::LABEL)
            } else if k.as_bytes()[0].is_ascii_digit() || k == "." {
                (token::CARD, token::LABEL)
            } else {
                (token::WELL, token::LABEL)
            };
            let label = key.clone();
            let button =
                control(&key, k, move |m| m.press(&label))
                    .w(0.)
                    .grow(1.)
                    .h_full()
                    .fill(bg)
                    .child(text(key).color(ink).text_size(
                        if m.mode == Programmer || k.len() > 3 {
                            14.
                        } else if m.mode == Scientific {
                            17.
                        } else {
                            20.
                        },
                    ));
            parts::enabled(
                button,
                m.mode != Programmer
                    || k.len() != 1
                    || !k.as_bytes()[0].is_ascii_hexdigit()
                    || k.chars().next().is_some_and(|c| c.is_digit(m.base)),
            )
        }))
}

fn history(m: &App) -> View {
    let mut list = col().h_full().pad(12.).gap(8.).child(
        row()
            .align(Align::Center)
            .child(text("History").font(TextRole::Headline).grow(1.))
            .child(parts::enabled(
                parts::tool(Icon::Delete, "Clear history", |m: &mut App| {
                    m.history.clear()
                }),
                !m.history.is_empty(),
            )),
    );
    if m.history.is_empty() {
        list = list.child(
            text("Press Enter or = to keep a result here.")
                .wrap(3)
                .color(token::SECONDARY),
        )
    }
    list.child(
        col()
            .h(0.)
            .grow(1.)
            .scroll(Axis::Vertical)
            .gap(4.)
            .children(m.history.iter().enumerate().rev().map(|(i, r)| {
                col()
                    .key(format!("record/{i}"))
                    .role(Role::Button)
                    .label(format!("{} = {}", r.input, r.value))
                    .on_press(move |m: &mut App| m.recall(i))
                    .pad(10.)
                    .radius(8.)
                    .gap(4.)
                    .align(Align::End)
                    .child(
                        text(r.input.clone())
                            .color(token::SECONDARY)
                            .w_full()
                            .text_align(TextAlign::End),
                    )
                    .child(
                        text(r.value.clone())
                            .font(TextRole::Title3)
                            .w_full()
                            .text_align(TextAlign::End),
                    )
            })),
    )
}

fn programmer(m: &App) -> View {
    let value = m.integer().unwrap_or(0);
    let compact = m.window.size().1 < 575.;
    let mut top = col().gap(if compact { 1. } else { 3. });
    for (name, base) in [("HEX", 16), ("DEC", 10), ("OCT", 8), ("BIN", 2)] {
        let digits = bits::digits(value, base);
        let shown = digits.clone();
        let entry = control(name, name, move |m| {
            m.base = base;
            m.set(digits.clone());
            m.committed = true
        })
        .pad_x(8.)
        .h(if base == 2 && shown.len() > 32 {
            34.
        } else if compact {
            18.
        } else {
            23.
        })
        .gap(10.)
        .child(text(name).font(TextRole::Footnote).w(38.))
        .child(
            text(shown)
                .family("Consolas")
                .text_size(12.)
                .wrap(2)
                .grow(1.)
                .min_w(0.),
        );
        top = top.child(parts::chosen(entry, base == m.base))
    }
    top = top.child(row().gap(4.).children([8, 16, 32, 64].map(|w| {
        parts::chosen(
            small(&format!("{w} bit"), move |m| {
                m.width = w;
                m.set(bits::digits(value & bits::mask(w), m.base))
            })
            .grow(1.),
            m.width == w,
        )
    })));
    for chunk in (0..m.width).rev().collect::<Vec<_>>().chunks(16) {
        top = top.child(row().gap(1.).children(chunk.iter().map(|&i| {
            let mask = 1u64 << i;
            let set = value & mask != 0;
            let label = format!("Bit {i}");
            parts::chosen(
                control(&label, &label, move |m| {
                    m.set(bits::digits(value ^ mask, m.base))
                })
                .tooltip(label)
                .h(if compact { 17. } else { 22. })
                .w(0.)
                .grow(1.)
                .child(text(if set { "1" } else { "0" }).font(TextRole::Footnote)),
                set,
            )
        })))
    }
    top
}

fn extras(m: &App) -> View {
    match m.mode {
        Standard | Scientific => row()
            .h(30.)
            .gap(2.)
            .children(["MC", "MR", "M+", "M−", "MS"].map(|k| {
                let button = small(k, move |m| m.press(k)).grow(1.);
                parts::enabled(
                    parts::chosen(button, k == "MR" && m.memory.is_some())
                        .tooltip(m.memory.clone().unwrap_or_else(|| "Memory is empty".into())),
                    m.memory.is_some() || !matches!(k, "MC" | "MR"),
                )
            })),
        Programmer => programmer(m),
        Units | Currency => {
            let (_, a, b) = m.pair();
            row()
                .gap(6.)
                .align(Align::Center)
                .child(
                    small(a, |m| m.menu = Some("from"))
                        .key("from")
                        .grow(1.)
                        .fill(token::WELL),
                )
                .child(
                    small("⇄", |m| {
                        let (n, a, b) = m.pair();
                        m.set(format!("{n} {b} in {a}"))
                    })
                    .label("Swap units"),
                )
                .child(
                    small(b, |m| m.menu = Some("to"))
                        .key("to")
                        .grow(1.)
                        .fill(token::WELL),
                )
        }
        Sheet | Graph => col(),
        Dates => col()
            .gap(8.)
            .child(
                text("YYYY-MM-DD")
                    .font(TextRole::Footnote)
                    .color(token::SECONDARY),
            )
            .child(row().gap(4.).children(
                [("Between", "to"), ("Add", "+"), ("Subtract", "-")].map(|(label, op)| {
                    small(label, move |m| {
                        let first = m.input.split_whitespace().next().unwrap_or_default();
                        let end = if op == "to" { first } else { "30" };
                        m.set(format!("{first} {op} {end}"));
                        m.committed = true
                    })
                    .grow(1.)
                }),
            )),
    }
}

fn inset(m: &App) -> f32 {
    if m.mode == Sheet {
        12. + ((m.window.size().0 - 780.) / 2.).max(0.)
    } else {
        12.
    }
}
fn menu(m: &App, which: &str) -> el::Overlay<App> {
    let mut menu = Menu::new().on_dismiss(|m: &mut App| m.menu = None);
    if which == "mode" {
        for mode in MODES {
            let name = format!("{mode:?}");
            menu = menu.item(
                MenuItem::new(name.clone())
                    .key(name)
                    .radio(m.mode == mode)
                    .on_press(move |m: &mut App| m.switch(mode)),
            )
        }
        // What a narrow title bar has no room for.
        let w = m.window.size().0;
        if w < PIN_FITS {
            menu = menu.separator();
            if w < HISTORY_FITS && !matches!(m.mode, Sheet | Graph) {
                menu = menu.item(MenuItem::new("History").key("history").checked(m.panel).on_press(|m: &mut App| m.panel = !m.panel))
            }
            menu = menu.item(
                MenuItem::new("Always on top").key("pin").checked(m.window.is_topmost()).on_press(|m: &mut App| m.pin()),
            )
        }
    } else {
        let from = which == "from";
        let (_, a, b) = m.pair();
        let units: Vec<_> = if m.mode == Currency {
            glaze_calc::currency::CODES.split_whitespace().collect()
        } else if from {
            glaze_calc::symbols().collect()
        } else {
            glaze_calc::compatible(a).collect()
        };
        for unit in units {
            menu = menu.item(
                MenuItem::new(unit)
                    .key(unit)
                    .radio(unit == if from { a } else { b })
                    .on_press(move |m: &mut App| m.convert(from, unit)),
            )
        }
    }
    el::menu(
        menu.build()
            .max_h(m.window.size().1 - 60.)
            .scroll(Axis::Vertical),
    )
    .at(
        if which == "to" { 142. } else { inset(m) },
        if which == "mode" { 42. } else { 126. },
    )
    .on_dismiss(|m| m.menu = None)
}

pub fn page(m: &App) -> View {
    let (w, h) = m.window.size();
    let wide = w >= 620. && !matches!(m.mode, Sheet | Graph);
    let panel = m.panel && !wide;
    // What it calculates, and what belongs to that, stand in the title bar: the rest is keys.
    let mut title = TitleBar::new("Calculator").strip(
        row().align(Align::Center).child(
            control("Choose mode", "mode", |m| m.menu = Some("mode"))
                .gap(6.)
                .pad_x(8.)
                .h(30.)
                .child(text(format!("{:?}", m.mode)).font(TextRole::Headline))
                .child(el::icon(Icon::ChevronDown).size(14.)),
        ),
    );
    let tools = match m.mode {
        Graph => Some(crate::graph::controls(m)),
        Sheet => Some(
            row()
                .align(Align::Center)
                .child(
                    small("‹", |m| m.open_sheet(m.book.id.saturating_sub(1)))
                        .label("Previous sheet")
                        .disabled(m.book.id <= 1),
                )
                .child(text(format!("{}", m.book.id.max(1))))
                .child(
                    small("›", |m| m.open_sheet(m.book.id.saturating_add(1)))
                        .label("Next sheet")
                        .disabled(m.book.id >= m.book.last),
                )
                .child(small("New", |m| m.open_sheet(m.book.last.saturating_add(1))).disabled(m.book.loading)),
        ),
        _ => None,
    };
    let roomy = w >= 560.;
    let (up, own) = if roomy { (tools, None) } else { (None, tools) };
    if let Some(tools) = up {
        title = title.trailing(tools)
    }
    if !wide && !matches!(m.mode, Sheet | Graph) && w >= HISTORY_FITS {
        title = title.trailing(parts::chosen(
            parts::tool(Icon::Clock, "History", |m: &mut App| m.panel = !m.panel).key("history"),
            panel,
        ))
    }
    if w >= PIN_FITS {
        title = title.trailing(parts::chosen(
            parts::tool(Icon::Pin, "Always on top", |m: &mut App| m.pin()),
            m.window.is_topmost(),
        ))
    }
    let mut body = col()
        .w(0.)
        .grow(1.)
        .h_full()
        .gap(6.)
        .pad_x(inset(m))
        .pad_y(8.)
        .children(own.map(|tools| row().justify(Justify::End).child(tools)));
    if m.mode == Graph {
        body = body.child(crate::graph::view(m))
    } else if m.mode == Sheet {
        body = body.child(crate::sheet::view(m))
    } else if panel {
        body = body.child(history(m).h(0.).grow(1.))
    } else {
        let q = el::text_input("expression")
            .label("Expression")
            .value(m.input.clone())
            .placeholder("Type a calculation")
            .max_len(256)
            .h(36.)
            .pad_x(8.)
            .text_size(17.)
            .on_input(App::typed)
            .on_submit(|m, _| m.enter());
        let value = m.result();
        let error = value.is_err() && !m.input.is_empty();
        let shown = if m.input.is_empty() {
            "0".to_owned()
        } else {
            value.unwrap_or_else(|e| {
                let why = e.to_string();
                if m.offline && engine::money(&m.input).is_some() {
                    "Connect to get rates".into()
                } else if !m.warning && why == "Check the expression" {
                    "…".into()
                } else {
                    why
                }
            })
        };
        let size = if error {
            15.
        } else {
            ((w - if wide { 292. } else { 52. }) / (0.62 * shown.chars().count().max(1) as f32))
                .clamp(14., if m.mode == Programmer { 24. } else { 38. })
        };
        let answer = control("Copy answer", "answer", |m| m.copy())
            .tooltip(format!("{shown}   Ctrl+C"))
            .justify(Justify::End)
            .pad_x(6.)
            .h(if m.mode == Programmer { 32. } else { 48. })
            .child(
                text(shown)
                    .font(TextRole::LargeTitle)
                    .text_size(size)
                    .text_align(TextAlign::End)
                    .w_full(),
            );
        body = body.child(q);
        if m.mode != Programmer || h >= 575. || error {
            body = body.child(answer)
        }
        if m.mode == Currency || engine::money(&m.input).is_some() {
            body = body.child(
                row()
                    .align(Align::Center)
                    .child(
                        text(m.rates.as_ref().map_or_else(
                            || {
                                if m.loading {
                                    "Getting rates…".into()
                                } else {
                                    "Rates unavailable".into()
                                }
                            },
                            |r| format!("Exchange Rate API · {}", r.date()),
                        ))
                        .font(TextRole::Footnote)
                        .color(token::SECONDARY)
                        .grow(1.),
                    )
                    .child(parts::tool(Icon::Refresh, "Update rates", |m: &mut App| {
                        m.rates(true)
                    })),
            )
        }
        let rows: &[&str] = match m.mode {
            Units | Currency => &["7 8 9 ⌫", "4 5 6 C", "1 2 3 ±", "0 . ="],
            Scientific => &[
                "sin cos tan log ln",
                "π √ x² ^ abs",
                "( ) % C ⌫",
                "7 8 9 ÷ 1/x",
                "4 5 6 × −",
                "1 2 3 + ±",
                "0 . =",
            ],
            Programmer => &[
                "AND OR XOR NOT << >>",
                "A B C D E F",
                "7 8 9 ÷ AC",
                "4 5 6 × ⌫",
                "1 2 3 − +",
                "0 =",
            ],
            Dates => &["7 8 9 ⌫", "4 5 6 -", "1 2 3 +", "C 0 ="],
            _ => &[
                "% ( ) ⌫",
                "C x² √ ÷",
                "7 8 9 ×",
                "4 5 6 −",
                "1 2 3 +",
                "± 0 . =",
            ],
        };
        let pad = col()
            .gap(if m.mode == Programmer && h < 575. {
                2.
            } else {
                5.
            })
            .child(extras(m))
            .children(rows.iter().map(|s| keys(m, s)));
        body = body.child(pad.h(0.).grow(1.));
    }
    let mut content = row().h_full().child(body);
    if wide {
        content = content.child(row().w(248.).h_full().child(parts::sheet(history(m), true)))
    }
    parts::page(&m.window, title, content)
        .overlay(m.menu.map(|s| menu(m, s)))
        .on_key(|m, key, tx| {
            if m.menu.is_some() {
                return Handled::No;
            }
            if m.mode == Graph && key == KeyCode(0x74) {
                m.graph.reset_view();
                return Handled::Yes;
            }
            if m.mode == Graph && !tx.modifiers().alt {
                return Handled::No;
            }
            if m.mode == Sheet && !tx.modifiers().alt {
                if key == KeyCode(0x74) {
                    if m.book.id == 0 {
                        m.open_sheet(0)
                    } else {
                        m.save_sheet();
                        m.recalculate();
                        if m.book.results.money {
                            m.rates(true)
                        }
                    }
                    return Handled::Yes;
                }
                return Handled::No;
            }
            if tx.modifiers().ctrl
                && key != KeyCode::of('C')
                && matches!(m.mode, Standard | Scientific)
            {
                match key.0 {
                    72 if m.window.size().0 < 620. => m.panel = !m.panel,
                    77 => m.press("MS"),
                    82 => m.press("MR"),
                    76 => m.press("MC"),
                    80 => m.press("M+"),
                    81 => m.press("M−"),
                    _ => return Handled::No,
                }
                return Handled::Yes;
            }
            if key == KeyCode::ESCAPE {
                if m.panel {
                    m.panel = false
                } else {
                    m.set(String::new())
                }
            } else if tx.modifiers().alt && (49..=56).contains(&key.0) {
                m.switch(MODES[key.0 as usize - 49])
            } else if key == KeyCode(0x74) {
                if m.mode == Currency {
                    m.rates(true)
                } else {
                    m.enter()
                }
            } else if tx.modifiers().ctrl && key == KeyCode::of('C') {
                m.copy()
            } else {
                return Handled::No;
            }
            Handled::Yes
        })
}
