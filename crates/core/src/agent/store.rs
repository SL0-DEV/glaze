//! Profile paths, content fingerprints, exclusive locking, atomic file helpers and bounded undo
//! history for `glaze-ctl`.
//!
//! Configuration files live in `%APPDATA%\glaze` (or `--config-dir`). Lock and undo history state
//! live in `%LOCALAPPDATA%\glaze\agent-ctl` (or `--state-dir`, defaulting to `<config-dir>\.glaze-ctl`
//! whenever `--config-dir` is explicitly overridden so isolated runs stay self-contained).

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::agent::docs::DocId;

/// Maximum committed undo history entries retained on disk.
pub const MAX_HISTORY_ENTRIES: usize = 32;
/// Maximum combined size of retained history snapshot files in bytes (4 MiB).
pub const MAX_HISTORY_TOTAL_BYTES: u64 = 4 * 1024 * 1024;
/// Default wait while another `glaze-ctl` invocation holds the profile lock.
pub const DEFAULT_LOCK_TIMEOUT_MS: u64 = 2_000;
/// Upper bound on `--lock-timeout-ms`.
pub const MAX_LOCK_TIMEOUT_MS: u64 = 10_000;
/// Maximum size of a single history entry JSON file read back from disk (2 MiB).
const MAX_HISTORY_RECORD_BYTES: u64 = 2 * 1024 * 1024;
/// Windows sharing violation error code (`ERROR_SHARING_VIOLATION`).
const ERROR_SHARING_VIOLATION: i32 = 32;

/// Resolved directories for one `glaze-ctl` invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentPaths {
    pub config_dir: PathBuf,
    pub state_dir: PathBuf,
    pub isolated: bool,
}

impl AgentPaths {
    /// Resolves paths from optional CLI overrides, falling back to Glaze's standard directories.
    pub fn resolve(config_dir: Option<PathBuf>, state_dir: Option<PathBuf>) -> Result<Self> {
        let isolated = config_dir.is_some();
        let config_dir = match config_dir {
            Some(dir) => dir,
            None => glaze_config::dir()?,
        };
        let state_dir = match state_dir {
            Some(dir) => dir,
            None if isolated => config_dir.join(".glaze-ctl"),
            None => {
                let local = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set")?;
                PathBuf::from(local).join("glaze").join("agent-ctl")
            }
        };
        Ok(Self {
            config_dir,
            state_dir,
            isolated,
        })
    }

    /// Creates self-contained paths rooted under `root` for isolated tests.
    #[cfg(test)]
    pub fn for_test(root: &std::path::Path) -> Self {
        Self {
            config_dir: root.join("config"),
            state_dir: root.join("state"),
            isolated: true,
        }
    }

    pub fn doc_path(&self, doc: DocId) -> PathBuf {
        self.config_dir.join(doc.filename())
    }

    pub fn user_themes_dir(&self) -> PathBuf {
        self.config_dir.join("themes")
    }

    pub fn lock_path(&self) -> PathBuf {
        self.state_dir.join("lock")
    }

    pub fn history_dir(&self) -> PathBuf {
        self.state_dir.join("history")
    }

    pub fn history_index_path(&self) -> PathBuf {
        self.history_dir().join("index.json")
    }

    pub fn history_record_path(&self, id: &str) -> PathBuf {
        self.history_dir().join(format!("{id}.json"))
    }
}

/// Exclusive per-profile lock held across mutating operations (apply and undo).
///
/// Backed by a Windows file handle opened with `share_mode(0)`, so the OS kernel releases it
/// automatically even if a process crashes; the lock file itself is never deleted to avoid
/// delete-while-open races.
pub struct ProfileLock {
    _file: File,
}

