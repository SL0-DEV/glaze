//! Paired Bluetooth devices for the shell's Bluetooth panel and Settings: what they are, whether
//! they are connected, how much battery they report, and connecting headphones and speakers.
//!
//! Windows lets a program connect only what plays or records sound: their driver takes
//! `KSPROPSETID_BtAudio` requests, which is what Windows' own list sends. A mouse or keyboard
//! connects by itself as soon as it is switched on.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use glaze_ui::icons::Icon;
use windows::Devices::Enumeration::{DeviceInformation, DeviceInformationKind};
use windows::Foundation::IPropertyValue;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GETIDLIST_FILTER_ENUMERATOR, CM_GETIDLIST_FILTER_PRESENT, CM_Get_DevNode_PropertyW, CM_Get_Device_ID_List_SizeW,
    CM_Get_Device_ID_ListW, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_SUCCESS,
};
use windows::Win32::Devices::Properties::{DEVPROP_TYPE_BYTE, DEVPROP_TYPE_GUID, DEVPROPTYPE};
use windows::Win32::Foundation::{DEVPROPKEY, PROPERTYKEY};
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, DEVICE_STATE_UNPLUGGED, IDeviceTopology, IMMDevice, IMMDeviceEnumerator, IPart,
    MMDeviceEnumerator, eAll,
};
use windows::Win32::Media::KernelStreaming::{
    IKsControl, KSIDENTIFIER, KSIDENTIFIER_0, KSIDENTIFIER_0_0, KSPROPERTY_ONESHOT_DISCONNECT,
    KSPROPERTY_ONESHOT_RECONNECT, KSPROPERTY_TYPE_GET, KSPROPSETID_BtAudio,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, STGM_READ,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToGUID;
use windows::core::{GUID, HSTRING, Interface, PCWSTR, w};

/// Classic Bluetooth and Low Energy, by the names Windows gives the two protocols.
pub const PROTOCOLS: [&str; 2] =
    ["{e0cbf06c-cd8b-4647-bb8a-263b43f0f974}", "{bb7bb05e-5972-42b5-94fc-76eaa7084d49}"];
const CONNECTED: &str = "System.Devices.Aep.IsConnected";
const CATEGORY: &str = "System.Devices.Aep.Category";
const CONTAINER: &str = "System.Devices.Aep.ContainerId";

/// `PKEY_Device_ContainerId`: the same for every part of one physical device.
const ENDPOINT_CONTAINER: PROPERTYKEY = PROPERTYKEY { fmtid: CONTAINER_SET, pid: 2 };
const NODE_CONTAINER: DEVPROPKEY = DEVPROPKEY { fmtid: CONTAINER_SET, pid: 2 };
const CONTAINER_SET: GUID = GUID::from_u128(0x8c7ed206_3f8a_4827_b3ab_ae9e1faefc6c);
/// `DEVPKEY_Bluetooth_Battery`, 0–100.
const BATTERY: DEVPROPKEY = DEVPROPKEY { fmtid: GUID::from_u128(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5), pid: 2 };

/// How long a device gets to connect.
pub const PATIENCE: Duration = Duration::from_secs(12);

#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    /// The association endpoint's id, for pairing and removing.
    pub id: String,
    pub name: String,
    pub icon: Icon,
    pub connected: bool,
    /// 0–100, while it is connected and says so.
    pub battery: Option<u8>,
    /// Its audio driver takes a request to connect or disconnect ([`connect`]).
    pub sound: bool,
    pub container: Option<GUID>,
}

fn icon(category: &str) -> Icon {
    let has = |words: &[&str]| words.iter().any(|word| category.contains(word));
    if has(&["Headset", "Headphone", "Audio.Head"]) {
        Icon::Headphones
    } else if has(&["Audio", "Speaker"]) {
        Icon::Speaker
    } else if has(&["Keyboard"]) {
        Icon::Keyboard
    } else if has(&["Mouse", "Pointer"]) {
        Icon::Pointer
    } else if has(&["Computer"]) {
        Icon::Desktop
    } else if has(&["Imaging", "Camera"]) {
        Icon::Camera
    } else {
        Icon::Bluetooth
    }
}

/// The device behind an answer of Windows' device list, without its battery and sound driver.
pub fn device(info: &DeviceInformation) -> Option<Device> {
    let name = info.Name().ok()?.to_string();
    let property = |name: &str| {
        info.Properties().ok()?.Lookup(&HSTRING::from(name)).ok()?.cast::<IPropertyValue>().ok()
    };
    let category = property(CATEGORY)
        .and_then(|value| {
            let mut names = windows::core::Array::new();
            value.GetStringArray(&mut names).ok()?;
            Some(names.iter().map(ToString::to_string).collect::<Vec<_>>().join(" "))
        })
        .unwrap_or_default();
    (!name.is_empty()).then(|| Device {
        id: info.Id().map(|id| id.to_string()).unwrap_or_default(),
        connected: property(CONNECTED).and_then(|value| value.GetBoolean().ok()).unwrap_or(false),
        container: property(CONTAINER).and_then(|value| value.GetGuid().ok()),
        icon: icon(&category),
        battery: None,
        sound: false,
        name,
    })
}

