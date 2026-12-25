//! Memory that no program's row shows: what Windows and its drivers keep in the kernel, by the
//! four letters each part marks its own with, and the leaks behind the largest amounts. All of it
//! is read without administrator rights, and only when What's slow or an agent asks.

use anyhow::{Result, ensure};
use glaze_app::files::size;
use std::collections::HashMap;
use std::mem::size_of;
use windows::{
    Win32::{
        Devices::DeviceAndDriverInstallation::*,
        Foundation::*,
        Graphics::Gdi::*,
        System::{Registry::*, Threading::*},
        UI::{Shell::*, WindowsAndMessaging::SW_HIDE},
    },
    core::{GUID, HSTRING, PCWSTR, w},
};

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(class: u32, data: *mut u8, len: u32, used: *mut u32) -> i32;
}

const POOL_TAGS: u32 = 22;
const HANDLES: u32 = 64;
const GB: u64 = 1 << 30;

/// What one part of Windows, or one driver, keeps.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub tag: String,
    /// In plain words, where it is known.
    pub name: Option<&'static str>,
    pub bytes: u64,
    /// How many pieces that is.
    pub pieces: u64,
    /// Always in physical memory.
    pub fixed: bool,
}

/// A display adapter, with the version of its driver.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Adapter {
    pub name: String,
    pub amd: bool,
    pub version: [u32; 4],
    /// Whether a screen shows its picture.
    pub in_use: bool,
    /// Turned off in Device Manager.
    pub off: bool,
    /// Its device's id, for turning it off and on.
    pub device: String,
}

/// Why there is so much, and what ends it.
#[derive(Clone, Debug, PartialEq)]
pub struct Leak {
    pub title: String,
    pub detail: String,
    pub fix: Option<Fix>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Fix {
    /// Turns off a display adapter that no screen is connected to.
    TurnOff(Adapter),
    Page(&'static str),
    /// Shows the program with this id.
    Program(u32),
}

#[derive(Clone, Debug, Default)]
pub struct Kernel {
    pub paged: u64,
    pub fixed: u64,
    /// The largest first.
    pub parts: Vec<Part>,
    pub leaks: Vec<Leak>,
    pub adapters: Vec<Adapter>,
}

impl Kernel {
    /// The largest amounts by what they are for, those marked alike in plain words together.
    pub fn largest(&self, most: usize) -> Vec<(String, u64)> {
        let mut found: Vec<(String, u64)> = Vec::new();
        for part in &self.parts {
            let name = part.name.map_or_else(|| format!("Marked “{}”", part.tag), str::to_owned);
            match found.iter_mut().find(|f| f.0 == name) {
                Some(known) => known.1 += part.bytes,
                None => found.push((name, part.bytes)),
            }
        }
        found.sort_by_key(|f| std::cmp::Reverse(f.1));
        found.truncate(most);
        found
    }
}

/// The first of AMD's display drivers that no longer keeps something of every program that starts.
const AMD_FIXED: [u32; 4] = [32, 0, 32029, 2010];

pub fn read() -> Kernel {
    let parts = pool_parts(&query(POOL_TAGS));
    let adapters = adapters();
    let ended = ended_programs(&parts);
    let of = |fixed: bool| parts.iter().filter(|p| p.fixed == fixed).map(|p| p.bytes).sum();
    let mut leaks = known_leaks(&parts, &adapters, ended.as_ref());
    if leaks.is_empty() {
        leaks.extend(unknown_leak(&parts, drivers_with));
    }
    Kernel { paged: of(false), fixed: of(true), parts, leaks, adapters }
}

fn query(class: u32) -> Vec<u8> {
    let mut data = vec![0_u8; 1 << 20];
    loop {
        let mut used = 0;
        // SAFETY: the buffer is as long as told, and outlives the call.
        match unsafe { NtQuerySystemInformation(class, data.as_mut_ptr(), data.len() as u32, &mut used) } {
            0 => return data,
            // It has to be longer.
            -1073741820 if data.len() < 256 << 20 => data = vec![0; data.len() * 2],
            _ => return Vec::new(),
        }
    }
}

/// The list Windows gives: a count, then for each tag its letters and, for memory that may be
/// paged out and for memory that may not, the pieces taken, those given back, and the bytes left.
fn pool_parts(data: &[u8]) -> Vec<Part> {
    let number = |at: usize| data.get(at..at + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()));
    let long = |at: usize| data.get(at..at + 8).map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap()));
    let mut parts: Vec<_> = (0..number(0) as usize)
        .map(|i| 8 + i * 40)
        .filter(|at| at + 40 <= data.len())
        .flat_map(|at| {
            let tag = data[at..at + 4].iter().map(|b| if b.is_ascii_graphic() { *b as char } else { ' ' });
            let tag = tag.collect::<String>().trim_end().to_owned();
            [(8, false), (24, true)].map(|(start, fixed)| Part {
                name: plain_name(&tag),
                tag: tag.clone(),
                bytes: long(at + start + 8),
                pieces: number(at + start).wrapping_sub(number(at + start + 4)).into(),
                fixed,
            })
        })
        .filter(|p| p.bytes > 0)
        .collect();
    parts.sort_unstable_by_key(|p| std::cmp::Reverse(p.bytes));
    parts
}

