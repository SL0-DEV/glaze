//! The shelf: files put aside from the bar or the dock, to be dragged out again somewhere else
//! (`%APPDATA%\glaze\shelf.json`). It holds where they are, not copies. Only what never was a
//! file, such as a picture dragged out of a browser, is kept in [`folder`].

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

const MOST: usize = 200;
/// How long a file of our own stays after it left the shelf: a slow copy may still read it.
const LEFT_OVER: Duration = Duration::from_secs(7 * 24 * 3600);

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shelf {
    /// The newest last.
    pub items: Vec<Item>,
    /// Whether things stay after they were dragged out.
    pub keep: bool,
    last_id: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Item {
    pub id: u64,
    pub path: PathBuf,
}

impl Item {
    pub fn name(&self) -> String {
        self.path.file_name().unwrap_or(self.path.as_os_str()).to_string_lossy().into_owned()
    }
}

pub fn path() -> Result<PathBuf> {
    Ok(crate::dir()?.join("shelf.json"))
}

/// Where what never was a file is kept.
pub fn folder() -> Result<PathBuf> {
    Ok(PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA")?).join("glaze").join("shelf"))
}

impl Shelf {
    pub fn load() -> Result<Self> {
        crate::shared::read(&path()?)
    }

    /// Changes the shelf on the disk, one program at a time, and returns it as it is then.
    pub fn change<T>(change: impl FnOnce(&mut Self) -> Result<T>) -> Result<(Self, T)> {
        crate::shared::change(&path()?, change)
    }

    /// Puts files on it. One that is there already becomes the newest. How many are new.
    pub fn add(&mut self, paths: impl IntoIterator<Item = PathBuf>) -> Result<usize> {
        let mut new = 0;
        for path in paths {
            ensure!(path.is_absolute(), "{} is not a full path.", path.display());
            let same = |item: &Item| item.path.as_os_str().eq_ignore_ascii_case(path.as_os_str());
            if let Some(at) = self.items.iter().position(same) {
                let item = self.items.remove(at);
                self.items.push(item);
                continue;
            }
            ensure!(self.items.len() < MOST, "The shelf is full.");
            self.last_id += 1;
            self.items.push(Item { id: self.last_id, path });
            new += 1;
        }
        Ok(new)
    }

    /// Takes things off it; the files stay where they are.
    pub fn remove(&mut self, ids: &[u64]) {
        self.items.retain(|item| !ids.contains(&item.id));
    }
}

/// A new file in [`folder`] for something called `name`, whatever that has in it.
pub fn new_file(name: &str) -> Result<PathBuf> {
    let folder = folder()?;
    std::fs::create_dir_all(&folder)?;
    Ok(free_name(&folder, name))
}

fn free_name(folder: &Path, name: &str) -> PathBuf {
    let plain: String = name.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { ' ' } else { c }).collect();
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let plain = plain.trim_matches(['.', ' ']);
    let given = Path::new(if plain.is_empty() { "Dropped" } else { plain });
    let ending = given.extension().map(|e| format!(".{}", e.to_string_lossy())).filter(|e| e.len() <= 12).unwrap_or_default();
    let whole = given.to_string_lossy();
    let stem: String = whole[..whole.len() - ending.len()].chars().take(80).collect();
    let stem = stem.trim_end();
    (1..)
        .map(|n| folder.join(if n == 1 { format!("{stem}{ending}") } else { format!("{stem} ({n}){ending}") }))
        .find(|path| !path.exists())
        .expect("a name is free")
}

/// Deletes files of our own that left the shelf a week ago.
pub fn tidy() -> Result<()> {
    tidy_in(&folder()?, &Shelf::load()?, SystemTime::now())
}

fn tidy_in(folder: &Path, shelf: &Shelf, now: SystemTime) -> Result<()> {
    let Ok(files) = std::fs::read_dir(folder) else { return Ok(()) };
    for file in files.flatten() {
        let used = shelf.items.iter().any(|item| item.path == file.path());
        let old = file.metadata().and_then(|m| m.modified()).is_ok_and(|at| now.duration_since(at).is_ok_and(|age| age > LEFT_OVER));
        if old && !used && file.file_type().is_ok_and(|kind| kind.is_file()) {
            std::fs::remove_file(file.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_kept_once_and_the_newest_last() {
        let mut shelf = Shelf::default();
        let paths = |names: &[&str]| names.iter().map(|n| PathBuf::from(format!(r"C:\Work\{n}"))).collect::<Vec<_>>();
        assert_eq!(shelf.add(paths(&["a.png", "b.png"])).unwrap(), 2);
        assert_eq!(shelf.add(paths(&["A.PNG", "c.png"])).unwrap(), 1);
        let names = |shelf: &Shelf| shelf.items.iter().map(Item::name).collect::<Vec<_>>();
        assert_eq!(names(&shelf), ["b.png", "a.png", "c.png"]);
        shelf.remove(&[1, 2]);
        assert_eq!(names(&shelf), ["c.png"]);
        // An id is never given twice.
        shelf.add(paths(&["d.png"])).unwrap();
        assert_eq!(shelf.items[1].id, 4);
        assert!(shelf.add([PathBuf::from("d.png")]).is_err());
        assert!(shelf.add((0..MOST).map(|n| PathBuf::from(format!(r"C:\{n}")))).is_err());
    }

    #[test]
    fn what_never_was_a_file_gets_a_name_windows_takes() {
        let folder = std::env::temp_dir().join(format!("glaze-shelf-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let name = |given: &str| free_name(&folder, given).file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(name("What? A: \"cat\"/dog.png"), "What A cat dog.png");
        assert_eq!(name(" .. "), "Dropped");
        assert_eq!(name(&"long ".repeat(60)).chars().count(), 79);
        std::fs::write(folder.join("cat.png"), "x").unwrap();
        assert_eq!(name("cat.png"), "cat (2).png");
        // Only what is off the shelf goes, and only after a while.
        std::fs::write(folder.join("kept.png"), "x").unwrap();
        let mut shelf = Shelf::default();
        shelf.add([folder.join("kept.png")]).unwrap();
        tidy_in(&folder, &shelf, SystemTime::now()).unwrap();
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);
        tidy_in(&folder, &shelf, SystemTime::now() + LEFT_OVER * 2).unwrap();
        assert_eq!(name("cat.png"), "cat.png");
        assert_eq!(name("kept.png"), "kept (2).png");
        std::fs::remove_dir_all(folder).unwrap();
    }
}