/// What [`device`] needs to know of each device.
pub fn properties() -> windows_collections::IIterable<HSTRING> {
    windows_collections::IIterable::from([CONNECTED, CATEGORY, CONTAINER].map(HSTRING::from).to_vec())
}

/// Every paired device, the connected ones first.
pub fn paired() -> windows::core::Result<Vec<Device>> {
    let kinds = PROTOCOLS.map(|id| format!("System.Devices.Aep.ProtocolId:=\"{id}\"")).join(" OR ");
    let flag = |name: &str, on: bool| format!("System.Devices.Aep.{name}:=System.StructuredQueryType.Boolean#{on}");
    // Known devices need no search with the radio, which takes half a minute.
    let query =
        format!("({kinds}) AND ({} OR {})", flag("IsPaired", true), flag("Bluetooth.IssueInquiry", false));
    let found = DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(
        &HSTRING::from(query),
        &properties(),
        DeviceInformationKind::AssociationEndpoint,
    )?
    .join()?;
    let mut devices: Vec<_> = found
        .into_iter()
        .filter(|info| info.Pairing().and_then(|pairing| pairing.IsPaired()).unwrap_or(false))
        .filter_map(|info| device(&info))
        .collect();
    let batteries = batteries();
    let sound: Vec<GUID> = endpoints().into_iter().map(|(container, _)| container).collect();
    for device in &mut devices {
        let Some(container) = device.container else { continue };
        device.battery = batteries.get(&container).copied().filter(|_| device.connected);
        device.sound = sound.contains(&container);
    }
    devices.sort_by_key(|device| (device.name.to_lowercase(), !device.connected));
    // A device of both kinds answers twice.
    devices.dedup_by(|a, b| a.name == b.name);
    devices.sort_by_key(|device| !device.connected);
    Ok(devices)
}

/// Asks the headphones or speakers in `container` to connect, or lets them go. Windows answers
/// before it is done: [`paired`] tells when they are there.
pub fn connect(container: GUID, on: bool) -> Result<(), String> {
    let request = if on { KSPROPERTY_ONESHOT_RECONNECT } else { KSPROPERTY_ONESHOT_DISCONNECT };
    let property = KSIDENTIFIER {
        Anonymous: KSIDENTIFIER_0 {
            Anonymous: KSIDENTIFIER_0_0 {
                Set: KSPROPSETID_BtAudio,
                Id: request.0 as u32,
                Flags: KSPROPERTY_TYPE_GET,
            },
        },
    };
    // Music and calls are two profiles, each with a driver of its own.
    let answers: Vec<_> = endpoints()
        .into_iter()
        .filter(|(own, _)| *own == container)
        .map(|(_, control)| {
            let mut read = 0;
            // SAFETY: a live control, and a property that carries no data.
            unsafe {
                control.KsProperty(&property, size_of::<KSIDENTIFIER>() as u32, std::ptr::null_mut(), 0, &mut read)
            }
        })
        .collect();
    match answers.iter().find_map(|answer| answer.as_ref().err()) {
        None if answers.is_empty() => Err("Windows has no sound driver for this device".into()),
        // One profile that is already as asked refuses, while the other obeys.
        Some(error) if answers.iter().all(Result::is_err) => Err(error.message()),
        _ => Ok(()),
    }
}

/// [`connect`], and waits until the device is there or gone. For a thread that may wait.
pub fn connect_and_wait(device: &Device, on: bool) -> Result<(), String> {
    let container = device.container.filter(|_| device.sound).ok_or("This device connects by itself when it is switched on")?;
    connect(container, on)?;
    let until = Instant::now() + PATIENCE;
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(500));
        let now = paired().map_err(|e| e.message())?;
        if now.iter().any(|own| own.id == device.id && own.connected == on) {
            return Ok(());
        }
    }
    Err(match on {
        true => format!("{} didn't answer. Is it switched on and near?", device.name),
        false => format!("{} stayed connected", device.name),
    })
}