fn plain_name(tag: &str) -> Option<&'static str> {
    Some(match tag {
        "File" => "Open files",
        "D2d" => "Names of disks",
        "Proc" => "Programs",
        "Thre" => "Threads",
        "Toke" => "Sign-in tokens",
        "Even" | "Mutt" | "Sema" => "Signals between programs",
        "MmSt" | "MmRe" | "MmCa" => "Files kept in memory",
        "smCB" | "smNp" | "smBt" | "smBl" => "Compressed memory",
        "FMfn" | "FMsl" | "FMfl" => "Filters over the file system, such as antivirus programs",
        "CIcr" => "Checks of programs' signatures",
        "NVRM" => "NVIDIA's display driver",
        "DAL3" => "AMD's display driver",
        "Stub" | "None" => "Drivers that don't say whose it is",
        _ if tag.starts_with("Ntf") || tag == "Ntxi" || tag == "NtxI" => "The file system",
        _ if tag.starts_with("Etw") => "Event logs",
        _ if tag.starts_with("CM") => "The registry",
        _ if tag.starts_with("Dxg") || tag.starts_with("Vid") => "Graphics",
        _ => return None,
    })
}

/// How many programs that have ended Windows still holds, and the running one that keeps most of
/// them: its id and how many.
struct Ended {
    held: u64,
    by: Option<(u32, usize)>,
}

fn ended_programs(parts: &[Part]) -> Option<Ended> {
    let pieces = parts.iter().filter(|p| p.tag == "Proc" && p.fixed).map(|p| p.pieces).sum::<u64>();
    let running = running_programs()?;
    let held = pieces.saturating_sub(running);
    if held < 2000 {
        return None;
    }
    // One handle to a program of our own tells the number of that kind.
    // SAFETY: opened for the least there is, on this process, and closed right after.
    let own = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, std::process::id()) }.ok()?;
    let handles = query(HANDLES);
    // SAFETY: the handle opened above.
    let _ = unsafe { CloseHandle(own) };
    let long = |at: usize| handles.get(at..at + 8).map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap()));
    let entries = (0..long(0) as usize).map(|i| 16 + i * 40).filter(|at| at + 40 <= handles.len());
    let kind = |at: usize| u16::from_le_bytes([handles[at + 30], handles[at + 31]]);
    let wanted = entries.clone().find(|&at| long(at + 8) == u64::from(std::process::id()) && long(at + 16) == own.0 as u64).map(kind)?;
    let mut counts = HashMap::<u32, usize>::new();
    for at in entries.filter(|&at| kind(at) == wanted) {
        *counts.entry(long(at + 8) as u32).or_default() += 1;
    }
    let by = counts.into_iter().max_by_key(|c| c.1).filter(|c| c.1 as u64 > held / 4);
    Some(Ended { held, by })
}

fn running_programs() -> Option<u64> {
    let mut info = windows::Win32::System::ProcessStatus::PERFORMANCE_INFORMATION::default();
    // SAFETY: writes into a local of the size it is told.
    unsafe { windows::Win32::System::ProcessStatus::GetPerformanceInfo(&mut info, size_of_val(&info) as u32) }.ok()?;
    Some(info.ProcessCount.into())
}

