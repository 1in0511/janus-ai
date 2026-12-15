//! Undoing the file changes a request made: each file goes back to what it held before,
//! newest change first, but only while it still holds what the request left there. A
//! file changed since, by the user or a later request, is left alone and reported.
use super::{
    files::{read_text, replace},
    transfer::same_entry,
};
use crate::{
    domain::changes::FileChange,
    workspace::{Workspace, paths::writable},
};
use cap_std::fs::Dir;
use std::{io, path::Path};

pub(crate) struct Undone {
    /// What undoing changed, in the order it did: each file from what the request left
    /// to what it held before, an empty `after` for a file the request created.
    pub changes: Vec<FileChange>,
    /// Files left as they are, with why.
    pub skipped: Vec<(String, String)>,
    /// How many of those could not be put back, rather than were changed since.
    pub failed: usize,
}

/// What undoing `change` did to its file: back from what the request left to what it
/// held before.
fn undoing(change: &FileChange) -> FileChange {
    FileChange {
        path: change.path.clone(),
        before: (!change.after.is_empty() || change.before.is_none()).then(|| change.after.clone()),
        after: change.before.clone().unwrap_or_default(),
    }
}

impl Workspace {
    /// Undoes `changes`, given oldest first as the request made them.
    pub(crate) fn undo(&self, changes: &[FileChange]) -> Result<Undone, String> {
        let dir = self.dir()?;
        let mut undone = Undone {
            changes: Vec::new(),
            skipped: Vec::new(),
            failed: 0,
        };
        // Changes already put back with a later one: the old name of a file renamed
        // only in case.
        let mut done = vec![false; changes.len()];
        for (index, change) in changes.iter().enumerate().rev() {
            if done[index] {
                continue;
            }
            // A file moved here goes only if it can go back where it came from: with that
            // place taken since, removing it would leave its text nowhere.
            let moved_from = changes[..index]
                .iter()
                .enumerate()
                .rev()
                .find(|(_, earlier)| {
                    change.before.is_none()
                        && !change.after.is_empty()
                        && earlier.path != change.path
                        && earlier.after.is_empty()
                        && earlier.before.as_deref() == Some(change.after.as_str())
                });
            // On a file system that ignores case, a file renamed only in case is still
            // found under its old name: it is renamed back rather than removed.
            if let Some((source_index, source)) = moved_from
                && let Some(renamed) = self.renamed_in_case(&dir, source, change)
            {
                done[source_index] = true;
                match renamed {
                    Ok(true) => undone.changes.extend([
                        FileChange {
                            path: change.path.clone(),
                            before: Some(change.after.clone()),
                            after: String::new(),
                        },
                        FileChange {
                            path: source.path.clone(),
                            before: None,
                            after: change.after.clone(),
                        },
                    ]),
                    Ok(false) => undone.skipped.push((
                        change.path.clone(),
                        t!("之后又被修改过", "changed since").into(),
                    )),
                    Err(error) => {
                        undone.failed += 1;
                        undone.skipped.push((change.path.clone(), error));
                    }
                }
                continue;
            }
            // Its old place is put back first, and the file here goes only once that
            // worked: a folder made read-only since, or a file where the folder was,
            // would otherwise leave its text nowhere.
            if let Some((source_index, source)) = moved_from {
                done[source_index] = true;
                let kept = match self.undo_one(&dir, source) {
                    Ok(true) => {
                        undone.changes.push(undoing(source));
                        None
                    }
                    Ok(false) => Some((
                        t!("之后又被修改过", "changed since").into(),
                        tf!(
                            "从 {} 移来，而那里已有别的文件，所以保留",
                            "moved from {}, where another file is now, so it was kept",
                            source.path
                        ),
                    )),
                    Err(error) => Some((
                        {
                            undone.failed += 1;
                            error
                        },
                        tf!(
                            "从 {} 移来，而那里放不回去，所以保留",
                            "moved from {}, where it could not be put back, so it was kept",
                            source.path
                        ),
                    )),
                };
                if let Some((why_source, why)) = kept {
                    undone.skipped.push((change.path.clone(), why));
                    undone.skipped.push((source.path.clone(), why_source));
                    continue;
                }
            }
            match self.undo_one(&dir, change) {
                Ok(true) => undone.changes.push(undoing(change)),
                Ok(false) => undone.skipped.push((
                    change.path.clone(),
                    t!("之后又被修改过", "changed since").into(),
                )),
                Err(error) => {
                    undone.failed += 1;
                    undone.skipped.push((change.path.clone(), error));
                }
            }
        }
        Ok(undone)
    }

