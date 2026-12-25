//! The part Windows starts at sign-in. It starts the desktop in a process of its own, starts it
//! again when it ends, and goes back to Explorer when that keeps happening: whatever goes wrong,
//! the person gets a desktop.

use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use glaze_bars::taskbar::{JournalLease, Taskbar};
use glaze_tweaks::sign_in::{self, State};
use windows::Win32::Foundation::*;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetSystemMetrics, SM_SHUTTINGDOWN};
use windows::core::{PCWSTR, w};

/// Set by the desktop process once the desktop is there.
pub const READY: PCWSTR = w!("Local\\glaze-logon-ready");
/// Set by `glaze-logon --explorer`.
const EXPLORER: PCWSTR = w!("Local\\glaze-logon-explorer");

const WINLOGON: PCWSTR = w!("Software\\Microsoft\\Windows NT\\CurrentVersion\\Winlogon");
const SHELL: PCWSTR = w!("Shell");

/// A desktop that isn't there by then isn't coming.
const APPEARS: Duration = Duration::from_secs(15);
/// A start is trusted after this long; what fails in Windows' own parts fails within a minute.
const LASTS: Duration = Duration::from_secs(120);
const HOUR: Duration = Duration::from_secs(3600);

#[derive(Debug, PartialEq, Eq)]
enum Next {
    Everything,
    /// Settings and other Store apps won't open, and windows don't snap; all else works.
    WithoutStoreApps,
    Explorer,
}

/// Decides how to go on after the desktop ended.
#[derive(Debug, Default)]
struct Ends {
    /// Starts in a row that didn't last.
    early: u32,
    /// How sure it is that the desktop is to blame (`sign_in::State`).
    marks: u32,
    /// When the others ended, within the last hour.
    late: Vec<Duration>,
}

impl Ends {
    /// From the note of the sign-ins before.
    fn from(state: State) -> Self {
        let State::Tried { ends, marks } = state else { return Self::default() };
        // Nobody was left to clear the note: that session was cut off, for whatever reason.
        Self { early: ends, marks: marks + u32::from(ends > 0), ..Self::default() }
    }

    /// The note while a start runs that may take the whole session with it.
    fn trying(&self) -> State {
        State::Tried { ends: self.early + 1, marks: self.marks }
    }

    /// The note once a start has lasted. What was left out for a mere guess is tried again at the
    /// next sign-in.
    fn lasted(&self) -> State {
        let ends = if self.marks >= sign_in::SURE { self.early } else { 0 };
        State::Tried { ends, marks: self.marks }
    }

    fn next(&self) -> Next {
        match self.early {
            0 => Next::Everything,
            1 => Next::WithoutStoreApps,
            _ => Next::Explorer,
        }
    }

