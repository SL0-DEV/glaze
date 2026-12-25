//! Foreground first (`system.foreground_first`, on by default): while the processor is full, the
//! app in front goes first. Busy background apps drop to idle priority, where they still get
//! every core nothing else wants, and the console programs the app in front runs itself (a
//! build) drop one step, below its window. Focusing a lowered app puts it back at once.
//!
//! Only Windows' own priority classes, from outside: nothing is injected, and games, anti-cheat
//! programs and Windows' own are never opened for writing ([`Untouchable`]). No EcoQoS either
//! (it costs more energy per unit of work on desktop Ryzen; docs/system.md).
//!
//! Install on a message-pumping thread; [`governor`] is that thread. One message-only window
//! with a 1 s timer that reads `GetSystemTimes`; processes are only listed while the processor
//! is full. One foreground WinEvent hook. Lowered processes are journaled to
//! `%LOCALAPPDATA%\glaze\foreground-first-<session>.json` *before* they are lowered, and put
//! back on drop, or by the next start after a crash. One session mutex owns that journal.

mod policy;
mod snapshot;
mod sound;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_INVALID_PARAMETER, FILETIME, HANDLE, HWND, LPARAM, LRESULT, MAX_PATH,
    WAIT_ABANDONED, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::SystemInformation::{GetSystemTimeAsFileTime, GetWindowsDirectoryW};
use windows::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, CreateMutexW, GetCurrentThread, GetPriorityClass,
    GetProcessTimes, IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, OpenProcess,
    PROCESS_ACCESS_RIGHTS, PROCESS_CREATION_FLAGS, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, QueryFullProcessImageNameW,
    ReleaseMutex, SetPriorityClass, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
    WaitForSingleObject,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, EVENT_SYSTEM_FOREGROUND, EnumChildWindows,
    GetForegroundWindow, GetWindowThreadProcessId, HWND_MESSAGE, IsWindowVisible, KillTimer,
    RegisterClassW, SetCoalescableTimer, SetTimer, WINDOW_EX_STYLE, WINDOW_STYLE, WINEVENT_OUTOFCONTEXT, WM_TIMER,
    WNDCLASSW,
};
use windows::core::{BOOL, PWSTR, w};

use crate::registry::Registry;
use crate::undo::{Store, Value};
use crate::worker::Worker;
use policy::{Input, Key, LINEAGE, Level, Lowered, Plan, Tracked};
use snapshot::{Snapshot, SystemTimes};

/// Share of all processors busy over one tick that counts as saturated.
pub const BUSY_SHARE: f64 = 0.70;
const TICK: usize = 1;
const TICK_MS: u32 = 1000;
/// How far Windows may move a tick, to join other wake-ups.
const TICK_SLACK_MS: u32 = 250;
/// One short extra tick after the first busy one: it measures who is using the processor.
const SOON: usize = 2;
const SOON_MS: u32 = 250;
/// After this long without saturation, everything goes back to normal: lowering only lasts
/// while it matters, which also bounds how long children have to be told apart.
const CALM_RESTORE: Duration = Duration::from_secs(30);
/// The journal is written before anything is lowered. Other news (children, exits) can wait:
/// recovery finds children by itself.
const JOURNAL_EVERY: Duration = Duration::from_secs(10);
/// How long the list of programs with sound is good for.
const SOUND_EVERY: Duration = Duration::from_secs(3);

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

struct State {
    window: HWND,
    exempt: Vec<String>,
    session: u32,
    untouchable: Untouchable,
    journal: PathBuf,
    /// The journal misses some news; `written` is when it was last complete.
    stale: bool,
    written: Instant,
    lowered: Lowered,
    /// Processes we may not or cannot lower (system path, access denied): not retried.
    refused: HashSet<Key>,
    /// Which processes of the app in front are console programs.
    console: HashMap<Key, bool>,
    sound: Vec<u32>,
    sound_read: Option<Instant>,
    /// The app in front. Launchers (the desktop, Glaze's own panels) don't count: the app they
    /// opened over stays first.
    foreground: Option<u32>,
    /// Only these program names are ever lowered (live tests on a shared machine).
    only: Option<Vec<String>>,
    times: SystemTimes,
    calm_since: Option<Instant>,
    /// The last busy tick's snapshot, for CPU deltas. Dropped (with its buffer) when calm.
    previous: Option<(Snapshot, Instant)>,
    buffer: Vec<u8>,
}

#[derive(Default, Serialize, Deserialize)]
struct Journal {
    lowered: Vec<(Key, Tracked)>,
}

/// Owns the journal for this session: one governor (or one recovery) at a time.
struct Lease(HANDLE);