fn known_leaks(parts: &[Part], adapters: &[Adapter], ended: Option<&Ended>) -> Vec<Leak> {
    let mut leaks = Vec::new();
    // AMD's display driver opens the file of every program that starts and keeps it.
    let files = parts.iter().find(|p| p.tag == "File" && p.fixed);
    let old = adapters.iter().find(|a| a.amd && !a.off && a.version < AMD_FIXED);
    if let (Some(files), Some(amd)) = (files, old)
        && files.pieces >= 1_000_000
    {
        // The names of those files, in memory of their own.
        let names = parts.iter().find(|p| p.tag == "D2d").map_or(0, |p| p.bytes);
        let version = amd.version.map(|v| v.to_string()).join(".");
        let mut detail = format!(
            "{} so far. It keeps something of every program that starts, until Windows restarts. This is a fault in version {version}; AMD's drivers from 32.0.32029.2010 on don't have it.",
            size(files.bytes + names)
        );
        let idle = !amd.in_use && adapters.iter().any(|a| a.in_use && a.device != amd.device);
        if idle {
            detail.push_str(&format!(" No screen is connected to {}, so it can also be turned off.", amd.name));
        }
        leaks.push(Leak {
            title: "AMD's display driver doesn't give memory back".into(),
            detail,
            fix: Some(if idle && !amd.device.is_empty() { Fix::TurnOff(amd.clone()) } else { Fix::Page("https://www.amd.com/en/support") }),
        });
    }
    if let Some(ended) = ended {
        leaks.push(Leak {
            title: format!("{} programs that have ended are still held", ended.held),
            detail: "Each keeps some of Windows' memory. They go once the program that holds them is closed, or when Windows restarts.".into(),
            fix: ended.by.map(|(program, _)| Fix::Program(program)),
        });
    }
    leaks
}

/// More than a driver has any use for, with those that mark their memory like that.
fn unknown_leak(parts: &[Part], drivers: impl Fn(&str) -> Vec<String>) -> Option<Leak> {
    let part = parts.iter().find(|p| p.fixed && p.bytes >= 2 * GB && !p.tag.starts_with("sm"))?;
    let whose = match (part.name, drivers(&part.tag).as_slice()) {
        (Some(name), _) => format!("It is marked “{}”: {}.", part.tag, name.to_lowercase()),
        (None, []) => format!("It is marked “{}”.", part.tag),
        (None, some) => format!("It is marked “{}”, as in {}.", part.tag, some.join(" and ")),
    };
    Some(Leak {
        title: "A driver holds a lot of memory".into(),
        detail: format!("{} that can't be used for anything else. {whose} A restart gives it back; a newer driver may end it.", size(part.bytes)),
        fix: None,
    })
}

