use crate::sample::{self, Owned, Task};
use anyhow::{Context, Result, ensure};
use windows::{
    Win32::{
        Foundation::*,
        System::{RemoteDesktop::ProcessIdToSessionId, Threading::*},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{BOOL, HSTRING, w},
};

pub const PRIORITIES: [(&str, PROCESS_CREATION_FLAGS); 5] = [
    ("High", HIGH_PRIORITY_CLASS),
    ("Above normal", ABOVE_NORMAL_PRIORITY_CLASS),
    ("Normal", NORMAL_PRIORITY_CLASS),
    ("Below normal", BELOW_NORMAL_PRIORITY_CLASS),
    ("Low", IDLE_PRIORITY_CLASS),
];

#[derive(Clone, Copy)]
pub enum Action {
    Switch,
    Close,
    Reveal,
    Properties,
    Search,
    Copy,
    Efficiency(bool),
    Priority(usize),
    Affinity(usize),
    Freeze(bool),
}

fn verified_window(t: &Task) -> Result<HWND> {
    let (window, _) = t.window.as_ref().context("Choose an app with a window")?;
    let hwnd = HWND(*window as *mut _);
    let mut pid = 0;
    // SAFETY: never use the cached window before checking its current owner.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        ensure!(
            pid == t.id.0 && IsWindowVisible(hwnd).as_bool(),
            "That window has closed"
        );
    }
    Ok(hwnd)
}

fn allowed(t: &Task, session: u32, critical: bool) -> bool {
    !critical
        && !t.info.protected
        && t.id.0 > 4
        && t.id.0 != std::process::id()
        && session != 0
        && session == t.info.session
        && t.id.1 != 0
}

fn writable(t: &Task, access: PROCESS_ACCESS_RIGHTS) -> Result<Owned> {
    let h = sample::checked(t.id, access)?;
    let exe = sample::path(h.0).context("Cannot verify executable")?;
    ensure!(
        sample::owner_is_me(h.0) && exe.eq_ignore_ascii_case(&t.info.path),
        "This process belongs to Windows or another account"
    );
    let mut session = 0;
    let mut critical = BOOL::default();
    // SAFETY: deny on any failed check, including an unknown critical-process flag.
    unsafe {
        ProcessIdToSessionId(std::process::id(), &mut session)?;
        IsProcessCritical(h.0, &mut critical)?;
    }
    ensure!(
        allowed(t, session, critical.as_bool()),
        "Protected process or another session"
    );
    Ok(h)
}

/// Ends a process, or an app's processes together, whether or not they have a window.
pub fn end(tasks: &[Task]) -> Result<()> {
    let root = tasks.first().context("No app selected")?;
    let mut handles = Vec::new();
    for task in tasks {
        ensure!(
            task.info.path.eq_ignore_ascii_case(&root.info.path)
                && task.info.user == root.info.user
                && (tasks.len() == 1 || task.info.user != "Unavailable"),
            "App ownership changed"
        );
        handles.push(writable(task, PROCESS_TERMINATE)?);
    }
    terminate_handles(handles)
}

/// Ends a process and its verified live descendants (which may have different executables).
pub fn end_tree(tasks: &[Task]) -> Result<()> {
    ensure!(!tasks.is_empty(), "No process selected");
    let mut handles = Vec::new();
    for task in tasks {
        handles.push(writable(task, PROCESS_TERMINATE)?);
    }
    // End children before their parent so parent supervisors don't respawn them.
    handles.reverse();
    terminate_handles(handles)
}

fn terminate_handles(handles: Vec<Owned>) -> Result<()> {
    // Hold every verified handle before ending any member. Never re-open a PID to terminate.
    for h in handles {
        // SAFETY: creation time, owner, session, image and critical status checked.
        unsafe {
            if let Err(why) = TerminateProcess(h.0, 1) {
                // Other processes in the group/tree often exit with the first one.
                let mut code = 0;
                GetExitCodeProcess(h.0, &mut code)?;
                ensure!(code != STILL_ACTIVE.0 as u32, why);
            }
        }
    }
    Ok(())
}

