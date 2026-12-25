//! Bluetooth: what is paired, and pairing something new.
use crate::{
    app::{App, Message},
    pages::Page,
    ui,
};
use anyhow::{Context, Error, Result, bail, ensure};
use glaze_app::{Handle, glaze_ui::icons::Icon, kit::AlertDialog};
use glaze_bars::flyouts::{
    bluetooth::{self as devices, Device, PROTOCOLS},
    controls,
    quick::{QuickLane, RadioKind},
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
    },
    time::Duration,
};
use windows::{
    Devices::Enumeration::*,
    Foundation::TypedEventHandler,
    core::HSTRING,
};

/// How long a look around lasts, as Windows' own does.
const LOOK: Duration = Duration::from_secs(30);

/// A code to compare or type, and where the answer goes.
pub struct Code {
    device: String,
    code: String,
    /// Shown for the person to type on the device, with nothing to answer here.
    shown_only: bool,
    answer: Sender<bool>,
}

#[derive(Default)]
pub struct State {
    paired: Option<Vec<Device>>,
    near: Vec<Device>,
    /// Set to end the look around.
    looking: Option<Arc<AtomicBool>>,
    pairing: Option<String>,
    /// The device that is connecting or going.
    changing: Option<String>,
    pub code: Option<Code>,
}

/// What Windows is asked for: devices of either kind that aren't paired.
fn query() -> HSTRING {
    let kinds = PROTOCOLS.map(|id| format!("System.Devices.Aep.ProtocolId:=\"{id}\"")).join(" OR ");
    HSTRING::from(format!("({kinds}) AND System.Devices.Aep.IsPaired:=System.StructuredQueryType.Boolean#False"))
}

fn paired() -> Vec<Device> {
    devices::paired().inspect_err(|e| log::warn!("listing Bluetooth devices: {e}")).unwrap_or_default()
}

/// The paired devices as the person's own agents see them, or with `change` (an id and whether
/// to connect) what became of one.
pub fn agent(change: Option<(&str, bool)>) -> Result<Value> {
    let all = devices::paired()?;
    let Some((id, on)) = change else {
        let settings: Vec<_> = all
            .iter()
            .map(|own| {
                json!({"id":format!("bluetooth/{}", own.id), "name":own.name, "page":"Bluetooth", "value":own.connected,
                    "battery":own.battery, "choices":if own.sound { vec![true, false] } else { vec![] }})
            })
            .collect();
        return Ok(json!(settings));
    };
    let own = all.iter().find(|own| id.strip_prefix("bluetooth/") == Some(&own.id)).context("Refresh the Bluetooth devices first.")?;
    ensure!(own.sound, "This device connects by itself when it is switched on.");
    if own.connected != on {
        devices::connect_and_wait(own, on).map_err(Error::msg)?;
    }
    Ok(json!({"id":id, "before":own.connected, "value":on}))
}

fn connect(app: &mut App, device: &Device) {
    let (device, on) = (device.clone(), !device.connected);
    app.state.bluetooth.changing = Some(device.id.clone());
    app.notice = None;
    app.slow("bluetooth-connect", move || devices::connect_and_wait(&device, on), |app, done| {
        app.state.bluetooth.changing = None;
        if let Err(error) = done {
            app.fail(&Error::msg(error));
        }
        if app.page == Page::Bluetooth {
            app.load();
        }
    });
}

pub fn load(app: &mut App) {
    app.read("bluetooth", paired, |app, found| app.state.bluetooth.paired = Some(found));
    app.read("controls", controls::read, |app, now| app.state.controls = Some(now));
}

/// Watches for devices that want to pair, and shows each as it answers.
fn look(handle: &Handle<Message>, stop: &AtomicBool) -> Result<()> {
    let watcher = DeviceInformation::CreateWatcherWithKindAqsFilterAndAdditionalProperties(
        &query(),
        &devices::properties(),
        DeviceInformationKind::AssociationEndpoint,
    )?;
    let tell = handle.clone();
    watcher.Added(&TypedEventHandler::new(move |_, info: windows::core::Ref<DeviceInformation>| {
        if let Some(new) = info.as_ref().and_then(devices::device) {
            tell.send(Box::new(move |app| {
                let near = &mut app.state.bluetooth.near;
                if !near.iter().any(|own| own.id == new.id || own.name == new.name) {
                    near.push(new);
                }
            }));
        }
        Ok(())
    }))?;
    let gone = handle.clone();
    watcher.Removed(&TypedEventHandler::new(move |_, info: windows::core::Ref<DeviceInformationUpdate>| {
        if let Some(id) = info.as_ref().and_then(|info| info.Id().ok()) {
            gone.send(Box::new(move |app| app.state.bluetooth.near.retain(|own| id != own.id.as_str())));
        }
        Ok(())
    }))?;
    // Without a listener for updates the watcher never says a device is gone.
    watcher.Updated(&TypedEventHandler::new(|_, _| Ok(())))?;
    watcher.Start()?;
    let mut left = LOOK;
    while !stop.load(Ordering::Relaxed) && !left.is_zero() {
        std::thread::sleep(Duration::from_millis(200));
        left = left.saturating_sub(Duration::from_millis(200));
    }
    watcher.Stop()?;
    Ok(())
}