    /// It ended `now`, after it had `run` so long.
    fn ended(&mut self, now: Duration, run: Duration) {
        if run < LASTS {
            self.early += 1;
            self.marks += sign_in::SURE;
            return;
        }
        self.late.retain(|at| now - *at < HOUR);
        self.late.push(now);
        if self.late.len() > 3 {
            self.early = 2;
        }
    }
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: ours, closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn event(name: PCWSTR) -> Result<Handle> {
    // SAFETY: an event that resets itself.
    Ok(Handle(unsafe { CreateEventW(None, false, false, name) }.context("making an event")?))
}

/// Which of these is set or has ended, if one is in time.
fn wait(handles: &[HANDLE], time: Option<Duration>) -> Option<usize> {
    let time = time.map_or(INFINITE, |t| t.as_millis() as u32);
    // SAFETY: open handles.
    let first = unsafe { WaitForMultipleObjects(handles, false, time) }.0;
    (first < handles.len() as u32).then_some(first as usize)
}

/// The whole session: starts the desktop, then Glaze itself (`core`), and stays until the person
/// signs out.
pub fn run(core: &Path) -> Result<()> {
    // SAFETY: a mutex held until this process ends.
    let _one = Handle(unsafe { CreateMutexW(None, true, sign_in::SESSION) }?);
    // SAFETY: queries.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        log::info!("already running for this session");
        return Ok(());
    }
    // SAFETY: a query.
    if !unsafe { GetShellWindow() }.is_invalid() {
        log::info!("a desktop is there already");
        return Ok(());
    }
    if !core.is_file() {
        log::error!("Glaze is no longer there: Explorer from now on");
        return explorer(false);
    }
    let (ready, back) = (event(READY)?, event(EXPLORER)?);
    std::thread::spawn(|| {
        if shift_is_held() {
            log::info!("Shift is held: Explorer this time");
            let _ = go_back();
        }
    });
    let begin = Instant::now();
    let mut ends = Ends::from(sign_in::state());
    let mut programs_started = false;
    loop {
        let store_apps = match ends.next() {
            Next::Explorer => {
                log::error!("the desktop keeps ending: going back to Explorer");
                sign_in::note(State::WentBack);
                return explorer(false);
            }
            next => next == Next::Everything,
        };
        sign_in::note(ends.trying());
        let start = Instant::now();
        let mut desktop = desktop_process(store_apps)?;
        let process = HANDLE(desktop.as_raw_handle());
        let mut event = wait(&[process, back.0, ready.0], Some(APPEARS));
        if event == Some(2) {
            log::info!("the desktop is there after {} ms, Store apps: {store_apps}", start.elapsed().as_millis());
            if !std::mem::replace(&mut programs_started, true) {
                // It runs once per session; the one Windows starts itself then ends at once.
                if let Err(error) = Command::new(core).spawn() {
                    log::error!("starting Glaze: {error}");
                }
                std::thread::spawn(|| {
                    if let Err(error) = crate::startup::run() {
                        log::warn!("starting the programs that start with Windows: {error:#}");
                    }
                });
            }
            event = wait(&[process, back.0], Some(LASTS));
            if event.is_none() {
                sign_in::note(ends.lasted());
                event = wait(&[process, back.0], None);
            }
        }
        // SAFETY: a query.
        if unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) } != 0 {
            return Ok(());
        }
        let _ = desktop.kill();
        let code = desktop.wait().ok().and_then(|s| s.code());
        if event == Some(1) {
            log::info!("asked to go back to Explorer");
            sign_in::note(State::FINE);
            return explorer(true);
        }
        log::error!("the desktop ended after {} s ({:#x})", start.elapsed().as_secs(), code.unwrap_or(0));
        ends.ended(begin.elapsed(), start.elapsed());
    }
}

/// Whether Shift stays down in the first seconds. The sign-in screen has the keyboard at the
/// very start, and a key says nothing here until it is ours.
fn shift_is_held() -> bool {
    const STEP: Duration = Duration::from_millis(50);
    let mut held = 0;
    for _ in 0..50 {
        // SAFETY: a query.
        let down = unsafe { GetAsyncKeyState(VK_SHIFT.0 as i32) } < 0;
        held = if down { held + 1 } else { 0 };
        if held == 8 {
            return true;
        }
        std::thread::sleep(STEP);
    }
    false
}

/// Signing out soon after signing in is no failed start.
pub fn signing_out() {
    if let State::Tried { ends, marks } = sign_in::state() {
        sign_in::note(State::Tried { ends: ends.saturating_sub(1), marks });
    }
}

/// Gives the desktop back to Explorer for this session.
pub fn go_back() -> Result<()> {
    // SAFETY: opened, set and closed here.
    let running = unsafe {
        OpenEventW(EVENT_MODIFY_STATE, false, EXPLORER).map(Handle).is_ok_and(|event| SetEvent(event.0).is_ok())
    };
    if running {
        return wait_for_desktop();
    }
    // SAFETY: a query.
    if unsafe { GetShellWindow() }.is_invalid() { explorer(true) } else { Ok(()) }
}

fn desktop_process(store_apps: bool) -> Result<Child> {
    let mut command = Command::new(std::env::current_exe()?);
    command.arg("--desktop");
    if !store_apps {
        command.arg("--no-store-apps");
    }
    command.spawn().context("starting the desktop")
}

/// Starts Explorer as the desktop: for this session, or for good. It takes that part only while
/// it is the sign-in program, so ours steps aside meanwhile.
fn explorer(this_session: bool) -> Result<()> {
    let ours = our_value();
    if ours.is_some() {
        // SAFETY: a value in the person's own part of the registry; the names are literals.
        let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, WINLOGON, SHELL) };
    }
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let started = Command::new(Path::new(&windows).join("explorer.exe")).spawn().context("starting Explorer");
    let done = started.and_then(|_| wait_for_desktop());
    if let Some(value) = ours.filter(|_| this_session) {
        write_value(&value);
    }
    done?;
    if let Err(error) = give_taskbar_back() {
        log::warn!("the taskbar as it was before Glaze: {error:#}");
    }
    Ok(())
}