pub fn perform(t: &Task, action: Action) -> Result<String> {
    use Action::*;
    let info = &t.info;
    if matches!(action, Copy) {
        use glaze_app::glaze_ui::el::{Clipboard, SystemClipboard};
        SystemClipboard.set(&format!(
            "{}  PID {}\r\n{}\r\n{}\r\n{}\r\n{} threads, {} handles, {} memory, {} committed",
            info.name,
            t.id.0,
            info.user,
            info.path,
            info.command,
            t.threads,
            t.handles,
            glaze_app::files::size(t.usage.memory),
            glaze_app::files::size(t.private)
        ));
        return Ok("Details copied".into());
    }
    if matches!(action, Search) {
        let escaped = info
            .name
            .bytes()
            .map(|b| format!("%{b:02X}"))
            .collect::<String>();
        // SAFETY: fixed HTTPS origin, only the encoded executable name is sent.
        unsafe {
            ensure!(
                ShellExecuteW(
                    None,
                    w!("open"),
                    &HSTRING::from(format!("https://www.bing.com/search?q={escaped}")),
                    None,
                    None,
                    SW_SHOWNORMAL
                )
                .0 as isize
                    > 32,
                "Unable to open the browser"
            );
        }
        return Ok(String::new());
    }
    let h = match action {
        Freeze(_) => writable(t, PROCESS_SUSPEND_RESUME)?,
        Affinity(_) | Priority(_) | Efficiency(_) => writable(t, PROCESS_SET_INFORMATION)?,
        Close => writable(t, Default::default())?,
        _ => sample::checked(t.id, Default::default())?,
    };
    // SAFETY: h is the same live process for the duration of this operation.
    unsafe {
        match action {
            Close => {
                PostMessageW(Some(verified_window(t)?), WM_CLOSE, WPARAM(0), LPARAM(0))?;
                return Ok("Close requested".into());
            }
            Switch => {
                let hwnd = verified_window(t)?;
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindowAsync(hwnd, SW_RESTORE);
                }
                ensure!(
                    SetForegroundWindow(hwnd).as_bool(),
                    "Windows could not activate the window"
                );
            }
            Reveal | Properties => {
                let path = sample::path(h.0).context("File location unavailable")?;
                if matches!(action, Reveal) {
                    glaze_app::files::reveal(path.as_ref())?;
                } else {
                    SHObjectProperties(None, SHOP_FILEPATH, &HSTRING::from(path), None).ok()?;
                }
            }

            Freeze(freeze) => {
                #[link(name = "ntdll")]
                unsafe extern "system" {
                    fn NtSuspendProcess(handle: HANDLE) -> NTSTATUS;
                    fn NtResumeProcess(handle: HANDLE) -> NTSTATUS;
                }
                ensure!(!info.windows, "Windows processes cannot be frozen here");
                ensure!(t.suspended != freeze, "Refresh to check the process state");
                let status = if freeze {
                    NtSuspendProcess(h.0)
                } else {
                    NtResumeProcess(h.0)
                };
                ensure!(status.0 >= 0, "Windows declined this change");
                return Ok(if freeze {
                    "Frozen. Choose Continue to resume."
                } else {
                    "Continued"
                }
                .into());
            }
            Affinity(mask) => {
                ensure!(mask != 0, "Choose at least one processor");
                SetProcessAffinityMask(h.0, mask)?;
                return Ok("Processor affinity updated".into());
            }
            Priority(i) => {
                SetPriorityClass(h.0, PRIORITIES[i].1)?;
                return Ok(format!("Priority set to {}", PRIORITIES[i].0));
            }
            Efficiency(on) => {
                let state = PROCESS_POWER_THROTTLING_STATE {
                    Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                    ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
                    StateMask: if on {
                        PROCESS_POWER_THROTTLING_EXECUTION_SPEED
                    } else {
                        0
                    },
                };
                SetProcessInformation(
                    h.0,
                    ProcessPowerThrottling,
                    (&raw const state).cast(),
                    size_of_val(&state) as u32,
                )?;
                return Ok(if on {
                    "Efficiency mode on"
                } else {
                    "Efficiency mode off"
                }
                .into());
            }
            Copy | Search => unreachable!(),
        }
    }
    Ok(String::new())
}

