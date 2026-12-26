//! The words in pictures and PDFs. Reading them takes a moment for each file (`glaze_app::words`),
//! so what was read stays in `%LOCALAPPDATA%\glaze\words.jsonl`: Files' `text:` searches, Photos
//! and the launcher all look there, and a file is read once. Words of files that are gone leave
//! it with the next search in their folder, or the next capture saved there.
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// How large the file of words may get before the oldest go.
const KEPT: usize = 64 << 20;

/// A file as it was when it was read. One that differs has to be read again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub path: PathBuf,
    pub size: u64,
    /// In seconds since 1970.
    pub modified: u64,
}

impl File {
    pub fn new(path: PathBuf, size: u64, modified: SystemTime) -> Self {
        Self { path, size, modified: modified.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) }
    }

    /// As it is on the drive now.
    pub fn at(path: &Path) -> std::io::Result<Self> {
        let meta = fs::metadata(path)?;
        Ok(Self::new(path.to_owned(), meta.len(), meta.modified()?))
    }
}

/// What was read of a file, one line of JSON each. A later line about the same file counts.
#[derive(Serialize, Deserialize)]
struct Line<'a> {
    #[serde(borrow)]
    path: Cow<'a, str>,
    size: u64,
    modified: u64,
    #[serde(borrow)]
    words: Cow<'a, str>,
}

/// The files read so far in one folder, and whether the words looked for are in them.
pub struct Known {
    folder: String,
    files: HashMap<String, Seen>,
}
struct Seen {
    size: u64,
    modified: u64,
    found: bool,
    /// Met again by this search, unchanged.
    here: bool,
}

/// A file with the words looked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Met {
    pub file: File,
    /// Some of its words around them.
    pub around: String,
}

fn file() -> Result<PathBuf> {
    Ok(glaze_tweaks::palette::local_dir()?.join("words.jsonl"))
}

/// Text as it is looked through: small letters, one space between words.
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&word.to_lowercase());
    }
    out
}

/// Every line of the file of words. Half a line, from a PC that went off, is passed over.
fn lines(from: &Path, mut each: impl FnMut(&[u8], Line)) {
    let Ok(file) = fs::File::open(from) else { return };
    let mut reader = BufReader::with_capacity(1 << 18, file);
    let mut line = Vec::new();
    while reader.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
        if let Ok(read) = serde_json::from_slice(&line) {
            each(&line, read);
        }
        line.clear();
    }
}

impl Known {
    /// Looks for `phrase` ([`plain`]) in what was read below `folder` before; `None`: everywhere.
    pub fn new(folder: Option<&Path>, phrase: &str) -> Self {
        let mut folder = folder.unwrap_or(Path::new("")).to_string_lossy().to_lowercase();
        if !folder.is_empty() && !folder.ends_with('\\') {
            folder.push('\\');
        }
        let mut files = HashMap::new();
        lines(&file().unwrap_or_default(), |_, line| {
            let path = line.path.to_lowercase();
            if path.starts_with(&folder) {
                let found = line.words.contains(phrase);
                files.insert(path, Seen { size: line.size, modified: line.modified, found, here: false });
            }
        });
        Self { folder, files }
    }

    /// Whether the words are in `file`. `None` when it has to be read first.
    pub fn found(&mut self, file: &File) -> Option<bool> {
        let seen = self.files.get_mut(&file.path.to_string_lossy().to_lowercase())?;
        seen.here = (seen.size, seen.modified) == (file.size, file.modified);
        seen.here.then_some(seen.found)
    }

    /// After a search met every file in the folder: forgets those that are gone or changed.
    pub fn tidy(self) -> Result<()> {
        let path = file()?;
        let large = fs::metadata(&path).is_ok_and(|m| m.len() > KEPT as u64);
        if !large && self.files.values().all(|seen| seen.here) {
            return Ok(());
        }
        let stays = |line: &Line| {
            let path = line.path.to_lowercase();
            let same = |seen: &Seen| seen.here && (seen.size, seen.modified) == (line.size, line.modified);
            !path.starts_with(&self.folder) || self.files.get(&path).is_some_and(same)
        };
        let mut size = 0;
        lines(&path, |raw, line| size += if stays(&line) { raw.len() } else { 0 });
        let half = path.with_extension(format!("{}.new", std::process::id()));
        let mut out = BufWriter::new(fs::File::create(&half)?);
        let mut written = Ok(());
        lines(&path, |raw, line| {
            if !stays(&line) || written.is_err() {
                return;
            }
            // The oldest stand first. Some room is left, or every search would be back here.
            if large && size > KEPT / 4 * 3 {
                size -= raw.len();
            } else {
                written = out.write_all(raw);
            }
        });
        written?;
        out.into_inner().map_err(|e| e.into_error())?;
        fs::rename(&half, &path)?;
        Ok(())
    }
}