    /// Renames a file moved from `source` to `moved` back, when the two names differ
    /// only in case and are one entry; `None` when they are two.
    fn renamed_in_case(
        &self,
        dir: &Dir,
        source: &FileChange,
        moved: &FileChange,
    ) -> Option<Result<bool, String>> {
        if source.path.to_lowercase() != moved.path.to_lowercase() {
            return None;
        }
        let from = self.locate(dir, &moved.path, true).ok()?;
        let to = self.locate(dir, &source.path, true).ok()?;
        match (dir.symlink_metadata(&from), dir.symlink_metadata(&to)) {
            (Ok(a), Ok(b)) if same_entry(&a, &b) => {}
            _ => return None,
        }
        Some((|| {
            writable(&from)?;
            writable(&to)?;
            if !self.holds(dir, moved) {
                return Ok(false);
            }
            dir.rename(&from, dir, &to)
                .map_err(|error| tf!("无法改回原名：{error}", "Cannot rename it back: {error}"))?;
            Ok(true)
        })())
    }

    /// Whether a file still holds what `change` left there, nothing for a deleted one.
    fn holds(&self, dir: &Dir, change: &FileChange) -> bool {
        let Ok(path) = self.locate(dir, &change.path, true) else {
            return change.after.is_empty();
        };
        match dir.symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() => {
                read_text(dir, &path).is_ok_and(|text| text == change.after)
            }
            Ok(_) => false,
            Err(error) => error.kind() == io::ErrorKind::NotFound && change.after.is_empty(),
        }
    }

    /// Puts one file back; `false` when it no longer holds what the change left.
    fn undo_one(&self, dir: &Dir, change: &FileChange) -> Result<bool, String> {
        writable(Path::new(&change.path))?;
        let located = self.locate(dir, &change.path, true);
        let current = match &located {
            Ok(path) => match dir.symlink_metadata(path) {
                Ok(metadata) if metadata.is_file() => Some(read_text(dir, path)?),
                Ok(_) => return Ok(false),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(_) => {
                    return Err(t!("无法读取文件信息", "Cannot read the file information").into());
                }
            },
            // Its directory is gone too, so the file is.
            Err(_) if change.after.is_empty() => None,
            Err(error) => return Err(error.clone()),
        };
        let unchanged = match &current {
            Some(text) => *text == change.after,
            None => change.after.is_empty(),
        };
        if !unchanged {
            return Ok(false);
        }
        match &change.before {
            Some(text) => {
                let path = match located {
                    Ok(path) => path,
                    Err(_) => {
                        let parent = Path::new(&change.path).parent().unwrap_or(Path::new(""));
                        let parent = self.locate_tree(dir, &parent.to_string_lossy())?;
                        dir.create_dir_all(&parent).map_err(|error| {
                            tf!(
                                "无法创建目录：{error}",
                                "Cannot create the directory: {error}"
                            )
                        })?;
                        self.locate(dir, &change.path, true)?
                    }
                };
                writable(&path)?;
                replace(dir, &path, text)?;
            }
            None => {
                if current.is_some() {
                    let path = located?;
                    writable(&path)?;
                    dir.remove_file(&path)
                        .map_err(|_| t!("无法删除文件", "Cannot delete the file"))?;
                }
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests;
