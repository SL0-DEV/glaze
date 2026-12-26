//! Tells of each notification as it arrives, where Windows itself shows none (it needs Explorer
//! for that, docs/no-explorer.md). Windows' list has them all the same, but its change event
//! wants package identity (see `notifications`), and its undocumented signals (WNF) are silent for
//! the second one of an app. So this looks at the file Windows writes each of them to: at its size
//! and time, never into it.

use std::collections::HashSet;
use std::fs::OpenOptions;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::Duration;

use windows::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;

use super::notifications::{Notification, NotificationList, NotificationsLane};
use super::toast;
use super::toggles::dnd;
use crate::flyouts::Done;
use crate::wake::{Msg, Waker};

/// Between two looks at the file, which take some 40 µs each.
const LOOK: Duration = Duration::from_millis(500);
/// Between two of the whole list, where there is no such file.
const POLL: Duration = Duration::from_secs(3);
/// An app often sends a few at once.
const SETTLE: Duration = Duration::from_millis(40);

enum Wake {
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
        std::thread::Builder::new().name("arrivals".into()).spawn(move || {
            let mut lane = NotificationsLane::new(icons);
            let mut book = Book::windows();
            let mut seen = Seen::default();
            book.changed();
            seen.new_in(lane.list());
            loop {
                match woken.recv_timeout(if book.state.is_some() { LOOK } else { POLL }) {
                    Ok(Wake::Dismiss(id)) => {
                        let _ = lane.dismiss(id).inspect_err(|e| log::warn!("notification {id}: {e}"));
                    }
                    Ok(Wake::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                    Err(RecvTimeoutError::Timeout) => {}
                }
                if !book.changed() {
                    continue;
                }
                std::thread::sleep(SETTLE);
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

/// Where Windows writes them down: a database, and the log its changes go to first.
struct Book {
    files: [PathBuf; 2],
    /// Size and time of the last write.
    state: Option<(u64, u64)>,
}

impl Book {
    fn windows() -> Self {
        let folder = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Microsoft/Windows/Notifications");
        Self { files: ["wpndatabase.db-wal", "wpndatabase.db"].map(|name| folder.join(name)), state: None }
    }

    /// Whether something was written since the last call. Without a file nobody knows: always.
    fn changed(&mut self) -> bool {
        // Opened, as a folder's own list has old numbers of a file that is in use.
        let state = |file: &PathBuf| {
            let file = OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES.0).open(file).ok()?.metadata().ok()?;
            Some((file.file_size(), file.last_write_time()))
        };
        let now = self.files.iter().find_map(state);
        std::mem::replace(&mut self.state, now) != now || now.is_none()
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

    #[test]
    fn a_write_is_noticed_while_the_file_is_in_use() {
        use std::io::Write;
        let folder = std::env::temp_dir().join(format!("glaze-arrivals-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let mut book = Book { files: ["log", "book"].map(|name| folder.join(name)), state: None };
        assert!(book.changed() && book.changed(), "nothing to go by");
        std::fs::write(&book.files[1], "one").unwrap();
        assert!(book.changed() && !book.changed());
        let mut log = std::fs::File::create(&book.files[0]).unwrap();
        assert!(book.changed() && !book.changed());
        log.write_all(b"two").unwrap();
        assert!(book.changed() && !book.changed());
        drop(log);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
