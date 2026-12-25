//! Pure rules: which programs wait while the processor is full, and which come back.
//!
//! Processes group into *families*: a process and everything it started, cut at launchers
//! (Explorer, svchost, Glaze itself...), so two apps started from the dock stay apart.
//!
//! - A background family that uses [`HOG_SHARE`] of a core goes to idle priority as a whole.
//! - The app in front, and everything it started, never waits behind the background. Only the
//!   console programs it runs (compilers, scripts, `node`) go one step down when they are the
//!   ones filling the processor, so a build doesn't slow the window it was started from.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

/// A family using this share of one core, while the processor is full, waits.
pub const HOG_SHARE: f64 = 0.5;
/// `SYSTEM_PROCESS_INFORMATION::BasePriority` of the normal priority class.
pub const NORMAL_BASE: i32 = 8;
/// How long an exited lowered process is remembered, so the lowered children it started just
/// before exiting are still recognized as ours (FILETIME units: 10 minutes).
pub const LINEAGE: i64 = 10 * 60 * 10_000_000;

/// How far down a process goes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Level {
    /// Background work: runs on what nothing else wants.
    #[default]
    Idle,
    /// Work of the app in front: behind its windows, ahead of the background.
    Below,
}

impl Level {
    /// `BasePriority` of the level's priority class.
    pub const fn base(self) -> i32 {
        match self {
            Self::Idle => 4,
            Self::Below => 6,
        }
    }
}

/// Processes that start other apps. A child of one starts its own family.
const LAUNCHERS: &[&str] = &[
    "explorer.exe",
    "svchost.exe",
    "services.exe",
    "wininit.exe",
    "winlogon.exe",
    "userinit.exe",
    "sihost.exe",
    "taskhostw.exe",
    "runtimebroker.exe",
    "dllhost.exe",
    "applicationframehost.exe",
    "startmenuexperiencehost.exe",
    "shellexperiencehost.exe",
    "shellhost.exe",
    "searchhost.exe",
];

/// Never lowered themselves, besides launchers and Glaze: the desktop, input and console
/// pipeline. What they start still can be.
const KEEP: &[&str] = &[
    "dwm.exe",
    "csrss.exe",
    "audiodg.exe",
    "ctfmon.exe",
    "textinputhost.exe",
    "fontdrvhost.exe",
    "lockapp.exe",
    "taskmgr.exe",
    "conhost.exe",
    "openconsole.exe",
];

/// Never lowered, with everything they started: recorders, remote desktops and headsets, whose
/// picture breaks up when they wait.
const LIVE: &[&str] = &[
    "obs64.exe",
    "obs32.exe",
    "streamlabs obs.exe",
    "streamlabs desktop.exe",
    "xsplit.core.exe",
    "sharex.exe",
    "sunshine.exe",
    "parsecd.exe",
    "rustdesk.exe",
    "teamviewer.exe",
    "teamviewer_desktop.exe",
    "anydesk.exe",
    "remoting_host.exe",
    "moonlight.exe",
    "vrserver.exe",
    "vrcompositor.exe",
    "ovrserver_x64.exe",
];

/// Console programs a person types into. They stay level with the window they are in; only the
/// work they start goes down.
const INTERACTIVE: &[&str] = &[
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "bash.exe",
    "sh.exe",
    "zsh.exe",
    "fish.exe",
    "nu.exe",
    "wsl.exe",
    "wslhost.exe",
    "ssh.exe",
    "vim.exe",
    "nvim.exe",
    "hx.exe",
    "nano.exe",
    "emacs.exe",
    "claude.exe",
    "codex.exe",
    "opencode.exe",
];

/// Identifies one process instance: PIDs are reused, creation times are not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Key {
    pub pid: u32,
    pub created: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Proc {
    pub key: Key,
    pub parent: u32,
    pub session: u32,
    pub base_priority: i32,
    /// Lowercase image file name, e.g. `rustc.exe`.
    pub name: String,
    /// CPU time (100 ns units) used since the previous snapshot; 0 without one.
    pub cpu: u64,
}