fn start_looking(app: &mut App) {
    let stop = Arc::new(AtomicBool::new(false));
    app.state.bluetooth.near.clear();
    app.state.bluetooth.looking = Some(stop.clone());
    let handle = app.handle.clone();
    app.slow("bluetooth-look", move || look(&handle, &stop), |app, done| {
        app.state.bluetooth.looking = None;
        if let Err(error) = done {
            app.fail(&error);
        }
    });
}

/// Ends the look around, when the person leaves or has found their device.
pub fn stop(app: &mut App) {
    if let Some(stop) = &app.state.bluetooth.looking {
        stop.store(true, Ordering::Relaxed);
    }
}

fn pair(handle: &Handle<Message>, id: &str, name: &str) -> Result<()> {
    let info = DeviceInformation::CreateFromIdAsync(&HSTRING::from(id))?.join().context("The device is not near any more")?;
    let custom = info.Pairing()?.Custom()?;
    let (ask, name) = (handle.clone(), name.to_owned());
    custom.PairingRequested(&TypedEventHandler::new(
        move |_, args: windows::core::Ref<DevicePairingRequestedEventArgs>| {
            let args = args.ok()?;
            let kind = args.PairingKind()?;
            if kind == DevicePairingKinds::ConfirmOnly {
                return args.Accept();
            }
            let (answer, told) = mpsc::channel();
            let shown_only = kind == DevicePairingKinds::DisplayPin;
            let code = Code { device: name.clone(), code: args.Pin()?.to_string(), shown_only, answer };
            ask.send(Box::new(move |app| app.state.bluetooth.code = Some(code)));
            // Windows waits for this handler, and gives up by itself after a while.
            if shown_only || told.recv_timeout(Duration::from_secs(45)).unwrap_or(false) {
                args.Accept()?;
            }
            Ok(())
        },
    ))?;
    let kinds = DevicePairingKinds::ConfirmOnly | DevicePairingKinds::ConfirmPinMatch | DevicePairingKinds::DisplayPin;
    let result = custom.PairAsync(kinds)?.join()?.Status()?;
    match result {
        DevicePairingResultStatus::Paired | DevicePairingResultStatus::AlreadyPaired => Ok(()),
        DevicePairingResultStatus::RejectedByHandler | DevicePairingResultStatus::PairingCanceled => Ok(()),
        DevicePairingResultStatus::AuthenticationTimeout | DevicePairingResultStatus::ConnectionRejected => {
            bail!("The device did not agree. Put it in pairing mode and try again.")
        }
        DevicePairingResultStatus::NotReadyToPair => bail!("The device is not ready. Put it in pairing mode and try again."),
        other => bail!("The device could not be paired (Windows says {}).", other.0),
    }
}

fn start_pairing(app: &mut App, device: &Device) {
    stop(app);
    let (id, name, handle) = (device.id.clone(), device.name.clone(), app.handle.clone());
    app.state.bluetooth.pairing = Some(id.clone());
    app.notice = None;
    app.slow("bluetooth-pair", move || pair(&handle, &id, &name), |app, done| {
        let state = &mut app.state.bluetooth;
        (state.pairing, state.code) = (None, None);
        match done {
            Ok(()) => state.near.clear(),
            Err(error) => app.fail(&error),
        }
        if app.page == Page::Bluetooth {
            app.load();
        }
    });
}

fn unpair(id: &str) -> Result<()> {
    let info = DeviceInformation::CreateFromIdAsync(&HSTRING::from(id))?.join()?;
    let status = info.Pairing()?.UnpairAsync()?.join()?.Status()?;
    match status {
        DeviceUnpairingResultStatus::Unpaired | DeviceUnpairingResultStatus::AlreadyUnpaired => Ok(()),
        DeviceUnpairingResultStatus::AccessDenied => bail!("Windows did not let the device go. Try it as an administrator."),
        _ => bail!("Windows could not remove the device."),
    }
}