pub fn run(program: &str, args: &str, admin: bool) -> Result<()> {
    let program = program.trim().trim_matches('"');
    ensure!(
        !program.is_empty() && !program.contains(['"', '\0']) && !args.contains('\0'),
        "Enter a program name"
    );
    if admin {
        ensure!(
            program.to_ascii_lowercase().ends_with(".exe"),
            "Choose an .exe file to run as administrator"
        );
        // SAFETY: explicit user action. The executable and arguments remain separate.
        unsafe {
            ensure!(
                ShellExecuteW(
                    None,
                    w!("runas"),
                    &HSTRING::from(program),
                    &HSTRING::from(args),
                    None,
                    SW_SHOWNORMAL
                )
                .0 as isize
                    > 32,
                "Windows declined the launch"
            );
        }
    } else {
        use std::os::windows::process::CommandExt;
        std::process::Command::new(program).raw_arg(args).spawn()?;
    }
    Ok(())
}

#[test]
fn protected_targets_are_never_eligible() {
    use crate::sample::{Id, Info};
    let task = |protected| Task {
        id: Id(10001, 1),
        info: Info {
            session: 2,
            protected,
            ..Default::default()
        }
        .into(),
        ..Default::default()
    };
    let normal = task(false);
    assert!(allowed(&normal, 2, false));
    assert!(!allowed(&normal, 2, true));
    assert!(!allowed(&normal, 3, false));
    assert!(!allowed(&task(true), 2, false));
    assert!(verified_window(&normal).is_err());
}

