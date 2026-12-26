//! Tells of each notification as it arrives, where Windows itself shows none (it needs Explorer
//! for that, docs/no-explorer.md). Windows' list has them all the same, but its change event
//! wants package identity (see `notifications`). So this waits for the signal behind Windows' own
//! count of them, a WNF state, and then reads the list; without the signal, every few seconds.

use std::collections::HashSet;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::Duration;

use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::core::{s, w};

use super::notifications::{Notification, NotificationList, NotificationsLane};
use super::toast;
use super::toggles::dnd;
use crate::flyouts::Done;
use crate::wake::{Msg, Waker};

/// `WNF_SHEL_NOTIFICATIONS`: how many there are, published with every change.
const COUNT: u64 = 0x0D83_063E_A3BC_1035;
const POLL: Duration = Duration::from_secs(3);
/// An app often sends a few at once.
const SETTLE: Duration = Duration::from_millis(40);

type Changed = unsafe extern "system" fn(u64, u32, *const c_void, *const Sender<Wake>, *const c_void, u32) -> i32;
type Subscribe =
    unsafe extern "system" fn(*mut *mut c_void, u64, u32, Changed, *const Sender<Wake>, *const c_void, u32, u32) -> i32;
type Unsubscribe = unsafe extern "system" fn(*mut c_void) -> i32;

enum Wake {
    Changed,
    Dismiss(u32),
    Stop,
}

/// Watching while it lives.
pub struct Arrivals(Sender<Wake>);

impl Arrivals {
    /// New ones come as [`Done::Arrived`], the oldest first; those there already don't, nor
    /// those that come while do not disturb is on.
    pub fn watch(waker: Waker, icons: PathBuf) -> std::io::Result<Self> {
        let (wake, woken) = mpsc::channel();
        let changed = wake.clone();
        std::thread::Builder::new().name("arrivals".into()).spawn(move || {
            let mut lane = NotificationsLane::new(icons);
            let mut seen = Seen::default();
            seen.new_in(lane.list());
            let signal = Signal::subscribe(changed);
            loop {
                let wait = if signal.is_some() { Duration::MAX } else { POLL };
                let first = match woken.recv_timeout(wait) {
                    Ok(wake) => Some(wake),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                };
                if matches!(first, Some(Wake::Changed)) {
                    std::thread::sleep(SETTLE);
                }
                for wake in first.into_iter().chain(woken.try_iter()) {
                    match wake {
                        Wake::Changed => {}
                        Wake::Dismiss(id) => {
                            let _ = lane.dismiss(id).inspect_err(|e| log::warn!("notification {id}: {e}"));
                        }
                        Wake::Stop => return,
                    }
                }
                let mut new = seen.new_in(lane.list());
                if !new.is_empty() && dnd::read() != Some(true) {
                    new.iter_mut().for_each(|note| note.offer = toast::offer(note.id));
                    waker.send(Msg::Flyout(Done::Arrived(new)));
                }
            }
        })?;
        Ok(Self(wake))
    }

    /// Takes one off Windows' list.
    pub fn dismiss(&self, id: u32) {
        let _ = self.0.send(Wake::Dismiss(id));
    }
}

impl Drop for Arrivals {
    fn drop(&mut self) {
        let _ = self.0.send(Wake::Stop);
    }
}

#[derive(Default)]
struct Seen(HashSet<(u32, u64)>);

impl Seen {
    /// What `list` (the newest first) has that the last one hadn't, the oldest first.
    fn new_in(&mut self, list: NotificationList) -> Vec<Notification> {
        // It couldn't be read this time: what is there isn't new the next time.
        if list.error.is_some() {
            return Vec::new();
        }
        let list = list.notifications;
        // An app may put another text under an id it used before.
        let now: HashSet<_> = list.iter().map(|n| (n.id, n.at)).collect();
        let before = std::mem::replace(&mut self.0, now);
        list.into_iter().filter(|n| !before.contains(&(n.id, n.at))).rev().collect()
    }
}

/// The subscription, and what it calls back with.
struct Signal {
    handle: *mut c_void,
    unsubscribe: Unsubscribe,
    _to: Box<Sender<Wake>>,
}

impl Signal {
    fn subscribe(to: Sender<Wake>) -> Option<Self> {
        let to = Box::new(to);
        // SAFETY: ntdll's own functions, with the signatures every caller in Windows uses. The
        // box outlives the subscription, which ends (and waits for running calls) in `drop`.
        unsafe {
            let ntdll = GetModuleHandleW(w!("ntdll.dll")).ok()?;
            let subscribe: Subscribe =
                std::mem::transmute(GetProcAddress(ntdll, s!("RtlSubscribeWnfStateChangeNotification"))?);
            let unsubscribe: Unsubscribe =
                std::mem::transmute(GetProcAddress(ntdll, s!("RtlUnsubscribeWnfNotificationWaitForCompletion"))?);
            let mut handle = std::ptr::null_mut();
            let status = subscribe(&mut handle, COUNT, 0, changed, &raw const *to, std::ptr::null(), 0, 0);
            if status < 0 {
                log::info!("new notifications: no signal ({status:#x}); looking every {POLL:?}");
                return None;
            }
            Some(Self { handle, unsubscribe, _to: to })
        }
    }
}

impl Drop for Signal {
    fn drop(&mut self) {
        // SAFETY: the subscription made above, ended once.
        unsafe { (self.unsubscribe)(self.handle) };
    }
}

unsafe extern "system" fn changed(
    _: u64,
    _: u32,
    _: *const c_void,
    to: *const Sender<Wake>,
    _: *const c_void,
    _: u32,
) -> i32 {
    // SAFETY: the sender `subscribe` was given, alive until the subscription ends.
    let _ = unsafe { &*to }.send(Wake::Changed);
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(id: u32, at: u64) -> Notification {
        Notification {
            id,
            app: "Mail".into(),
            aumid: None,
            package_family_name: None,
            icon: None,
            title: format!("{id}"),
            body: String::new(),
            at,
            offer: None,
        }
    }

    #[test]
    fn only_what_was_not_there_before_arrives_oldest_first() {
        let list = |notifications| NotificationList { notifications, error: None };
        let mut seen = Seen::default();
        seen.new_in(list(vec![note(2, 20), note(1, 10)]));
        assert_eq!(seen.new_in(list(vec![note(4, 40), note(3, 30), note(2, 20)])), [note(3, 30), note(4, 40)]);
        assert!(seen.new_in(list(vec![note(4, 40)])).is_empty());
        seen.new_in(NotificationList { notifications: vec![], error: Some("unavailable") });
        assert!(seen.new_in(list(vec![note(4, 40)])).is_empty(), "a failed read makes nothing new");
        assert_eq!(seen.new_in(list(vec![note(4, 50)])), [note(4, 50)], "the same id with something new");
    }

    /// Windows' own signal, on this PC; nothing is shown or changed.
    #[test]
    fn windows_has_the_signal() {
        let (tx, rx) = mpsc::channel();
        let signal = Signal::subscribe(tx).expect("subscribed");
        assert!(matches!(rx.recv_timeout(Duration::from_secs(2)), Ok(Wake::Changed)), "the current state comes at once");
        drop(signal);
    }
}
