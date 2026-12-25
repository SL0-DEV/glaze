//! Per-user preferences and the default-on activity publisher, using core's existing
//! config notification and message loop. Children watch its lifetime-checked publication.

use crate::desktop_extras::DesktopExtras;
use glaze_config::Config;
use glaze_tweaks::foreground_first::Governor;
use glaze_tweaks::game_activity::GameWatcher;
use glaze_tweaks::system::SystemTweaks;
use std::sync::mpsc;

pub struct SystemSettings {
    preferences: Option<mpsc::Sender<Config>>,
    worker: Option<std::thread::JoinHandle<()>>,
    game: Option<GameWatcher>,
    first: Governor,
}

impl SystemSettings {
    pub fn new(config: &Config) -> Self {
        let (send, requests) = mpsc::channel::<Config>();
        // The same worker owns crash recovery, ordered transitions and final restoration.
        let worker = std::thread::spawn(move || {
            let mut extras = DesktopExtras::new();
            let mut preferences = None;
            for desired in requests {
                extras.apply(&desired);
                if preferences.is_none() {
                    preferences = SystemTweaks::new()
                        .inspect_err(|error| {
                            log::warn!("system preferences unavailable: {error:#}")
                        })
                        .ok();
                }
                if let Some(controller) = &mut preferences
                    && let Err(error) = controller.apply(&desired.system)
                {
                    log::warn!("system preferences not applied: {error:#}");
                }
            }
            // Dropping SystemTweaks restores the original preferences.
        });
        let mut settings = Self {
            preferences: Some(send),
            worker: Some(worker),
            game: None,
            first: Governor::default(),
        };
        settings.apply(config);
        settings
    }

    pub fn apply(&mut self, config: &Config) {
        if let Some(send) = &self.preferences
            && send.send(config.clone()).is_err()
        {
            log::warn!("system preferences worker stopped");
        }
        if config.system.game_activity.unwrap_or(true) {
            if self.game.is_none() {
                self.game = GameWatcher::start()
                    .inspect_err(|error| log::warn!("game activity unavailable: {error:#}"))
                    .ok();
            }
        } else {
            self.game = None;
        }
        let system = &config.system;
        self.first.set(
            system
                .foreground_first
                .unwrap_or(true)
                .then(|| system.foreground_first_exempt.clone()),
        );
    }

    /// Called on normal quit and panic; drops cover error exits as well.
    pub fn stop(&mut self) {
        self.game = None;
        // Everything it lowered goes back to normal.
        self.first.set(None);
        self.preferences = None;
        if let Some(worker) = self.worker.take() {
            crate::finish_worker(worker, std::time::Duration::from_millis(1500));
        }
    }
}

impl Drop for SystemSettings {
    fn drop(&mut self) {
        self.stop();
    }
}
