//! Says when connected headphones, a mouse or a keyboard run low, and the PC itself where Explorer
//! isn't there to say it. Windows shows a device's battery only in its settings.
use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use glaze_bars::flyouts::bluetooth;
use glaze_bars::system;
use glaze_bars::wake::Waker;
use windows::core::GUID;

use super::Reply;

const FIRST: Duration = Duration::from_secs(90);
const EVERY: Duration = Duration::from_secs(10 * 60);
/// Said once below each, in percent.
const LEVELS: [u8; 2] = [10, 20];
/// Charged by this much, a battery is said again.
const CHARGED: u8 = 5;
/// The PC's own battery among the devices.
const PC: GUID = GUID::zeroed();

/// A battery that runs low.
#[derive(Debug, Clone, PartialEq)]
pub struct Low {
    /// The device; `None` is the PC.
    pub name: Option<String>,
    pub percent: u8,
}

/// The level at which each one was last said.
#[derive(Default)]
struct Said(HashMap<GUID, u8>);

impl Said {
    /// Which of `now` to say. One that isn't connected keeps what was said of it.
    fn news(&mut self, now: &HashMap<GUID, u8>) -> Vec<(GUID, u8)> {
        self.0.retain(|id, level| now.get(id).is_none_or(|percent| *percent <= *level + CHARGED));
        let mut news = Vec::new();
        for (&id, &percent) in now {
            let Some(level) = LEVELS.into_iter().find(|level| percent <= *level) else { continue };
            if self.0.get(&id).is_none_or(|said| level < *said) {
                self.0.insert(id, level);
                news.push((id, percent));
            }
        }
        news
    }
}

pub struct Batteries {
    next: Instant,
    said: Arc<Mutex<Said>>,
}

impl Batteries {
    pub fn new() -> Self {
        Self { next: Instant::now() + FIRST, said: Arc::default() }
    }

    pub fn due(&self) -> Instant {
        self.next
    }

    /// Looks at them when it is time, on a thread that goes away again. `pc`: at the PC's own too.
    pub fn tick(&mut self, now: Instant, pc: bool, replies: &Sender<Reply>, waker: &Waker) {
        if now < self.next {
            return;
        }
        self.next = now + EVERY;
        let (said, replies, waker) = (self.said.clone(), replies.clone(), waker.clone());
        let started = std::thread::Builder::new().name("batteries".into()).spawn(move || {
            let mut levels = bluetooth::batteries();
            if pc && let Some(battery) = system::battery().filter(|battery| !battery.charging) {
                levels.insert(PC, battery.percent);
            }
            let news = said.lock().unwrap_or_else(|e| e.into_inner()).news(&levels);
            if news.is_empty() {
                return;
            }
            let devices = bluetooth::paired().unwrap_or_default();
            let low = news.into_iter().map(|(id, percent)| {
                let name = devices.iter().find(|device| device.container == Some(id)).map(|device| device.name.clone());
                Low { name: (id != PC).then(|| name.unwrap_or_else(|| "A Bluetooth device".into())), percent }
            });
            if replies.send(Reply::Low(low.collect())).is_ok() {
                waker.wake();
            }
        });
        if let Err(error) = started {
            log::warn!("batteries: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_battery_is_said_once_at_each_level_until_it_is_charged() {
        let mut said = Said::default();
        let mut at = |percent: Option<u8>| {
            let now = percent.map(|percent| (GUID::from_u128(1), percent)).into_iter().collect();
            said.news(&now).len()
        };
        assert_eq!([at(Some(60)), at(Some(20)), at(Some(17)), at(Some(10)), at(Some(9))], [0, 1, 0, 1, 0]);
        assert_eq!([at(None), at(Some(9))], [0, 0], "switched off and on");
        assert_eq!([at(Some(80)), at(Some(18))], [0, 1], "charged and used again");
    }
}