impl Lease {
    fn acquire() -> Result<Self> {
        // SAFETY: session-local named mutex, closed (and released) on drop.
        let handle =
            unsafe { CreateMutexW(None, false, w!("Local\\glaze.foreground-first.v1"))? };
        // SAFETY: valid owned handle, zero timeout.
        let acquired = unsafe { WaitForSingleObject(handle, 0) };
        if !matches!(acquired, WAIT_OBJECT_0 | WAIT_ABANDONED) {
            // SAFETY: not acquired, so only close.
            let _ = unsafe { CloseHandle(handle) };
            bail!("another foreground-first governor owns the journal");
        }
        Ok(Self(handle))
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        // SAFETY: acquired on this thread above.
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

/// While alive, keeps the foreground app ahead of busy background apps. Bound to the
/// installing thread, which must pump messages. Drop puts every lowered process back.
pub struct ForegroundFirst {
    window: HWND,
    hook: HWINEVENTHOOK,
    _thread: PhantomData<Rc<()>>,
    // Dropped last: the journal stays ours until everything is restored.
    _lease: Lease,
}

impl ForegroundFirst {
    /// Also puts back what a crashed run left lowered; what it cannot restore yet is kept
    /// and retried.
    pub fn start(exempt: Vec<String>) -> Result<Self> {
        Self::start_scoped(exempt, None)
    }

    /// [`start`](Self::start), lowering only the named programs. For live tests on a machine
    /// other work shares; never used by core.
    #[doc(hidden)]
    pub fn start_scoped(exempt: Vec<String>, only: Option<Vec<String>>) -> Result<Self> {
        ensure!(
            STATE.with_borrow(|state| state.is_none()),
            "foreground first already installed on this thread"
        );
        let lease = Lease::acquire()?;
        let session = session()?;
        let journal = journal_path(session)?;
        let unresolved = recover(&journal);
        STATE.with_borrow_mut(|state| {
            *state = Some(State {
                window: HWND::default(),
                exempt,
                session,
                untouchable: Untouchable::read(),
                journal,
                stale: false,
                written: Instant::now(),
                lowered: unresolved,
                refused: HashSet::new(),
                console: HashMap::new(),
                sound: Vec::new(),
                sound_read: None,
                foreground: foreground_pid(None),
                only: only.map(|names| names.iter().map(|n| n.to_lowercase()).collect()),
                times: SystemTimes::now().unwrap_or_else(|_| SystemTimes::zero()),
                calm_since: None,
                previous: None,
                buffer: Vec::new(),
            })
        });
        let mut this = Self {
            window: HWND::default(),
            hook: HWINEVENTHOOK::default(),
            _thread: PhantomData,
            _lease: lease,
        };
        // SAFETY: process module is loaded for the lifetime of this code.
        let instance = unsafe { GetModuleHandleW(None)? };
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: w!("glaze-foreground-first"),
            ..Default::default()
        };
        // SAFETY: static class strings/callback; already registered (restart) is fine.
        unsafe { RegisterClassW(&class) };
        // SAFETY: message-only window for the timer; destroyed in drop on this thread.
        this.window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class.lpszClassName,
                w!(""),
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(instance.into()),
                None,
            )?
        };
        STATE.with_borrow_mut(|state| {
            if let Some(state) = state {
                state.window = this.window;
            }
        });
        // SAFETY: our window; the timer dies with it.
        if unsafe { SetCoalescableTimer(Some(this.window), TICK, TICK_MS, None, TICK_SLACK_MS) }
            == 0
        {
            bail!("foreground first SetCoalescableTimer failed");
        }
        // SAFETY: static out-of-context callback, unhooked in drop on this thread.
        this.hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(on_foreground),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        if this.hook.is_invalid() {
            bail!("foreground first SetWinEventHook failed");
        }
        Ok(this)
    }

    /// Puts back what a crashed run left lowered, without starting anything. Core calls this
    /// when the feature is off, so turning it off after a crash still restores everything.
    pub fn recover() {
        // A live governor owns its journal; never "recover" from under it.
        let Ok(_lease) = Lease::acquire() else {
            return;
        };
        if let Ok(journal) = session().and_then(journal_path) {
            recover(&journal);
        }
    }

    /// Whether a crashed run left something to [`recover`](Self::recover).
    fn left_behind() -> bool {
        session().and_then(journal_path).is_ok_and(|path| path.exists())
    }

    /// How many processes are lowered right now (diagnostics).
    pub fn lowered(&self) -> usize {
        STATE.with_borrow(|state| {
            state.as_ref().map_or(0, |state| {
                state.lowered.values().filter(|t| t.gone.is_none()).count()
            })
        })
    }

    /// The process it currently protects as the foreground (diagnostics).
    pub fn foreground(&self) -> Option<u32> {
        STATE.with_borrow(|state| state.as_ref().and_then(|state| state.foreground))
    }

    /// Program names (`obs64.exe`) never to lower, besides the built-in list.
    pub fn set_exempt(&mut self, exempt: Vec<String>) {
        STATE.with_borrow_mut(|state| {
            if let Some(state) = state {
                state.exempt = exempt;
                state.refused.clear();
                // Restore newly exempt apps now, not on their next focus.
                state.reconcile();
            }
        });
    }
}