impl ProfileLock {
    /// Acquires the exclusive lock, retrying briefly until `timeout` expires.
    pub fn acquire(paths: &AgentPaths, timeout: Duration) -> std::result::Result<Self, LockError> {
        std::fs::create_dir_all(&paths.state_dir)
            .map_err(|e| LockError::Io(format!("creating state directory: {e}")))?;
        let lock_path = paths.lock_path();
        let deadline = Instant::now() + timeout;
        loop {
            match OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .share_mode(0)
                .open(&lock_path)
            {
                Ok(file) => return Ok(Self { _file: file }),
                Err(err) if is_lock_busy(&err) => {
                    if Instant::now() >= deadline {
                        return Err(LockError::Busy {
                            timeout_ms: timeout.as_millis() as u64,
                        });
                    }
                    thread::sleep(Duration::from_millis(15));
                }
                Err(err) => {
                    return Err(LockError::Io(format!("opening profile lock: {err}")));
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockError {
    Busy { timeout_ms: u64 },
    Io(String),
}

fn is_lock_busy(err: &std::io::Error) -> bool {
    err.raw_os_error() == Some(ERROR_SHARING_VIOLATION)
        || err.kind() == std::io::ErrorKind::PermissionDenied
}

/// Fingerprint of one document on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocFingerprint {
    pub exists: bool,
    pub sha256: Option<String>,
    pub bytes: u64,
}

impl DocFingerprint {
    pub fn absent() -> Self {
        Self {
            exists: false,
            sha256: None,
            bytes: 0,
        }
    }

    pub fn from_bytes(bytes: &[u8]) -> Self {
        Self {
            exists: true,
            sha256: Some(sha256_hex(bytes)),
            bytes: bytes.len() as u64,
        }
    }

    fn token_part(&self) -> String {
        match &self.sha256 {
            Some(hash) => format!("sha256:{hash}"),
            None => "absent".to_owned(),
        }
    }
}

/// Composite freshness snapshot covering every managed document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateSnapshot {
    pub state_token: String,
    pub documents: BTreeMap<String, DocFingerprint>,
}

pub(super) type DocumentBytes = BTreeMap<DocId, Option<Vec<u8>>>;

impl StateSnapshot {
    /// Reads all managed documents and computes their fingerprints and composite `state_token`.
    pub fn capture(paths: &AgentPaths) -> Result<(Self, DocumentBytes)> {
        let mut raw_bytes = BTreeMap::new();
        let mut documents = BTreeMap::new();
        for doc in DocId::ALL {
            let path = paths.doc_path(doc);
            let bytes = match std::fs::read(&path) {
                Ok(b) => Some(b),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => {
                    return Err(e).with_context(|| format!("reading {}", doc.filename()));
                }
            };
            let fp = match &bytes {
                Some(b) => DocFingerprint::from_bytes(b),
                None => DocFingerprint::absent(),
            };
            documents.insert(doc.as_str().to_owned(), fp);
            raw_bytes.insert(doc, bytes);
        }
        let state_token = compute_state_token(&documents);
        Ok((
            Self {
                state_token,
                documents,
            },
            raw_bytes,
        ))
    }
}

pub fn compute_state_token(documents: &BTreeMap<String, DocFingerprint>) -> String {
    let mut material = String::from("v1");
    for doc in DocId::ALL {
        let key = doc.as_str();
        let part = documents
            .get(key)
            .map_or_else(|| "absent".to_owned(), DocFingerprint::token_part);
        material.push('|');
        material.push_str(key);
        material.push('=');
        material.push_str(&part);
    }
    let digest = sha256_hex(material.as_bytes());
    format!("glaze-state-v1:{}", &digest[..32])
}

/// Per-document backup stored inside a history record (never returned verbatim in stdout listings).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryDocBackup {
    pub doc: DocId,
    pub existed_before: bool,
    pub before_text: Option<String>,
    pub after_text: String,
    pub sha256_before: Option<String>,
    pub sha256_after: String,
}

/// Full history record stored at `<state-dir>/history/<id>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryRecord {
    pub id: String,
    pub timestamp_utc: String,
    pub summary: String,
    pub state_before: String,
    pub state_after: String,
    pub docs: Vec<HistoryDocBackup>,
}

/// Public, privacy-safe summary of a history entry stored in `index.json` and returned by `history`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryMeta {
    pub id: String,
    pub timestamp_utc: String,
    pub summary: String,
    pub docs: Vec<String>,
    pub undone: bool,
    pub state_before: String,
    pub state_after: String,
    pub doc_hashes_after: BTreeMap<String, String>,
}

/// Persistent history index stored at `<state-dir>/history/index.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HistoryIndex {
    pub next_seq: u64,
    pub entries: Vec<HistoryMeta>,
}

