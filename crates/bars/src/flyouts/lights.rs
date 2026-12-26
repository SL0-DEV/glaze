//! How bright each screen is, and changing it: a laptop's own through WMI
//! (`WmiMonitorBrightness`, `WmiMonitorBrightnessMethods.WmiSetBrightness`), the others over
//! their cable through DDC/CI (`GetMonitorBrightness`, `SetMonitorBrightness`), where every
//! question and every answer takes tens of milliseconds.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use windows::Win32::Devices::Display::{
    DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, PHYSICAL_MONITOR, SetMonitorBrightness,
};
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY,
    WBEM_GENERIC_FLAG_TYPE, WBEM_INFINITE, WbemLocator,
};
use windows::core::{BOOL, BSTR, PCWSTR, w};

/// So long after a look the screens aren't asked again before a change, so a drag moves as fast
/// as they take it.
const FRESH: Duration = Duration::from_secs(3);

/// A screen whose brightness can be changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Light {
    /// The monitor's device path, the same after a restart.
    pub id: String,
    /// Windows' name of the display it shows (`\\.\DISPLAY1`).
    pub device: String,
    pub name: String,
    /// 0–100.
    pub level: u32,
}

/// What one slider for all of them shows: the brightest one's level.
pub fn level(lights: &[Light]) -> Option<u32> {
    lights.iter().map(|light| light.level).max()
}

/// `lights` moved together: the brightest gets `level`, and each of the others keeps its share of
/// that. The shares outlast going all the way down, until one is changed by itself.
pub fn linked(lights: &[Light], level: u32) -> Vec<Light> {
    /// Each one's share, and the level it was last given here.
    static SHARES: Mutex<Vec<(String, u32, f64)>> = Mutex::new(Vec::new());
    let mut shares = SHARES.lock().unwrap_or_else(|held| held.into_inner());
    // A monitor may round what it is given.
    let stands = |light: &Light| shares.iter().any(|(id, at, _)| *id == light.id && at.abs_diff(light.level) <= 1);
    if shares.len() != lights.len() || !lights.iter().all(stands) {
        let top = self::level(lights).unwrap_or(0);
        let share = |own: u32| if top == 0 { 1.0 } else { f64::from(own) / f64::from(top) };
        *shares = lights.iter().map(|light| (light.id.clone(), light.level, share(light.level))).collect();
    }
    let level = level.min(100);
    lights
        .iter()
        .map(|light| {
            let mut light = light.clone();
            if let Some((_, at, share)) = shares.iter_mut().find(|(id, ..)| *id == light.id) {
                light.level = (f64::from(level) * *share).round() as u32;
                *at = light.level;
            }
            light
        })
        .collect()
}

/// How a screen is spoken to.
enum Reach {
    /// WMI, by the name it has there.
    Panel(String),
    /// Its cable: the display it shows, its place among the monitors that show that one, and the
    /// lowest and highest value it takes.
    Cable { shows: HMONITOR, place: usize, min: u32, max: u32 },
}

/// The screens as last seen, and the connection to ask them again. For a thread with COM.
pub struct Lights {
    wmi: Option<IWbemServices>,
    seen: Vec<(Light, Reach)>,
    at: Option<Instant>,
}

impl Lights {
    pub(super) fn new() -> Self {
        Self { wmi: connect(), seen: Vec::new(), at: None }
    }

