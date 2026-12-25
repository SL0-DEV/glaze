//! Signing in without Explorer (docs/no-explorer.md): Windows starts `glaze-logon` in its place,
//! through the per-user `Shell` value that Windows has for this (no administrator, only this
//! account). Opt-in (`experimental.without_explorer`), from the next sign-in on, and undone from
//! its own journal, `%LOCALAPPDATA%\glaze\undo-sign-in.json`, which outlives the run.
//!
//! The program runs from a copy beside the journal: Windows holds a running program's file, and
//! an update of Glaze must not wait for the person to sign out.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{
    INFINITE, OpenMutexW, ReleaseMutex, SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetSystemMetrics, SM_SHUTTINGDOWN};
use windows::core::{PCWSTR, w};

use crate::palette::local_dir;
use crate::registry::Registry;
use crate::undo::{Store, Undo, Value, Write};

pub const PROGRAM: &str = "glaze-logon.exe";
pub const WINLOGON: &str = r"Software\Microsoft\Windows NT\CurrentVersion\Winlogon";
const EXPLORER: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer";

/// Held by `glaze-logon` in a session it was started for.
pub const SESSION: PCWSTR = w!("Local\\glaze-logon");

/// What the next sign-in and core need to know about this one: no file when all is well, else
/// Glaze's version and either how many starts in a row did not last or that the PC went back to
/// Explorer because of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Tried {
        /// Starts in a row that didn't last, the running one included.
        ends: u32,
        /// How sure it is that the desktop itself is to blame: a session cut off early (a power
        /// cut, a reset) counts one, a desktop that was seen to end counts [`SURE`].
        marks: u32,
    },
    WentBack,
}

/// From so many marks on, what was left out stays out until the next version.
pub const SURE: u32 = 2;

impl State {
    pub const FINE: Self = Self::Tried { ends: 0, marks: 0 };
}

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn folder() -> Result<PathBuf> {
    Ok(local_dir()?.join("logon"))
}

/// A new version starts over: what failed may be repaired in it.
fn parse(text: &str) -> State {
    match text.trim().split_once(' ') {
        Some((VERSION, "explorer")) => State::WentBack,
        Some((VERSION, tried)) => {
            let mut numbers = tried.split(' ').map(|n| n.parse().unwrap_or(0));
            State::Tried { ends: numbers.next().unwrap_or(0), marks: numbers.next().unwrap_or(0) }
        }
        _ => State::FINE,
    }
}

pub fn state() -> State {
    let text = folder().ok().and_then(|f| std::fs::read_to_string(f.join("state")).ok());
    parse(&text.unwrap_or_default())
}

pub fn note(state: State) {
    let write = || -> Result<()> {
        let folder = folder()?;
        let file = folder.join("state");
        let text = match state {
            State::FINE if !file.exists() => return Ok(()),
            State::FINE => return Ok(std::fs::remove_file(file)?),
            State::Tried { ends, marks } => format!("{VERSION} {ends} {marks}"),
            State::WentBack => format!("{VERSION} explorer"),
        };
        std::fs::create_dir_all(&folder)?;
        Ok(std::fs::write(file, text)?)
    };
    if let Err(error) = write() {
        log::warn!("noting how signing in went: {error:#}");
    }
}

/// Whether this session runs without Explorer.
pub fn running() -> bool {
    // SAFETY: an existing mutex, opened and closed.
    unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, SESSION).is_ok_and(|mutex| CloseHandle(mutex).is_ok()) }
}

/// Waits until `glaze-logon` ends, however it does. Whether it ran at all.
pub fn wait_for_end() -> bool {
    // SAFETY: an existing mutex; one its owner left is ours for the moment, and given on.
    unsafe {
        let Ok(mutex) = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, SESSION) else {
            return false;
        };
        WaitForSingleObject(mutex, INFINITE);
        let _ = ReleaseMutex(mutex);
        let _ = CloseHandle(mutex);
    }
    true
}