/// The governor on a thread of its own, so a full processor or a slow answer never holds up
/// core. That thread goes ahead of normal ones: it has to act exactly when nothing else gets a
/// turn.
#[derive(Default)]
pub struct Governor(Option<Worker<Vec<String>>>);

impl Governor {
    /// `Some(exempt)` runs it, `None` stops it and puts everything back, also what a crashed
    /// run left behind.
    pub fn set(&mut self, wanted: Option<Vec<String>>) {
        let Some(exempt) = wanted else {
            if self.0.take().is_none() && ForegroundFirst::left_behind() {
                ForegroundFirst::recover();
            }
            return;
        };
        if self.0.is_none() {
            self.0 = Worker::start("foreground-first", || {
                // SAFETY: this thread's own pseudo handle.
                let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
                let mut first: Option<ForegroundFirst> = None;
                Ok(move |exempt: Vec<String>| match &mut first {
                    Some(first) => first.set_exempt(exempt),
                    None => {
                        first = ForegroundFirst::start(exempt)
                            .inspect_err(|error| log::warn!("foreground first: {error:#}"))
                            .ok();
                    }
                })
            })
            .inspect_err(|error| log::warn!("foreground first: {error:#}"))
            .ok();
        }
        if let Some(worker) = &self.0 {
            worker.submit(exempt);
        }
    }
}

impl Drop for ForegroundFirst {
    fn drop(&mut self) {
        if !self.hook.is_invalid() {
            // SAFETY: our hook, on its installing thread.
            let _ = unsafe { UnhookWinEvent(self.hook) };
        }
        if !self.window.is_invalid() {
            // SAFETY: our window and timer, created on this thread.
            unsafe {
                let _ = KillTimer(Some(self.window), TICK);
                let _ = DestroyWindow(self.window);
            }
        }
        if let Some(state) = STATE.with_borrow_mut(Option::take) {
            let failed = restore_all(state.lowered);
            keep_or_remove_journal(&state.journal, &failed);
        }
    }
}

fn session() -> Result<u32> {
    let mut session = 0;
    // SAFETY: writable out parameter.
    unsafe { ProcessIdToSessionId(std::process::id(), &mut session)? };
    Ok(session)
}

/// One journal per desktop session, like the session mutex that owns it.
fn journal_path(session: u32) -> Result<PathBuf> {
    Ok(crate::palette::local_dir()?.join(format!("foreground-first-{session}.json")))
}

/// Puts back the processes a crashed run lowered (if still alive and still idle). Returns
/// what it could not restore yet (access denied), which stays journaled.
fn recover(journal: &Path) -> Lowered {
    let Ok(text) = std::fs::read_to_string(journal) else {
        return Lowered::new();
    };
    let Ok(old) = serde_json::from_str::<Journal>(&text) else {
        // Kept for a human: deleting it could strand idle processes.
        log::error!("foreground first: unreadable journal, set aside as .corrupt.json");
        let _ = std::fs::rename(journal, journal.with_extension("corrupt.json"));
        return Lowered::new();
    };
    let lowered: Lowered = old.lowered.into_iter().collect();
    log::info!(
        "foreground first: restoring {} processes from a previous run",
        lowered.len()
    );
    let failed = restore_all(lowered);
    keep_or_remove_journal(journal, &failed);
    failed
}

/// Restores every tracked process and the idle children they started, parents first, then
/// sweeps once more for children started meanwhile. Returns what is still unresolved: failed
/// restores, or every record when a snapshot was unavailable.
fn restore_all(lowered: Lowered) -> Lowered {
    let mut buffer = Vec::new();
    let Ok(first) = Snapshot::take(&mut buffer, None) else {
        // Blind: restore what we know, keep every record for later.
        for (&key, tracked) in &lowered {
            let _ = restore(key, tracked.level);
        }
        return lowered;
    };
    // Lineage for the sweeps: exited tracked processes are gone by now at the latest.
    let alive: HashSet<Key> = first.procs.iter().map(|p| p.key).collect();
    let now = filetime_now();
    let mut lineage = lowered.clone();
    for (key, tracked) in &mut lineage {
        if !alive.contains(key) {
            tracked.gone.get_or_insert(now);
        }
    }
    let mut failed = Lowered::new();
    // Children are decided before their parents change class, then restored parents first.
    let sweep = |snapshot: &Snapshot, lineage: &mut Lowered, failed: &mut Lowered| {
        for (key, level) in policy::lowered_or_inherited(&snapshot.procs, lineage) {
            let tracked = lineage.get(&key).cloned().unwrap_or_else(|| Tracked {
                since: key.created,
                gone: None,
                level,
                name: snapshot
                    .procs
                    .iter()
                    .find(|p| p.key == key)
                    .map_or_else(String::new, |p| p.name.clone()),
            });
            if restore(key, level) == Restored::Failed {
                failed.insert(key, tracked.clone());
            }
            lineage.insert(key, tracked);
        }
    };
    sweep(&first, &mut lineage, &mut failed);
    match Snapshot::take(&mut buffer, None) {
        Ok(second) => sweep(&second, &mut lineage, &mut failed),
        Err(error) => {
            log::warn!("foreground first: second sweep unavailable, keeping records: {error:#}");
            failed.extend(lowered);
        }
    }
    if !failed.is_empty() {
        log::warn!(
            "foreground first: {} processes could not be restored; kept for the next start",
            failed.len()
        );
    }
    failed
}

