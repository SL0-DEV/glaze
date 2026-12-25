//! One JSON file that several programs change: read, changed and written by one of them at a time.

use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// What is in the file; without one, the default.
pub fn read<T: DeserializeOwned + Default>(path: &Path) -> Result<T> {
    match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).with_context(|| format!("in {}", path.display())),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// Changes the file and returns what is in it then. Nothing is written when `change` fails.
pub fn change<T, R>(path: &Path, change: impl FnOnce(&mut T) -> Result<R>) -> Result<(T, R)>
where
    T: DeserializeOwned + Serialize + Default,
{
    fs::create_dir_all(path.parent().context("the file has no folder")?)?;
    let lock = File::create(path.with_extension("lock"))?;
    lock.lock()?;
    let mut value = read(path)?;
    let done = change(&mut value)?;
    let temp = path.with_extension("json.tmp");
    fs::write(&temp, serde_json::to_string_pretty(&value)? + "\n")?;
    fs::rename(&temp, path)?;
    Ok((value, done))
}
