//! Windows' optional taskbar command for force-quitting an app.
use std::collections::BTreeMap;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::Arc;

use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::Threading::{
    IsProcessCritical, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    TerminateProcess,
};
use windows::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};
use windows::core::{BOOL, w};

use crate::apps::{ItemWindow, class_name};

fn enabled() -> bool {
    let mut value = 0u32;
    let mut bytes = size_of::<u32>() as u32;
    // SAFETY: the output buffer is one DWORD, as requested.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced\TaskbarDeveloperSettings"
            ),
            w!("TaskbarEndTask"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut bytes),
        )
    };
    status.is_ok() && value != 0
}

fn owner(window: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: read-only query, leaving zero for a stale window.
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    pid
}

struct Target {
    pid: u32,
    process: OwnedHandle,
    windows: Vec<isize>,
}

/// Keep the process handles for the life of the menu. A reused PID or window
/// handle must never redirect a command to a newly launched application.
#[derive(Clone)]
pub struct EndTask(Arc<[Target]>);

impl EndTask {
    pub fn for_windows(windows: &[ItemWindow]) -> Option<Self> {
        if windows.is_empty() || !enabled() {
            return None;
        }
        // SAFETY: read-only query for the desktop shell's window.
        let shell = owner(unsafe { GetShellWindow() });
        let mut groups = BTreeMap::<u32, Vec<isize>>::new();
        for window in windows {
            let hwnd = super::hwnd(window.hwnd);
            let pid = owner(hwnd);
            if pid == 0
                || pid == std::process::id()
                || pid == shell
                || class_name(hwnd) == "ApplicationFrameWindow"
            {
                continue;
            }
            groups.entry(pid).or_default().push(window.hwnd);
        }
        let mut targets = Vec::new();
        for (pid, windows) in groups {
            // SAFETY: take ownership of the new handle exactly once. Reject
            // protected and critical processes, including failed queries.
            let process = unsafe {
                let rights = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE;
                let Ok(handle) = OpenProcess(rights, false, pid) else {
                    continue;
                };
                let process = OwnedHandle::from_raw_handle(handle.0);
                let mut critical = BOOL::default();
                if IsProcessCritical(handle, &mut critical).is_err() || critical.as_bool() {
                    continue;
                }
                process
            };
            targets.push(Target {
                pid,
                process,
                windows,
            });
        }
        (!targets.is_empty()).then(|| Self(targets.into()))
    }

    pub fn run(&self) {
        for target in self.0.iter() {
            if target
                .windows
                .iter()
                .any(|&w| owner(super::hwnd(w)) == target.pid)
            {
                // SAFETY: only the captured process, still owning a selected window.
                let handle = HANDLE(target.process.as_raw_handle());
                if let Err(e) = unsafe { TerminateProcess(handle, 1) } {
                    log::warn!("End task failed for PID {}: {e}", target.pid);
                }
            }
        }
    }
}