/// The drivers of Bluetooth sound devices, by the device each belongs to.
fn endpoints() -> Vec<(GUID, IKsControl)> {
    // SAFETY: COM for this thread (kept for its life), then calls on live objects.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(all) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else {
            return Vec::new();
        };
        // What is not connected counts as unplugged.
        let states = windows::Win32::Media::Audio::DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_UNPLUGGED.0);
        let Ok(found) = all.EnumAudioEndpoints(eAll, states) else { return Vec::new() };
        (0..found.GetCount().unwrap_or(0)).filter_map(|at| driver(&all, &found.Item(at).ok()?)).collect()
    }
}

/// The Bluetooth driver behind an endpoint, or `None` for any other.
fn driver(all: &IMMDeviceEnumerator, endpoint: &IMMDevice) -> Option<(GUID, IKsControl)> {
    // SAFETY: calls on live objects; the id string is freed after its last use.
    unsafe {
        let topology: IDeviceTopology = endpoint.Activate(CLSCTX_ALL, None).ok()?;
        let part: IPart = topology.GetConnector(0).ok()?.GetConnectedTo().ok()?.cast().ok()?;
        let id = part.GetTopologyObject().ok()?.GetDeviceId().ok()?;
        let bluetooth = id.to_string().is_ok_and(|id| id.to_ascii_lowercase().starts_with(r"{2}.\\?\bth"));
        let control = bluetooth.then(|| all.GetDevice(PCWSTR(id.0)).ok()?.Activate(CLSCTX_ALL, None).ok()).flatten();
        CoTaskMemFree(Some(id.0.cast()));
        let container = endpoint.OpenPropertyStore(STGM_READ).ok()?.GetValue(&ENDPOINT_CONTAINER).ok()?;
        Some((PropVariantToGUID(&container).ok()?, control?))
    }
}

/// What each connected device's driver last heard of its battery.
pub fn batteries() -> HashMap<GUID, u8> {
    [w!("BTHENUM"), w!("BTHLE"), w!("BTHLEDEVICE"), w!("BTHHFENUM")]
        .into_iter()
        .flat_map(nodes)
        .filter_map(|node| {
            let level: u8 = property(node, &BATTERY, DEVPROP_TYPE_BYTE)?;
            let container: GUID = property(node, &NODE_CONTAINER, DEVPROP_TYPE_GUID)?;
            (level <= 100).then_some((container, level))
        })
        .collect()
}

/// The present device nodes one bus driver made.
fn nodes(bus: PCWSTR) -> Vec<u32> {
    let flags = CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT;
    let mut length = 0;
    // SAFETY: a valid name, and out-parameters that outlive the calls.
    let ids = unsafe {
        if CM_Get_Device_ID_List_SizeW(&mut length, bus, flags) != CR_SUCCESS {
            return Vec::new();
        }
        let mut ids = vec![0; length as usize];
        if CM_Get_Device_ID_ListW(bus, &mut ids, flags) != CR_SUCCESS {
            return Vec::new();
        }
        ids
    };
    ids.split(|&c| c == 0)
        .filter(|id| !id.is_empty())
        .filter_map(|id| {
            let mut node = 0;
            let id = HSTRING::from_wide(id);
            // SAFETY: as above.
            let found = unsafe { CM_Locate_DevNodeW(&mut node, &id, CM_LOCATE_DEVNODE_NORMAL) };
            (found == CR_SUCCESS).then_some(node)
        })
        .collect()
}

/// A property of the node, if it has it as `kind`, which must be how Windows calls a `T`.
fn property<T: Copy + Default>(node: u32, key: &DEVPROPKEY, kind: DEVPROPTYPE) -> Option<T> {
    let (mut value, mut length, mut found) = (T::default(), size_of::<T>() as u32, DEVPROPTYPE::default());
    // SAFETY: the buffer has the length given; all outlive the call.
    let read =
        unsafe { CM_Get_DevNode_PropertyW(node, key, &mut found, Some((&raw mut value).cast()), &mut length, 0) };
    (read == CR_SUCCESS && found == kind && length as usize == size_of::<T>()).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_category_gives_the_icon() {
        assert_eq!(icon("Audio.Headphone Multimedia"), Icon::Headphones);
        assert_eq!(icon("Audio.Speaker"), Icon::Speaker);
        assert_eq!(icon("Input.Mouse"), Icon::Pointer);
        assert_eq!(icon(""), Icon::Bluetooth);
    }

    /// Reads this PC's devices (changes nothing): `-- --ignored --nocapture`.
    #[test]
    #[ignore = "reads this PC's own devices"]
    fn lists_what_is_paired_here() {
        let started = std::time::Instant::now();
        let devices = paired().unwrap();
        eprintln!("{} devices in {:?}", devices.len(), started.elapsed());
        assert!(started.elapsed() < Duration::from_secs(5));
        for device in devices {
            eprintln!("{:?} connected {} battery {:?} sound {}", device.icon, device.connected, device.battery, device.sound);
        }
    }
}