/// A process that waits because of us. Times are FILETIMEs (100 ns since 1601).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tracked {
    /// Since when: taken *before* lowering it, or the creation time of a child that inherited
    /// its priority. Only children created after it are ours.
    pub since: i64,
    /// When a snapshot first missed it. Kept for [`LINEAGE`] so its late children are known.
    pub gone: Option<i64>,
    pub name: String,
    #[serde(default)]
    pub level: Level,
}

pub type Lowered = HashMap<Key, Tracked>;

#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    /// Processes to put back to normal. Done before `lower`, which may name them again when
    /// they only change level.
    pub restore: Vec<Key>,
    /// Normal-priority processes to lower.
    pub lower: Vec<(Key, Level)>,
    /// Children that inherited a lowered priority: tracked from their creation time so they are
    /// restored too.
    pub adopt: Vec<(Key, Level)>,
    /// Tracked processes that changed their own class: no longer ours, never restored.
    pub release: Vec<Key>,
}

pub fn is_launcher(name: &str) -> bool {
    LAUNCHERS.contains(&name) || name.starts_with("glaze")
}

/// Never lowered, by name. The caller also refuses games and Windows' own programs by path.
fn is_kept(name: &str) -> bool {
    is_launcher(name) || KEEP.contains(&name) || crate::dwm::anti_cheat(Path::new(name))
}

/// Process relationships for one snapshot.
pub struct Tree<'a> {
    by_pid: HashMap<u32, &'a Proc>,
    children: HashMap<u32, Vec<&'a Proc>>,
}

impl<'a> Tree<'a> {
    pub fn new(procs: &'a [Proc]) -> Self {
        let by_pid: HashMap<u32, &Proc> = procs.iter().map(|p| (p.key.pid, p)).collect();
        let mut tree = Self {
            by_pid,
            children: HashMap::new(),
        };
        for p in procs {
            if let Some(parent) = tree.parent(p) {
                tree.children.entry(parent.key.pid).or_default().push(p);
            }
        }
        tree
    }

