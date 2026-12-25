//! What the person's own agents can read and change here (`glaze_agent`, `--agent`): the same
//! table of settings as the pages. What a wrong value could make hard to undo is not in it.
use crate::{
    find, lane, pages,
    setting::{self, Setting, Value},
};
use anyhow::{Context, Result, ensure};
use glaze_agent::{Answer, Call, SoFar};
use glaze_app::ask;
use glaze_tweaks::windows_apps as tweaks;
use pages::windows_apps::{self, packages};
use glaze_config::programs::Page;
use serde::Deserialize;
use serde_json::{Value as Json, json};

pub fn answer(call: &Call, so_far: SoFar) -> Result<Answer> {
    lane::com();
    match call.tool.as_str() {
        "windows_settings" => list(&call.read()?),
        "windows_setting_change" => change(call, so_far, &call.read()?),
        "windows_apps" => Ok(json!(windows_apps::read()?).into()),
        "windows_app_change" => app_change(call, so_far),
        "windows_network_usage" => Ok(pages::network::usage().into()),
        other => anyhow::bail!("Settings has no tool {other}."),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", tag = "action", deny_unknown_fields)]
enum Action {
    Stop { id: String },
    Undo { id: String },
    Safe,
    Remove { id: String },
    GetBack { id: String },
}

fn confirm(call: &Call, so_far: SoFar, title: String, items: Vec<(String, String, String)>, note: String, yes: &str) -> Result<()> {
    so_far(json!({"waiting_for": "the person to confirm in Glaze"}));
    let question = ask::Question { title, items, note, yes: yes.into(), why: None };
    // Settings runs in an MTA. The consent window needs its own OLE apartment.
    let who = call.who().to_owned();
    let reply = std::thread::Builder::new().name("settings-consent".into())
        .spawn(move || ask::ask(&who, question))?
        .join().map_err(|_| anyhow::anyhow!("The confirmation window closed."))??;
    ensure!(reply == ask::Reply::Yes, "No approval. Nothing changed. Do not ask again.");
    Ok(())
}

fn app_change(call: &Call, so_far: SoFar) -> Result<Answer> {
    let action = call.read::<Action>()?;
    let choice = |id: &str| tweaks::CHOICES.iter().find(|c| c.id == id).context("Use a choice id from windows_apps.");
    match action {
        Action::Undo { id } => Ok(json!({"restored": tweaks::undo(*choice(&id)?)?}).into()),
        Action::Stop { .. } | Action::Safe => {
            let preview = match action {
                Action::Stop { id } => vec![choice(&id)?.status()?],
                _ => windows_apps::safe(&tweaks::CHOICES.iter().map(|c| c.status()).collect::<Result<Vec<_>>>()?),
            };
            ensure!(!preview.is_empty() && preview.iter().all(|s| s.state == tweaks::State::Available), "Nothing to turn off.");
            let items = preview.iter().map(|s| (s.choice.label.into(), String::new(), "Off".into())).collect();
            confirm(call, so_far, "Turn off these Windows features?".into(), items, windows_apps::effects(&preview), "Turn off")?;
            tweaks::apply(&preview)?;
            Ok(json!({"stopped": preview.iter().map(|s| s.choice.id).collect::<Vec<_>>()}).into())
        }
        Action::Remove { id } => {
            let item = windows_apps::read()?.apps.into_iter().find(|a| a.app.family == id)
                .context("Use an app family from windows_apps.")?;
            let full = item.full.context("This app is not installed.")?;
            ensure!(!item.protected && item.cost.processes == 0, "This app is protected or running.");
            ensure!(!item.needs_editor, "Choose Glaze Notes or another editor for .txt first.");
            let row = (item.app.name.into(), "This account only".into(), item.file_bytes.map(glaze_app::files::size).unwrap_or_default());
            confirm(call, so_far, format!("Remove {}?", item.app.name), vec![row], item.app.warning(), "Remove")?;
            packages::remove(item.app, full)?;
            Ok(json!({"removed": id, "store": item.store}).into())
        }
        Action::GetBack { id } => {
            let app = packages::allowed(&id).context("Use an app family from windows_apps.")?;
            let store = format!("ms-windows-store://pdp/?PFN={}", app.family);
            match packages::restore(app) {
                Ok(restored) => Ok(json!({"restored": restored, "store": store}).into()),
                Err(error) => Ok(json!({"restored": false, "store": store, "reason": error.to_string()}).into()),
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Find {
    #[serde(default)]
    query: String,
}

fn line(page: Page, setting: &Setting, value: Value) -> Json {
    let mut line = json!({
        "id": setting.id,
        "name": setting.label,
        "page": pages::name(page),
        "value": setting.to_json(value),
    });
    if !setting.detail.is_empty() {
        line["about"] = setting.detail.into();
    }
    match setting.kind {
        setting::Kind::Choice(options, ..) => line["choices"] = json!(options),
        setting::Kind::Level(..) => line["choices"] = json!("0 to 100"),
        _ => {}
    }
    line
}

fn list(ask: &Find) -> Result<Answer> {
    // These snapshots can identify running apps and private networks. Request them explicitly.
    match ask.query.trim().to_ascii_lowercase().as_str() {
        "security" => return Ok(json!({"security": pages::security::read()}).into()),
        "vpn" => {
            let profiles = pages::vpn::read()?;
            let settings: Vec<_> = profiles.iter().map(pages::vpn::setting).collect();
            return Ok(json!({"settings":settings, "manage":"ms-settings:network-vpn"}).into());
        }
        "audio routes" => return Ok(pages::sound::agent_routes(None)?.into()),
        _ => {}
    }
    let mut found: Vec<_> = setting::all()
        .filter(|(page, setting)| find::matches(&ask.query, *page, setting.label, setting.words))
        .filter_map(|(page, setting)| Some(line(page, setting, setting.read()?)))
        .collect();
    // Devices come and go, so they are not in the table.
    let devices: [(Page, &str, fn() -> Result<Json>); 2] = [
        (Page::Bluetooth, "devices headphones speaker connect battery", || pages::bluetooth::agent(None)),
        (Page::Sound, "output microphone input default device speakers headphones", pages::sound::defaults),
    ];
    for (page, words, read) in devices {
        if !ask.query.trim().is_empty() && find::matches(&ask.query, page, "", words) {
            found.extend(read()?.as_array().into_iter().flatten().cloned());
        }
    }
    Ok(json!({"settings": found}).into())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    id: String,
    value: Json,
}

fn change(call: &Call, so_far: SoFar, ask: &Change) -> Result<Answer> {
    if ask.id.starts_with("vpn/") {
        let connect = ask.value.as_bool().context("Use true to connect or false to disconnect.")?;
        let profile = pages::vpn::read()?.into_iter().find(|p| p.id == ask.id).context("Refresh the VPN list first.")?;
        let before = profile.connected;
        if before != connect {
            let verb = if connect { "Connect" } else { "Disconnect" };
            let item = (profile.label(), String::new(), verb.to_owned());
            confirm(call, so_far, format!("{verb} this VPN?"), vec![item],
                "This can change how apps reach the network.".into(), verb)?;
            pages::vpn::change(&profile, connect, Default::default())?;
        }
        return Ok(json!({"id":ask.id, "before":before, "value":connect}).into());
    }
    if ask.id.starts_with("bluetooth/") {
        let on = ask.value.as_bool().context("Use true to connect or false to disconnect.")?;
        return Ok(pages::bluetooth::agent(Some((&ask.id, on)))?.into());
    }
    if ask.id.starts_with("audio/") {
        let device = ask.value.as_str().context("Choose a device id or Default.")?;
        if let Some(side) = pages::sound::side(&ask.id) {
            return Ok(pages::sound::set_default(side, device)?.into());
        }
        return Ok(pages::sound::agent_routes(Some((&ask.id, device)))?.into());
    }
    let (page, setting) = setting::all()
        .find(|(_, setting)| setting.id == ask.id)
        .with_context(|| format!("There is no setting {}. windows_settings lists them.", ask.id))?;
    let before = setting.read().with_context(|| format!("This PC has no “{}”.", setting.label))?;
    let new = setting.from_json(&ask.value)?;
    setting.write(new)?;
    let now = setting.read().unwrap_or(new);
    ensure!(now != before || now == new, "Windows kept “{}” as it was.", setting.label);
    let mut answer = line(page, setting, now);
    answer["before"] = setting.to_json(before);
    Ok(answer.into())
}
