//! Starts the programs that start with Windows, as Explorer does at sign-in: once per session,
//! and none that the person has switched off.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use anyhow::{Context, Result};
use glaze_desktop::{
    startup_apps,
    startup_programs::{self, Program},
};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Registry::*;
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::{SEE_MASK_FLAG_NO_UI, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, PWSTR};

/// Starts them all, one after another, on the thread it is called on.
pub fn run() -> Result<()> {
    if !first_in_session()? {
        log::info!("the programs that start with Windows have been started before");
        return Ok(());
    }
    // SAFETY: COM of this thread, for opening shortcuts.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    // What an installer left to do comes first and is waited for, as in Windows.
    for (name, command) in startup_programs::commands(HKEY_CURRENT_USER, "RunOnce", KEY_WOW64_64KEY)? {
        // With a "!" the entry stays until it has worked.
        let keep = name.starts_with('!');
        if !keep {
            forget(&name);
        }
        match start(&command) {
            Ok(process) => {
                // SAFETY: the handle just opened, closed once.
                unsafe {
                    WaitForSingleObject(process, INFINITE);
                    let _ = CloseHandle(process);
                }
                if keep {
                    forget(&name);
                }
            }
            Err(error) => log::warn!("a program to run once: {error:#}"),
        }
    }
    let programs = startup_programs::list()?;
    let on: Vec<Program> = programs.into_iter().filter(|p| p.enabled() != Some(false)).collect();
    let mut failed = 0;
    for program in &on {
        let started = if program.source == "StartupFolder" {
            open(&program.command, "")
        } else {
            // SAFETY: the handle just opened, closed once.
            start(&program.command).map(|process| drop(unsafe { CloseHandle(process) }))
        };
        if let Err(error) = started {
            failed += 1;
            // The names of the person's programs stay out of the log.
            log::warn!("a program that starts with Windows: {error:#}");
        }
    }
    let apps: Vec<_> = startup_apps::list()?.into_iter().filter(startup_apps::App::starts).collect();
    for app in &apps {
        if let Err(error) = app.start() {
            failed += 1;
            log::warn!("a Store app that starts with Windows: {error:#}");
        }
    }
    let all = on.len() + apps.len();
    log::info!("{} programs that start with Windows started, {} of them Store apps, {failed} failed", all - failed, apps.len());
    Ok(())
}

/// Explorer leaves the same mark, so neither of the two starts them a second time.
fn first_in_session() -> Result<bool> {
    let mut session = 0;
    let mut disposition = REG_CREATE_KEY_DISPOSITION::default();
    let mut key = HKEY::default();
    // SAFETY: locals; the key is one that Windows drops at sign-out, closed here.
    unsafe {
        ProcessIdToSessionId(GetCurrentProcessId(), &mut session)?;
        let path = format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\SessionInfo\{session}\StartupHasBeenRun");
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            &HSTRING::from(path),
            None,
            None,
            REG_OPTION_VOLATILE,
            KEY_QUERY_VALUE,
            None,
            &mut key,
            Some(&mut disposition),
        )
        .ok()
        .context("noting that programs have been started")?;
        let _ = RegCloseKey(key);
    }
    Ok(disposition == REG_CREATED_NEW_KEY)
}

fn forget(name: &str) {
    // SAFETY: one value of the person's own RunOnce key.
    let _ = unsafe {
        RegDeleteKeyValueW(
            HKEY_CURRENT_USER,
            windows::core::w!(r"Software\Microsoft\Windows\CurrentVersion\RunOnce"),
            &HSTRING::from(name),
        )
    };
}

/// Starts a command line.
fn start(command: &str) -> Result<HANDLE> {
    let mut line: Vec<u16> = command.encode_utf16().chain([0]).collect();
    let info = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut process = PROCESS_INFORMATION::default();
    // SAFETY: a command line of our own that Windows may write in.
    let started = unsafe {
        CreateProcessW(None, Some(PWSTR(line.as_mut_ptr())), None, None, false, Default::default(), None, None, &info, &mut process)
    };
    match started {
        Ok(()) => {
            // SAFETY: closed once.
            let _ = unsafe { CloseHandle(process.hThread) };
            Ok(process.hProcess)
        }
        // Explorer leaves out programs that ask for an administrator, too.
        Err(error) if error.code() == ERROR_ELEVATION_REQUIRED.to_hresult() => Err(error).context("it asks for an administrator"),
        // Names without a folder that only Windows' list of programs knows, documents, scripts.
        Err(_) => {
            let (file, arguments) = split(command);
            open(file, arguments).map(|()| HANDLE::default())
        }
    }
}

/// Opens a file as a double-click does.
fn open(file: &str, arguments: &str) -> Result<()> {
    let folder = Path::new(file).parent().map(|p| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>());
    let (file, arguments) = (HSTRING::from(file), HSTRING::from(arguments));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI,
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(arguments.as_ptr()),
        lpDirectory: folder.as_ref().map_or(PCWSTR::null(), |f| PCWSTR(f.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: strings alive through the call.
    unsafe { ShellExecuteExW(&mut info) }.context("opening it")
}

/// The program and the rest of a command line.
fn split(command: &str) -> (&str, &str) {
    let command = command.trim();
    let parts = match command.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"'),
        None => command.split_once(' '),
    };
    parts.map_or((command.trim_matches('"'), ""), |(program, rest)| (program, rest.trim_start()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_line_is_a_program_and_the_rest() {
        assert_eq!(split(r#""C:\Program Files\A b\a.exe" --quiet "x y""#), (r"C:\Program Files\A b\a.exe", r#"--quiet "x y""#));
        assert_eq!(split("notes.lnk  -min "), ("notes.lnk", "-min"));
        assert_eq!(split(r#""C:\a b.txt""#), (r"C:\a b.txt", ""));
        assert_eq!(split("ctfmon"), ("ctfmon", ""));
    }
}
