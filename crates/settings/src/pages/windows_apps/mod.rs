mod cost;
pub mod packages;

use crate::{admin, app::App, pages::power::{SERVICE_GROUPS, SERVICE_GROUPS_ABOUT}, reg, ui};
use anyhow::{Result, ensure};
use cost::{Cost, Snapshot};
use glaze_app::{files::size, glaze_ui::icons::Icon, kit::Segmented};
use glaze_bars::{flyouts::index, system};
use glaze_config::programs::Program;
use glaze_tweaks::windows_apps::{self as tweaks, CHOICES, State as Mode, Status};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use windows::{Management::Deployment::{PackageManager, PackageTypes}, core::HSTRING};

pub const TITLE: &str = "Windows’ own apps";
pub const REPLACED: &str = "Apps Glaze replaces";
const BACKGROUND: &str = "Running in the background";
pub const SAFE: &str = "Use the safe choices";

#[derive(Default)]
pub struct State {
    pub replaced: bool,
    details: bool,
    busy: bool,
    inventory: Option<Inventory>,
}

#[derive(Serialize)]
pub struct Inventory {
    pub choices: Vec<Status>,
    pub apps: Vec<packages::Item>,
    activity: Vec<Activity>,
    permissions: Vec<Permission>,
    #[serde(skip)]
    edge: bool,
    #[serde(skip)]
    services_grouped: bool,
}

#[derive(Serialize)]
struct Activity {
    name: &'static str,
    about: &'static str,
    cost: Cost,
    settings: Option<&'static str>,
}

#[derive(Serialize)]
struct Permission {
    name: String,
    family: String,
    cost: Cost,
}