/// Starts `glaze-logon` again whenever it ends and leaves no desktop: Windows does that for
/// Explorer only, and a task manager ends any program. Returns once Explorer has the session.
pub fn keep(core: &Path) {
    while wait_for_end() {
        // Its desktop goes with it, or Explorer's has come before.
        std::thread::sleep(Duration::from_secs(1));
        // SAFETY: queries.
        if unsafe { !GetShellWindow().is_invalid() || GetSystemMetrics(SM_SHUTTINGDOWN) != 0 } {
            return;
        }
        log::warn!("the sign-in program ended; starting it again");
        let started = folder().and_then(|f| Ok(Command::new(f.join(PROGRAM)).arg(core).spawn()?));
        if let Err(error) = started {
            log::error!("starting the sign-in program again: {error:#}");
            return;
        }
        let begin = std::time::Instant::now();
        while !running() && begin.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Gives a session without Explorer its desktop and taskbar back, for when Glaze's go away.
/// Whether it was one.
pub fn bring_explorer_back() -> Result<bool> {
    if !running() {
        return Ok(false);
    }
    Command::new(folder()?.join(PROGRAM)).arg("--explorer").spawn().context("asking for Explorer")?;
    Ok(true)
}

fn dword(key: &'static str, name: &'static str, value: u32) -> Write {
    Write { key, name, value: Value::Dword(value) }
}

/// `program` in Explorer's place, and Windows' own parts that only Explorer can show off: they
/// would take the keyboard and show nothing.
fn writes(program: &Path, core: &Path) -> Result<Vec<Write>> {
    let line = format!("\"{}\" \"{}\"", program.display(), core.display());
    ensure!(!line.contains(','), "Windows can't start a program from a folder with a comma in its name");
    Ok(vec![
        // The widgets board loading itself ahead ends the process that hosts the desktop.
        dword(r"Software\Microsoft\Windows\CurrentVersion\Dsh", "IsPrelaunchEnabled", 0),
        // Alt+Tab is Windows' plain one where Glaze's isn't running.
        dword(EXPLORER, "AltTabSettings", 1),
        // No picker for the other half after snapping a window.
        dword(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced", "SnapAssist", 0),
        // Last: with it, everything else is in place.
        Write { key: WINLOGON, name: "Shell", value: Value::String(line) },
    ])
}

pub struct SignIn<S = Registry> {
    undo: Undo<S>,
    folder: PathBuf,
}

impl SignIn {
    pub fn new() -> Result<Self> {
        Ok(Self::with(Registry, local_dir()?.join("undo-sign-in.json"), folder()?))
    }
}

impl<S: Store> SignIn<S> {
    fn with(store: S, journal: PathBuf, folder: PathBuf) -> Self {
        Self { undo: Undo::new(store, journal, Duration::ZERO), folder }
    }

    /// Has the next sign-in go without Explorer, with the programs in `glaze`, or with it again.
    /// Whether that changed anything.
    pub fn set(&mut self, on: bool, glaze: &Path) -> Result<bool> {
        if !on {
            return self.undo.restore_if_unchanged();
        }
        let program = self.folder.join(PROGRAM);
        place(&glaze.join(PROGRAM), &program).context("putting the sign-in program in place")?;
        self.undo.apply(&writes(&program, &glaze.join("glaze-core.exe"))?)
    }
}

/// Copies a program that may be running from where it goes. The running one moves into a folder of
/// its own and keeps its file's name, by which the bars know the process that hosts the desktop.
fn place(from: &Path, to: &Path) -> Result<()> {
    let (folder, name) = (to.parent().context("no folder")?, to.file_name().context("no name")?);
    let mut before = (1..10).map(|n| folder.join(format!("before-{n}")));
    // What still runs can't be removed.
    before.clone().for_each(|f| drop(std::fs::remove_dir_all(f)));
    let new = std::fs::read(from).with_context(|| format!("reading {}", from.display()))?;
    if std::fs::read(to).is_ok_and(|old| old == new) {
        return Ok(());
    }
    std::fs::create_dir_all(folder)?;
    let next = to.with_extension("new");
    std::fs::write(&next, new)?;
    if !to.exists() {
        return Ok(std::fs::rename(&next, to)?);
    }
    let before = before.find(|f| !f.exists()).context("too many older ones still run")?;
    std::fs::create_dir(&before)?;
    std::fs::rename(to, before.join(name))?;
    std::fs::rename(&next, to).inspect_err(|_| drop(std::fs::rename(before.join(name), to)))?;
    let _ = std::fs::remove_dir_all(&before);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::undo::tests::{Memory, Scratch};

    #[test]
    fn only_this_versions_note_counts() {
        assert_eq!(parse(&format!("{VERSION} 2 1\r\n")), State::Tried { ends: 2, marks: 1 });
        assert_eq!(parse(&format!("{VERSION} 2\r\n")), State::Tried { ends: 2, marks: 0 });
        assert_eq!(parse(&format!("{VERSION} explorer")), State::WentBack);
        assert_eq!(parse("0.0.1 explorer"), State::FINE);
        assert_eq!(parse(""), State::FINE);
    }

    #[test]
    fn switching_it_off_leaves_windows_as_it_was() {
        let scratch = Scratch::new("sign-in");
        let (glaze, folder) = (scratch.0.join("Glaze"), scratch.0.join("logon"));
        std::fs::create_dir_all(&glaze).unwrap();
        let registry = Memory::default();
        let mut store = registry.clone();
        store.write(EXPLORER, "AltTabSettings", &Value::Dword(0)).unwrap();
        let mut sign_in = SignIn::with(registry.clone(), scratch.0.join("undo.json"), folder.clone());

        assert!(sign_in.set(true, &glaze).is_err(), "nothing to start: Explorer stays");
        assert_eq!(registry.read(WINLOGON, "Shell").unwrap(), None);

        std::fs::write(glaze.join(PROGRAM), "one").unwrap();
        assert!(sign_in.set(true, &glaze).unwrap());
        let line = format!("\"{}\" \"{}\"", folder.join(PROGRAM).display(), glaze.join("glaze-core.exe").display());
        assert_eq!(registry.read(WINLOGON, "Shell").unwrap(), Some(Value::String(line)));
        assert!(!sign_in.set(true, &glaze).unwrap());

        // An update brings another program; the copy follows.
        std::fs::write(glaze.join(PROGRAM), "two").unwrap();
        sign_in.set(true, &glaze).unwrap();
        assert_eq!(std::fs::read_to_string(folder.join(PROGRAM)).unwrap(), "two");

        assert!(sign_in.set(false, &glaze).unwrap());
        assert_eq!(registry.read(WINLOGON, "Shell").unwrap(), None);
        assert_eq!(registry.read(EXPLORER, "AltTabSettings").unwrap(), Some(Value::Dword(0)));
        assert!(!sign_in.set(false, &glaze).unwrap());
    }

    #[test]
    fn a_running_program_is_replaced_and_keeps_its_name() {
        let scratch = Scratch::new("sign-in-running");
        let folder = scratch.0.join("logon");
        let (new, program) = (scratch.0.join("new"), folder.join(PROGRAM));
        let windows = std::env::var("SystemRoot").unwrap();
        place(&Path::new(&windows).join(r"System32\ping.exe"), &program).unwrap();
        let run = || {
            let mut ping = Command::new(&program);
            ping.args(["-n", "60", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap()
        };
        let mut running = [run(), run()];

        // Two updates before the person signs out.
        for text in ["two", "three"] {
            std::fs::write(&new, text).unwrap();
            place(&new, &program).unwrap();
            assert_eq!(std::fs::read_to_string(&program).unwrap(), text);
        }
        assert!(folder.join("before-1").join(PROGRAM).exists());
        assert!(!folder.join("before-2").exists(), "nothing runs from there");

        running.iter_mut().for_each(|p| drop((p.kill(), p.wait())));
        place(&new, &program).unwrap();
        assert!(!folder.join("before-1").exists());
    }
}
