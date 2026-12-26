//! The PC at a glance, and the switches people reach for most.
use super::{DISK, about, storage};
use crate::{app::App, pages::Page, setting::{self, Value}, ui};
use anyhow::Error;
use glaze_app::{
    files::size,
    glaze_ui::{
        TextRole,
        el::{Align, col, icon, row, text, token},
        icons::Icon,
    },
    kit::Progress,
};
use glaze_bars::{
    flyouts::{
        controls,
        quick::{QuickLane, RadioKind},
        toggles,
    },
    system,
};

/// Settings of other pages that show here too.
const OFTEN: [&str; 2] = ["night-light", "do-not-disturb"];

pub fn load(app: &mut App) {
    super::about::load(app);
    storage::load(app);
    super::updates::load(app);
    app.read("controls", controls::read, |app, now| app.state.controls = Some(now));
    app.read(
        "often",
        || OFTEN.map(|id| (id, setting::find(id).and_then(setting::Setting::read))),
        |app, found| app.values.extend(found.into_iter().filter_map(|(id, value)| Some((id, value?)))),
    );
}

/// The name, large, and what it is made of.
fn this_pc(facts: &about::Facts) -> ui::V {
    let line = [facts.windows.clone(), facts.processor.clone(), format!("{} memory", facts.memory())];
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(3.0)
        .child(text(facts.name.clone()).font(TextRole::Title2).color(token::LABEL))
        .child(text(line.join(" · ")).font(TextRole::Callout).wrap(3).color(token::SECONDARY));
    let card = row()
        .key("this pc")
        .w_full()
        .pad_x(16.0)
        .pad_y(14.0)
        .gap(14.0)
        .align(Align::Center)
        .radius(token::RADIUS_CARD)
        .fill(token::CARD)
        .child(icon(Icon::Desktop).size(34.0).color(token::ACCENT))
        .child(words);
    card.child(ui::button("About", |app| app.go(Page::About)))
}

fn switches(app: &App) -> Vec<ui::V> {
    let Some(now) = &app.state.controls else { return Vec::new() };
    let mut rows = Vec::new();
    if let Some(radio) = now.radios.iter().find(|radio| radio.kind == RadioKind::Bluetooth) {
        rows.push(ui::Row::new("Bluetooth").icon(Icon::Bluetooth).switch(app, radio.on, |app, on| {
            for radio in app.state.controls.iter_mut().flat_map(|now| &mut now.radios) {
                if radio.kind == RadioKind::Bluetooth {
                    radio.on = on;
                }
            }
            app.change("bluetooth", move || QuickLane::new().set_radio(RadioKind::Bluetooth, on).map_err(Error::msg));
        }));
    }
    for (id, glyph) in OFTEN.into_iter().zip([Icon::NightLight, Icon::Moon]) {
        if let (Some(own), Some(&Value::On(on))) = (setting::find(id), app.values.get(id)) {
            rows.push(ui::Row::new(own.label).icon(glyph).switch(app, on, move |app, on| app.set(own, Value::On(on))));
        }
    }
    if let Some(on) = now.airplane {
        rows.push(ui::Row::new("Airplane mode").icon(Icon::Airplane).switch(app, on, |app, on| {
            if let Some(now) = &mut app.state.controls {
                now.airplane = Some(on);
            }
            app.change("airplane", move || toggles::airplane::set(on).map_err(Error::msg));
        }));
    }
    rows
}

pub fn view(app: &App) -> Vec<ui::V> {
    let state = &app.state;
    let mut parts = Vec::new();
    parts.extend(state.about.as_ref().map(|facts| this_pc(facts)));
    parts.extend(ui::group("Often used", switches(app)));
    let mut now = Vec::new();
    if let Some(battery) = system::battery() {
        let glyph = if battery.charging { Icon::Charging } else { Icon::Battery(battery.percent as u8) };
        now.push(
            ui::Row::new("Battery")
                .detail(format!("{}%{}", battery.percent, if battery.charging { ", charging" } else { "" }))
                .icon(glyph)
                .link(app, Icon::ChevronRight, |app| app.go(Page::Power)),
        );
    }
    if let Some(drive) = state.drives.iter().flatten().find(|drive| drive.windows) {
        let used = (drive.total - drive.free) as f32 / drive.total.max(1) as f32;
        now.push(
            ui::Row::new("Storage")
                .detail(format!("{}: {} free", drive.name, size(drive.free)))
                .icon(DISK)
                .below(Progress::new("Space used", used).build())
                .link(app, Icon::ChevronRight, |app| app.go(Page::Storage)),
        );
    }
    let updates = &state.updates;
    if let Some(known) = &updates.known {
        let detail = match &updates.found {
            _ if known.restart => "A restart finishes an update".into(),
            Some(found) if !found.is_empty() => format!("{} to install", found.len()),
            _ => known.last().map_or("Nothing is waiting".into(), |day| format!("Last installed {day}")),
        };
        now.push(
            ui::Row::new("Windows Update")
                .detail(detail)
                .icon(Icon::Refresh)
                .link(app, Icon::ChevronRight, |app| app.go(Page::Updates)),
        );
    }
    now.push(
        ui::Row::new("Wallpaper, theme, bars and widgets")
            .detail("In Glaze Studio")
            .icon(Icon::Palette)
            .link(app, Icon::ChevronRight, |_| super::studio()),
    );
    parts.extend(ui::group("This PC", now));
    parts
}
