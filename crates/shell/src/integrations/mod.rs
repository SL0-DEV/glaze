//! Integration UI/registration. Shared providers live in `glaze-integrations`; all drawing stays here.
pub mod media;
pub mod widgets;
#[cfg(test)]
#[path = "../../../../plugins/grok/src/host_tests.rs"]
mod grok_plugin_tests;
pub mod calendar;
pub mod custom;
pub mod games;
mod panels;
#[cfg(test)]
mod tests;

use glaze_bars::{Module, ModuleRef};
use glaze_integrations::{Availability, Data, Hub, Lease, Provider, Snapshot, config::Config};
use glaze_ui::{FileWatch, Rect};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use windows::Win32::{
    Foundation::{LPARAM, WPARAM},
    System::Threading::GetCurrentThreadId,
    UI::WindowsAndMessaging::{PostThreadMessageW, WM_APP},
};

const WAKE: u32 = WM_APP + 146;
thread_local! { static STATE: RefCell<State> = RefCell::new(State::new()); }
struct State {
    config: Config,
    hub: Hub,
    bars: BTreeMap<Provider, Lease>,
    dirty: Arc<AtomicBool>,
    /// The notifications snapshot changed: the only provider the bars draw directly (media
    /// reaches them as `Msg::Media`, and a playing track's timeline changes every few seconds).
    notifications: Arc<AtomicBool>,
    reload: Arc<AtomicBool>,
    consent_complete: Arc<AtomicBool>,
    _watcher: Option<FileWatch>,
    app: Option<(String, String)>,
    generation: u64,
    locked: bool,
    display_off: bool,
    game_active: bool,
    foreground_id: Option<String>,
    #[cfg(test)]
    fixtures: BTreeMap<Provider, Snapshot>,
}
pub fn config_path() -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("glaze/integrations.json")
}
fn load() -> anyhow::Result<Config> {
    match std::fs::read_to_string(config_path()) {
        Ok(text) => Config::parse(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(e.into()),
    }
}
fn wake(thread: u32) {
    // COM can consume thread messages. The inbox retains the wake; the thread wake covers startup.
    crate::inbox::post(WAKE, 0);
    // SAFETY: posting to an id never dereferences foreign memory.
    let _ = unsafe { PostThreadMessageW(thread, WAKE, WPARAM(0), LPARAM(0)) };
}
impl State {
    fn new() -> Self {
        // SAFETY: each State belongs to the calling UI thread.
        let thread = unsafe { GetCurrentThreadId() };
        let dirty = Arc::new(AtomicBool::new(false));
        let changed = dirty.clone();
        let notifications = Arc::new(AtomicBool::new(false));
        let notified = notifications.clone();
        let hub = Hub::new(move |provider| {
            if provider == Provider::Notifications {
                notified.store(true, Ordering::Release);
            }
            if !changed.swap(true, Ordering::AcqRel) {
                wake(thread);
            }
        });
        let reload = Arc::new(AtomicBool::new(false));
        let reload_flag = reload.clone();
        let watcher = FileWatch::new(&config_path(), move || {
            reload_flag.store(true, Ordering::Release);
            wake(thread);
        })
        .inspect_err(|e| log::warn!("integration config watcher: {e:#}"))
        .ok();
        let config = load()
            .inspect_err(|e| log::warn!("integrations.json: {e:#}"))
            .unwrap_or_default();
        let consent_complete = Arc::new(AtomicBool::new(false));
        if config.notifications.enabled {
            request_notification_consent(thread, &consent_complete);
        }
        Self {
            config,
            hub,
            bars: BTreeMap::new(),
            dirty,
            notifications,
            reload,
            consent_complete,
            _watcher: watcher,
            app: None,
            generation: 0,
            locked: false,
            display_off: false,
            game_active: false,
            foreground_id: None,
            #[cfg(test)]
            fixtures: BTreeMap::new(),
        }
    }
}

fn request_notification_consent(thread: u32, complete: &Arc<AtomicBool>) {
    if cfg!(test) {
        return;
    }
    let complete = complete.clone();
    if let Err(e) = glaze_integrations::notifications::request_access_once(move || {
        complete.store(true, Ordering::Release);
        wake(thread);
    }) {
        log::warn!("notification consent: {e:#}");
    }
}
pub fn config() -> Config {
    STATE.with_borrow(|s| s.config.clone())
}

/// Stops every provider and joins its worker while the workers still run. Call once, after
/// everything holding a lease is gone and before `main` returns. The state is a thread-local of
/// the UI thread, and those are dropped only inside `ExitProcess`, after Windows has ended every
/// other thread: its `join` would then meet a killed worker, which std treats as a bug ("threads
/// should not terminate unexpectedly"): the shell's exit crash (0xc0000409, 0xe06d7363 unwinding).
pub fn shutdown() {
    crate::agenda::let_go();
    let leases = STATE.with_borrow_mut(|s| std::mem::take(&mut s.bars));
    drop(leases);
    STATE.with_borrow(|s| s.hub.stop_all());
}
pub fn acquire(provider: Provider) -> anyhow::Result<Lease> {
    STATE.with_borrow(|s| {
        anyhow::ensure!(!s.locked && !s.display_off && !s.game_active, "integrations suspended");
        s.hub.acquire(provider, &s.config)
    })
}
pub fn generation() -> u64 {
    STATE.with_borrow(|s| s.generation)
}
/// Release background providers for games; visibility reconciliation reacquires on resume.
pub fn set_game_activity(active: bool) {
    let changed = STATE.with_borrow_mut(|s| {
        if s.game_active == active { return false; }
        s.game_active = active;
        s.hub.stop_all();
        s.bars.clear();
        s.generation += 1;
        true
    });
    if changed { media::changed(true); }
}
pub fn fact(wparam: usize, lparam: isize) {
    use glaze_desktop::hold::Fact;
    let changed = STATE.with_borrow_mut(|s| {
        let before = s.locked || s.display_off;
        match Fact::from_wparam(wparam) {
            Some(Fact::SessionLocked) => s.locked = lparam != 0,
            Some(Fact::DisplayOff) => s.display_off = lparam != 0,
            _ => {}
        }
        if before == (s.locked || s.display_off) {
            return false;
        }
        s.hub.stop_all();
        s.bars.clear();
        s.generation += 1;
        true
    });
    if changed {
        media::changed(true);
    }
}
impl State {
    fn live_notifications<T>(
        &self,
        read: impl FnOnce(&glaze_integrations::notifications::Snapshot) -> T,
    ) -> Option<T> {
        if !self.config.notifications.enabled {
            return None;
        }
        let project = |snapshot: &Snapshot| match snapshot {
            Snapshot {
                availability: Availability::Live,
                data: Some(Data::Notifications(n)),
                ..
            } => Some(read(n)),
            _ => None,
        };
        #[cfg(test)]
        if let Some(snapshot) = self.fixtures.get(&Provider::Notifications) {
            return project(snapshot);
        }
        self.bars
            .get(&Provider::Notifications)?
            .with_snapshot(project)
    }

    fn app_id<'a>(&'a self, app: &'a glaze_bars::apps::Item) -> Option<&'a str> {
        app.aumid.as_deref().or_else(|| {
            let ids = &self.config.notifications.app_ids;
            ids.get(&app.key)
                .or_else(|| ids.get(&app.path.to_lowercase()))
                .map(String::as_str)
        })
    }
}

/// Called by the shell after messages, before presenting. Reading unchanged cached state does no IO.
/// Returns whether the bars must repaint: the settings were reloaded or notifications changed.
pub fn process() -> bool {
    let (changed, notifications, reload) = STATE.with_borrow_mut(|state| {
        let reload_requested = state.reload.swap(false, Ordering::AcqRel);
        let mut reload = false;
        if reload_requested {
            match load() {
                Ok(config) if state.config != config => {
                    if config.notifications.enabled && !state.config.notifications.enabled {
                        // Studio's Enable writes this file; consent must originate on this UI thread.
                        // SAFETY: obtains only the calling thread's numeric id.
                        request_notification_consent(
                            unsafe { GetCurrentThreadId() },
                            &state.consent_complete,
                        );
                    }
                    state.hub.stop_all();
                    state.bars.clear();
                    state.config = config;
                    state.generation += 1;
                    reload = true;
                }
                Ok(_) => {}
                Err(e) => log::warn!("integrations.json: {e:#}; keeping valid config"),
            }
        }
        if state.consent_complete.swap(false, Ordering::AcqRel) {
            state.hub.stop_all();
            state.bars.clear();
            state.generation += 1;
            reload = true;
        }
        (
            state.dirty.swap(false, Ordering::AcqRel),
            state.notifications.swap(false, Ordering::AcqRel),
            reload,
        )
    });
    if changed || reload {
        media::changed(reload);
    }
    notifications || reload
}

fn provider(module: &ModuleRef) -> Option<Provider> {
    match module {
        ModuleRef::Builtin(Module::Notifications) => Some(Provider::Notifications),
        _ => None,
    }
}
pub fn bar_subscriptions<'a>(modules: impl Iterator<Item = &'a ModuleRef>, dock: bool) {
    STATE.with_borrow_mut(|state| {
        let mut wanted: BTreeSet<_> = modules
            .filter_map(|module| {
                provider(module).or_else(|| {
                    matches!(module, ModuleRef::Builtin(Module::App))
                        .then_some(Provider::Notifications)
                })
            })
            .filter(|p| p.enabled(&state.config))
            .collect();
        if dock && state.config.notifications.enabled {
            wanted.insert(Provider::Notifications);
        }
        wanted.retain(|p| match p {
            Provider::Notifications => state.config.notifications.live_verified,
            _ => true,
        });
        if state.locked || state.display_off || state.game_active {
            wanted.clear();
        }
        state.bars.retain(|p, _| wanted.contains(p));
        for p in wanted {
            if !state.bars.contains_key(&p)
                && let Ok(lease) = state.hub.acquire(p, &state.config)
            {
                state.bars.insert(p, lease);
            }
        }
    });
}