    /// Asks every screen.
    pub fn read(&mut self) -> Vec<Light> {
        let displays = glaze_desktop::displays();
        let mut panels = self.panels();
        self.seen.clear();
        for (shows, device) in monitors() {
            let display = displays.iter().find(|display| display.device == device);
            let id = display.map_or_else(|| device.clone(), |display| display.path.clone());
            let name = display.and_then(|display| display.name.clone());
            let mut add = |id, level, reach| {
                let built_in = matches!(reach, Reach::Panel(_)) || display.is_some_and(|display| display.built_in);
                let name = name.clone().unwrap_or_else(|| if built_in { "Built-in screen" } else { "Screen" }.into());
                self.seen.push((Light { id, device: device.clone(), name, level }, reach));
            };
            if let Some(at) = panels.iter().position(|(own, _)| instance(&id).eq_ignore_ascii_case(own)) {
                let (own, level) = panels.swap_remove(at);
                add(id, level, Reach::Panel(own));
                continue;
            }
            for (place, monitor) in Physical::of(shows).0.iter().enumerate() {
                let (mut min, mut now, mut max) = (0, 0, 0);
                // SAFETY: a live handle, and out-pointers that outlive the call.
                let answered = unsafe { GetMonitorBrightness(monitor.hPhysicalMonitor, &mut min, &mut now, &mut max) };
                if answered != 0 && max > min {
                    let id = if place == 0 { id.clone() } else { format!("{id}#{place}") };
                    add(id, percent(min, now, max), Reach::Cable { shows, place, min, max });
                }
            }
        }
        number(self.seen.iter_mut().map(|(light, _)| &mut light.name));
        self.at = Some(Instant::now());
        self.seen.iter().map(|(light, _)| light.clone()).collect()
    }

    /// The screens as just seen, asked again only after a while.
    pub fn known(&mut self) -> Vec<Light> {
        if self.at.is_some_and(|at| at.elapsed() < FRESH) {
            return self.seen.iter().map(|(light, _)| light.clone()).collect();
        }
        self.read()
    }

    /// Gives each screen the level it has in `lights`; those that have it already are left alone.
    pub fn set(&mut self, lights: &[Light]) -> Result<(), String> {
        if self.known().is_empty() {
            return Err("No screen here lets its brightness be changed.".into());
        }
        let mut refused = None;
        for want in lights {
            let Some(at) = self.seen.iter().position(|(light, _)| light.id == want.id) else { continue };
            if self.seen[at].0.level == want.level {
                continue;
            }
            if self.write(&self.seen[at].1, want.level) {
                self.seen[at].0.level = want.level;
            } else {
                refused = Some(self.seen[at].0.name.clone());
            }
        }
        self.at = refused.is_none().then(Instant::now);
        refused.map_or(Ok(()), |name| Err(format!("{name} did not take the new brightness.")))
    }

    fn write(&self, reach: &Reach, level: u32) -> bool {
        match reach {
            Reach::Panel(own) => self.set_panel(own, level).is_some(),
            &Reach::Cable { shows, place, min, max } => {
                let value = min + ((max - min) * level.min(100) + 50) / 100;
                Physical::of(shows).0.get(place).is_some_and(|monitor| {
                    // SAFETY: a live handle, destroyed after the call.
                    unsafe { SetMonitorBrightness(monitor.hPhysicalMonitor, value) != 0 }
                })
            }
        }
    }

    /// The screens Windows itself can dim, by their name in WMI, and their level.
    fn panels(&self) -> Vec<(String, u32)> {
        let Some(wmi) = &self.wmi else { return Vec::new() };
        let query = "SELECT InstanceName, CurrentBrightness FROM WmiMonitorBrightness WHERE Active = TRUE";
        all(wmi, query)
            .iter()
            .filter_map(|panel| {
                let own = property(panel, w!("InstanceName"))?.to_string();
                Some((own, property(panel, w!("CurrentBrightness"))?.to_string().trim().parse().ok()?))
            })
            .collect()
    }

