//! Taking file operations back, and doing them again. What an operation did is worked out from
//! what is there before and after it, so nothing that was there before is ever touched, and one
//! stopped midway can still be taken back.

use crate::{
    shell::{self, Operation},
    trash::{self, Which},
};
use anyhow::Result;
use std::{collections::HashSet, path::Path};
use windows::Win32::{Foundation::HWND, UI::Shell::IOperationsProgressDialog};

/// What may come of an operation, noted before it runs.
pub enum Plan {
    /// Items that go from one path to another.
    Moves(Vec<(String, String)>),
    /// Items there weren't before.
    Makes(Vec<String>),
    Deletes { paths: Vec<String>, since: u64 },
}

fn there(path: &str) -> bool {
    Path::new(path).symlink_metadata().is_ok()
}

impl Plan {
    pub fn before(operation: &Operation) -> Option<Self> {
        let into = |path: &String, folder: &Path| {
            let to = folder.join(Path::new(path).file_name()?);
            Some((path.clone(), to.to_str()?.to_owned()))
        };
        let beside = |path: &String, name: &str| {
            let to = Path::new(path).with_file_name(name);
            Some((path.clone(), to.to_str()?.to_owned()))
        };
        let mut moves: Vec<_> = match operation {
            Operation::Copy { paths, .. } | Operation::Delete { paths, .. } if paths.iter().any(|p| trash::holds(p)) => return None,
            Operation::Copy { paths, destination, moving } => {
                let all = paths.iter().filter_map(|path| into(path, Path::new(destination)));
                if !moving {
                    return Some(Self::Makes(all.map(|(_, to)| to).filter(|to| !there(to)).collect()));
                }
                all.collect()
            }
            Operation::New { destination, name, .. } => {
                let to = Path::new(destination).join(name).to_str()?.to_owned();
                return (!there(&to)).then(|| Self::Makes(vec![to]));
            }
            Operation::Rename { path, name } => beside(path, name).into_iter().collect(),
            Operation::BatchRename(items) => items.iter().filter_map(|(path, name)| beside(path, name)).collect(),
            Operation::MoveGroups(groups) => {
                let of = |(folder, paths): &(String, Vec<String>)| paths.iter().filter_map(|path| into(path, Path::new(folder))).collect::<Vec<_>>();
                groups.iter().flat_map(of).collect()
            }
            Operation::Return(items) => items.clone(),
            Operation::Delete { paths, permanent: false } => {
                return Some(Self::Deletes { paths: paths.clone(), since: trash::now() });
            }
            Operation::Redo(items) => {
                let paths = items.iter().map(|item| item.path.clone()).collect();
                return Some(Self::Deletes { paths, since: trash::now() });
            }
            _ => return None,
        };
        // Into something that is there already it is merged, or replaces it: not to be told apart
        // later. A name another of the items gives up is fine, and its own in other letters.
        let given_up: HashSet<_> = moves.iter().map(|(from, _)| from.to_lowercase()).collect();
        moves.retain(|(from, to)| from != to && (given_up.contains(&to.to_lowercase()) || !there(to)));
        Some(Self::Moves(moves))
    }

    /// What takes back what was done of it.
    pub fn back(self) -> Option<Operation> {
        match self {
            Self::Moves(moves) => {
                let taken: HashSet<_> = moves.iter().map(|(_, to)| to.to_lowercase()).collect();
                let done = moves.iter().filter(|(from, to)| there(to) && (taken.contains(&from.to_lowercase()) || !there(from)));
                // The last one first: it may stand where the one before it was.
                let back: Vec<_> = done.rev().map(|(from, to)| (to.clone(), from.clone())).collect();
                (!back.is_empty()).then_some(Operation::Return(back))
            }
            Self::Makes(mut paths) => {
                paths.retain(|path| there(path));
                (!paths.is_empty()).then_some(Operation::Delete { paths, permanent: false })
            }
            Self::Deletes { mut paths, since } => {
                paths.retain(|path| !there(path));
                (!paths.is_empty()).then_some(Operation::Restore(Which::Undo { paths, since }))
            }
        }
    }
}

/// Does it, and says what takes back what was done of it, also where that isn't all.
pub fn perform(operation: Operation, owner: HWND, dialog: Option<IOperationsProgressDialog>) -> (Result<()>, Option<Operation>) {
    if let Operation::Restore(which @ Which::Undo { .. }) = &operation {
        return match trash::undo(which, owner) {
            Ok(items) => (Ok(()), (!items.is_empty()).then_some(Operation::Redo(items))),
            Err(error) => (Err(error), None),
        };
    }
    let plan = Plan::before(&operation);
    let result = shell::operate_with_dialog(operation, owner, dialog);
    (result, plan.and_then(Plan::back))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_places_are_taken_back_and_done_again() -> Result<()> {
        let _sta = shell::Apartment::new()?;
        let root = std::env::temp_dir().join(format!("glaze-undo-{}", std::process::id()));
        std::fs::create_dir_all(root.join("in"))?;
        for name in ["a.txt", "b.txt", "d.txt"] {
            std::fs::write(root.join(name), name)?;
        }
        let path = |name: &str| root.join(name).to_string_lossy().into_owned();
        let read = |name: &str| std::fs::read_to_string(root.join(name)).unwrap_or_default();
        let run = |operation| {
            let (result, back) = perform(operation, HWND::default(), None);
            result.map(|()| back.expect("a way back"))
        };

        // One takes the name another gives up; back again it goes the other way around.
        let back = run(Operation::BatchRename(vec![(path("b.txt"), "c.txt".into()), (path("a.txt"), "b.txt".into())]))?;
        assert_eq!((read("a.txt"), read("b.txt"), read("c.txt")), (String::new(), "a.txt".into(), "b.txt".into()));
        let again = run(back)?;
        assert_eq!((read("a.txt"), read("b.txt"), read("c.txt")), ("a.txt".into(), "b.txt".into(), String::new()));
        run(run(again)?)?;

        let back = run(Operation::Rename { path: path("a.txt"), name: "A.txt".into() })?;
        let name = || std::fs::read_dir(&root).unwrap().flatten().map(|e| e.file_name()).find(|n| n.eq_ignore_ascii_case("a.txt"));
        assert_eq!(name().unwrap(), "A.txt");
        run(back)?;
        assert_eq!(name().unwrap(), "a.txt");

        let moved = Operation::Copy { paths: vec![path("a.txt"), path("d.txt")], destination: path("in"), moving: true };
        let back = run(moved)?;
        assert_eq!((read("a.txt"), read(r"in\a.txt"), read(r"in\d.txt")), (String::new(), "a.txt".into(), "d.txt".into()));
        // Something new under the old name stays as it is, and nothing is taken back halfway.
        std::fs::write(root.join("a.txt"), "new")?;
        assert!(run(back.clone()).is_err());
        assert_eq!((read("a.txt"), read(r"in\d.txt")), ("new".into(), "d.txt".into()));
        std::fs::remove_file(root.join("a.txt"))?;
        run(back)?;
        assert_eq!((read("a.txt"), read("d.txt")), ("a.txt".into(), "d.txt".into()));

        // A copy is only taken away where there was nothing before it.
        std::fs::write(root.join(r"in\a.txt"), "older")?;
        let copied = Operation::Copy { paths: vec![path("a.txt"), path("d.txt")], destination: path("in"), moving: false };
        assert!(matches!(Plan::before(&copied), Some(Plan::Makes(made)) if made == [path(r"in\d.txt")]));
        std::fs::remove_dir_all(&root)?;
        Ok(())
    }
}