impl HistoryIndex {
    pub fn load(paths: &AgentPaths) -> Result<Self> {
        let path = paths.history_index_path();
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let index: Self =
                    serde_json::from_str(&text).context("parsing agent history index")?;
                if index
                    .entries
                    .iter()
                    .any(|entry| !is_safe_history_id(&entry.id))
                {
                    bail!("invalid id in agent history index");
                }
                Ok(index)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).context("reading agent history index"),
        }
    }

    pub fn save(&self, paths: &AgentPaths) -> Result<()> {
        let path = paths.history_index_path();
        let text = serde_json::to_string_pretty(self)? + "\n";
        glaze_bars::files::write_atomic(&path, text.as_bytes())
    }

    /// Generates a collision-free, filename-safe history id and advances the sequence counter.
    pub fn allocate_id(&mut self, timestamp_utc: &str, state_after: &str) -> String {
        self.next_seq = self.next_seq.saturating_add(1);
        let compact_ts: String = timestamp_utc
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        let short_hash = state_after
            .rsplit(':')
            .next()
            .unwrap_or(state_after)
            .chars()
            .take(8)
            .collect::<String>();
        format!("{compact_ts}-{:04}-{short_hash}", self.next_seq)
    }

    /// Appends a committed record, then prunes oldest entries to stay within entry and byte caps.
    pub fn commit(&mut self, paths: &AgentPaths, record: &HistoryRecord) -> Result<()> {
        let mut doc_hashes_after = BTreeMap::new();
        let mut docs = Vec::new();
        for item in &record.docs {
            docs.push(item.doc.as_str().to_owned());
            doc_hashes_after.insert(item.doc.as_str().to_owned(), item.sha256_after.clone());
        }
        self.entries.push(HistoryMeta {
            id: record.id.clone(),
            timestamp_utc: record.timestamp_utc.clone(),
            summary: record.summary.clone(),
            docs,
            undone: false,
            state_before: record.state_before.clone(),
            state_after: record.state_after.clone(),
            doc_hashes_after,
        });
        // Persist the new index first. No previous undo snapshot may disappear if
        // the index write fails, even at the history cap.
        let mut total = 0;
        let keep = self
            .entries
            .iter()
            .rev()
            .take(MAX_HISTORY_ENTRIES)
            .take_while(|item| {
                total +=
                    std::fs::metadata(paths.history_record_path(&item.id)).map_or(0, |m| m.len());
                total <= MAX_HISTORY_TOTAL_BYTES
            })
            .count();
        let retired: Vec<_> = self.entries.drain(..self.entries.len() - keep).collect();
        self.save(paths)?;
        for entry in retired {
            remove_history_record(paths, &entry.id);
        }
        Ok(())
    }

    pub fn find_target(&self, id: Option<&str>) -> Option<&HistoryMeta> {
        match id {
            Some(wanted) => self.entries.iter().find(|entry| entry.id == wanted),
            None => self.entries.iter().rev().find(|entry| !entry.undone),
        }
    }

    pub fn mark_undone(&mut self, id: &str) -> bool {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) {
            entry.undone = true;
            true
        } else {
            false
        }
    }
}

/// Saves a full history record atomically before applying edits.
pub fn write_history_record(paths: &AgentPaths, record: &HistoryRecord) -> Result<()> {
    let path = paths.history_record_path(&record.id);
    let text = serde_json::to_string(record)? + "\n";
    if text.len() as u64 > MAX_HISTORY_TOTAL_BYTES {
        bail!("change is too large for undo history, split it into smaller patches");
    }
    glaze_bars::files::write_atomic(&path, text.as_bytes())
}

/// Removes an uncommitted history record (for rollback cleanup).
pub fn remove_history_record(paths: &AgentPaths, id: &str) {
    let _ = std::fs::remove_file(paths.history_record_path(id));
}

/// Reads a saved history record by id, rejecting unsafe ids or oversized files.
pub fn read_history_record(paths: &AgentPaths, id: &str) -> Result<HistoryRecord> {
    if !is_safe_history_id(id) {
        bail!("invalid history id {id:?}");
    }
    let path = paths.history_record_path(id);
    let meta =
        std::fs::metadata(&path).with_context(|| format!("history record {id:?} not found"))?;
    if meta.len() > MAX_HISTORY_RECORD_BYTES {
        bail!("history record {id:?} exceeds size limit");
    }
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading history {id:?}"))?;
    let record: HistoryRecord =
        serde_json::from_str(&text).with_context(|| format!("parsing history {id:?}"))?;
    if record.id != id
        || record.docs.iter().any(|d| {
            d.existed_before != d.before_text.is_some()
                || d.before_text.as_deref().map(|t| sha256_hex(t.as_bytes())) != d.sha256_before
                || sha256_hex(d.after_text.as_bytes()) != d.sha256_after
        })
    {
        bail!("history record {id:?} is inconsistent");
    }
    Ok(record)
}

pub fn is_safe_history_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Returns the current UTC timestamp formatted as RFC 3339 (`YYYY-MM-DDTHH:MM:SSZ`).
pub fn utc_now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(data))
}