/// The code to compare, over the page.
pub fn dialog(app: &App) -> Option<ui::Dialog> {
    let Code { device, code, shown_only, answer } = app.state.bluetooth.code.as_ref()?;
    let reply = |yes: bool| {
        let answer = answer.clone();
        move |app: &mut App| {
            let _ = answer.send(yes);
            app.state.bluetooth.code = None;
        }
    };
    let (title, body) = if *shown_only {
        (format!("Type {code} on {device}"), "Then press Enter there.")
    } else {
        (format!("Does {device} show {code}?"), "Pair only when both show the same.")
    };
    let dialog = AlertDialog::new(title, body, reply(*shown_only));
    Some(dialog.confirm(if *shown_only { "Done" } else { "Yes, pair" }, reply(true)).build())
}

pub fn view(app: &App) -> Vec<ui::V> {
    let state = &app.state.bluetooth;
    let radio = app.state.controls.as_ref().map(|now| now.radios.iter().find(|radio| radio.kind == RadioKind::Bluetooth));
    let on = match radio {
        None => return vec![ui::waiting("Looking for Bluetooth…")],
        Some(None) => return vec![ui::waiting("This PC has no Bluetooth")],
        Some(Some(radio)) => radio.on,
    };
    let switch = ui::Row::new("Bluetooth").icon(Icon::Bluetooth).switch(app, on, |app, on| {
        for radio in app.state.controls.iter_mut().flat_map(|now| &mut now.radios) {
            if radio.kind == RadioKind::Bluetooth {
                radio.on = on;
            }
        }
        app.change("bluetooth", move || QuickLane::new().set_radio(RadioKind::Bluetooth, on).map_err(Error::msg));
    });
    let mut parts = Vec::from_iter(ui::group("", [switch]));
    if !on {
        return parts;
    }
    parts.extend(ui::group(
        "Your devices",
        state.paired.iter().flatten().map(|own| {
            let (id, name, device) = (own.id.clone(), own.name.clone(), own.clone());
            let changing = state.changing.as_ref() == Some(&own.id);
            let detail = match own.battery {
                _ if changing && own.connected => "Disconnecting…".into(),
                _ if changing => "Connecting…".into(),
                Some(battery) => format!("Connected · {battery}% battery"),
                None if own.connected => "Connected".into(),
                None => "Not connected".to_owned(),
            };
            let remove = ui::button("Remove", move |app| {
                let id = id.clone();
                app.confirm(&format!("Remove {name}?"), "Using it again needs pairing it again.", "Remove", move |app| {
                    let id = id.clone();
                    app.change("unpair", move || unpair(&id));
                });
            })
            .key(format!("remove/{}", own.id));
            let connect = (own.sound && !changing).then(|| {
                ui::button(if own.connected { "Disconnect" } else { "Connect" }, move |app| connect(app, &device))
                    .key(format!("connect/{}", own.id))
            });
            ui::Row::new(own.name.clone())
                .key(format!("paired/{}", own.id))
                .detail(detail)
                .icon(own.icon.clone())
                .end(app, ui::buttons(connect.into_iter().chain([remove])))
        }),
    ));
    let looking = state.looking.is_some();
    let add = ui::Row::new("Add a device")
        .detail(if looking { "Looking around. Put the device in pairing mode." } else { "Headphones, a controller, a phone…" })
        .icon(Icon::Add);
    let add = if looking { add.button(app, "Stop", stop) } else { add.button(app, "Look for devices", start_looking) };
    let mut new = vec![add];
    new.extend(state.near.iter().map(|own| {
        let row = ui::Row::new(own.name.clone()).key(format!("near/{}", own.id)).icon(own.icon.clone());
        if state.pairing.as_ref() == Some(&own.id) {
            return row.fact(app, "Pairing…");
        }
        let device = own.clone();
        row.button(app, "Pair", move |app| start_pairing(app, &device))
    }));
    parts.extend(ui::group("", new));
    parts.extend(ui::group("More", [
        ui::Row::new("Send or receive files").detail("Use Bluetooth File Transfer")
            .link(app, Icon::External, |app| {
                if let Some(root) = std::env::var_os("SystemRoot") {
                    let tool = std::path::PathBuf::from(root).join("System32").join("fsquirt.exe");
                    app.window.modal(move |owner| ui::shell_open(owner, &tool.to_string_lossy(), ""));
                }
            }),
        ui::windows(app, "Printers, cameras and other devices", "", "connecteddevices"),
    ]));
    parts
}