    /// The live parent that really started `p`: same session and created before it (a later
    /// one is a reused PID).
    fn creator(&self, p: &Proc) -> Option<&'a Proc> {
        let parent = *self.by_pid.get(&p.parent)?;
        (parent.key != p.key && parent.key.created <= p.key.created && parent.session == p.session)
            .then_some(parent)
    }

    /// The creator, unless it is a launcher (which starts a new family).
    pub fn parent(&self, p: &Proc) -> Option<&'a Proc> {
        self.creator(p).filter(|parent| !is_launcher(&parent.name))
    }

    /// `p` and the processes it comes from, up to the first of its family. Bounded: parent links
    /// only go back in time, but stay defensive about bad snapshots.
    fn line(&self, p: &'a Proc) -> impl Iterator<Item = &'a Proc> {
        std::iter::successors(Some(p), |p| self.parent(p)).take(64)
    }

    pub fn root(&self, p: &'a Proc) -> &'a Proc {
        self.line(p).last().unwrap_or(p)
    }

    /// `pid` and everything it started.
    pub fn subtree(&self, pid: u32) -> HashSet<Key> {
        let mut out = HashSet::new();
        let Some(start) = self.by_pid.get(&pid) else {
            return out;
        };
        let mut stack = vec![*start];
        while let Some(p) = stack.pop() {
            if out.insert(p.key) {
                stack.extend(self.children.get(&p.key.pid).into_iter().flatten());
            }
        }
        out
    }

    /// The parts of a family that play or record sound: the process with the stream, what it
    /// comes from, and its namesakes (a browser's other processes), but not everything else the
    /// family runs (a terminal that plays a sound may still have a build in it).
    fn sounding(&self, pid: u32) -> HashSet<Key> {
        let Some(&source) = self.by_pid.get(&pid) else {
            return HashSet::new();
        };
        let mut out: HashSet<Key> = self.line(source).map(|p| p.key).collect();
        let root = self.root(source).key;
        out.extend(
            self.by_pid
                .values()
                .filter(|p| p.name == source.name && self.root(p).key == root)
                .map(|p| p.key),
        );
        out
    }
}

/// Tracked processes that are alive but no longer at our level: the app changed its own class.
fn released(procs: &[Proc], lowered: &Lowered) -> HashSet<Key> {
    procs
        .iter()
        .filter(|p| {
            lowered
                .get(&p.key)
                .is_some_and(|tracked| p.base_priority != tracked.level.base())
        })
        .map(|p| p.key)
        .collect()
}

/// Processes that inherited a lowered priority from us: started by a tracked, still-lowered
/// process *after* we lowered it, including by one that has exited since. An app that was idle
/// on its own (Chromium backgrounds its renderers) is never claimed. A child the tracked parent
/// started with the same class on purpose is indistinguishable from inheritance: claimed too.
fn inherited(
    tree: &Tree,
    procs: &[Proc],
    lowered: &Lowered,
    released: &HashSet<Key>,
) -> HashMap<Key, Level> {
    let mut since: HashMap<Key, (i64, Level)> = lowered
        .iter()
        .filter(|(key, _)| !released.contains(key))
        .map(|(&key, tracked)| (key, (tracked.since, tracked.level)))
        .collect();
    let mut out = HashMap::new();
    let mut low: Vec<&Proc> = procs
        .iter()
        .filter(|p| {
            [Level::Idle, Level::Below].iter().any(|l| p.base_priority == l.base())
                && !lowered.contains_key(&p.key)
        })
        .collect();
    // Parents are always created first, so one pass in creation order covers grandchildren.
    low.sort_by_key(|p| p.key.created);
    for p in low {
        let level = match tree.creator(p) {
            Some(parent) => since
                .get(&parent.key)
                .filter(|(at, _)| *at <= p.key.created)
                .map(|&(_, level)| level),
            // The creator exited (its PID may name a newer process by now): a tracked process
            // with that PID that was alive when `p` was created (created before it, first
            // missed after it) is the creator.
            None => lowered
                .iter()
                .find(|(key, tracked)| {
                    key.pid == p.parent
                        && key.created <= p.key.created
                        && tracked.since <= p.key.created
                        && tracked.gone.is_some_and(|gone| p.key.created <= gone)
                })
                .map(|(_, tracked)| tracked.level),
        };
        if let Some(level) = level.filter(|level| level.base() == p.base_priority) {
            since.insert(p.key, (p.key.created, level));
            out.insert(p.key, level);
        }
    }
    out
}

pub struct Input<'a> {
    pub procs: &'a [Proc],
    pub session: u32,
    /// The app in front.
    pub front: Option<u32>,
    pub lowered: &'a Lowered,
    /// Whether the processor was full during the interval the `cpu` deltas cover.
    pub busy: bool,
    /// Length of that interval, in 100 ns units.
    pub interval: u64,
    /// The person's own list: these and everything they start never wait.
    pub exempt: &'a [String],
    /// Processes that play or record sound right now.
    pub sound: &'a [u32],
}

/// Everything to put back on stop, calm or crash recovery: the tracked processes still alive,
/// plus the children that inherited from them, in creation order (parents first). Inheritance is
/// decided by creation times alone, so it holds after the parents are back to normal; restoring
/// only ever changes our own level to normal, so a tracked app's own choice stays.
pub fn lowered_or_inherited(procs: &[Proc], lowered: &Lowered) -> Vec<(Key, Level)> {
    let tree = Tree::new(procs);
    let inherited = inherited(&tree, procs, lowered, &HashSet::new());
    let mut out: Vec<(Key, Level)> = procs
        .iter()
        .filter_map(|p| {
            let level = lowered.get(&p.key).map(|tracked| tracked.level);
            Some((p.key, level.or_else(|| inherited.get(&p.key).copied())?))
        })
        .collect();
    out.sort_by_key(|(key, _)| key.created);
    out
}

