//! Boot-session ephemeral persistence for Transparency Board.
//!
//! Saves compact vector board data to `%LOCALAPPDATA%\glaze\board-session\boards-<token>.json`,
//! where `<token>` lives only in Windows' volatile registry (`REG_OPTION_VOLATILE`). Closing
//! Transparency Board frees 100% of its RAM while keeping all boards ready for the next open;
//! shutting down or rebooting Windows drops the volatile token and purges the temporary file.

use std::path::PathBuf;

use anyhow::{Context, Result};
use glaze_desktop::boot_session;

use crate::model::SessionData;

/// Persistence handle for the current Windows boot session.
#[derive(Debug, Clone)]
pub struct SessionStore {
    dir: PathBuf,
    /// Fixed token for isolated tests; `None` uses Windows' volatile registry boot-session token.
    fixed_token: Option<String>,
}

impl SessionStore {
    /// Production store under `%LOCALAPPDATA%\glaze\board-session`, bound to Windows' volatile
    /// boot-session registry key.
    pub fn system() -> Result<Self> {
        Ok(Self {
            dir: boot_session::session_dir()?,
            fixed_token: None,
        })
    }

    /// Isolated store for unit tests (never touches real `HKCU` or `%LOCALAPPDATA%`).
    pub fn isolated(dir: PathBuf, token: impl Into<String>) -> Self {
        Self {
            dir,
            fixed_token: Some(token.into()),
        }
    }

    fn current_token(&self) -> Option<String> {
        match &self.fixed_token {
            Some(token) => Some(token.clone()),
            None => boot_session::current_token(),
        }
    }

    fn ensure_token(&self) -> Result<String> {
        match &self.fixed_token {
            Some(token) => Ok(token.clone()),
            None => boot_session::ensure_token(),
        }
    }

    /// Purges snapshots from any previous boot and loads the active boot session's boards.
    /// Returns a fresh default session if none was saved yet (or if a file was unreadable).
    pub fn load(&self) -> SessionData {
        let active = self.current_token();
        if let Err(err) = boot_session::purge_stale_in(&self.dir, active.as_deref()) {
            log::warn!("purging stale board sessions: {err:#}");
        }
        let Some(token) = active else {
            return SessionData::default();
        };
        let path = self.dir.join(boot_session::session_file_name(&token));
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return SessionData::default(),
            Err(err) => {
                log::warn!("reading board session {}: {err}", path.display());
                return SessionData::default();
            }
        };
        match serde_json::from_slice::<SessionData>(&bytes) {
            Ok(mut data) => {
                data.sanitize();
                data
            }
            Err(err) => {
                log::warn!("corrupt board session {}: {err}; starting clean", path.display());
                SessionData::default()
            }
        }
    }

    /// Atomically saves `data` for the current boot session. Avoids disk/registry writes when
    /// the session is pristine and no file has been written yet.
    pub fn save(&self, data: &SessionData) -> Result<()> {
        if data.is_pristine() && self.current_token().is_none() {
            return Ok(());
        }
        let token = self.ensure_token()?;
        std::fs::create_dir_all(&self.dir)
            .with_context(|| format!("creating {}", self.dir.display()))?;
        let path = self.dir.join(boot_session::session_file_name(&token));
        let temp = self
            .dir
            .join(format!("boards-{token}.{}.tmp", std::process::id()));
        // Compact JSON keeps disk writes small (a few KB) and fast on close or debounced edit.
        let bytes = serde_json::to_vec(data).context("serializing board session")?;
        std::fs::write(&temp, bytes)
            .with_context(|| format!("writing {}", temp.display()))?;
        std::fs::rename(&temp, &path)
            .with_context(|| format!("renaming {} to {}", temp.display(), path.display()))?;
        Ok(())
    }

    /// Removes all temporary session data immediately (used on shutdown and `--clear-session`).
    pub fn clear(&self) -> Result<()> {
        if self.fixed_token.is_some() {
            let _ = boot_session::clear_all_in(&self.dir)?;
        } else {
            let _ = boot_session::clear_all()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{BoardState, ItemKind, PALETTE};
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_dir() -> PathBuf {
        std::env::temp_dir().join(format!(
            "glaze-board-store-test-{}-{}",
            std::process::id(),
            TEST_SEQ.fetch_add(1, Ordering::Relaxed)
        ))
    }

    #[test]
    fn saves_and_restores_across_close_reopen_in_same_boot_then_wipes_on_new_boot() {
        let dir = temp_dir();
        let boot_1 = "11111111111111112222222222222222";
        let boot_2 = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

        // Pristine save does not write an empty file unnecessarily.
        let store1 = SessionStore::isolated(dir.clone(), boot_1);
        let loaded = store1.load();
        assert!(loaded.is_pristine());

        // Draw across two boards and save (simulating close).
        let mut state = BoardState::new(loaded);
        state.add_item(
            PALETTE[0].rgb,
            4.5,
            false,
            ItemKind::Arrow {
                from: [20.0, 30.0],
                to: [240.0, 120.0],
            },
        );
        state.new_board();
        state.add_item(
            PALETTE[4].rgb,
            4.5,
            true,
            ItemKind::Rect {
                from: [100.0, 100.0],
                to: [300.0, 220.0],
            },
        );
        store1.save(&state.data).unwrap();

        // Reopen in the SAME boot session -> all boards and drawings are restored.
        let restored = store1.load();
        assert_eq!(restored.boards.len(), 2);
        assert_eq!(restored.active_board, 1);
        assert_eq!(restored.boards[0].items.len(), 1);
        assert_eq!(restored.boards[1].items.len(), 1);

        // Next boot has a different volatile session token -> old boot's file is purged!
        let store2 = SessionStore::isolated(dir.clone(), boot_2);
        let fresh = store2.load();
        assert!(fresh.is_pristine());
        assert!(!dir.join(boot_session::session_file_name(boot_1)).exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_snapshot_recovers_cleanly_without_panicking() {
        let dir = temp_dir();
        let token = "abcdef0123456789abcdef0123456789";
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(boot_session::session_file_name(token)), b"{not-json").unwrap();
        let store = SessionStore::isolated(dir.clone(), token);
        let data = store.load();
        assert!(data.is_pristine());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