fn keep_or_remove_journal(journal: &Path, failed: &Lowered) {
    if failed.is_empty() {
        remove_journal(journal);
    } else if let Err(error) = write_journal(journal, failed) {
        log::error!("foreground first: journal: {error:#}");
    }
}

fn remove_journal(journal: &Path) {
    if let Err(error) = std::fs::remove_file(journal)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("foreground first: removing journal: {error}");
    }
}

fn write_journal(journal: &Path, lowered: &Lowered) -> Result<()> {
    let contents = Journal {
        lowered: lowered
            .iter()
            .map(|(&key, tracked)| (key, tracked.clone()))
            .collect(),
    };
    std::fs::create_dir_all(journal.parent().context("journal has no parent")?)?;
    let temp = journal.with_extension("json.tmp");
    std::fs::write(&temp, serde_json::to_vec(&contents)?)?;
    std::fs::rename(temp, journal)?;
    Ok(())
}

impl State {
    fn tick(&mut self) {
        let Ok(now) = SystemTimes::now() else {
            return;
        };
        let busy = now.busy_since(&self.times) >= BUSY_SHARE;
        self.times = now;
        if busy {
            self.calm_since = None;
        } else if self.calm_since.get_or_insert_with(Instant::now).elapsed() >= CALM_RESTORE
            && !self.lowered.is_empty()
        {
            self.restore_everything();
        }
        if busy {
            // Self-correct a missed or transient foreground event before deciding anything.
            // No visible foreground (mid-activation) keeps the last one protected.
            if let Some(current) = foreground_pid(None)
                && Some(current) != self.foreground
            {
                self.foreground_changed(current);
            }
        }
        if !busy {
            // Calm: nothing competes, so nothing to decide. Free the snapshot memory.
            self.previous = None;
            self.buffer = Vec::new();
            self.console = HashMap::new();
            self.write_news();
            return;
        }
        let previous = self.previous.take();
        if previous.is_none() {
            // The first busy tick only takes the baseline. Decide soon, not in a second, with
            // what was installed since the last time.
            self.untouchable = Untouchable::read();
            // SAFETY: our window; the timer dies with it.
            unsafe { SetTimer(Some(self.window), SOON, SOON_MS, None) };
        }
        let snapshot = match Snapshot::take(&mut self.buffer, previous.as_ref().map(|p| &p.0)) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                log::warn!("foreground first: {error:#}");
                return;
            }
        };
        let taken = Instant::now();
        let interval = previous.map_or(0, |(_, at)| (taken - at).as_nanos() as u64 / 100);
        let mut plan = self.plan(&snapshot, true, interval);
        // Who plays sound is only worth asking when something would wait for it.
        let matters = plan.lower.iter().any(|(_, level)| *level == Level::Idle)
            || self.lowered.values().any(|tracked| tracked.gone.is_none());
        if matters && self.sound_read.is_none_or(|at| at.elapsed() >= SOUND_EVERY) {
            self.sound = sound::programs();
            self.sound_read = Some(Instant::now());
            plan = self.plan(&snapshot, true, interval);
        }
        self.apply(plan, &snapshot);
        self.previous = Some((snapshot, taken));
    }

    fn plan(&mut self, snapshot: &Snapshot, busy: bool, interval: u64) -> Plan {
        let known = &mut self.console;
        policy::plan(
            &Input {
                procs: &snapshot.procs,
                session: self.session,
                front: self.foreground,
                lowered: &self.lowered,
                busy,
                interval,
                exempt: &self.exempt,
                sound: &self.sound,
            },
            &mut |p| *known.entry(p.key).or_insert_with(|| is_console(p.key.pid)),
        )
    }

    /// Back to normal after a calm spell; lowering resumes on the next saturation.
    fn restore_everything(&mut self) {
        let count = self.lowered.values().filter(|t| t.gone.is_none()).count();
        let failed = restore_all(std::mem::take(&mut self.lowered));
        if count > 0 {
            log::info!("foreground first: calm for {CALM_RESTORE:?}, restored {count} processes");
        }
        keep_or_remove_journal(&self.journal, &failed);
        self.lowered = failed;
    }

    fn foreground_changed(&mut self, pid: u32) {
        self.foreground = Some(pid);
        self.reconcile();
    }

    /// Restores what is now focused or exempt (no lowering): after a focus or exemption change.
    fn reconcile(&mut self) {
        // Exited records count too: their idle children may be the ones now focused.
        if self.lowered.is_empty() {
            return;
        }
        let mut buffer = Vec::new();
        let Ok(snapshot) = Snapshot::take(&mut buffer, None) else {
            return;
        };
        let plan = self.plan(&snapshot, false, 0);
        self.apply(plan, &snapshot);
    }

    fn apply(&mut self, plan: Plan, snapshot: &Snapshot) {
        let name = |key: &Key| {
            snapshot
                .procs
                .iter()
                .find(|p| p.key == *key)
                .map_or("?", |p| p.name.as_str())
        };
        let mut changed = !plan.adopt.is_empty() || !plan.release.is_empty();
        for key in plan.release {
            self.lowered.remove(&key);
        }
        let mut restored = Vec::new();
        for key in plan.restore {
            // Not tracked: a child that inherited, at whatever level it is now.
            let level = self.lowered.get(&key).map(|tracked| tracked.level).or_else(|| {
                let base = snapshot.procs.iter().find(|p| p.key == key)?.base_priority;
                [Level::Idle, Level::Below].into_iter().find(|level| level.base() == base)
            });
            let level = level.unwrap_or_default();
            match restore(key, level) {
                // Kept (and journaled, if it was only inherited) on failure: retried on the
                // next focus, on drop and by recovery.
                Restored::Failed => {
                    if let std::collections::hash_map::Entry::Vacant(entry) =
                        self.lowered.entry(key)
                    {
                        entry.insert(Tracked {
                            since: key.created,
                            gone: None,
                            level,
                            name: name(&key).to_owned(),
                        });
                        changed = true;
                    }
                }
                Restored::Done | Restored::Gone => {
                    self.lowered.remove(&key);
                    restored.push(key);
                    changed = true;
                }
            }
        }
        // Not worth a line: what only moves to another level.
        restored.retain(|key| !plan.lower.iter().any(|(lower, _)| lower == key));
        if !restored.is_empty() {
            log::info!("foreground first: restored {}", names(&restored, name));
        }
        for (key, level) in plan.adopt {
            self.lowered.insert(
                key,
                Tracked {
                    since: key.created,
                    gone: None,
                    level,
                    name: name(&key).to_owned(),
                },
            );
        }

        let candidates: Vec<(Key, Level)> = plan
            .lower
            .into_iter()
            // Still tracked: putting it back failed just now.
            .filter(|(key, _)| !self.refused.contains(key) && !self.lowered.contains_key(key))
            .filter(|(key, _)| {
                self.only
                    .as_ref()
                    .is_none_or(|only| only.iter().any(|n| n == name(key)))
            })
            .collect();
        // Focus may have moved while this tick snapshotted and planned: never lower on a stale
        // foreground. The queued foreground event replans; the next busy tick lowers.
        if !candidates.is_empty()
            && !foreground_pid(None).is_some_and(|now| Some(now) != self.foreground)
        {
            // Write-ahead: journal first, lower after. No journal, no lowering.
            let since = filetime_now();
            for &(key, level) in &candidates {
                self.lowered.insert(
                    key,
                    Tracked {
                        since,
                        gone: None,
                        level,
                        name: name(&key).to_owned(),
                    },
                );
            }
            if let Err(error) = write_journal(&self.journal, &self.lowered) {
                log::warn!("foreground first: journal unavailable, not lowering: {error:#}");
                for (key, _) in &candidates {
                    self.lowered.remove(key);
                }
            } else {
                self.written = Instant::now();
                self.stale = false;
                let (mut idle, mut below) = (Vec::new(), Vec::new());
                // Focus moving during the journal write or the batch stops the batch.
                // SAFETY: plain window query.
                let front = unsafe { GetForegroundWindow() };
                for (key, level) in candidates {
                    // SAFETY: plain window query.
                    if unsafe { GetForegroundWindow() } != front {
                        self.lowered.remove(&key);
                        continue;
                    }
                    match lower(key, level, &self.untouchable) {
                        Ok(true) => match level {
                            Level::Idle => idle.push(key),
                            Level::Below => below.push(key),
                        },
                        Ok(false) | Err(_) => {
                            self.lowered.remove(&key);
                            self.refused.insert(key);
                        }
                    }
                }
                changed = true;
                for (keys, how) in [(idle, "to the background"), (below, "below its window")] {
                    if !keys.is_empty() {
                        log::info!("foreground first: moved {how}: {}", names(&keys, name));
                    }
                }
            }
        }

        // Exited processes stay known for a while, for children they started before exiting.
        let alive: HashSet<Key> = snapshot.procs.iter().map(|p| p.key).collect();
        let now = filetime_now();
        let before = self.lowered.len();
        for (key, tracked) in &mut self.lowered {
            if !alive.contains(key) && tracked.gone.is_none() {
                tracked.gone = Some(now);
                changed = true;
            }
        }
        self.lowered
            .retain(|_, tracked| tracked.gone.is_none_or(|gone| now - gone < LINEAGE));
        self.refused.retain(|key| alive.contains(key));
        self.console.retain(|key, _| alive.contains(key));
        self.stale |= changed || self.lowered.len() != before;
        if self.lowered.is_empty() || self.written.elapsed() >= JOURNAL_EVERY {
            self.write_news();
        }
    }

    fn write_news(&mut self) {
        if !std::mem::take(&mut self.stale) {
            return;
        }
        self.written = Instant::now();
        keep_or_remove_journal(&self.journal, &self.lowered);
    }
}