pub fn foreground(group: Option<&glaze_bars::apps::Group>) {
    STATE.with_borrow_mut(|s| {
        s.foreground_id = group.and_then(|g| {
            g.aumid.clone().or_else(|| {
                g.exe
                    .as_ref()
                    .and_then(|path| s.config.notifications.app_ids.get(path).cloned())
            })
        })
    });
}
pub fn app_title(name: &str) -> String {
    let count = STATE.with_borrow(|s| {
        let id = s.foreground_id.as_ref()?;
        s.live_notifications(|n| {
            n.counts
                .iter()
                .filter(|(key, _)| key.eq_ignore_ascii_case(id))
                .map(|(_, count)| count)
                .sum::<usize>()
        })
    });
    match count {
        Some(count) if count > 0 => format!("{name} · {count}"),
        _ => name.into(),
    }
}

pub fn notification_count() -> Option<usize> {
    STATE.with_borrow(|s| s.live_notifications(|n| n.cards.len()))
}

pub fn module_click(module: &ModuleRef, anchor: Rect, monitor: &glaze_desktop::Monitor) -> bool {
    if let Some(provider) = provider(module) {
        crate::flyouts::open(
            if provider == Provider::Notifications {
                crate::flyouts::Kind::Notifications
            } else {
                crate::flyouts::Kind::Integration(provider)
            },
            anchor,
            monitor,
        );
        true
    } else {
        false
    }
}
pub fn panel(provider: Provider) -> Box<dyn crate::flyouts::Panel> {
    Box::new(panels::Integration::new(provider))
}
pub fn notification_center(cx: &mut crate::flyouts::Cx) -> Box<dyn crate::flyouts::Panel> {
    Box::new(panels::NotificationCenter::new(cx))
}