pub fn read() -> Result<Inventory> {
    let now = Snapshot::read()?;
    let mut main = HashMap::new();
    let mut permissions = Vec::new();
    // Codecs and service packages may also be main packages. Only show launchable apps.
    let launchable: HashSet<_> = index::apps_folder().into_iter()
        .filter_map(|(id, ..)| Some(id.split_once('!')?.0.to_ascii_lowercase())).collect();
    for p in PackageManager::new()?.FindPackagesByUserSecurityIdWithPackageTypes(&HSTRING::new(), PackageTypes::Main)? {
        let family = p.Id()?.FamilyName()?.to_string();
        if launchable.contains(&family.to_ascii_lowercase()) && packages::eligible(&p).unwrap_or(false)
            && family != "Microsoft.WindowsStore_8wekyb3d8bbwe"
            && family != "Microsoft.DesktopAppInstaller_8wekyb3d8bbwe"
            && let Ok(name) = p.DisplayName()
            && !name.is_empty() && !name.to_string().starts_with("ms-resource:")
            && family.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
        {
            permissions.push(Permission { name: name.to_string(), cost: now.cost(&family, &[]), family: family.clone() });
        }
        if let Some(app) = packages::allowed(&family) {
            ensure!(main.insert(app.family, p).is_none(), "More than one copy of {} is registered.", app.name);
        }
    }
    permissions.sort_by_cached_key(|p| (p.cost.processes == 0, p.name.to_lowercase()));
    let apps = packages::APPS.iter().map(|app| app.item(main.get(app.family), &now)).collect::<Result<_>>()?;
    let choices = CHOICES.iter().map(|c| c.status()).collect::<Result<_>>()?;
    let activity = vec![
        Activity { name: "Phone Link", about: "Calls, messages and phone alerts",
            cost: now.cost("Microsoft.YourPhone_8wekyb3d8bbwe", &["phoneexperiencehost.exe", "yourphoneappproxyhost.exe", "yourphone.exe"]),
            settings: Some("mobile-devices") },
        Activity { name: "Mobile devices", about: "Continue from your phone",
            cost: now.cost("MicrosoftWindows.CrossDevice_cw5n1h2txyewy", &["crossdeviceresume.exe", "crossdeviceservice.exe"]),
            settings: Some("mobile-devices") },
        Activity { name: "Microsoft Edge", about: "Includes all open tabs",
            cost: now.cost("", &["msedge.exe"]), settings: None },
        Activity { name: "Start menu", about: "Windows’ app launcher",
            cost: now.cost("", &["startmenuexperiencehost.exe"]), settings: None },
        Activity { name: "Windows Search", about: "Includes web content in Search",
            cost: now.with_web_views(&["searchhost.exe", "searchapp.exe"]), settings: Some("search-permissions") },
        Activity { name: "Widgets", about: "News and weather board",
            cost: now.with_web_views(&["widgets.exe", "widgetboard.exe", "widgetservice.exe", "widgetsplatformruntime.exe"]), settings: None },
        Activity { name: "Copilot", about: "Microsoft’s AI assistant",
            cost: now.cost("Microsoft.Copilot_8wekyb3d8bbwe", &["copilot.exe", "microsoft.copilot.exe"]), settings: Some("startupapps") },
        Activity { name: "Snipping Tool", about: "Screenshots and recording",
            cost: now.cost("Microsoft.ScreenSketch_8wekyb3d8bbwe", &["snippingtool.exe"]), settings: Some("appsfeatures-app?Microsoft.ScreenSketch_8wekyb3d8bbwe") },
        Activity { name: "Game Bar", about: "Game clips and overlays",
            cost: now.cost("Microsoft.XboxGamingOverlay_8wekyb3d8bbwe", &["gamebar.exe", "gamebarftserver.exe", "gamebarpresencewriter.exe"]),
            settings: Some("gaming-gamedvr") },
        Activity { name: "OneDrive", about: "Keeps files in sync",
            cost: now.cost("", &["onedrive.exe"]), settings: None },
    ];
    let edge = reg::text(reg::Hive::Machine, r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\msedge.exe", "").is_some();
    Ok(Inventory { choices, apps, activity, permissions, edge, services_grouped: admin::SERVICE_GROUPS.read() })
}

pub fn load(app: &mut App) {
    app.read("windows-apps", read, |app, result| match result {
        Ok(inventory) => app.state.windows.inventory = Some(inventory),
        Err(e) => {
            app.state.windows.inventory = None;
            app.fail(&e);
        }
    });
}

pub fn safe(choices: &[Status]) -> Vec<Status> {
    choices.iter().filter(|s| s.choice.safe && s.state == Mode::Available).cloned().collect()
}

pub fn effects(choices: &[Status]) -> String {
    choices.iter().map(|s| s.choice.effect).collect::<Vec<_>>().join(" ")
}

fn apply(app: &mut App, choices: Vec<Status>) {
    let details = choices.iter().map(|s| format!("{} off. {}", s.choice.label, s.choice.effect)).collect::<Vec<_>>().join("\n");
    app.confirm("Use these changes?", &details, "Turn off", move |app| {
        let choices = choices.clone();
        app.change("windows-choices", move || tweaks::apply(&choices));
    });
}

fn switch(app: &App, status: &Status) -> ui::V {
    let choice = status.choice;
    let row = ui::Row::new(choice.label).key(choice.id).detail(format!("When off: {}", choice.effect));
    let back = move |app: &mut App| app.change(choice.id, move || tweaks::undo(choice).map(|_| ()));
    match status.state {
        Mode::Available | Mode::Stopped => {
            let shown = status.clone();
            row.switch(app, status.state == Mode::Available, move |app, on| {
                if on { back(app) } else { apply(app, vec![shown.clone()]) }
            })
        }
        Mode::Changed => row.detail("Changed elsewhere. Keep the newer choice.").button(app, "Forget undo", back),
        Mode::AlreadyOff => row.fact(app, "Already off"),
        Mode::Managed => row.fact(app, "Set by policy"),
        Mode::Unavailable => row.fact(app, "Not set up"),
    }
}

fn studio(app: &mut App) {
    if !system::open_app(Program::Studio, &["--settings", "replace"]) {
        app.notice = Some("Glaze Studio is not installed.".into());
    }
}

fn background(app: &App, data: &Inventory) -> Vec<ui::V> {
    let mut parts = Vec::new();
    let preview = safe(&data.choices);
    let mut tools = vec![ui::button("Refresh", |app| app.load())];
    if !preview.is_empty() {
        tools.insert(0, ui::main_button(SAFE, move |app| apply(app, preview.clone())).key("safe-choices"));
    }
    parts.push(ui::buttons(tools));
    parts.push(ui::note("Private memory and CPU time since launch, including open apps."));
    parts.extend(ui::group("This session", data.activity.iter().map(|a| {
        let row = ui::Row::new(a.name).detail(a.about);
        let text = a.cost.summary();
        if let Some(page) = a.settings {
            row.end(app, ui::buttons([
                glaze_app::glaze_ui::el::text(text).color(glaze_app::glaze_ui::el::token::SECONDARY),
                glaze_app::parts::tool(Icon::External, format!("{} in Windows Settings", a.name), move |app: &mut App| app.windows_page(page)),
            ]))
        } else {
            row.fact(app, text)
        }
    })));
    parts.push(ui::note("Takes full effect the next time you sign in. Switch back to restore your settings."));
    parts.extend(ui::group("Automatic actions", data.choices.iter().map(|s| switch(app, s))));
    parts.extend(ui::group("Services", [
        ui::Row::new(SERVICE_GROUPS).detail(SERVICE_GROUPS_ABOUT)
            .switch(app, data.services_grouped, |app, on| app.change("service-groups", move || admin::SERVICE_GROUPS.write(on))),
    ]));
    let expanded = app.state.windows.details;
    let edge = data.edge.then(|| {
        // Edge opens no page of its settings for another program.
        ui::Row::new("Edge when it’s closed").detail("In Edge, open Settings, then System and performance: Startup boost and background apps.")
            .button(app, "Open Edge", |app| app.window.modal(|owner| ui::shell_open(owner, "msedge.exe", "")))
    });
    parts.extend(ui::group("More choices", edge.into_iter().chain([
        ui::Row::new("Store app permissions").detail("Choose Never in Windows to stop background work. Alerts may wait.")
            .button(app, if expanded { "Hide" } else { "Choose an app" }, |app| app.state.windows.details = !app.state.windows.details),
        ui::windows(app, "Search highlights", "Turn off daily highlights in Search. Web results depend on your region and policies.", "search-permissions"),
        ui::Row::new("Start, Search and Widgets").detail("Signing in without Explorer also gives up Win + Z and Store startup tasks.")
            .button(app, "Review in Studio", studio),
        ui::windows(app, "Tips and suggestions", "In Additional settings, turn off tips to stop advice from Windows.", "notifications"),
    ])));
    if expanded {
        parts.push(ui::note("Windows shows background permissions only for supported apps. Desktop apps may have their own controls."));
        if data.permissions.is_empty() {
            parts.push(ui::windows(app, "Installed apps", "Open an app’s advanced options in Windows.", "appsfeatures"));
        }
        parts.extend(ui::group("Store apps", data.permissions.iter().map(|p| {
            let target = format!("appsfeatures-app?{}", p.family);
            ui::Row::new(p.name.clone()).key(p.family.clone()).detail(p.cost.summary())
                .link(app, Icon::External, move |app| app.windows_page(&target))
        })));
    }
    parts
}

fn open_store(app: &mut App, target: String) {
    app.window.modal(move |owner| ui::shell_open(owner, &target, ""));
}

fn package_row(app: &App, item: &packages::Item) -> ui::V {
    let package = item.app;
    let mut details = Vec::new();
    if let Some(replacement) = package.replacement {
        details.push(format!("Glaze {replacement}"));
    }
    let row = ui::Row::new(package.name).key(package.family);
    let Some(full) = item.full.clone() else {
        let target = item.store.clone();
        let pending = item.pending;
        details.push("Not installed".into());
        return row.detail(details.join(" · ")).button(app, "Get it back", move |app| {
            let target = target.clone();
            if !pending {
                return open_store(app, target);
            }
            app.state.windows.busy = true;
            app.slow("reinstall", move || packages::restore(package), move |app, result| {
                app.state.windows.busy = false;
                if let Err(e) = result {
                    app.fail(&e);
                    open_store(app, target);
                }
                app.load();
            });
        });
    };
    details.push(item.file_bytes.map(size).unwrap_or_else(|| "Size unavailable".into()));
    details.push(if item.cost.processes > 0 { "Running" } else { "Not running" }.into());
    let row = row.detail(details.join(" · "));
    if item.protected {
        return row.fact(app, "Protected");
    }
    if item.needs_editor {
        return row.detail(format!("{} · Choose an editor for .txt first.", details.join(" · ")))
            .button(app, "Default apps", |app| app.windows_page("defaultapps"));
    }
    if item.cost.processes > 0 {
        return row.fact(app, "Close first");
    }
    row.button(app, "Remove", move |app| {
        let full = full.clone();
        app.confirm(&format!("Remove {}?", package.name), &package.warning(), "Remove", move |app| {
            let full = full.clone();
            app.state.windows.busy = true;
            app.slow("remove", move || packages::remove(package, full), |app, result| {
                app.state.windows.busy = false;
                if let Err(e) = result { app.fail(&e) }
                app.load();
            });
        });
    })
}

fn replacements(app: &App, data: &Inventory) -> Vec<ui::V> {
    let mut parts = vec![ui::note("For your account only. Sizes count app files, including files Windows may keep. Reinstalling an app won’t restore its data.")];
    let group = |replaced| data.apps.iter().filter(move |i| i.app.replacement.is_some() == replaced).map(|i| package_row(app, i));
    parts.extend(ui::group(REPLACED, group(true)));
    if data.apps.iter().any(|i| i.full.is_some() && i.needs_editor) {
        parts.extend(ui::group("", [ui::Row::new("Use Glaze Notes for text files")
            .detail("Turn on Notes in Studio, then choose it for .txt in Default apps. Press F5 here afterwards.")
            .button(app, "Offer Notes", studio)]));
    }
    parts.extend(ui::group("Other Windows apps", group(false)));
    parts
}

pub fn view(app: &App) -> Vec<ui::V> {
    let state = &app.state.windows;
    if state.busy {
        return vec![ui::waiting("Waiting for Windows…")];
    }
    let Some(data) = &state.inventory else {
        return if app.notice.is_some() {
            vec![ui::buttons([ui::button("Try again", |app| { app.notice = None; app.load(); })])]
        } else { vec![ui::waiting("Checking apps and memory…")] };
    };
    let tabs = Segmented::new("Windows apps", [BACKGROUND, REPLACED], usize::from(state.replaced))
        .key("windows-sections").on_change(|app: &mut App, at| app.state.windows.replaced = at == 1).build().w_full();
    let mut parts = vec![tabs];
    parts.extend(if state.replaced { replacements(app, data) } else { background(app, data) });
    parts
}
