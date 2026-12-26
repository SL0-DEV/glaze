//! File-backed name search. The shell uses only the bounded named-pipe client; scanning and
//! watches live in the opt-in `glaze-index` process. See `docs/index.md`.

mod backing;
mod budget;
mod journal;
mod names;
pub mod pipe;
pub mod query;
mod quiet;
mod residency;
mod room;
pub mod rules;
pub mod scan;
pub mod service;
mod spool;
mod startup;
pub mod store;
mod volumes;
pub mod watch;
pub mod words;

use serde::{Deserialize, Serialize};

pub const PIPE: &str = r"\\.\pipe\glaze-index";

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum Request {
    Search { query: String, limit: usize },
    Sizes { path: String, limit: usize },
    Tree { path: String, depth: usize, limit: usize },
    Largest { path: String, limit: usize },
    /// The person's own files with one of these endings, the newest first and `skip` of them left
    /// out: a page of all pictures, say. Files under `least` bytes don't count, nor those of
    /// programs and projects, nor those in the folders `without`.
    Newest {
        endings: Vec<String>,
        least: u64,
        skip: usize,
        limit: usize,
        #[serde(default)]
        without: Vec<String>,
    },
    Status,
    Rescan,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hit {
    pub name: String,
    pub path: String,
    pub directory: bool,
    pub size: u64,
    pub files: u32,
    /// Unix seconds, saturated at the representable range.
    pub modified: u32,
    /// Logical bytes and file count are lower bounds when an excluded/inaccessible tree exists.
    #[serde(default)]
    pub size_unknown: bool,
    #[serde(default)]
    pub excluded: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum Progress {
    Starting,
    Loading { checked: usize, total: usize },
    Reading { drive: String, files: usize, total: Option<usize> },
    Updating,
    Ready,
    Off,
    Failed,
    NoRoom,
}

impl Progress {
    pub fn busy(&self) -> bool {
        matches!(self, Self::Starting | Self::Loading { .. } | Self::Reading { .. } | Self::Updating)
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Response {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree: Option<SizeTree>,
    pub hits: Vec<Hit>,
    /// How many files a [`Request::Newest`] has in all its pages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<usize>,
    pub entries: usize,
    pub scanning: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<Progress>,
    pub elapsed_us: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A query result only. Children omitted at the depth boundary are not enumerated.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SizeTree {
    pub entry: Hit,
    pub children: Vec<SizeTree>,
    pub remaining: usize,
    pub remaining_bytes: u64,
}