/// Use one live snapshot for the entire dock. A split app or an alias pin gets
/// its retained notifications on the first tile only.
pub fn dock_badges(apps: &[glaze_bars::apps::Item]) -> Vec<usize> {
    STATE.with_borrow(|s| {
        s.live_notifications(|n| {
            if n.counts.is_empty() {
                return Vec::new();
            }
            let ids: Vec<_> = apps.iter().map(|app| s.app_id(app)).collect();
            let mut badges = vec![0; apps.len()];
            for (key, count) in &n.counts {
                if !key.is_empty()
                    && let Some(index) = ids
                        .iter()
                        .position(|id| id.is_some_and(|id| id.eq_ignore_ascii_case(key)))
                {
                    badges[index] += count;
                }
            }
            badges
        })
        .unwrap_or_default()
    })
}
pub fn open_app(app: &glaze_bars::apps::Item, anchor: Rect, monitor: &glaze_desktop::Monitor) {
    STATE.with_borrow_mut(|s| {
        let id = s.app_id(app).unwrap_or_default().to_owned();
        s.app = Some((id, app.name.clone()));
    });
    crate::flyouts::open(crate::flyouts::Kind::AppActions, anchor, monitor);
}
pub fn app_panel() -> Box<dyn crate::flyouts::Panel> {
    let app = STATE.with_borrow_mut(|s| s.app.take()).unwrap_or_default();
    Box::new(panels::AppActions::new(app.0, app.1))
}