/// "rustc.exe ×3, cargo.exe" for the log.
fn names<'a>(keys: &[Key], name: impl Fn(&Key) -> &'a str) -> String {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for key in keys {
        let n = name(key);
        match counts.iter_mut().find(|(seen, _)| *seen == n) {
            Some((_, count)) => *count += 1,
            None => counts.push((n, 1)),
        }
    }
    counts
        .iter()
        .map(|&(n, count)| {
            if count > 1 {
                format!("{n} ×{count}")
            } else {
                n.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// An open process handle, checked to be the instance `key` names.
struct Process(HANDLE);

impl Process {
    fn open(key: Key, rights: PROCESS_ACCESS_RIGHTS) -> Result<Self> {
        // SAFETY: closed on drop.
        let process = Self(unsafe {
            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | rights, false, key.pid)?
        });
        let (mut created, mut exit, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        // SAFETY: valid handle, writable out parameters.
        unsafe { GetProcessTimes(process.0, &mut created, &mut exit, &mut kernel, &mut user)? };
        let created =
            (u64::from(created.dwLowDateTime) | (u64::from(created.dwHighDateTime) << 32)) as i64;
        if created != key.created {
            return Err(Replaced.into());
        }
        Ok(process)
    }

    fn open_query(pid: u32) -> Result<Self> {
        // SAFETY: query-only handle, closed on drop.
        Ok(Self(unsafe {
            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?
        }))
    }

    fn priority_class(&self) -> u32 {
        // SAFETY: valid handle with query rights.
        unsafe { GetPriorityClass(self.0) }
    }

    fn path(&self) -> Result<String> {
        let mut buffer = [0u16; MAX_PATH as usize * 4];
        let mut len = buffer.len() as u32;
        // SAFETY: writable buffer of `len` units.
        unsafe {
            QueryFullProcessImageNameW(
                self.0,
                PROCESS_NAME_WIN32,
                PWSTR(buffer.as_mut_ptr()),
                &mut len,
            )?
        };
        Ok(String::from_utf16_lossy(&buffer[..len as usize]).to_lowercase())
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: exclusively owned handle.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Programs that are never opened for anything but a look at their path: Windows' own, games and
/// anti-cheat.
struct Untouchable {
    /// `c:\windows\`, lowercase.
    system_root: String,
    /// Windows' own list of the games it has seen on this PC, lowercase paths.
    games: HashSet<String>,
}

impl Untouchable {
    fn read() -> Self {
        Self {
            system_root: system_root(),
            games: known_games(),
        }
    }

    /// `path` in lowercase.
    fn covers(&self, path: &str) -> bool {
        const STORES: &[&str] = &[
            r"\steamapps\common\",
            r"\epic games\",
            r"\riot games\",
            r"\xboxgames\",
            r"\gog galaxy\games\",
            r"\gog games\",
            r"\ubisoft game launcher\games\",
            r"\ea games\",
            r"\origin games\",
            r"\battlestate games\",
            r"\call of duty",
            r"\overwatch",
            r"\world of warcraft",
            r"\diablo ",
        ];
        path.starts_with(&self.system_root)
            || STORES.iter().any(|store| path.contains(store))
            || self.games.contains(path)
            || crate::dwm::anti_cheat(Path::new(path))
    }
}

/// The games Windows itself has recognized (the Game Bar's list), wherever they are installed.
fn known_games() -> HashSet<String> {
    const LIST: &str = r"System\GameConfigStore\Children";
    Registry
        .subkeys(LIST)
        .into_iter()
        .filter_map(|game| {
            match Registry.read(&format!(r"{LIST}\{game}"), "MatchedExeFullPath") {
                Ok(Some(Value::String(path))) => Some(path.to_lowercase()),
                _ => None,
            }
        })
        .collect()
}

const fn class(level: Level) -> PROCESS_CREATION_FLAGS {
    match level {
        Level::Idle => IDLE_PRIORITY_CLASS,
        Level::Below => BELOW_NORMAL_PRIORITY_CLASS,
    }
}

/// Lowers a normal-priority process, if it may be touched at all. `Ok(false)`: left alone.
fn lower(key: Key, level: Level, untouchable: &Untouchable) -> Result<bool> {
    // The look comes first: a game never sees a handle that could change it.
    let look = Process::open(key, PROCESS_ACCESS_RIGHTS(0))?;
    if untouchable.covers(&look.path()?) || look.priority_class() != NORMAL_PRIORITY_CLASS.0 {
        return Ok(false);
    }
    let process = Process::open(key, PROCESS_SET_INFORMATION)?;
    // SAFETY: valid handle with set-information rights.
    unsafe { SetPriorityClass(process.0, class(level))? };
    Ok(true)
}

/// Is this a console program, by its file's header? Work of the app in front, not a window.
fn is_console(pid: u32) -> bool {
    Process::open_query(pid)
        .and_then(|process| process.path())
        .is_ok_and(|path| console_file(Path::new(&path)).unwrap_or(false))
}

fn console_file(path: &Path) -> std::io::Result<bool> {
    use std::io::{Read, Seek, SeekFrom};
    const IMAGE_SUBSYSTEM_WINDOWS_CUI: u16 = 3;
    let mut file = std::fs::File::open(path)?;
    let mut dos = [0u8; 64];
    file.read_exact(&mut dos)?;
    let header = u32::from_le_bytes([dos[60], dos[61], dos[62], dos[63]]);
    // Signature (4), file header (20), then `Subsystem` at 68 of the optional header.
    file.seek(SeekFrom::Start(u64::from(header) + 4 + 20 + 68))?;
    let mut subsystem = [0u8; 2];
    file.read_exact(&mut subsystem)?;
    Ok(dos.starts_with(b"MZ") && u16::from_le_bytes(subsystem) == IMAGE_SUBSYSTEM_WINDOWS_CUI)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Restored {
    /// Normal again, or the app had already chosen another class itself.
    Done,
    /// Exited, or its PID now names another process.
    Gone,
    /// Still lowered and could not be changed (access denied): keep the record.
    Failed,
}

/// Back to normal, unless the app changed its own class meanwhile.
fn restore(key: Key, level: Level) -> Restored {
    let process = match Process::open(key, PROCESS_SET_INFORMATION) {
        Ok(process) => process,
        Err(error) if is_gone(&error) => return Restored::Gone,
        Err(_) => return Restored::Failed,
    };
    match process.priority_class() {
        0 => Restored::Failed,
        now if now == class(level).0 => {
            // SAFETY: valid handle with set-information rights.
            match unsafe { SetPriorityClass(process.0, NORMAL_PRIORITY_CLASS) } {
                Ok(()) => Restored::Done,
                Err(_) => Restored::Failed,
            }
        }
        _ => Restored::Done,
    }
}

/// OpenProcess reports an exited PID as an invalid parameter; `Process::open` reports a
/// reused one as replaced.
fn is_gone(error: &anyhow::Error) -> bool {
    error.downcast_ref::<Replaced>().is_some()
        || error
            .downcast_ref::<windows::core::Error>()
            .is_some_and(|e| e.code() == ERROR_INVALID_PARAMETER.to_hresult())
}

#[derive(Debug)]
struct Replaced;

impl std::fmt::Display for Replaced {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the PID now names another process")
    }
}

impl std::error::Error for Replaced {}

/// Same clock as process creation times.
fn filetime_now() -> i64 {
    // SAFETY: no arguments; reads the current system time.
    let now = unsafe { GetSystemTimeAsFileTime() };
    (u64::from(now.dwLowDateTime) | (u64::from(now.dwHighDateTime) << 32)) as i64
}

fn system_root() -> String {
    let mut buffer = [0u16; MAX_PATH as usize];
    // SAFETY: writable buffer.
    let len = unsafe { GetWindowsDirectoryW(Some(&mut buffer)) } as usize;
    let mut root = String::from_utf16_lossy(&buffer[..len.min(buffer.len())]).to_lowercase();
    if root.is_empty() {
        root = r"c:\windows".into();
    }
    root.push('\\');
    root
}

/// The app behind the foreground window. `None` keeps the last one: no window, a hidden one (a
/// console flashing up for a child process is not what the person sees), or one of a launcher
/// (the desktop, the taskbar, Glaze's own panels). A packaged app's frame belongs to
/// ApplicationFrameHost; the app itself owns a child window.
fn foreground_pid(window: Option<HWND>) -> Option<u32> {
    // SAFETY: plain window queries.
    let window = window.unwrap_or_else(|| unsafe { GetForegroundWindow() });
    // SAFETY: plain window query; false for an invalid handle.
    if window.is_invalid() || !unsafe { IsWindowVisible(window) }.as_bool() {
        return None;
    }
    let mut pid = 0;
    // SAFETY: valid out parameter.
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    if pid == 0 {
        return None;
    }
    let path = Process::open_query(pid).and_then(|process| process.path());
    let name = path.as_deref().map_or("", |path| path.rsplit('\\').next().unwrap_or(path));
    if name == "applicationframehost.exe" {
        let mut found = (pid, 0u32);
        // SAFETY: callback only reads `found` through the LPARAM for this call's duration.
        unsafe {
            let _ = EnumChildWindows(
                Some(window),
                Some(child_app),
                LPARAM(&mut found as *mut (u32, u32) as isize),
            );
        }
        return (found.1 != 0).then_some(found.1);
    }
    (!policy::is_launcher(name)).then_some(pid)
}

unsafe extern "system" fn child_app(child: HWND, found: LPARAM) -> BOOL {
    // SAFETY: `found` points at the caller's (frame pid, app pid) for this enumeration.
    let found = unsafe { &mut *(found.0 as *mut (u32, u32)) };
    let mut pid = 0;
    // SAFETY: valid out parameter.
    unsafe { GetWindowThreadProcessId(child, Some(&mut pid)) };
    if pid != 0 && pid != found.0 {
        found.1 = pid;
        return false.into();
    }
    true.into()
}

unsafe extern "system" fn on_foreground(
    _: HWINEVENTHOOK,
    _: u32,
    window: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    // The event's HWND: GetForegroundWindow can still return the previous window here.
    let Some(pid) = foreground_pid(Some(window)) else {
        return;
    };
    STATE.with_borrow_mut(|state| {
        if let Some(state) = state {
            state.foreground_changed(pid);
        }
    });
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_TIMER && (wparam.0 == TICK || wparam.0 == SOON) {
        if wparam.0 == SOON {
            // SAFETY: our window's own timer, wanted once.
            let _ = unsafe { KillTimer(Some(window), SOON) };
        }
        STATE.with_borrow_mut(|state| {
            if let Some(state) = state {
                state.tick();
            }
        });
        return LRESULT(0);
    }
    // SAFETY: forwarding the window procedure's unchanged arguments.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_anti_cheat_and_windows_itself_are_never_touched() {
        let untouchable = Untouchable {
            system_root: r"c:\windows\".into(),
            games: [r"d:\stuff\indie\indie.exe".to_owned()].into(),
        };
        for path in [
            r"c:\windows\system32\svchost.exe",
            r"e:\steamlibrary\steamapps\common\some game\game.exe",
            r"e:\riot games\valorant\live\valorant.exe",
            r"d:\stuff\indie\indie.exe",
            r"d:\else\shooter_be.exe",
        ] {
            assert!(untouchable.covers(path), "{path}");
        }
        assert!(!untouchable.covers(r"c:\program files\blender\blender.exe"));
    }

    #[test]
    fn console_programs_are_told_by_their_header() {
        let system = Path::new(r"C:\Windows\System32");
        assert!(console_file(&system.join("ipconfig.exe")).unwrap());
        assert!(!console_file(&system.join("notepad.exe")).unwrap());
    }

    /// Lowers and puts back a program of our own.
    #[test]
    fn a_process_goes_down_and_comes_back_and_its_own_choice_stays() {
        let copy = std::env::temp_dir().join(format!("glaze-first-{}.exe", std::process::id()));
        std::fs::copy(r"C:\Windows\System32\PING.EXE", &copy).unwrap();
        let mut child = std::process::Command::new(&copy)
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut buffer = Vec::new();
        let snapshot = Snapshot::take(&mut buffer, None).unwrap();
        let key = snapshot.procs.iter().find(|p| p.key.pid == child.id()).unwrap().key;
        let class_now = || Process::open_query(child.id()).unwrap().priority_class();
        // The copy may sit in a temp folder inside Windows'.
        let free = Untouchable { system_root: "?".into(), games: HashSet::new() };
        let normal = class_now() == NORMAL_PRIORITY_CLASS.0;
        for level in [Level::Idle, Level::Below] {
            if normal {
                assert!(lower(key, level, &free).unwrap());
                assert_eq!(class_now(), class(level).0);
                let base = |s: &Snapshot| s.procs.iter().find(|p| p.key == key).unwrap().base_priority;
                assert_eq!(base(&Snapshot::take(&mut buffer, None).unwrap()), level.base());
                // Another level than ours is the app's own.
                let other = if level == Level::Idle { Level::Below } else { Level::Idle };
                assert_eq!(restore(key, other), Restored::Done);
                assert_eq!(class_now(), class(level).0);
                assert_eq!(restore(key, level), Restored::Done);
            }
            assert_eq!(class_now(), if normal { NORMAL_PRIORITY_CLASS.0 } else { class_now() });
        }
        child.kill().unwrap();
        child.wait().unwrap();
        drop(child);
        // `Gone`, unless something still holds on to the ended process.
        assert_ne!(restore(key, Level::Idle), Restored::Failed);
        let _ = std::fs::remove_file(copy);
    }
}
