//! The big files of the wallpapers that come with Glaze. Setup leaves them out to stay small;
//! [`missing`] says which ones a wallpaper still needs, and [`get`] fetches them. glaze-core does
//! that for the wallpapers in use, so choosing one is enough.
//!
//! `themes/catalog.json` lists every file with its size and hash, so what arrives is checked
//! against what was reviewed, and nothing else ever lands in the folder.

use std::fs;
use std::path::{Component, Path, PathBuf};

#[cfg(feature = "get")]
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

/// Files up to this size are always in Setup: manifests, shaders and the pictures on the cards.
/// `scripts/release/wallpaper-files.ps1` leaves out the rest.
pub const IN_SETUP: u64 = 256 * 1024;

/// The release whose `themes/` has every file of the catalog. The release build checks that too.
pub const RELEASE: &str = "v0.4.0";

/// Where files wait until all of them are right: beside the themes, so moving them is a rename.
#[cfg(feature = "get")]
const WAITING: &str = ".getting";

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct File {
    /// Under the themes folder, with forward slashes.
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

/// The files `catalog.json` lists for one themes folder.
#[derive(Debug, Default)]
pub struct Catalog {
    root: PathBuf,
    files: Vec<File>,
}

impl Catalog {
    /// Empty when `root` has no catalog, as the user's own themes don't.
    pub fn read(root: &Path) -> Self {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Theme {
            assets: Vec<File>,
        }
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Json {
            themes: Vec<Theme>,
            legacy_assets: Vec<File>,
        }
        let json: Json = fs::read(root.join("catalog.json"))
            .ok()
            .and_then(|json| serde_json::from_slice(&json).ok())
            .unwrap_or_default();
        let mut files: Vec<_> = json
            .themes
            .into_iter()
            .flat_map(|theme| theme.assets)
            .chain(json.legacy_assets)
            .collect();
        files.retain(|file| {
            Path::new(&file.path)
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
        });
        Self {
            root: root.to_owned(),
            files,
        }
    }

    /// The one that lists the theme in `dir`.
    fn of(dir: &Path) -> Self {
        let root = dir
            .ancestors()
            .skip(1)
            .take(2)
            .find(|root| root.join("catalog.json").is_file());
        root.map(Self::read).unwrap_or_default()
    }

    /// Every file of the theme in `dir`.
    fn files(&self, dir: &Path) -> impl Iterator<Item = &File> {
        let folder = dir
            .strip_prefix(&self.root)
            .ok()
            .filter(|folder| !folder.as_os_str().is_empty());
        self.files.iter().filter(move |file| {
            folder.is_some_and(|folder| Path::new(&file.path).starts_with(folder))
        })
    }

    /// What the theme in `dir` still needs.
    pub fn missing(&self, dir: &Path) -> Vec<File> {
        self.files(dir)
            .filter(|file| !self.root.join(&file.path).exists())
            .cloned()
            .collect()
    }

    /// The files of the theme in `dir` that Glaze fetched, and can fetch again. One of another size
    /// is the person's own version of it.
    pub fn fetched(&self, dir: &Path) -> Vec<File> {
        let is_ours = |file: &&File| {
            self.root.join(&file.path).metadata().is_ok_and(|found| found.len() == file.bytes)
        };
        self.files(dir)
            .filter(|file| file.bytes > IN_SETUP)
            .filter(is_ours)
            .cloned()
            .collect()
    }
}

/// What the theme in `dir` still needs. Nothing for a theme that didn't come with Glaze.
pub fn missing(dir: &Path) -> Vec<File> {
    Catalog::of(dir).missing(dir)
}

/// Removes the files Glaze fetched for the theme in `dir`. Using it again fetches them again.
pub fn remove(dir: &Path) -> std::io::Result<()> {
    let catalog = Catalog::of(dir);
    catalog
        .fetched(dir)
        .iter()
        .try_for_each(|file| fs::remove_file(catalog.root.join(&file.path)))
}

pub fn size(files: &[File]) -> u64 {
    files.iter().map(|file| file.bytes).sum()
}

/// "11 MB", as the cards say it. Never "0 MB".
pub fn size_label(bytes: u64) -> String {
    let mb = bytes as f64 / 1_000_000.0;
    if mb < 9.95 {
        format!("{:.1} MB", mb.max(0.1))
    } else {
        format!("{mb:.0} MB")
    }
}

/// How far getting a wallpaper is, for the windows that show it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Progress {
    /// The theme's folder.
    pub dir: PathBuf,
    pub got: u64,
    pub of: u64,
    /// Why it stopped. For a wallpaper in use, glaze-core tries again by itself.
    pub error: Option<String>,
}

impl Progress {
    fn file() -> Option<PathBuf> {
        Some(
            PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
                .join("glaze")
                .join("wallpaper-files.json"),
        )
    }

    /// What Glaze is getting now, if anything.
    pub fn read() -> Option<Self> {
        serde_json::from_slice(&fs::read(Self::file()?).ok()?).ok()
    }