/// The drivers with `tag` in them, but for Windows' own: names of files.
fn drivers_with(tag: &str) -> Vec<String> {
    let Ok(windows) = std::env::var("SystemRoot") else { return Vec::new() };
    let Ok(files) = std::fs::read_dir(format!(r"{windows}\System32\drivers")) else { return Vec::new() };
    let wanted = format!("{tag:<4}");
    let mut found: Vec<_> = files
        .flatten()
        .filter(|f| f.path().extension().is_some_and(|e| e.eq_ignore_ascii_case("sys")))
        .filter(|f| std::fs::read(f.path()).is_ok_and(|bytes| holds(&bytes, wanted.as_bytes())))
        .filter(|f| !std::fs::read(f.path()).is_ok_and(|bytes| holds(&bytes, &wide("Microsoft Corporation"))))
        .map(|f| f.file_name().to_string_lossy().into_owned())
        .collect();
    found.truncate(3);
    found
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn holds(bytes: &[u8], wanted: &[u8]) -> bool {
    bytes.windows(wanted.len()).any(|w| w == wanted)
}

// ---- Display adapters ----------------------------------------------------------------------------

const DISPLAY: GUID = GUID::from_u128(0x4d36e968_e325_11ce_bfc1_08002be10318);

/// The display adapters in this PC, those that are turned off too.
fn adapters() -> Vec<Adapter> {
    let shown = shown_adapters();
    let filter = HSTRING::from(format!("{DISPLAY:?}").trim_matches(['{', '}']).to_owned());
    let filter = HSTRING::from(format!("{{{filter}}}"));
    let flags = CM_GETIDLIST_FILTER_CLASS | CM_GETIDLIST_FILTER_PRESENT;
    let mut length = 0;
    // SAFETY: the list is as long as Windows said just before, and told so.
    let ids = unsafe {
        if CM_Get_Device_ID_List_SizeW(&mut length, &filter, flags) != CR_SUCCESS {
            return Vec::new();
        }
        let mut list = vec![0_u16; length as usize];
        if CM_Get_Device_ID_ListW(&filter, &mut list, flags) != CR_SUCCESS {
            return Vec::new();
        }
        String::from_utf16_lossy(&list)
    };
    ids.split('\0')
        .filter(|id| id.len() > 3 && id[..3].eq_ignore_ascii_case("PCI"))
        .map(|id| {
            // "PCI\VEN_1002&DEV_164E&…\4&…" without what tells two alike apart.
            let model = id.rsplit_once('\\').map_or(id, |(model, _)| model).to_uppercase();
            let shown = shown.iter().find(|s| s.device.to_uppercase() == model);
            let class = |name: PCWSTR| class_value(id, name);
            Adapter {
                name: shown.map(|s| s.name.clone()).or_else(|| class(w!("DriverDesc"))).unwrap_or_default(),
                amd: model.contains("VEN_1002"),
                version: version_of(&class(w!("DriverVersion")).unwrap_or_default()),
                in_use: shown.is_some_and(|s| s.in_use),
                off: is_off(id),
                device: id.to_owned(),
            }
        })
        .collect()
}

/// Those that Windows draws with, by the model in `device`.
fn shown_adapters() -> Vec<Adapter> {
    let mut found: Vec<Adapter> = Vec::new();
    let text = |s: &[u16]| String::from_utf16_lossy(&s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())]);
    for i in 0.. {
        let mut device = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        // SAFETY: writes into a local whose size it is told.
        if !unsafe { EnumDisplayDevicesW(None, i, &mut device, 0) }.as_bool() {
            return found;
        }
        let (model, in_use) = (text(&device.DeviceID), device.StateFlags.contains(DISPLAY_DEVICE_ATTACHED_TO_DESKTOP));
        match found.iter_mut().find(|a| a.device == model) {
            Some(known) => known.in_use |= in_use,
            None => found.push(Adapter { name: text(&device.DeviceString), in_use, device: model, ..Default::default() }),
        }
    }
    found
}

fn version_of(text: &str) -> [u32; 4] {
    let mut parts = text.split('.').map(|p| p.trim().parse().unwrap_or(0));
    [(); 4].map(|()| parts.next().unwrap_or(0))
}

/// A value of the driver that device `id` uses.
fn class_value(id: &str, name: PCWSTR) -> Option<String> {
    let read = |key: &str, name: PCWSTR| {
        let mut data = [0_u16; 256];
        let mut size = size_of_val(&data) as u32;
        // SAFETY: writes at most the size it is told into the local.
        let read = unsafe {
            RegGetValueW(HKEY_LOCAL_MACHINE, &HSTRING::from(key), name, RRF_RT_REG_SZ, None, Some(data.as_mut_ptr().cast()), Some(&mut size))
        };
        read.is_ok().then(|| String::from_utf16_lossy(&data[..(size as usize / 2).saturating_sub(1)]))
    };
    let driver = read(&format!(r"SYSTEM\CurrentControlSet\Enum\{id}"), w!("Driver"))?;
    read(&format!(r"SYSTEM\CurrentControlSet\Control\Class\{driver}"), name)
}

fn is_off(id: &str) -> bool {
    let (mut node, mut status, mut problem) = (0, Default::default(), Default::default());
    // SAFETY: queries into locals; an id that is gone fails the first.
    unsafe {
        CM_Locate_DevNodeW(&mut node, &HSTRING::from(id), CM_LOCATE_DEVNODE_NORMAL) == CR_SUCCESS
            && CM_Get_DevNode_Status(&mut status, &mut problem, node, 0) == CR_SUCCESS
            && problem == CM_PROB_DISABLED
    }
}