/// The one place a process really ends in the tests: a child of our own, without a window.
#[test]
fn a_background_process_ends_and_another_identity_does_not() -> Result<()> {
    use std::{os::windows::process::CommandExt, process::Command, time::Duration};
    let mut child = Command::new("cmd.exe")
        .args(["/d", "/c", "pause"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()?;
    let sample = sample::Sampler::default().read(false, None)?;
    let task = sample
        .tasks
        .iter()
        .find(|t| t.id.0 == child.id())
        .context("Not sampled")?;
    assert!(
        task.window.is_none() && !task.info.protected,
        "{:?}",
        task.info
    );
    let mut stale = task.clone();
    stale.id.1 -= 1;
    assert!(end(&[stale]).is_err(), "an older process with the same PID");
    std::thread::sleep(Duration::from_millis(20));
    assert!(child.try_wait()?.is_none());
    let mut local = task.clone();
    // Exercise the user-app path only on this disposable child.
    std::sync::Arc::make_mut(&mut local.info).windows = false;
    perform(&local, Action::Freeze(true))?;
    local.suspended = true;
    perform(&local, Action::Freeze(false))?;
    end(std::slice::from_ref(task))?;
    assert_eq!(child.wait()?.code(), Some(1));
    Ok(())
}

pub fn affinity(t: &Task) -> Result<(usize, usize)> {
    let h = writable(t, PROCESS_QUERY_INFORMATION)?;
    let (mut current, mut all) = (0, 0);
    // SAFETY: the two masks belong to the checked process.
    unsafe {
        GetProcessAffinityMask(h.0, &mut current, &mut all)?;
    }
    ensure!(all != 0, "This app spans multiple processor groups");
    Ok((current, all))
}
pub fn dump(t: &Task, path: &std::path::Path) -> Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::System::Diagnostics::Debug::{MiniDumpNormal, MiniDumpWriteDump};
    let h = writable(t, PROCESS_QUERY_INFORMATION | PROCESS_VM_READ)?;
    let file = std::fs::File::create_new(path).context("Choose a new file name")?;
    // SAFETY: both handles stay live. No full-memory or handle data requested.
    unsafe {
        MiniDumpWriteDump(
            h.0,
            t.id.0,
            HANDLE(file.as_raw_handle()),
            MiniDumpNormal,
            None,
            None,
            None,
        )?;
    }
    Ok(())
}
pub fn unsaved(t: &Task) -> bool {
    t.window.as_ref().is_some_and(|(_, caption)| {
        let s = caption.trim().to_lowercase();
        s.starts_with(['*', '●', '•'])
            || s.ends_with('*')
            || s.contains("unsaved")
            || s.contains("modified")
    })
}

pub fn restart(t: &Task) -> Result<()> {
    let h = writable(t, PROCESS_SYNCHRONIZE)?;
    ensure!(
        !t.info.command.is_empty() && !t.info.command.contains('\0'),
        "Command line unavailable"
    );
    // Do not replay another program's arguments with elevated privileges.
    let mut elevated = BOOL::default();
    // SAFETY: query our own token.
    unsafe {
        use windows::Win32::Security::*;
        let mut raw = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw)?;
        let token = Owned(raw);
        GetTokenInformation(
            token.0,
            TokenElevation,
            Some((&raw mut elevated).cast()),
            4,
            &mut 0,
        )?;
    }
    ensure!(
        !elevated.as_bool(),
        "Restart from a non-administrator Task Manager"
    );
    if t.info.name.eq_ignore_ascii_case("explorer.exe") && t.info.windows {
        use windows::Win32::System::RestartManager::*;
        let mut key = [0; 33];
        let mut session = 0;
        let app = RM_UNIQUE_PROCESS {
            dwProcessId: t.id.0,
            ProcessStartTime: FILETIME {
                dwLowDateTime: t.id.1 as u32,
                dwHighDateTime: (t.id.1 >> 32) as u32,
            },
        };
        // SAFETY: target this exact Explorer instance, without forcing shutdown. Never WM_CLOSE the desktop.
        unsafe {
            RmStartSession(&mut session, None, windows::core::PWSTR(key.as_mut_ptr())).ok()?;
            let result = RmRegisterResources(session, None, Some(&[app]), None)
                .ok()
                .and_then(|_| RmShutdown(session, 0, None).ok());
            let _ = RmEndSession(session);
            result?;
        }
    } else {
        perform(t, Action::Close)?;
    }
    // SAFETY: a timeout or cancelled close must not launch a duplicate.
    ensure!(
        unsafe { WaitForSingleObject(h.0, 15000) } == WAIT_OBJECT_0,
        "App is still open. Save your work and try again."
    );
    relaunch(&t.info.path, &t.info.command, Default::default())?;
    Ok(())
}

fn relaunch(path: &str, command: &str, flags: PROCESS_CREATION_FLAGS) -> Result<Owned> {
    let mut line: Vec<_> = command.encode_utf16().chain([0]).collect();
    let mut pi = PROCESS_INFORMATION::default();
    let si = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: explicit checked image path, separate writable command buffer, no inherited handles.
    unsafe {
        CreateProcessW(
            &HSTRING::from(path),
            Some(windows::core::PWSTR(line.as_mut_ptr())),
            None,
            None,
            false,
            flags,
            None,
            None,
            &si,
            &mut pi,
        )?;
    }
    drop(Owned(pi.hThread));
    Ok(Owned(pi.hProcess))
}

#[test]
fn restart_preserves_child_arguments() -> Result<()> {
    let exe = std::env::var("ComSpec")?;
    let child = relaunch(&exe, &format!("\"{exe}\" /d /c exit 37"), CREATE_NO_WINDOW)?;
    let mut code = 0;
    // SAFETY: only the hidden child started above.
    unsafe {
        assert_eq!(WaitForSingleObject(child.0, 5000), WAIT_OBJECT_0);
        GetExitCodeProcess(child.0, &mut code)?;
    }
    assert_eq!(code, 37);
    Ok(())
}