    /// Says it to the other windows, or that nothing is being fetched.
    #[cfg(feature = "get")]
    fn tell(progress: Option<&Self>) {
        let Some(file) = Self::file() else { return };
        let Some(progress) = progress else {
            let _ = fs::remove_file(file);
            return;
        };
        let written = file
            .parent()
            .map(fs::create_dir_all)
            .and_then(|_| serde_json::to_vec(progress).ok());
        // Another window may be reading it: a later write says the same and more.
        let _ = written.map(|json| fs::write(file, json));
    }
}

/// Takes a piece of a download. An error ends it.
#[cfg(feature = "get")]
pub type Sink<'a> = &'a mut dyn FnMut(&[u8]) -> Result<()>;

/// Gets what the theme in `dir` still needs, telling every window how far it is. It ends early
/// once `wanted` answers false. The folder changes only when every file is there and right.
#[cfg(feature = "get")]
pub fn get(dir: &Path, mut wanted: impl FnMut() -> bool) -> Result<()> {
    const TELL_EVERY: std::time::Duration = std::time::Duration::from_millis(250);
    if missing(dir).is_empty() {
        return Ok(());
    }
    let mut now = Progress {
        dir: dir.to_owned(),
        ..Progress::default()
    };
    let (mut told, mut stopped) = (None::<std::time::Instant>, false);
    let result = get_from(
        dir,
        |got, of| {
            (now.got, now.of) = (got, of);
            if told.is_none_or(|at| at.elapsed() >= TELL_EVERY) {
                Progress::tell(Some(&now));
                told = Some(std::time::Instant::now());
            }
            stopped = !wanted();
            !stopped
        },
        |path, sink| {
            let path: String = path.split('/').map(escape).collect::<Vec<_>>().join("/");
            crate::http::get(
                "raw.githubusercontent.com",
                &format!("/Snowy7/glaze/{RELEASE}/themes/{path}"),
                0,
                sink,
            )
        },
    );
    now.error = result
        .as_ref()
        .err()
        .filter(|_| !stopped)
        .map(|error| error.to_string());
    Progress::tell(now.error.is_some().then_some(&now));
    result
}

/// Forgets what an earlier run left half done.
#[cfg(feature = "get")]
pub fn clean() {
    Progress::tell(None);
    for root in crate::theme_roots() {
        let _ = fs::remove_dir_all(root.join(WAITING));
    }
}

#[cfg(feature = "get")]
fn escape(part: &str) -> String {
    let mut out = String::new();
    for byte in part.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' => out.push(byte.into()),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// The folder files wait in, gone again with whatever is still in it.
#[cfg(feature = "get")]
struct Waiting(PathBuf);

#[cfg(feature = "get")]
impl Drop for Waiting {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
        // The last one takes the parent along; it stays while another theme's files wait there.
        let _ = self.0.parent().map(fs::remove_dir);
    }
}

#[cfg(feature = "get")]
fn get_from(
    dir: &Path,
    mut progress: impl FnMut(u64, u64) -> bool,
    mut download: impl FnMut(&str, Sink) -> Result<()>,
) -> Result<()> {
    use sha2::{Digest, Sha256};
    use std::io::Write;

    let catalog = Catalog::of(dir);
    let files = catalog.missing(dir);
    if files.is_empty() {
        return Ok(());
    }
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    let waiting = Waiting(
        catalog
            .root
            .join(WAITING)
            .join(format!("{name}-{}", std::process::id())),
    );
    fs::create_dir_all(&waiting.0)
        .with_context(|| format!("Glaze can\u{2019}t write to {}", catalog.root.display()))?;
    let (mut got, of) = (0, size(&files));
    for (n, file) in files.iter().enumerate() {
        let mut out = fs::File::create(waiting.0.join(n.to_string()))?;
        let (mut hash, mut bytes) = (Sha256::new(), 0);
        download(&file.path, &mut |piece| {
            bytes += piece.len() as u64;
            ensure!(
                bytes <= file.bytes,
                "{} is not the file it should be",
                file.path
            );
            hash.update(piece);
            out.write_all(piece)?;
            got += piece.len() as u64;
            ensure!(progress(got, of), "Stopped");
            Ok(())
        })?;
        let hash: String = hash
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        ensure!(
            bytes == file.bytes && hash.eq_ignore_ascii_case(&file.sha256),
            "{} is not the file it should be",
            file.path
        );
    }
    for (n, file) in files.iter().enumerate() {
        let to = catalog.root.join(&file.path);
        fs::create_dir_all(to.parent().context("a file has a folder")?)?;
        fs::rename(waiting.0.join(n.to_string()), to)?;
    }
    Ok(())
}

#[cfg(all(test, feature = "get"))]
mod tests {
    use super::*;
    use anyhow::bail;