/// Turns a display adapter off or on again, as Device Manager does. Windows asks first.
pub fn turn(adapter: &Adapter, on: bool) -> Result<()> {
    let id = &adapter.device;
    ensure!(
        id.starts_with("PCI\\") && id.chars().all(|c| c.is_ascii_alphanumeric() || r"\&_.{}-".contains(c)),
        "This device can't be changed from here"
    );
    // It may have become the one a screen is connected to.
    let now = adapters();
    ensure!(
        on || now.iter().any(|a| a.device == *id && !a.in_use) && now.iter().any(|a| a.in_use),
        "A screen is connected to it now"
    );
    let windows = std::env::var("SystemRoot")?;
    let file = HSTRING::from(format!(r"{windows}\System32\pnputil.exe"));
    let args = HSTRING::from(format!("/{}-device \"{id}\"", if on { "enable" } else { "disable" }));
    let mut launch = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: a program of Windows' own with the checked id; its handle is closed below.
    unsafe {
        ShellExecuteExW(&mut launch)?;
        let waited = WaitForSingleObject(launch.hProcess, 60_000);
        let _ = CloseHandle(launch.hProcess);
        ensure!(waited == WAIT_OBJECT_0, "Windows is still at it. Check again in a moment.");
    }
    ensure!(is_off(id) != on, "Windows left it as it was");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(tag: &str, bytes: u64, pieces: u64, fixed: bool) -> Part {
        Part { tag: tag.into(), name: plain_name(tag), bytes, pieces, fixed }
    }

    fn adapter(name: &str, amd: bool, version: &str, in_use: bool) -> Adapter {
        Adapter { name: name.into(), amd, version: version_of(version), in_use, off: false, device: format!(r"PCI\{name}\1") }
    }

    #[test]
    fn amds_leak_is_named_with_what_ends_it() {
        let parts = [part("File", 5_900 << 20, 14_700_000, true), part("D2d", 450 << 20, 14_600_000, false)];
        let card = adapter("GeForce", false, "32.0.16.1714", true);
        let built_in = adapter("Radeon", true, "32.0.21030.2001", false);
        let leaks = known_leaks(&parts, &[card.clone(), built_in.clone()], None);
        assert_eq!((leaks.len(), &leaks[0].fix), (1, &Some(Fix::TurnOff(built_in.clone()))));
        assert!(leaks[0].detail.starts_with("6.2 GB") && leaks[0].detail.contains("No screen is connected to Radeon"));
        // It shows the picture: only a newer driver helps.
        let only = Adapter { in_use: true, ..built_in.clone() };
        assert!(matches!(known_leaks(&parts, &[only], None)[0].fix, Some(Fix::Page(_))));
        // Turned off, with the driver that doesn't do it, or with few files open: nothing to say.
        let off = Adapter { off: true, ..built_in.clone() };
        let newer = adapter("Radeon", true, "32.0.32029.2010", true);
        assert!(known_leaks(&parts, &[card.clone(), off], None).is_empty());
        assert!(known_leaks(&parts, &[newer], None).is_empty());
        assert!(known_leaks(&[part("File", 90 << 20, 200_000, true)], &[card, built_in], None).is_empty());
    }

    #[test]
    fn a_large_unknown_part_names_its_drivers() {
        let parts = [part("Abcd", 3 * GB, 40_000, true), part("MmSt", 4 * GB, 1, false)];
        let leak = unknown_leak(&parts, |tag| vec![format!("{}.sys", tag.to_lowercase())]).unwrap();
        assert!(leak.detail.contains("“Abcd”, as in abcd.sys"), "{}", leak.detail);
        assert_eq!(unknown_leak(&parts[1..], |_| vec![]), None);
    }

    #[test]
    fn this_pc_can_be_read() {
        let now = read();
        assert!(now.fixed > 20 << 20 && now.paged > 20 << 20, "{} {}", now.fixed, now.paged);
        assert!(now.parts.is_sorted_by_key(|p| std::cmp::Reverse(p.bytes)));
        assert!(now.parts.iter().any(|p| p.tag == "Proc" && p.pieces >= 10));
        for a in &now.adapters {
            assert!(!a.name.is_empty() && a.version[0] > 0, "{a:?}");
        }
    }
}
