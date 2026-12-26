//! What Windows starts at sign-in when the person has switched Explorer off (Studio, Settings;
//! docs/no-explorer.md). Two processes of this program run then: the first starts and watches
//! the second, which hosts Windows' own desktop, Store apps and tray items. Glaze's bars, dock
//! and apps come on top exactly as they do above Explorer.
//!
//! - `<glaze-core.exe>`: Windows' sign-in; see `start`.
//! - `--desktop [--no-store-apps]`: the desktop itself, started by the first.
//! - `--explorer`: gives the desktop back to Explorer, now and at the next sign-in.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod appbars;
mod bands;
mod desktop;
mod start;
mod startup;
mod store_apps;
mod tray;

use std::sync::mpsc::channel;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};
use windows::Win32::System::ProcessStatus::EmptyWorkingSet;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_DWORD, RegSetKeyValueW};
use windows::Win32::System::Threading::{
    EVENT_MODIFY_STATE, GetCurrentProcess, OpenEventW, SetEvent, TerminateProcess,
};
use windows::core::w;

fn main() -> Result<()> {
    glaze_desktop::init_logging();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args[..] {
        ["--desktop"] => host(true),
        ["--desktop", "--no-store-apps"] => host(false),
        ["--explorer"] => start::go_back(),
        [core] if !core.starts_with('-') => start::run(core.as_ref()),
        _ => bail!("Glaze starts this program itself."),
    };
    if let Err(error) = &done {
        log::error!("{error:#}");
    }
    done
}

/// Hosts the desktop until this process is ended.
fn host(store_apps: bool) -> Result<()> {
    desktop::hide_minimized();
    let (made, is_made) = channel();
    let icons = std::thread::Builder::new().name("desktop".into()).spawn(move || desktop::run(&made))?;
    let taskbar = is_made.recv_timeout(Duration::from_secs(10)).context("the desktop didn't start")??;
    desktop::announce();
    desktop::show();
    tray::list_desktop(taskbar);
    desktop::watch_files();
    if store_apps {
        no_widgets_ahead();
        part("store apps", store_apps::run);
    }
    part("system items", store_apps::system_items);
    tray::announce();
    // Without the first process nobody would see this one fail: core starts both again.
    std::thread::spawn(|| {
        if glaze_tweaks::sign_in::wait_for_end() {
            log::warn!("the sign-in program ended: so does its desktop");
            // SAFETY: this process.
            let _ = unsafe { TerminateProcess(GetCurrentProcess(), 1) };
        }
    });
    // SAFETY: opened, set and closed here.
    unsafe {
        if let Ok(ready) = OpenEventW(EVENT_MODIFY_STATE, false, start::READY) {
            let _ = SetEvent(ready);
            let _ = CloseHandle(ready);
        }
    }
    std::thread::spawn(give_back);
    let _ = icons.join();
    // An ordinary end can hang in what Windows' parts leave behind.
    // SAFETY: this process.
    let _ = unsafe { TerminateProcess(GetCurrentProcess(), 1) };
    Ok(())
}

/// Gives back the memory that only the start needed: the shell's own parts and the graphics driver
/// they load fill many times what the desktop uses afterwards. Every hour once more, for what Task
/// View or a new screen took since; what is needed again comes back by itself.
fn give_back() {
    let mut wait = Duration::from_secs(3 * 60);
    loop {
        std::thread::sleep(wait);
        // HEAP_OPTIMIZE_RESOURCES_INFORMATION: version 1, no flags.
        let how = [1u32, 0];
        // SAFETY: documented requests for this process alone; the struct is a local of the size given.
        unsafe {
            let _ = HeapSetInformation(None, HeapOptimizeResources, Some((&raw const how).cast()), size_of_val(&how));
            let _ = EmptyWorkingSet(GetCurrentProcess());
        }
        wait = Duration::from_secs(60 * 60);
    }
}

/// Runs a part of Windows on a thread of its own; the desktop goes on without one that fails.
fn part(name: &'static str, run: fn() -> Result<()>) {
    let thread = std::thread::Builder::new().name(name.into()).spawn(move || {
        if let Err(error) = run() {
            log::error!("{name}: {error:#}");
        }
    });
    if let Err(error) = thread {
        log::error!("{name}: {error}");
    }
}

/// Windows loads its widgets board a minute after sign-in and asks Explorer's taskbar about it;
/// without one that ends the process. Core notes the value from before for undoing.
fn no_widgets_ahead() {
    let off = 0u32;
    // SAFETY: a local of the size given, in the person's own part of the registry.
    let set = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Dsh"),
            w!("IsPrelaunchEnabled"),
            REG_DWORD.0,
            Some((&raw const off).cast()),
            4,
        )
    };
    if set.is_err() {
        log::warn!("keeping Windows' widgets from loading ahead: {set:?}");
    }
}