    /// A themes folder with one theme that has its manifest and no movie.
    fn themes(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("glaze-media-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("sea")).unwrap();
        fs::write(root.join("sea/theme.json"), "{}").unwrap();
        // The hash of "waves".
        let json = r#"{"themes": [{"id": "sea", "assets": [
            {"path": "sea/theme.json", "bytes": 2, "sha256": "-"},
            {"path": "sea/media/loop.mp4", "bytes": 5, "sha256": "HASH"},
            {"path": "seaside/loop.mp4", "bytes": 5, "sha256": "-"},
            {"path": "sea/../../out.mp4", "bytes": 5, "sha256": "-"}]}], "legacy_assets": []}"#;
        use sha2::Digest;
        let hash: String = sha2::Sha256::digest(b"waves")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        fs::write(root.join("catalog.json"), json.replace("HASH", &hash)).unwrap();
        root
    }

    #[test]
    fn gets_what_is_missing_and_only_that() {
        let root = themes("gets");
        let sea = root.join("sea");
        assert_eq!(
            missing(&sea)
                .iter()
                .map(|f| f.path.as_str())
                .collect::<Vec<_>>(),
            ["sea/media/loop.mp4"]
        );
        let (mut asked, mut heard) = (Vec::new(), Vec::new());
        get_from(
            &sea,
            |got, of| {
                heard.push((got, of));
                true
            },
            |path, sink| {
                asked.push(path.to_owned());
                sink(b"wa")?;
                sink(b"ves")
            },
        )
        .unwrap();
        assert_eq!(
            (asked, heard),
            (vec!["sea/media/loop.mp4".to_owned()], vec![(2, 5), (5, 5)])
        );
        assert_eq!(fs::read(sea.join("media/loop.mp4")).unwrap(), b"waves");
        assert!(missing(&sea).is_empty() && !root.join(WAITING).exists());
        // Nothing left to get: nothing is asked for.
        get_from(&sea, |_, _| true, |_, _| bail!("asked again")).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    /// "Free up space" must never take a film someone put in place of ours.
    #[test]
    fn only_the_file_glaze_fetched_can_be_taken_away() {
        let root = themes("fetched");
        let big = IN_SETUP as usize + 1;
        let json = format!(
            r#"{{"themes": [{{"assets": [{{"path": "sea/media/loop.mp4", "bytes": {big}, "sha256": "-"}}]}}]}}"#
        );
        fs::write(root.join("catalog.json"), json).unwrap();
        let (sea, film) = (root.join("sea"), root.join("sea/media/loop.mp4"));
        fs::create_dir_all(film.parent().unwrap()).unwrap();
        fs::write(&film, vec![0; big + 7]).unwrap();
        remove(&sea).unwrap();
        assert!(film.exists());
        fs::write(&film, vec![0; big]).unwrap();
        remove(&sea).unwrap();
        assert!(!film.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_wrong_stopped_or_broken_download_leaves_nothing_behind() {
        let root = themes("wrong");
        let sea = root.join("sea");
        type Download = fn(&str, Sink) -> Result<()>;
        let wrong: [(Download, bool, &str); 4] = [
            (|_, sink| sink(b"waste"), true, "not the file"),
            (|_, sink| sink(b"waves and more"), true, "not the file"),
            (
                |_, sink| sink(b"wa").and_then(|()| bail!("No connection")),
                true,
                "No connection",
            ),
            (|_, sink| sink(b"waves"), false, "Stopped"),
        ];
        for (download, go_on, why) in wrong {
            let error = get_from(&sea, |_, _| go_on, download).unwrap_err();
            assert!(format!("{error:#}").contains(why), "{error:#}");
            assert!(!sea.join("media").exists() && !root.join(WAITING).exists());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_bundled_catalog_covers_every_big_file() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes");
        let catalog = Catalog::read(&root);
        assert!(catalog.files.len() > 100);
        let mut folders = vec![root.clone()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap().flatten() {
                let (path, about) = (entry.path(), entry.metadata().unwrap());
                if about.is_dir() {
                    folders.push(path);
                } else if about.len() > IN_SETUP {
                    let name = path
                        .strip_prefix(&root)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/");
                    let listed = catalog.files.iter().find(|file| file.path == name);
                    assert_eq!(listed.map(|file| file.bytes), Some(about.len()), "{name}");
                    // Cards show these without the big files.
                    assert!(!name.contains("/preview."), "{name} is a card's picture");
                }
            }
        }
    }

    #[test]
    #[ignore = "downloads from the public repository"]
    fn a_real_file_arrives_whole() {
        let mut bytes = 0;
        crate::http::get(
            "raw.githubusercontent.com",
            &format!("/Snowy7/glaze/{RELEASE}/themes/milky-way/preview.jpg"),
            0,
            &mut |piece| {
                bytes += piece.len();
                Ok(())
            },
        )
        .unwrap();
        let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes/milky-way/preview.jpg");
        assert_eq!(bytes as u64, fs::metadata(here).unwrap().len());
        assert!(
            crate::http::get(
                "raw.githubusercontent.com",
                "/Snowy7/glaze/nowhere",
                0,
                &mut |_| Ok(())
            )
            .is_err()
        );
    }
}
