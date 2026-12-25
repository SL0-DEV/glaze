//! What a drag onto the bars does with other programs' windows and with files.

use std::path::PathBuf;

use anyhow::Result;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, CoAllowSetForegroundWindow, CoCreateInstance};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Shell::{
    ApplicationActivationManager, IApplicationActivationManager, IShellItem, SHCreateItemFromParsingName,
    SHCreateShellItemArrayFromShellItem,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId, IsHungAppWindow};
use windows::core::HSTRING;

/// Brings a window forward while something is dragged from another program, whose turn it still
/// is: Windows lets only a program that got the last input do it, so this shares that input for
/// the call.
pub fn bring(window: HWND) -> bool {
    if super::activate(window) {
        return true;
    }
    // SAFETY: plain queries and calls on handles that may be stale; the input is unshared again.
    unsafe {
        let front = GetForegroundWindow();
        // Sharing input with a program that doesn't answer would hold us up too.
        if IsHungAppWindow(front).as_bool() {
            return false;
        }
        let (me, other) = (GetCurrentThreadId(), GetWindowThreadProcessId(front, None));
        if other == 0 || other == me || !AttachThreadInput(me, other, true).as_bool() {
            return false;
        }
        let done = super::activate(window);
        let _ = AttachThreadInput(me, other, false);
        done
    }
}

/// Opens files with an app of the dock: its program or shortcut, or a Store app's
/// `shell:AppsFolder\…` with its id.
pub fn open_with(app: String, aumid: Option<String>, files: Vec<PathBuf>) {
    let started = std::thread::Builder::new().name("open-with".into()).spawn(move || {
        let store = app.starts_with("shell:").then_some(aumid).flatten().filter(|id| id.contains('!'));
        let opened = match store {
            Some(id) => files.iter().try_for_each(|file| open_in_store_app(&id, file)),
            None => glaze_desktop::opening::open("open", &app, Some(&quoted(&files)), None).map_err(Into::into),
        };
        if let Err(e) = opened {
            log::warn!("couldn't open files with {app:?}: {e:#}");
        }
    });
    if let Err(e) = started {
        log::warn!("open with: {e}");
    }
}

/// Files as a program's arguments.
fn quoted(files: &[PathBuf]) -> String {
    let each = files.iter().map(|file| {
        let file = file.display().to_string();
        // A backslash before the closing quote would escape it.
        let end = if file.ends_with('\\') { "\\" } else { "" };
        format!("\"{file}{end}\"")
    });
    each.collect::<Vec<_>>().join(" ")
}

fn open_in_store_app(id: &str, file: &std::path::Path) -> Result<()> {
    let _com = glaze_desktop::desktop_wallpaper::Apartment::enter()?;
    // SAFETY: COM is on for this block; every object and string outlives its call.
    unsafe {
        let manager: IApplicationActivationManager = CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)?;
        let _ = CoAllowSetForegroundWindow(&manager, None);
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(file), None)?;
        let items = SHCreateShellItemArrayFromShellItem::<_, windows::Win32::UI::Shell::IShellItemArray>(&item)?;
        manager.ActivateForFile(&HSTRING::from(id), &items, None)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_file_stays_one_argument() {
        let files = [r"C:\My pictures\a b.png", r"D:\"].map(PathBuf::from);
        assert_eq!(quoted(&files), r#""C:\My pictures\a b.png" "D:\\""#);
    }
}