pub fn launcher_entries(apps: &mut Vec<glaze_bars::flyouts::index::App>) {
    let config = config();
    if !config.launcher.enabled {
        return;
    }
    let mut add = |id: String, name: String, path: String| {
        apps.push(glaze_bars::flyouts::index::App {
            id,
            name,
            path,
            icon: None,
            keywords: vec!["integration".into()],
            packaged: false,
        });
    };
    add(
        "integration:discord".into(),
        "Discord: open direct messages".into(),
        "https://discord.com/channels/@me".into(),
    );
    // Installed Steam and Epic games (reuses live provider snapshot if active, never duplicates).
    let discovered = STATE
        .with_borrow(|s| {
            s.bars.get(&Provider::Games).and_then(|lease| {
                lease.with_snapshot(|snap| {
                    games::snapshot_from(snap.data.as_ref()).map(|g| {
                        g.steam
                            .games
                            .iter()
                            .chain(&g.epic.games)
                            .map(|game| glaze_integrations::games::LauncherGame {
                                platform: game.platform,
                                id: game.id.clone(),
                                name: game.name.clone(),
                                launch_url: game.launch_url.clone(),
                                icon: game.icon_path.clone(),
                            })
                            .collect::<Vec<_>>()
                    })
                })
            })
        })
        .unwrap_or_else(glaze_integrations::games::launcher_games);
    append_launcher_games(apps, discovered);
}

pub(crate) fn append_launcher_games(
    apps: &mut Vec<glaze_bars::flyouts::index::App>,
    games: Vec<glaze_integrations::games::LauncherGame>,
) {
    for game in games {
        let already = apps.iter().any(|existing| {
            existing.name.eq_ignore_ascii_case(&game.name)
                || existing.path.eq_ignore_ascii_case(&game.launch_url)
        });
        if already {
            continue;
        }
        let (prefix, keywords) = match game.platform {
            glaze_integrations::games::Platform::Steam => {
                ("game:steam", vec!["steam".into(), "game".into()])
            }
            glaze_integrations::games::Platform::Epic => (
                "game:epic",
                vec!["epic".into(), "epic games".into(), "game".into()],
            ),
        };
        apps.push(glaze_bars::flyouts::index::App {
            id: format!("{prefix}:{}", game.id),
            name: game.name,
            path: game.launch_url,
            icon: game.icon.map(|p| p.to_string_lossy().into_owned()),
            keywords,
            packaged: false,
        });
    }
}

/// One bounded worker result; the panel holds it, so late replies cannot affect a replacement panel.
struct Task<T> {
    result: std::sync::mpsc::Receiver<Result<T, String>>,
}
impl<T: Send + 'static> Task<T> {
    fn spawn(job: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> Self {
        // SAFETY: only used as a message destination.
        let thread = unsafe { GetCurrentThreadId() };
        let (tx, result) = std::sync::mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("integration-action".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                let result = job().map_err(|e| e.to_string());
                if tx.send(result).is_ok() {
                    wake(thread);
                }
            });
        Self { result }
    }
    fn take(&self) -> Option<Result<T, String>> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Some(Err("Integration worker could not finish".into()))
            }
        }
    }
}
