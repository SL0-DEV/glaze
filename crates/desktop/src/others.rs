//! Programs that also draw a wallpaper, bars or widgets. Next to Glaze's own they cost twice and
//! fight over what stands on top, so Studio and the agents' `glaze` tool say which ones run.
//! Known by the names of their programs; none of them is opened or changed.

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};

/// What a program draws that Glaze can draw too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Wallpaper,
    Bars,
    Widgets,
}

/// One of the known programs.
#[derive(Debug, PartialEq, Eq)]
pub struct Other {
    pub name: &'static str,
    pub part: Part,
    /// Lowercase.
    exes: &'static [&'static str],
}

const fn other(name: &'static str, part: Part, exes: &'static [&'static str]) -> Other {
    Other { name, part, exes }
}

/// The process that draws, never a settings window or a service.
static KNOWN: [Other; 15] = [
    other("Wallpaper Engine", Part::Wallpaper, &["wallpaper32.exe", "wallpaper64.exe"]),
    other("Lively Wallpaper", Part::Wallpaper, &["lively.exe", "livelywpf.exe"]),
    other("DeskScapes", Part::Wallpaper, &["deskscapes.exe", "deskscapes64.exe"]),
    other("Seelen UI", Part::Bars, &["seelen-ui.exe"]),
    other("YASB", Part::Bars, &["yasb.exe"]),
    other("Zebar", Part::Bars, &["zebar.exe"]),
    other("RetroBar", Part::Bars, &["retrobar.exe"]),
    other("Cairo Desktop", Part::Bars, &["cairodesktop.exe"]),
    other("MyDockFinder", Part::Bars, &["mydock.exe", "dock_64.exe"]),
    other("ObjectDock", Part::Bars, &["objectdock.exe"]),
    other("RocketDock", Part::Bars, &["rocketdock.exe"]),
    other("Rainmeter", Part::Widgets, &["rainmeter.exe"]),
    other("BeWidgets", Part::Widgets, &["bewidgets.exe"]),
    other("XWidget", Part::Widgets, &["xwidget.exe"]),
    other("8GadgetPack", Part::Widgets, &["sidebar.exe"]),
];

/// Those among the programs named, each once.
pub fn among<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<&'static Other> {
    let mut found = Vec::new();
    for name in names {
        if let Some(other) = KNOWN.iter().find(|o| o.exes.iter().any(|exe| name.eq_ignore_ascii_case(exe)))
            && !found.contains(&other)
        {
            found.push(other);
        }
    }
    found
}

/// The id and the file name of every process.
pub fn processes() -> Vec<(u32, String)> {
    snapshot(|entry, name| (entry.th32ProcessID, name))
}

/// The process that started each running one, by their numbers.
pub fn parents() -> std::collections::HashMap<u32, u32> {
    snapshot(|entry, _| (entry.th32ProcessID, entry.th32ParentProcessID)).into_iter().collect()
}

fn snapshot<T>(take: impl Fn(&PROCESSENTRY32W, String) -> T) -> Vec<T> {
    // SAFETY: a snapshot handle closed below.
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return Vec::new();
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = Vec::new();
    // SAFETY: `entry.dwSize` is set; the snapshot is valid until closed.
    unsafe {
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            found.push(take(&entry, String::from_utf16_lossy(&entry.szExeFile[..len])));
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_known_program_is_found_once_whatever_its_case() {
        let found = among(["explorer.exe", "Wallpaper64.exe", "wallpaper32.exe", "BeWidgets.exe", "ui32.exe"]);
        let names: Vec<_> = found.iter().map(|o| (o.name, o.part)).collect();
        assert_eq!(names, [("Wallpaper Engine", Part::Wallpaper), ("BeWidgets", Part::Widgets)]);
        assert!(KNOWN.iter().flat_map(|o| o.exes).all(|exe| *exe == exe.to_ascii_lowercase()));
    }

    #[test]
    fn this_process_is_among_the_running_ones() {
        assert!(processes().iter().any(|(pid, _)| *pid == std::process::id()));
    }
}