/// Explorer starts with the taskbar hidden as Glaze left it, and nobody else may be there to put
/// it back. While the bars run it is theirs to do.
fn give_taskbar_back() -> Result<()> {
    let Some(_lease) = JournalLease::try_acquire(Duration::from_secs(5))? else {
        return Ok(());
    };
    let mut taskbar = Taskbar::native()?;
    let begin = Instant::now();
    // The taskbar comes a moment after the desktop.
    while let Err(error) = taskbar.restore() {
        if begin.elapsed() > Duration::from_secs(20) {
            return Err(error);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

fn wait_for_desktop() -> Result<()> {
    let begin = Instant::now();
    while begin.elapsed() < Duration::from_secs(20) {
        // SAFETY: a query.
        if !unsafe { GetShellWindow() }.is_invalid() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    anyhow::bail!("Explorer showed no desktop")
}

/// The sign-in program, if it is this one.
fn our_value() -> Option<Vec<u16>> {
    let mut text = [0u16; 1024];
    let mut size = size_of_val(&text) as u32;
    // SAFETY: a buffer of the size given.
    let read = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, WINLOGON, SHELL, RRF_RT_REG_SZ, None, Some(text.as_mut_ptr().cast()), Some(&mut size))
    };
    let text = text.get(..size as usize / 2).filter(|_| read.is_ok())?;
    String::from_utf16_lossy(text).to_lowercase().contains(sign_in::PROGRAM).then(|| text.to_vec())
}

fn write_value(text: &[u16]) {
    // SAFETY: the text with its end, as it was read.
    let written = unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, WINLOGON, SHELL, REG_SZ.0, Some(text.as_ptr().cast()), size_of_val(text) as u32)
    };
    if written.is_err() {
        log::warn!("keeping the sign-in program: {written:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    #[test]
    fn two_starts_that_do_not_last_lead_to_explorer() {
        let mut ends = Ends::default();
        assert_eq!(ends.next(), Next::Everything);
        ends.ended(s(66), s(66));
        assert_eq!(ends.next(), Next::WithoutStoreApps);
        ends.ended(s(70), s(4));
        assert_eq!(ends.next(), Next::Explorer);
    }

    #[test]
    fn one_power_cut_does_not_leave_store_apps_out_for_good() {
        // Cut off in the first minutes: the next session goes without, the one after tries again.
        let cut = Ends::from(Ends::default().trying());
        assert_eq!(cut.next(), Next::WithoutStoreApps);
        let again = Ends::from(cut.lasted());
        assert_eq!(again.next(), Next::Everything);
        // A second time is a pattern: without, and it stays that way.
        let twice = Ends::from(again.trying());
        assert_eq!(twice.next(), Next::WithoutStoreApps);
        assert_eq!(Ends::from(twice.lasted()).next(), Next::WithoutStoreApps);
    }

    #[test]
    fn a_desktop_seen_to_end_stays_without_what_ended_it() {
        let mut ends = Ends::default();
        ends.ended(s(20), s(20));
        assert_eq!(ends.next(), Next::WithoutStoreApps);
        assert_eq!(Ends::from(ends.lasted()).next(), Next::WithoutStoreApps);
        // Cut off as well while it was reduced: Explorer.
        assert_eq!(Ends::from(ends.trying()).next(), Next::Explorer);
    }

    #[test]
    fn a_desktop_that_lasted_comes_back_but_not_forever() {
        let mut ends = Ends::default();
        for hour in 1..10 {
            ends.ended(s(hour * 4000), s(4000));
            assert_eq!(ends.next(), Next::Everything, "once in more than an hour is no pattern");
        }
        for minutes in [5, 10, 15] {
            assert_eq!(ends.next(), Next::Everything);
            ends.ended(s(36_000 + minutes * 60), s(300));
        }
        assert_eq!(ends.next(), Next::Explorer);
    }
}