    /// `WmiMonitorBrightnessMethods.WmiSetBrightness(Timeout, Brightness)`.
    fn set_panel(&self, own: &str, level: u32) -> Option<()> {
        let wmi = self.wmi.as_ref()?;
        let methods = all(wmi, "SELECT * FROM WmiMonitorBrightnessMethods");
        let its = |panel: &&IWbemClassObject| {
            property(panel, w!("InstanceName")).is_some_and(|name| name.to_string() == own)
        };
        let path = BSTR::from(property(methods.iter().find(its)?, w!("__PATH"))?.to_string());
        let mut class = None;
        let mut inputs = None;
        // SAFETY: COM calls on live WMI objects; every out-pointer outlives its call.
        unsafe {
            let methods = BSTR::from("WmiMonitorBrightnessMethods");
            wmi.GetObject(&methods, WBEM_GENERIC_FLAG_TYPE(0), None, Some(&mut class), None).ok()?;
            class?.GetMethod(w!("WmiSetBrightness"), 0, &mut inputs, std::ptr::null_mut()).ok()?;
            let inputs = inputs?.SpawnInstance(0).ok()?;
            inputs.Put(w!("Timeout"), 0, &VARIANT::from(0i32), 0).ok()?;
            inputs.Put(w!("Brightness"), 0, &VARIANT::from(level as i32), 0).ok()?;
            let method = BSTR::from("WmiSetBrightness");
            wmi.ExecMethod(&path, &method, WBEM_GENERIC_FLAG_TYPE(0), None, &inputs, None, None).ok()
        }
    }
}

/// Screens with the same name get a number.
fn number<'a>(names: impl Iterator<Item = &'a mut String>) {
    let names: Vec<_> = names.collect();
    let plain: Vec<_> = names.iter().map(|name| (*name).clone()).collect();
    for (at, name) in names.into_iter().enumerate() {
        let same = |among: &[String]| among.iter().filter(|other| *other == name).count();
        if same(&plain) > 1 {
            *name = format!("{name} {}", same(&plain[..=at]));
        }
    }
}

