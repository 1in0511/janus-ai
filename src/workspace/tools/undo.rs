//! Undoing the file changes a request made: each file goes back to what it held before,
//! newest change first, but only while it still holds what the request left there. A
//! file changed since, by the user or a later request, is left alone and reported.
use super::files::{read_text, replace};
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
}

impl Workspace {
    /// Undoes `changes`, given oldest first as the request made them.
    pub(crate) fn undo(&self, changes: &[FileChange]) -> Result<Undone, String> {
        let dir = self.dir()?;
        let mut undone = Undone {
            changes: Vec::new(),
            skipped: Vec::new(),
        };
        for change in changes.iter().rev() {
            match self.undo_one(&dir, change) {
                Ok(true) => undone.changes.push(FileChange {
                    path: change.path.clone(),
                    before: (!change.after.is_empty() || change.before.is_none())
                        .then(|| change.after.clone()),
                    after: change.before.clone().unwrap_or_default(),
                }),
                Ok(false) => undone.skipped.push((
                    change.path.clone(),
                    t!("之后又被修改过", "changed since").into(),
                )),
                Err(error) => undone.skipped.push((change.path.clone(), error)),
            }
        }
        Ok(undone)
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
