//! What the person's own agents can ask of Files (`glaze_agent`, `--agent`): finding files, what
//! takes the space, and moving things to the Recycle Bin once the person said yes. Everything
//! goes through the same guards as the Storage page, and nothing is ever deleted for good.
use crate::{
    recycle::{self, Receipt, Work},
    search::Notice,
    shell::Apartment,
    storage::{self, Mode, Update, data},
    trash,
};
use anyhow::{Context, Result, bail, ensure};
use glaze_agent::{Answer, Call, SoFar, Then};
use glaze_app::{ask, files::size};
use glaze_index::{Hit, Request, SizeTree, pipe};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};

pub fn answer(call: &Call, so_far: SoFar) -> Result<Answer> {
    match call.tool.as_str() {
        "files_find" => find(&call.read()?),
        "files_places" => {
            let _apartment = Apartment::new()?;
            Ok(json!({"places": crate::places::registered()}).into())
        }
        "files_index_status" => {
            match pipe::request(&Request::Status, 500) {
                Ok(status) => Ok(serde_json::to_value(status)?.into()),
                Err(_) => {
                    let phase = if glaze_config::Config::load()?.experimental.file_index {
                        glaze_index::Progress::Failed
                    } else {
                        glaze_index::Progress::Off
                    };
                    Ok(json!({"entries":0, "scanning":false, "progress":phase}).into())
                }
            }
        }
        "files_list_zip" | "files_extract" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Archive { path: String }
            let Archive { path } = call.read()?;
            if call.tool == "files_extract" {
                data::plain(Path::new(&path))?;
                let folder = crate::archive::run(&[path], true)?;
                return Ok(json!({"folder": folder}).into());
            }
            let mut entries = crate::archive::list(Path::new(&path))?;
            let more = entries.len() > 500;
            entries.truncate(500);
            Ok(json!({"entries": entries, "more": more}).into())
        }
        "storage_map" => map(&call.read()?, so_far),
        "storage_suggestions" => suggestions(&call.read()?, so_far),
        "files_recycle" | "_recycle" => recycle(call, so_far),
        "_restore" => restore(&call.read()?),
        "recycle_bin" => bin(&call.read()?),
        "files_restore" => put_back(&call.read()?),
        other => bail!("Files has no tool {other}."),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Find {
    words: String,
    folder: Option<String>,
    #[serde(default = "forty")]
    limit: usize,
}
fn forty() -> usize {
    40
}
/// How long one `text:` search reads new pictures and PDFs before it answers.
const READING: Duration = Duration::from_secs(20);

fn find(Find { words, limit, folder }: &Find) -> Result<Answer> {
    if let Some(phrase) = words.strip_prefix("text:") {
        let phrase = phrase.trim().trim_matches('"');
        ensure!(!phrase.is_empty(), "Enter text to look for.");
        let limit = (*limit).clamp(1, 200);
        let Some(folder) = folder.as_deref() else {
            let met = glaze_index::words::find(phrase, limit);
            let rows: Vec<_> = met.into_iter().map(|met| json!({"path": met.file.path, "around": met.around})).collect();
            let note = "Only pictures and PDFs that were read before. With `folder`, text and new files are looked through too.";
            return Ok(json!({"found": rows, "note": note}).into());
        };
        let folder = Path::new(folder);
        ensure!(folder.is_absolute() && folder.is_dir(), "Choose an existing folder.");
        let mut rows = Vec::new();
        // Pictures and PDFs take a while each. What was read is kept, so asking again goes on.
        let (mut reading, mut unread) = (None, 0);
        let skipped = crate::search::contents(folder, phrase, &|| false, |entry, notice| {
            if let Some(e) = entry { rows.push(json!({"path":e.path})); }
            let mut late = false;
            if let Notice::Reading(done, all) = notice {
                unread = all - done;
                late = reading.get_or_insert_with(Instant::now).elapsed() > READING;
            }
            rows.len() <= limit && !late
        });
        let more = rows.len() > limit;
        rows.truncate(limit);
        let mut value = json!({"found":rows, "more":more, "skipped":skipped});
        if unread > 0 && !more {
            value["unread"] = json!(unread);
            value["note"] = json!("These pictures and PDFs were not read yet. Ask again to go on.");
        }
        return Ok(value.into());
    }
    let request = Request::Search { query: words.clone(), limit: (*limit).clamp(1, 100) };
    let found = pipe::request(&request, 3000)
        .context("Glaze's file index is not running. It starts with Glaze, and waits while a drive is nearly full.")?;
    if let Some(error) = found.error {
        bail!("{error}");
    }
    let rows: Vec<_> = found.hits.iter().map(|h| row(h, Path::new(""))).collect();
    let mut value = json!({"found": rows, "more": found.hits.len() == (*limit).clamp(1, 100), "progress": found.progress});
    if found.scanning {
        value["note"] = json!("The index is still being built; there may be more.");
    }
    Ok(value.into())
}

/// A file or folder as agents read it: below `root`, by the rest of its path.
fn row(hit: &Hit, root: &Path) -> Value {
    let path = Path::new(&hit.path);
    let mut row = json!({"path": path.strip_prefix(root).unwrap_or(path)});
    if hit.directory {
        row["folder"] = json!(true);
    }
    if !hit.size_unknown || hit.size > 0 {
        row["size"] = json!(size(hit.size));
    }
    if hit.modified > 0 {
        row["changed"] = json!(day(hit.modified));
    }
    row
}

/// 2026-12-22, for a count of seconds since 1970.
fn day(seconds: u32) -> String {
    let at = std::time::UNIX_EPOCH + Duration::from_secs(u64::from(seconds));
    let at = glaze_app::when::local(at);
    format!("{}-{:02}-{:02}", at.wYear, at.wMonth, at.wDay)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Map {
    path: String,
    depth: Option<usize>,
}

/// A drive or folder as Storage wants it named: `C:` means its root, not a current folder.
fn place(path: &str) -> Result<String> {
    let path = path.trim().replace('/', "\\");
    let path = if path.len() == 2 && path.ends_with(':') { path + "\\" } else { path };
    ensure!(Path::new(&path).is_dir(), "{path} is not a drive or folder here.");
    Ok(path)
}

fn map(input: &Map, so_far: SoFar) -> Result<Answer> {
    let root = place(&input.path)?;
    let depth = input.depth.unwrap_or(2).clamp(1, 4);
    let report = data::measure(&root, Mode::Map, &AtomicBool::new(false), &|update| {
        match update {
            Update::Progress(files) => so_far(json!({"files_read": files})),
            Update::Partial(ref report) if let Some(tree) = &report.tree => so_far(json!({
                "size_so_far": size(tree.entry.size),
                "inside_so_far": inside(tree, 1, report),
            })),
            _ => {}
        }
    })?;
    let tree = report.tree.as_ref().context("Nothing could be read there.")?;
    let base = Path::new(&root);
    let largest: Vec<_> = report.largest.iter().take(25).map(|h| row(h, base)).collect();
    let mut value = json!({
        "path": root,
        "size": size(tree.entry.size),
        "inside": inside(tree, depth, &report),
        "largest_files": largest,
        "recycle_bin": size(report.bin),
    });
    if let Some(space) = &report.space {
        value["drive"] = json!({"free": size(space.free), "of": size(space.total)});
    }
    if report.scanned {
        value["by_kind"] = storage::KINDS.iter().zip(report.kinds).filter(|(_, n)| *n > 0).map(|(k, n)| ((*k).to_owned(), json!(size(n)))).collect();
    }
    Ok(value.into())
}

fn inside(tree: &SizeTree, depth: usize, report: &data::Report) -> Value {
    let mut rows: Vec<Value> = Vec::new();
    for node in &tree.children {
        let mut row = json!({"name": node.entry.name, "size": size(node.entry.size)});
        if node.entry.directory && depth > 1 && !node.children.is_empty() {
            row["inside"] = inside(node, depth - 1, report);
        }
        if let Some(reason) = report.blocked.get(&node.entry.path) {
            row["keep"] = json!(reason);
        }
        rows.push(row);
    }
    if tree.remaining > 0 {
        rows.push(json!({"name": format!("{} smaller", tree.remaining), "size": size(tree.remaining_bytes)}));
    }
    json!(rows)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Suggest {
    path: String,
    #[serde(default)]
    duplicates: bool,
}

fn suggestions(input: &Suggest, so_far: SoFar) -> Result<Answer> {
    let root = place(&input.path)?;
    let mode = if input.duplicates { Mode::Duplicates } else { Mode::Scan };
    let files = std::cell::Cell::new(0);
    let groups = std::cell::RefCell::new(Vec::new());
    let report = data::measure(&root, mode, &AtomicBool::new(false), &|update| {
        match update {
            Update::Progress(n) => files.set(n),
            Update::Partial(report) => *groups.borrow_mut() = grouped(&report.suggestions),
            _ => return,
        }
        so_far(json!({"files_read": files.get(), "groups": *groups.borrow()}));
    })?;
    let mut value = json!({
        "path": root,
        "size": report.tree.as_ref().map(|t| size(t.entry.size)),
        "groups": grouped(&report.suggestions),
        "recycle_bin": size(report.bin),
    });
    if !report.note.is_empty() {
        value["note"] = json!(report.note);
    }
    Ok(value.into())
}

/// Suggestions by their reason, the largest of each first and the rest as a sum.
fn grouped(rows: &[data::Suggestion]) -> Vec<Value> {
    const EACH: usize = 25;
    let mut reasons: Vec<data::Reason> = Vec::new();
    for row in rows {
        if !reasons.contains(&row.reason) {
            reasons.push(row.reason);
        }
    }
    reasons
        .into_iter()
        .map(|reason| {
            let all: Vec<_> = rows.iter().filter(|r| r.reason == reason).collect();
            let items: Vec<_> = all
                .iter()
                .take(EACH)
                .map(|r| {
                    let mut item = row(&r.hit, Path::new(""));
                    if let Some(like) = &r.like {
                        item["same_as"] = json!(like);
                    }
                    item
                })
                .collect();
            let mut group = json!({
                "group": reason.title,
                "why": reason.note,
                "safe": reason.safe,
                "size": size(all.iter().map(|r| r.hit.size).sum()),
                "items": items,
            });
            if all.len() > EACH {
                group["more"] = json!(all.len() - EACH);
            }
            group
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recycle {
    paths: Vec<String>,
    why: Option<String>,
    /// `_recycle` only: what the list of changes calls it, and whether to go without asking.
    summary: Option<String>,
    #[serde(default)]
    quiet: bool,
    /// `_recycle` only: see `Then::Recycle`.
    over: Option<String>,
}

fn recycle(call: &Call, so_far: SoFar) -> Result<Answer> {
    let input: Recycle = call.read()?;
    // For Studio, about its wallpapers; agents cannot name this tool.
    let for_studio = call.tool == "_recycle";
    ensure!(for_studio || (!input.quiet && input.summary.is_none() && input.over.is_none()), "files_recycle takes paths and why.");
    ensure!(!input.paths.is_empty(), "Which files?");
    let guard = data::Guard::current();
    let mut items = Vec::new();
    for path in &input.paths {
        let path = path.trim_end_matches(['\\', '/']).replace('/', "\\");
        if for_studio {
            recycle::own_wallpaper(Path::new(&path))?;
        } else if let Some(reason) = guard.reason(&path) {
            bail!("{path}: {reason}. Nothing was moved.");
        }
        data::plain(Path::new(&path)).with_context(|| format!("{path}. Nothing was moved"))?;
        if !items.iter().any(|h: &Hit| h.path.eq_ignore_ascii_case(&path)) {
            items.push(measured(&path)?);
        }
    }
    let total: u64 = items.iter().map(|h| h.size).sum();
    let what = match items.as_slice() {
        [one] => format!("“{}”", one.name),
        more => format!("{} items", more.len()),
    };
    if !(input.quiet || (call.trusted && !for_studio)) {
        so_far(json!({"waiting_for": "the person's answer, in a window on their screen"}));
        let question = ask::Question {
            title: format!("{} wants to move {what} to the Recycle Bin", call.who()),
            why: input.why.clone().filter(|why| !why.trim().is_empty()),
            items: items.iter().map(|h| (h.name.clone(), folder_of(&h.path), size(h.size))).collect(),
            note: format!("{} in all. You can put them back from the Recycle Bin.", size(total)),
            yes: "Move to Recycle Bin".into(),
        };
        let refused = match ask::ask(call.who(), question)? {
            ask::Reply::Yes => None,
            ask::Reply::No => Some("The person said no. Do not ask again for the same files."),
            ask::Reply::Nobody => Some("The person did not answer, so nothing was moved."),
        };
        if let Some(answer) = refused {
            return Ok(json!({"moved": 0, "answer": answer}).into());
        }
    }
    let receipts = Arc::new(Mutex::new(Vec::new()));
    let work = if for_studio { Work::Wallpapers(items) } else { Work::Recycle(items) };
    let result = recycle::run(Default::default(), work, receipts.clone());
    let moved = std::mem::take(&mut *receipts.lock().unwrap());
    if moved.is_empty() {
        result?;
        bail!("Windows moved nothing.");
    }
    let mut value = json!({
        "moved": moved.len(),
        "size": size(moved.iter().map(|r| r.size).sum()),
        "note": "The space is free once the Recycle Bin is emptied, which only the person can do.",
    });
    if input.over.is_some() {
        // Nothing went from where the agent sees it.
        value = json!({});
    }
    // Some went before one could not: those can still come back.
    if let Err(error) = result {
        value["problem"] = json!(format!("{error:#}"));
    }
    let summary = input.summary.unwrap_or_else(|| format!("Moved {what} to the Recycle Bin"));
    let mut receipts: Vec<_> = moved.iter().map(Receipt::to_json).collect();
    if let Some(over) = &input.over {
        receipts.iter_mut().for_each(|receipt| receipt["over"] = json!(over));
    }
    Ok(Answer { value, pictures: Vec::new(), then: vec![Then::Recycled { summary, receipts }] })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bin {
    #[serde(default)]
    words: String,
    #[serde(default = "forty")]
    limit: usize,
}

/// Newest first, by the paths things had.
fn bin(Bin { words, limit }: &Bin) -> Result<Answer> {
    let _apartment = Apartment::new()?;
    let words = words.to_lowercase();
    let mut items = trash::entries(|| false, |_| {})?;
    items.retain(|e| words.split_whitespace().all(|word| e.known_path().to_lowercase().contains(word)));
    items.sort_by_key(|e| std::cmp::Reverse(e.modified));
    let limit = (*limit).clamp(1, 200);
    let rows: Vec<_> = items
        .iter()
        .take(limit)
        .map(|e| {
            let seconds = (e.modified / 10_000_000).saturating_sub(11_644_473_600);
            let mut row = json!({"path": e.known_path(), "deleted": day(seconds as u32)});
            if e.directory {
                row["folder"] = json!(true);
            }
            if let Some(bytes) = e.size.map(|size| size.bytes()) {
                row["size"] = json!(size(bytes));
            }
            row
        })
        .collect();
    Ok(json!({"items": rows, "more": items.len() > limit}).into())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PutBack {
    paths: Vec<String>,
}

/// Out of the bin by the paths things had, the newest of each, and never over something else.
fn put_back(input: &PutBack) -> Result<Answer> {
    ensure!(!input.paths.is_empty(), "Which files?");
    let _apartment = Apartment::new()?;
    let mut items = trash::entries(|| false, |_| {})?;
    items.sort_by_key(|e| std::cmp::Reverse(e.modified));
    let (mut held, mut back) = (Vec::new(), Vec::new());
    for path in &input.paths {
        let path = path.trim_end_matches(['\\', '/']).replace('/', "\\");
        let item = items.iter().find(|e| e.known_path().eq_ignore_ascii_case(&path));
        let item = item.with_context(|| format!("{path} is not in the Recycle Bin. Nothing was put back"))?;
        ensure!(!Path::new(&path).try_exists()?, "There is another {path} now. Nothing was put back.");
        if !held.contains(&item.path) {
            held.push(item.path.clone());
            back.push(item.known_path());
        }
    }
    trash::restore(&trash::Which::Items(held), Default::default())?;
    Ok(json!({"put_back": back}).into())
}

fn folder_of(path: &str) -> String {
    Path::new(path).parent().unwrap_or(Path::new("")).display().to_string()
}

/// What is there now, for the question and for the check right before it moves.
fn measured(path: &str) -> Result<Hit> {
    let meta = std::fs::symlink_metadata(path)?;
    let name = Path::new(path).file_name().context("A drive cannot be moved")?.to_string_lossy().into_owned();
    let size = if meta.is_dir() { folder_size(path) } else { meta.len() };
    Ok(Hit {
        name,
        path: path.to_owned(),
        directory: meta.is_dir(),
        size,
        files: 0,
        modified: data::seconds(meta.modified()?),
        size_unknown: false,
        excluded: false,
    })
}

/// From the index at once, else by reading it, for no longer than a person would wait.
fn folder_size(path: &str) -> u64 {
    let request = Request::Sizes { path: path.to_owned(), limit: 1 };
    if let Some(hit) = pipe::request(&request, 500).ok().and_then(|r| r.hits.into_iter().next())
        && hit.path.eq_ignore_ascii_case(path)
        && !hit.excluded
    {
        return hit.size;
    }
    let until = Instant::now() + Duration::from_secs(5);
    let (mut folders, mut sum) = (vec![std::path::PathBuf::from(path)], 0);
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            match entry.metadata() {
                Ok(meta) if meta.is_dir() => folders.push(entry.path()),
                Ok(meta) => sum += meta.len(),
                Err(_) => {}
            }
        }
        if Instant::now() > until {
            break;
        }
    }
    sum
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Restore {
    receipts: Vec<Value>,
}

fn restore(input: &Restore) -> Result<Answer> {
    let receipts: Vec<_> = input.receipts.iter().map(Receipt::from_json).collect::<Result<_>>()?;
    let mut paths: Vec<_> = receipts.iter().map(|r| r.path.clone()).collect();
    recycle::run(Default::default(), Work::Undo(receipts), Arc::default())
        .context("The files did not all come back. The Recycle Bin still has the others")?;
    for (path, receipt) in paths.iter_mut().zip(&input.receipts) {
        if let Some(over) = receipt["over"].as_str().filter(|over| Path::new(over).is_dir()) {
            recycle::own_wallpaper(Path::new(over))?;
            put_over(Path::new(&path), Path::new(over)).with_context(|| format!("It came back as {path}"))?;
            *path = over.into();
        }
    }
    Ok(json!({"put_back": paths}).into())
}

/// Moves a wallpaper's files over another's, one by one as Studio saves them: the engine may
/// have the folder open. `theme.json` is last, as that is what the engine reads again.
fn put_over(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    let mut entries = std::fs::read_dir(from)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|entry| entry.file_name() == "theme.json");
    for entry in entries {
        let place = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            put_over(&entry.path(), &place)?;
        } else {
            std::fs::rename(entry.path(), place)?;
        }
    }
    // Empty by now, so this removes nothing else.
    Ok(std::fs::remove_dir(from)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(tool: &str, input: Value) -> Result<Answer> {
        let call = Call { tool: tool.into(), input, trusted: true, ..Default::default() };
        answer(&call, &|_| {})
    }

    /// Under the profile, as the guard refuses what is not the person's.
    fn folder(name: &str) -> std::path::PathBuf {
        let root = std::path::PathBuf::from(std::env::var("LOCALAPPDATA").unwrap()).join(format!("agent-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("big")).unwrap();
        std::fs::write(root.join("big").join("film.mkv"), vec![1; 300_000]).unwrap();
        std::fs::write(root.join("note.txt"), "x").unwrap();
        root
    }

    #[test]
    fn content_search_reads_nested_text_and_skips_binary_files() -> Result<()> {
        let root = std::env::temp_dir().join(format!("glaze-content-{}", std::process::id()));
        std::fs::create_dir_all(root.join("inside"))?;
        std::fs::write(root.join("inside/note.txt"), "A Winter day")?;
        std::fs::write(root.join("not-text"), b"winter day\0")?;
        let args = json!({"words":"text:winter DAY", "folder":root});
        let value = call("files_find", args)?.value;
        assert_eq!(value["found"].as_array().unwrap().len(), 1);
        assert_eq!(value["found"][0]["path"], json!(root.join("inside").join("note.txt")));
        assert!(call("files_find", json!({"words":"text:hello", "folder":"nowhere"})).is_err());
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn agent_lists_and_extracts_without_replacing_the_source() -> Result<()> {
        let root = std::env::temp_dir().join(format!("glaze-agent-archive-{}", trash::now()));
        std::fs::create_dir(&root)?;
        let file = root.join("one.txt");
        std::fs::write(&file, "original")?;
        let zip = crate::archive::run(&[file.display().to_string()], false)?;
        let listing = call("files_list_zip", json!({"path": zip}))?.value;
        assert_eq!(listing["entries"][0]["name"], "one.txt");
        std::fs::write(&file, "changed")?;
        let extracted = call("files_extract", json!({"path": zip}))?.value;
        let path = Path::new(extracted["folder"].as_str().context("Missing folder")?);
        assert_eq!(std::fs::read(path.join("one.txt"))?, b"original");
        assert_eq!(std::fs::read(file)?, b"changed");
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn says_what_takes_the_space() -> Result<()> {
        let root = folder("map");
        let value = call("storage_map", json!({"path": root}))?.value;
        assert_eq!(value["inside"][0]["name"], "big");
        assert_eq!(value["inside"][0]["inside"][0]["name"], "film.mkv");
        assert_eq!(value["largest_files"][0]["path"], r"big\film.mkv");
        assert_eq!(value["by_kind"]["Video"], "293 KB");
        assert!(call("storage_map", json!({"path": root.join("gone")})).is_err());
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn some_things_never_move_however_an_agent_asks() -> Result<()> {
        let root = folder("guard");
        let (note, glaze) = (root.join("note.txt"), root.join("glaze"));
        std::fs::create_dir_all(&glaze)?;
        for path in [r"C:\Windows\explorer.exe".into(), r"C:\".into(), std::env::var("USERPROFILE")?, glaze.display().to_string()] {
            let refused = call("files_recycle", json!({"paths": [note, path]}));
            assert!(refused.is_err(), "{path}");
        }
        assert!(call("files_recycle", json!({"paths": [note], "quiet": true})).is_err(), "asking is not the agent's to skip");
        assert!(call("_recycle", json!({"paths": [note], "quiet": true})).is_err(), "only wallpapers go this way");
        assert!(note.exists(), "one refusal stops all of it");
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn what_was_saved_over_takes_its_place_again() -> Result<()> {
        let root = folder("over");
        let (old, now) = (root.join("old"), root.join("now"));
        for (dir, text) in [(&old, "old"), (&now, "now")] {
            std::fs::create_dir_all(dir.join("media"))?;
            std::fs::write(dir.join("theme.json"), text)?;
            std::fs::write(dir.join("media").join("base.wgsl"), text)?;
        }
        put_over(&old, &now)?;
        assert_eq!(std::fs::read_to_string(now.join("theme.json"))?, "old");
        assert_eq!(std::fs::read_to_string(now.join("media").join("base.wgsl"))?, "old");
        assert!(!old.exists());
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    /// The bin ends as it began.
    #[test]
    #[ignore = "moves its own files through the real Recycle Bin"]
    fn what_was_recycled_comes_back() -> Result<()> {
        let root = folder("bin");
        let film = root.join("big");
        let answer = call("files_recycle", json!({"paths": [film]}))?;
        ensure!(!film.exists(), "it moved");
        let [Then::Recycled { receipts, .. }] = answer.then.as_slice() else { bail!("no receipts") };
        // The bin lists it by its old path, and gives it back by that too, once.
        let listed = call("recycle_bin", json!({"words": film.to_string_lossy()}))?;
        assert_eq!(listed.value["items"][0]["path"], json!(film));
        std::fs::create_dir(&film)?;
        assert!(call("files_restore", json!({"paths": [film]})).is_err(), "never over another");
        std::fs::remove_dir(&film)?;
        call("files_restore", json!({"paths": [film]}))?;
        assert_eq!(std::fs::metadata(film.join("film.mkv"))?.len(), 300_000);
        assert!(call("files_restore", json!({"paths": [film]})).is_err());
        let answer = call("files_recycle", json!({"paths": [film]}))?;
        let [Then::Recycled { receipts: again, .. }] = answer.then.as_slice() else { bail!("no receipts") };
        assert_eq!(receipts.len(), again.len());
        let receipts = again;
        call("_restore", json!({"receipts": receipts}))?;
        assert_eq!(std::fs::metadata(film.join("film.mkv"))?.len(), 300_000);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }
}