/// Keeps what was read of `of` ([`plain`]).
pub fn keep(of: &File, words: &str) -> Result<()> {
    let line = Line { path: of.path.to_string_lossy(), size: of.size, modified: of.modified, words: words.into() };
    let mut line = serde_json::to_vec(&line)?;
    line.push(b'\n');
    let path = file()?;
    fs::create_dir_all(path.parent().unwrap_or(&path))?;
    // In one go: another window may be adding its own.
    fs::OpenOptions::new().create(true).append(true).open(path)?.write_all(&line)?;
    Ok(())
}

/// Forgets the files of a folder that are gone or changed.
pub fn tidy(folder: &Path) -> Result<()> {
    let mut known = Known::new(Some(folder), "");
    let paths: Vec<_> = known.files.keys().map(PathBuf::from).collect();
    for file in paths.iter().filter_map(|path| File::at(path).ok()) {
        known.found(&file);
    }
    known.tidy()
}

/// The files read so far in which words begin with each of those in `query`, the newest first.
pub fn find(query: &str, most: usize) -> Vec<Met> {
    file().map(|from| find_in(&from, query, most)).unwrap_or_default()
}

fn find_in(from: &Path, query: &str, most: usize) -> Vec<Met> {
    let query = plain(query);
    let mut met = HashMap::new();
    lines(from, |_, line| {
        let begins = |word: &str| line.words.match_indices(word).map(|(at, _)| at).find(|at| begins_word(&line.words, *at));
        let key = line.path.to_lowercase();
        let places: Option<Vec<_>> = query.split(' ').map(begins).collect();
        let Some(first) = places.and_then(|places| places.into_iter().min()) else {
            met.remove(&key);
            return;
        };
        let file = File { path: line.path.as_ref().into(), size: line.size, modified: line.modified };
        met.insert(key, Met { file, around: around(&line.words, first) });
    });
    let mut met: Vec<_> = met.into_values().collect();
    met.sort_by_key(|met| std::cmp::Reverse(met.file.modified));
    met.into_iter().filter(|met| File::at(&met.file.path).is_ok_and(|now| now == met.file)).take(most).collect()
}

fn begins_word(text: &str, at: usize) -> bool {
    !text[..at].chars().next_back().is_some_and(char::is_alphanumeric)
}

/// A few words of `text`, from just before `at`.
fn around(text: &str, at: usize) -> String {
    let before = text[..at].rmatch_indices(' ').nth(2).map_or(0, |(space, _)| space + 1);
    let from = if at - before > 40 { at } else { before };
    let end = text[from..].char_indices().nth(90).map_or(text.len(), |(n, _)| from + n);
    let lead = if from > 0 { "…" } else { "" };
    let more = if end < text.len() { "…" } else { "" };
    format!("{lead}{}{more}", text[from..end].trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_files_with_every_word_are_found_as_they_are_now() {
        let root = std::env::temp_dir().join(format!("glaze-kept-words-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let from = root.join("words.jsonl");
        let add = |name: &str, words: &str, back: u64| {
            let path = root.join(name);
            fs::write(&path, name).unwrap();
            let file = File { modified: File::at(&path).unwrap().modified - back, ..File::at(&path).unwrap() };
            fs::File::options().write(true).open(&path).unwrap().set_modified(UNIX_EPOCH + std::time::Duration::from_secs(file.modified)).unwrap();
            let line = Line { path: file.path.to_string_lossy(), size: file.size, modified: file.modified, words: words.into() };
            let mut out = fs::OpenOptions::new().create(true).append(true).open(&from).unwrap();
            writeln!(out, "{}", serde_json::to_string(&line).unwrap()).unwrap();
        };
        add("old.png", "your dentist appointment is on friday at 3", 90);
        add("new.png", "one two three four the (dentist) said friday", 20);
        add("inside.png", "a superdentist on friday", 10);
        add("gone.png", "dentist friday", 5);
        fs::remove_file(root.join("gone.png")).unwrap();
        add("again.png", "dentist friday", 4);
        add("again.png", "read again: nothing", 3);
        let found = find_in(&from, " Fri  DENT", 9);
        let names: Vec<_> = found.iter().map(|met| met.file.path.file_name().unwrap().to_string_lossy()).collect();
        assert_eq!(names, ["new.png", "old.png"]);
        assert_eq!(found[0].around, "…four the (dentist) said friday");
        assert_eq!(found[1].around, "your dentist appointment is on friday at 3");
        assert_eq!(find_in(&from, "dentist", 1).len(), 1);
        fs::remove_dir_all(root).unwrap();
    }
}