/// A monitor's name in WMI (`DISPLAY\LEN40BA\5&1c...`, there with `_0` after it) from its device
/// path (`\\?\DISPLAY#LEN40BA#5&1c...#{...}`).
fn instance(path: &str) -> String {
    let own = path.strip_prefix(r"\\?\").unwrap_or(path);
    let own = own.split_once("#{").map_or(own, |(own, _)| own);
    format!("{}_0", own.replace('#', r"\"))
}

/// The displays, with Windows' names for them.
fn monitors() -> Vec<(HMONITOR, String)> {
    unsafe extern "system" fn collect(monitor: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
        let mut info = MONITORINFOEXW {
            monitorInfo: MONITORINFO { cbSize: size_of::<MONITORINFOEXW>() as u32, ..Default::default() },
            ..Default::default()
        };
        // SAFETY: `info` says its size, and `out` is the Vec passed below, alive for the call.
        unsafe {
            if GetMonitorInfoW(monitor, (&raw mut info).cast()).as_bool() {
                let device = &info.szDevice;
                let len = device.iter().position(|&c| c == 0).unwrap_or(device.len());
                (*(out.0 as *mut Vec<(HMONITOR, String)>)).push((monitor, String::from_utf16_lossy(&device[..len])));
            }
        }
        true.into()
    }
    let mut out = Vec::new();
    // SAFETY: the callback only runs during the call.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(collect), LPARAM(&raw mut out as isize)) };
    out
}

/// The monitors that show one display (several when it is mirrored), let go with it.
struct Physical(Vec<PHYSICAL_MONITOR>);

impl Physical {
    fn of(shows: HMONITOR) -> Self {
        let mut count = 0;
        // SAFETY: the buffer has the length Windows just said.
        unsafe {
            if GetNumberOfPhysicalMonitorsFromHMONITOR(shows, &mut count).is_err() || count == 0 {
                return Self(Vec::new());
            }
            let mut all = vec![PHYSICAL_MONITOR::default(); count as usize];
            if GetPhysicalMonitorsFromHMONITOR(shows, &mut all).is_err() {
                return Self(Vec::new());
            }
            Self(all)
        }
    }
}

impl Drop for Physical {
    fn drop(&mut self) {
        if !self.0.is_empty() {
            // SAFETY: the handles are this one's own and not used after.
            let _ = unsafe { DestroyPhysicalMonitors(&self.0) };
        }
    }
}

fn connect() -> Option<IWbemServices> {
    // SAFETY: plain COM creation and a local connection.
    unsafe {
        let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
        let none = BSTR::new();
        locator.ConnectServer(&BSTR::from(r"root\WMI"), &none, &none, &none, 0, &none, None).ok()
    }
}

/// What a WQL query returns; nothing where WMI doesn't know its class.
fn all(wmi: &IWbemServices, query: &str) -> Vec<IWbemClassObject> {
    let mut out = Vec::new();
    // SAFETY: COM calls on live WMI objects; the out-pointers outlive each call.
    unsafe {
        let flags = WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY;
        let Ok(results) = wmi.ExecQuery(&BSTR::from("WQL"), &BSTR::from(query), flags, None) else { return out };
        loop {
            let (mut next, mut returned) = ([None], 0);
            if results.Next(WBEM_INFINITE, &mut next, &mut returned).is_err() || returned == 0 {
                return out;
            }
            out.extend(next[0].take());
        }
    }
}

fn property(object: &IWbemClassObject, name: PCWSTR) -> Option<VARIANT> {
    let mut value = VARIANT::default();
    // SAFETY: a COM call on a live object; `value` outlives it.
    unsafe { object.Get(name, 0, &mut value, None, None) }.ok()?;
    Some(value)
}

/// A DDC/CI value as a percent of its range.
fn percent(min: u32, now: u32, max: u32) -> u32 {
    if max <= min {
        return 0;
    }
    ((now.clamp(min, max) - min) * 100 + (max - min) / 2) / (max - min)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lights(levels: [u32; 2]) -> Vec<Light> {
        let one = |(at, level)| Light { id: format!("{at}"), device: String::new(), name: String::new(), level };
        (0..).zip(levels).map(one).collect()
    }

    fn levels(lights: &[Light]) -> [u32; 2] {
        [lights[0].level, lights[1].level]
    }

    #[test]
    fn screens_move_together_and_keep_their_difference() {
        let mut now = linked(&lights([80, 40]), 60);
        assert_eq!((levels(&now), level(&now)), ([60, 30], Some(60)));
        for to in [31, 7, 0] {
            now = linked(&now, to);
        }
        assert_eq!(levels(&now), [0, 0]);
        assert_eq!(levels(&linked(&now, 80)), [80, 40], "after going all the way down");
        assert_eq!(levels(&linked(&lights([50, 50]), 70)), [70, 70], "one was changed by itself");
        assert_eq!(levels(&linked(&lights([0, 0]), 30)), [30, 30]);
        assert_eq!(level(&[]), None);
    }

    #[test]
    fn values_of_a_monitor_become_percents() {
        assert_eq!(percent(0, 50, 100), 50);
        assert_eq!(percent(0, 128, 255), 50);
        assert_eq!(percent(10, 10, 20), 0);
        assert_eq!(percent(10, 25, 20), 100, "clamped");
        assert_eq!(percent(5, 5, 5), 0, "no range");
    }

    #[test]
    fn a_monitor_is_found_again_in_wmi_and_twins_are_numbered() {
        let path = r"\\?\DISPLAY#LEN40BA#5&1c2b&0&UID4353#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
        assert_eq!(instance(path), r"DISPLAY\LEN40BA\5&1c2b&0&UID4353_0");
        let mut names = ["DELL", "LG", "DELL", "DELL"].map(String::from);
        number(names.iter_mut());
        assert_eq!(names, ["DELL 1", "LG", "DELL 2", "DELL 3"]);
    }

    /// Only asks the screens of this PC.
    #[test]
    #[ignore = "needs a screen that answers"]
    fn the_screens_here_answer() {
        let mut lane = super::super::quick::QuickLane::new();
        let start = Instant::now();
        println!("{:#?} in {:?}", lane.lights.read(), start.elapsed());
    }
}