/// `console` says whether a process is a console program; asked only about what the app in front
/// started.
pub fn plan(input: &Input, console: &mut dyn FnMut(&Proc) -> bool) -> Plan {
    let tree = Tree::new(input.procs);
    let front = input.front.map(|pid| tree.subtree(pid)).unwrap_or_default();
    let mut spared: HashSet<Key> = HashSet::new();
    for p in input.procs {
        if LIVE.contains(&p.name.as_str())
            || input.exempt.iter().any(|name| name.eq_ignore_ascii_case(&p.name))
        {
            spared.extend(tree.subtree(p.key.pid));
        }
    }
    for &pid in input.sound {
        spared.extend(tree.sounding(pid));
    }

    let mut plan = Plan::default();
    let ours = |p: &&Proc| p.session == input.session && p.key.pid > 4;
    let released = released(input.procs, input.lowered);
    let inherited = inherited(&tree, input.procs, input.lowered, &released);
    plan.release = released.iter().copied().collect();

    let mut back = HashSet::new();
    let mut down: HashMap<Key, Level> = HashMap::new();
    for p in input.procs.iter().filter(ours) {
        let new = inherited.get(&p.key).copied();
        let tracked = input
            .lowered
            .get(&p.key)
            .filter(|_| !released.contains(&p.key))
            .map(|tracked| tracked.level);
        let Some(level) = tracked.or(new) else {
            continue;
        };
        let wrong = spared.contains(&p.key)
            || input.front == Some(p.key.pid)
            || match level {
                Level::Idle => front.contains(&p.key),
                // It left the front: it goes on down with the rest once that is decided.
                Level::Below => input.busy && !front.contains(&p.key),
            };
        if wrong {
            back.insert(p.key);
            plan.restore.push(p.key);
        } else {
            down.insert(p.key, level);
            if new.is_some() {
                plan.adopt.push((p.key, level));
            }
        }
    }
    if !input.busy || input.interval == 0 {
        return plan;
    }

    // What each process belongs to: its family in the background, or the piece of work it is
    // part of in front (a compiler with the processes it runs).
    let mut group: HashMap<Key, (Key, Level)> = HashMap::new();
    for p in input.procs.iter().filter(ours).filter(|p| !spared.contains(&p.key)) {
        if !front.contains(&p.key) {
            group.insert(p.key, (tree.root(p).key, Level::Idle));
            continue;
        }
        let work = tree
            .line(p)
            .take_while(|p| {
                Some(p.key.pid) != input.front
                    && !is_kept(&p.name)
                    && !INTERACTIVE.contains(&p.name.as_str())
                    && console(p)
            })
            .last();
        if let Some(work) = work {
            group.insert(p.key, (work.key, Level::Below));
        }
    }
    let mut used: HashMap<Key, u64> = HashMap::new();
    let mut already: HashSet<Key> = HashSet::new();
    for p in input.procs {
        if let Some(&(root, _)) = group.get(&p.key) {
            *used.entry(root).or_default() += p.cpu;
            if down.contains_key(&p.key) {
                already.insert(root);
            }
        }
    }
    let hog = (input.interval as f64 * HOG_SHARE) as u64;
    for p in input.procs {
        let Some(&(root, level)) = group.get(&p.key) else {
            continue;
        };
        let normal = back.contains(&p.key)
            || p.base_priority == NORMAL_BASE && !input.lowered.contains_key(&p.key);
        if normal && !is_kept(&p.name) && (already.contains(&root) || used[&root] >= hog) {
            plan.lower.push((p.key, level));
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: u64 = 10_000_000;

    fn proc(pid: u32, parent: u32, name: &str, cpu_cores: f64) -> Proc {
        Proc {
            key: Key {
                pid,
                created: i64::from(pid),
            },
            parent,
            session: 1,
            base_priority: NORMAL_BASE,
            name: name.into(),
            cpu: (cpu_cores * SECOND as f64) as u64,
        }
    }

    fn keys(pids: &[u32]) -> Vec<Key> {
        pids.iter()
            .map(|&pid| Key {
                pid,
                created: i64::from(pid),
            })
            .collect()
    }

    fn tracked(since: i64) -> Tracked {
        Tracked {
            since,
            gone: None,
            name: String::new(),
            level: Level::Idle,
        }
    }

    /// Lowered at time 0, before every test process was created.
    fn lowered(pids: &[u32]) -> Lowered {
        keys(pids).into_iter().map(|k| (k, tracked(0))).collect()
    }

    fn idle_keys(pids: &[u32]) -> Vec<(Key, Level)> {
        at(pids, Level::Idle)
    }

    fn at(pids: &[u32], level: Level) -> Vec<(Key, Level)> {
        keys(pids).into_iter().map(|key| (key, level)).collect()
    }

    fn run_with(procs: &[Proc], front: Option<u32>, lowered: &Lowered, busy: bool) -> Plan {
        run_sounding(procs, front, lowered, busy, &[])
    }

    fn run_sounding(
        procs: &[Proc],
        front: Option<u32>,
        lowered: &Lowered,
        busy: bool,
        sound: &[u32],
    ) -> Plan {
        const CONSOLE: &[&str] = &["pwsh.exe", "cargo.exe", "rustc.exe", "node.exe"];
        let input = Input {
            procs,
            session: 1,
            front,
            lowered,
            busy,
            interval: SECOND,
            exempt: &["blender.exe".into()],
            sound,
        };
        let mut plan = plan(&input, &mut |p| CONSOLE.contains(&p.name.as_str()));
        plan.lower.sort();
        plan.restore.sort();
        plan.adopt.sort();
        plan.release.sort();
        plan
    }

    fn run(procs: &[Proc], foreground: Option<u32>, lowered_pids: &[u32], busy: bool) -> Plan {
        run_with(procs, foreground, &lowered(lowered_pids), busy)
    }

    fn idle(mut procs: Vec<Proc>, pids: std::ops::RangeInclusive<u32>) -> Vec<Proc> {
        for p in procs.iter_mut().filter(|p| pids.contains(&p.key.pid)) {
            p.base_priority = Level::Idle.base();
        }
        procs
    }

    /// explorer → terminal → pwsh → cargo → rustc×2 (background build), explorer → game.
    fn desktop() -> Vec<Proc> {
        vec![
            proc(10, 1, "explorer.exe", 0.0),
            proc(20, 10, "windowsterminal.exe", 0.0),
            proc(21, 20, "pwsh.exe", 0.0),
            proc(22, 21, "cargo.exe", 0.0),
            proc(23, 22, "rustc.exe", 3.0),
            proc(24, 22, "rustc.exe", 2.0),
            proc(30, 10, "game.exe", 6.0),
            proc(40, 10, "discord.exe", 0.1),
        ]
    }

    #[test]
    fn a_busy_background_build_is_lowered_as_a_family_and_the_game_is_not() {
        let plan = run(&desktop(), Some(30), &[], true);
        // The whole terminal family, so cargo's next rustc starts at idle too.
        assert_eq!(plan.lower, idle_keys(&[20, 21, 22, 23, 24]));
        assert!(plan.restore.is_empty());
    }

    #[test]
    fn nothing_is_lowered_unless_the_cpu_is_saturated_or_for_quiet_families() {
        assert_eq!(run(&desktop(), Some(30), &[], false), Plan::default());
        let quiet: Vec<Proc> = desktop()
            .into_iter()
            .map(|p| Proc { cpu: 0, ..p })
            .collect();
        assert_eq!(run(&quiet, Some(30), &[], true), Plan::default());
    }

    #[test]
    fn focusing_a_lowered_app_restores_it_and_the_idle_children_it_started() {
        let mut procs = idle(desktop(), 20..=24);
        // rustc 25 started after cargo was lowered and inherited idle.
        procs.push(Proc {
            base_priority: Level::Idle.base(),
            ..proc(25, 22, "rustc.exe", 1.0)
        });
        let plan = run(&procs, Some(20), &[20, 21, 22, 23, 24], true);
        assert_eq!(plan.restore, keys(&[20, 21, 22, 23, 24, 25]));
        // Roles swap: the game is now the busy background app, and the build only waits behind
        // its own window.
        let mut expected = at(&[22, 23, 24, 25], Level::Below);
        expected.extend(idle_keys(&[30]));
        assert_eq!(plan.lower, expected);
        // While still in the background, the inherited child is adopted instead.
        let plan = run(&procs, Some(30), &[20, 21, 22, 23, 24], false);
        assert_eq!(plan.adopt, idle_keys(&[25]));
        assert!(plan.restore.is_empty() && plan.lower.is_empty());
    }

    #[test]
    fn new_normal_members_of_a_lowered_family_are_lowered_even_when_it_goes_quiet() {
        let mut procs = desktop();
        procs.push(proc(26, 21, "node.exe", 0.0));
        let procs: Vec<Proc> = idle(procs, 20..=24)
            .into_iter()
            .map(|p| Proc { cpu: 0, ..p })
            .collect();
        assert_eq!(
            run(&procs, Some(30), &[20, 21, 22, 23, 24], true).lower,
            idle_keys(&[26])
        );
    }

    #[test]
    fn the_foreground_subtree_is_protected_inside_a_launcher_family() {
        // steam → game (foreground) and steam → webhelper burning CPU in the background.
        let procs = vec![
            proc(10, 1, "explorer.exe", 0.0),
            proc(50, 10, "steam.exe", 0.1),
            proc(51, 50, "game.exe", 6.0),
            proc(52, 51, "crashhandler.exe", 0.0),
            proc(53, 50, "steamwebhelper.exe", 0.6),
        ];
        // The game's 6 cores don't count toward steam's family, the webhelper's 0.6 does.
        assert_eq!(run(&procs, Some(51), &[], true).lower, idle_keys(&[50, 53]));
    }

    #[test]
    fn exempt_processes_other_classes_and_other_sessions_are_never_lowered() {
        let procs = vec![
            proc(10, 1, "explorer.exe", 2.0),
            proc(60, 10, "obs64.exe", 2.0),
            proc(61, 10, "blender.exe", 2.0),
            Proc {
                base_priority: 10,
                ..proc(62, 10, "encoder.exe", 2.0)
            },
            Proc {
                session: 0,
                ..proc(63, 10, "service.exe", 2.0)
            },
            proc(64, 10, "glaze-index.exe", 2.0),
            proc(65, 10, "hog.exe", 2.0),
        ];
        assert_eq!(run(&procs, None, &[], true).lower, idle_keys(&[65]));
    }

    #[test]
    fn a_newly_exempt_lowered_app_is_restored_at_once() {
        let procs = idle(
            vec![
                proc(10, 1, "explorer.exe", 0.0),
                proc(61, 10, "blender.exe", 2.0),
            ],
            61..=61,
        );
        assert_eq!(run(&procs, None, &[61], false).restore, keys(&[61]));
    }

    #[test]
    fn inherited_children_on_the_users_list_come_back_but_console_hosts_stay_with_the_family() {
        let mut procs = idle(desktop(), 20..=24);
        for (pid, name) in [(25, "conhost.exe"), (26, "blender.exe")] {
            procs.push(Proc {
                base_priority: Level::Idle.base(),
                ..proc(pid, 21, name, 0.0)
            });
        }
        let plan = run(&procs, Some(30), &[20, 21, 22, 23, 24], false);
        assert_eq!(plan.restore, keys(&[26]));
        assert_eq!(plan.adopt, idle_keys(&[25]));
        // Once adopted, the console host still stays with its family.
        let plan = run(&procs, Some(30), &[20, 21, 22, 23, 24, 25], false);
        assert_eq!(plan.restore, keys(&[26]));
    }

    #[test]
    fn restoring_after_the_parents_are_normal_again_still_finds_their_late_children() {
        // Stop: tracked 22 was restored to normal first, then rustc 25 is found idle.
        let mut procs = idle(desktop(), 23..=24);
        procs.push(Proc {
            base_priority: Level::Idle.base(),
            ..proc(25, 22, "rustc.exe", 0.0)
        });
        assert_eq!(
            lowered_or_inherited(&procs, &lowered(&[22])),
            idle_keys(&[22, 23, 24, 25])
        );
    }

    #[test]
    fn an_exited_parents_pid_reused_by_a_newer_process_does_not_hide_its_children() {
        // cargo 22 (tracked, gone at 100) started rustc 25; PID 22 now names process 200.
        let procs = idle(
            vec![
                proc(10, 1, "explorer.exe", 0.0),
                Proc {
                    key: Key {
                        pid: 22,
                        created: 200,
                    },
                    ..proc(22, 10, "new.exe", 0.0)
                },
                proc(25, 22, "rustc.exe", 0.0),
            ],
            25..=25,
        );
        let lowered: Lowered = [(
            keys(&[22])[0],
            Tracked {
                since: 0,
                gone: Some(100),
                name: "cargo.exe".into(),
                level: Level::Idle,
            },
        )]
        .into_iter()
        .collect();
        assert_eq!(lowered_or_inherited(&procs, &lowered), idle_keys(&[25]));
    }

    #[test]
    fn stopping_restores_tracked_processes_and_their_idle_children_only() {
        // 30 is idle on its own (not ours); 24 inherited idle from tracked 22.
        let procs = idle(idle(desktop(), 22..=24), 30..=30);
        let mut back = lowered_or_inherited(&procs, &lowered(&[22, 23]));
        back.sort();
        assert_eq!(back, idle_keys(&[22, 23, 24]));
    }

    #[test]
    fn idle_children_that_predate_the_lowering_are_the_apps_own_choice() {
        // Chromium idles its background renderer 81 itself (created at t=80). 82 was started
        // after we lowered the browser at t=81, 83 is 82's child: both inherited idle from us.
        let mut procs = idle(
            vec![
                proc(10, 1, "explorer.exe", 0.0),
                proc(80, 10, "chrome.exe", 0.0),
                proc(81, 80, "chrome.exe", 0.0),
                proc(82, 80, "chrome.exe", 0.0),
                proc(83, 82, "chrome.exe", 0.0),
            ],
            80..=83,
        );
        procs[2].key.created = 80;
        let lowered: Lowered = [(procs[1].key, tracked(81))].into_iter().collect();
        let mut back = lowered_or_inherited(&procs, &lowered);
        back.sort();
        assert_eq!(back, [1, 3, 4].map(|at| (procs[at].key, Level::Idle)));
    }

    #[test]
    fn children_of_an_exited_lowered_parent_are_still_ours_until_it_was_seen_gone() {
        // cargo 22 (lowered at 0) exited; a snapshot first missed it at t=100. rustc 25 was
        // created at 25, while cargo lived. 150 was created after it was gone: not ours.
        let procs = idle(
            vec![
                proc(10, 1, "explorer.exe", 0.0),
                proc(25, 22, "rustc.exe", 1.0),
                proc(150, 22, "other.exe", 0.0),
            ],
            25..=150,
        );
        let lowered: Lowered = [(
            keys(&[22])[0],
            Tracked {
                since: 0,
                gone: Some(100),
                name: "cargo.exe".into(),
                level: Level::Idle,
            },
        )]
        .into_iter()
        .collect();
        assert_eq!(lowered_or_inherited(&procs, &lowered), idle_keys(&[25]));
        assert_eq!(
            run_with(&procs, Some(25), &lowered, false).restore,
            keys(&[25])
        );
    }

    #[test]
    fn an_app_that_changed_its_own_class_is_released_and_cannot_claim_children() {
        // Tracked cargo 22 raised itself to high (13), then started an idle child 25.
        let mut procs = idle(desktop(), 23..=24);
        procs[3].base_priority = 13;
        procs.push(Proc {
            base_priority: Level::Idle.base(),
            ..proc(25, 22, "rustc.exe", 0.0)
        });
        let plan = run(&procs, Some(20), &[22, 23, 24], false);
        assert_eq!(plan.release, keys(&[22]));
        assert_eq!(plan.restore, keys(&[23, 24]));
        // Stopping still sweeps by creation time (22 is high, so restoring it is a no-op).
        assert_eq!(
            lowered_or_inherited(&procs, &lowered(&[22, 23, 24])),
            idle_keys(&[22, 23, 24, 25])
        );
    }

    #[test]
    fn launchers_split_families_and_reused_parent_pids_do_not_join_them() {
        let procs = vec![
            proc(10, 1, "explorer.exe", 0.0),
            proc(70, 10, "chat.exe", 0.0),
            // Parent PID 70 but created before it: a reused PID, so its own family.
            Proc {
                key: Key {
                    pid: 71,
                    created: 5,
                },
                ..proc(71, 70, "worker.exe", 1.0)
            },
            proc(72, 10, "glaze-shell.exe", 0.0),
            proc(73, 72, "launched.exe", 1.0),
        ];
        let tree = Tree::new(&procs);
        assert_eq!(tree.root(&procs[2]).key.pid, 71);
        assert_eq!(tree.root(&procs[4]).key.pid, 73);
        // Focusing chat.exe does not protect the unrelated worker.
        assert_eq!(
            run(&procs, Some(70), &[], true).lower,
            [2, 4].map(|at| (procs[at].key, Level::Idle))
        );
    }

    #[test]
    fn a_build_in_the_terminal_in_front_goes_one_step_below_its_window() {
        let plan = run(&desktop(), Some(20), &[], true);
        // The terminal and its shell stay; the compiler waits behind them, the background game
        // (nothing here knows it is one) behind both.
        let mut expected = at(&[22, 23, 24], Level::Below);
        expected.extend(idle_keys(&[30]));
        assert_eq!(plan.lower, expected);
        // A small helper of the app in front is nothing to make wait.
        let quiet = vec![
            proc(10, 1, "explorer.exe", 0.0),
            proc(20, 10, "editor.exe", 5.0),
            proc(21, 20, "node.exe", 0.1),
            proc(22, 20, "editor.exe", 4.0),
        ];
        assert!(run(&quiet, Some(20), &[], true).lower.is_empty());
    }

    #[test]
    fn work_changes_level_with_the_window_it_belongs_to() {
        let mut procs = desktop();
        for p in procs.iter_mut().filter(|p| (22..=24).contains(&p.key.pid)) {
            p.base_priority = Level::Below.base();
        }
        let mut tracked = lowered(&[22, 23, 24]);
        for t in tracked.values_mut() {
            t.level = Level::Below;
        }
        // Still in front: nothing to do.
        let plan = run_with(&procs, Some(20), &tracked, true);
        assert!(plan.restore.is_empty() && plan.lower == idle_keys(&[30]), "{plan:?}");
        // The game comes to the front: only a full processor makes the build wait further.
        assert_eq!(run_with(&procs, Some(30), &tracked, false), Plan::default());
        let plan = run_with(&procs, Some(30), &tracked, true);
        assert_eq!(plan.restore, keys(&[22, 23, 24]));
        assert_eq!(plan.lower, idle_keys(&[20, 21, 22, 23, 24]));
        // Back to the terminal: off the bottom at once, and one step down again if it still
        // fills the processor.
        let procs = idle(desktop(), 20..=24);
        let plan = run(&procs, Some(20), &[20, 21, 22, 23, 24], true);
        assert_eq!(plan.restore, keys(&[20, 21, 22, 23, 24]));
        assert_eq!(plan.lower[..3], at(&[22, 23, 24], Level::Below)[..]);
    }

    #[test]
    fn what_plays_sound_keeps_playing_but_a_build_beside_it_waits() {
        let procs = vec![
            proc(10, 1, "explorer.exe", 0.0),
            proc(30, 10, "game.exe", 6.0),
            proc(80, 10, "chrome.exe", 0.2),
            proc(81, 80, "chrome.exe", 0.9),
            proc(82, 80, "chrome.exe", 0.1),
            proc(90, 10, "terminal.exe", 0.0),
            proc(91, 90, "player.exe", 0.1),
            proc(92, 90, "cargo.exe", 3.0),
        ];
        // Chrome's sound comes from one of its processes; its pages play the video.
        let plan = run_sounding(&procs, Some(30), &Lowered::new(), true, &[82, 91]);
        assert_eq!(plan.lower, idle_keys(&[92]));
        // Something that starts to play while it waits comes back.
        let low = idle(procs, 80..=82);
        let plan = run_sounding(&low, Some(30), &lowered(&[80, 81, 82]), true, &[82]);
        assert_eq!(plan.restore, keys(&[80, 81, 82]));
    }

    #[test]
    fn a_recorder_and_what_it_runs_never_wait_and_anti_cheat_is_left_alone() {
        let procs = vec![
            proc(10, 1, "explorer.exe", 0.0),
            proc(60, 10, "obs64.exe", 0.1),
            proc(61, 60, "obs-ffmpeg-mux.exe", 2.0),
            proc(62, 10, "easyanticheat_eos.exe", 2.0),
            proc(63, 10, "shooter_be.exe", 2.0),
        ];
        assert!(run(&procs, None, &[], true).lower.is_empty());
    }
}
