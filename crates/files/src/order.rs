//! How each folder was last sorted and grouped, kept between windows and restarts. A folder
//! nobody chose an order for is sorted as the last one that was.
//!
//! It has its own file, read again for every folder: each Files window writes all of its
//! preferences at once, so an older window would undo what a newer one remembered.
use crate::model::{Column, Sort};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Older folders are forgotten past this many.
const KEPT: usize = 500;

/// Newest first.
#[derive(Default, Serialize, Deserialize)]
struct Saved {
    folders: Vec<Folder>,
    /// The order chosen last, wherever that was.
    #[serde(default)]
    last: Option<Sort>,
}

#[derive(Serialize, Deserialize)]
struct Folder {
    path: String,
    #[serde(flatten)]
    sort: Sort,
}

fn file() -> anyhow::Result<PathBuf> {
    Ok(glaze_config::dir()?.join("files-folders.json"))
}

/// The order chosen for a folder, or else the one chosen last anywhere. The Recycle Bin starts
/// with what was deleted last.
pub fn of(path: &str) -> Option<Sort> {
    let saved = file().map(|file| read(&file)).unwrap_or_default();
    find(&saved, path).or(if crate::trash::is(path) {
        Some(Sort { column: Column::Modified, descending: true, group: None })
    } else {
        saved.last
    })
}

pub fn remember(path: &str, sort: Sort) -> anyhow::Result<()> {
    write(&file()?, path, sort)
}

fn read(file: &Path) -> Saved {
    std::fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// `D:\` and `D:` are one place, and so is any spelling in capitals.
fn same(a: &str, b: &str) -> bool {
    let bare = |path: &str| path.trim_end_matches(['\\', '/']).to_lowercase();
    bare(a) == bare(b)
}

fn find(saved: &Saved, path: &str) -> Option<Sort> {
    let folder = saved.folders.iter().find(|f| same(&f.path, path))?;
    Some(folder.sort)
}

fn write(file: &Path, path: &str, sort: Sort) -> anyhow::Result<()> {
    let mut saved = read(file);
    saved.folders.retain(|f| !same(&f.path, path));
    // The groups stay with the folder they were made for.
    if !crate::trash::is(path) {
        saved.last = Some(Sort { group: None, ..sort });
    }
    let path = path.to_owned();
    saved.folders.insert(0, Folder { path, sort });
    saved.folders.truncate(KEPT);
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let part = file.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&part, serde_json::to_vec(&saved)?)?;
    std::fs::rename(part, file)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_folder_keeps_its_own_order() {
        let dir = std::env::temp_dir().join(format!("glaze-order-{}", std::process::id()));
        let file = dir.join("files-folders.json");
        let newest = Sort {
            column: Column::Modified,
            descending: true,
            group: Some(Column::Type),
        };
        write(&file, r"D:\Games", newest).unwrap();
        write(&file, r"D:\", Sort::default()).unwrap();
        let saved = read(&file);
        assert_eq!(find(&saved, r"d:\games\"), Some(newest));
        assert_eq!(find(&saved, "D:"), Some(Sort::default()));
        assert_eq!(find(&saved, r"D:\Games\Mods"), None);
        assert_eq!(saved.last, Some(Sort::default()), "what the other folders follow");
        write(&file, r"D:\Games", newest).unwrap();
        assert_eq!(read(&file).last, Some(Sort { group: None, ..newest }), "without the groups");

        for n in 0..KEPT {
            write(&file, &format!(r"D:\{n}"), newest).unwrap();
        }
        let saved = read(&file);
        assert_eq!(saved.folders.len(), KEPT);
        assert_eq!(find(&saved, r"D:\Games"), None);

        // A damaged file costs the remembered orders, never the folder.
        std::fs::write(&file, "{").unwrap();
        assert_eq!(find(&read(&file), r"D:\1"), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
