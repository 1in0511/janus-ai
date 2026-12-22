//! Writing what a patch leaves of its files, all of it or nothing. What takes room is
//! written first, to temporary files beside them; after that files are only renamed,
//! which is taken back, last step first, where a later one fails.

use super::{
    super::{files, kept::Keeper, transfer::rename_exclusive},
    File, Left, Now,
};
use crate::workspace::paths::denied;
use cap_std::fs::Dir;
use std::{
    io,
    path::{Path, PathBuf},
};

/// Writes what the patch leaves of `files`. What undo cannot put back goes to `keeper`
/// first.
pub(super) fn write(dir: &Dir, files: &[File], keeper: &mut Keeper) -> Result<(), String> {
    for file in files {
        if let Now::Text(now) = &file.now
            && files::read_text(dir, &file.path).ok().as_ref() != Some(now)
        {
            return Err(tf!(
                "{} 在准备补丁时发生变化，请重新读取",
                "{} changed while the patch was being prepared; read it again",
                file.name
            ));
        }
    }
    let mut steps = Steps {
        dir,
        done: Vec::new(),
    };
    match steps.take(files, keeper) {
        Ok(()) => {
            steps.finish();
            Ok(())
        }
        Err(error) => Err(steps.back(error)),
    }
}

/// Whether nothing is to be done to `file`, the one at `at`.
fn stays(at: usize, file: &File) -> bool {
    match (&file.now, &file.left) {
        (Now::Nothing, Left::Nothing) => true,
        (Now::Text(now), Left::Text(left)) => now == left,
        (_, Left::Whole(from)) => *from == at,
        _ => false,
    }
}

/// Which of the files is to be renamed to `file`, as it is.
fn renamed(at: usize, file: &File, files: &[File]) -> Option<usize> {
    match (&file.now, &file.left) {
        (_, Left::Whole(from)) => Some(*from).filter(|from| *from != at),
        (Now::Nothing, Left::Text(left)) => file.from.filter(|from| {
            let from = &files[*from];
            matches!((&from.now, &from.left), (Now::Text(now), Left::Nothing) if now == left)
        }),
        _ => None,
    }
}

/// What was done to the files so far.
struct Steps<'a> {
    dir: &'a Dir,
    done: Vec<Step>,
}

enum Step {
    Folder(PathBuf),
    /// A temporary file, with new text or with that of a file about to be replaced.
    Staged(PathBuf),
    /// A file put out of the way under a temporary name, to be removed in the end.
    Aside(PathBuf, PathBuf),
    Put(PathBuf, PathBuf),
    /// A file replaced, and where the text it had is.
    Replaced(PathBuf, PathBuf),
}

impl Steps<'_> {
    fn take(&mut self, files: &[File], keeper: &mut Keeper) -> Result<(), String> {
        let changed = || {
            let files = files.iter().enumerate();
            files.filter(|(at, file)| !stays(*at, file))
        };
        let several = changed().count() > 1;
        let mut staged: Vec<Option<PathBuf>> = vec![None; files.len()];
        let mut backups = staged.clone();
        for (at, file) in changed() {
            if matches!(file.left, Left::Nothing) {
                continue;
            }
            self.folders(&file.path)?;
            if let (Left::Text(text), None) = (&file.left, renamed(at, file, files)) {
                let like = file.from.map_or(file, |from| &files[from]);
                staged[at] = Some(self.stage(file, &like.path, text)?);
                if let (true, Now::Text(now)) = (several, &file.now) {
                    backups[at] = Some(self.stage(file, &file.path, now)?);
                }
            }
        }
        for (at, file) in changed() {
            let regular = || {
                let metadata = self.dir.symlink_metadata(&file.path);
                metadata.is_ok_and(|metadata| metadata.is_file())
            };
            let moved = files.iter().any(|file| match file.left {
                Left::Whole(from) => from == at,
                _ => false,
            });
            if matches!(file.now, Now::Other { link: false, .. }) && !moved && regular() {
                keeper.keep(self.dir, &file.path);
            }
        }
        // Every place is free before the first file is put in one, so files may trade
        // places, and a name may change only in its case.
        let mut aside: Vec<Option<PathBuf>> = vec![None; files.len()];
        for (at, file) in changed() {
            let replaced = matches!((&file.now, &file.left), (Now::Text(_), Left::Text(_)));
            if !matches!(file.now, Now::Nothing) && !replaced {
                aside[at] = Some(self.set_aside(file)?);
            }
        }
        for (at, file) in changed() {
            let source = match renamed(at, file, files) {
                Some(from) => aside[from].as_ref(),
                None => staged[at].as_ref(),
            };
            match (source, &aside[at], &file.now) {
                (None, ..) => {}
                (Some(source), None, Now::Text(_)) => {
                    self.replace(file, source, backups[at].as_ref())?;
                }
                (Some(source), ..) => self.put(file, source)?,
            }
        }
        Ok(())
    }

    /// Makes the folders on the way to `path` that are not there.
    fn folders(&mut self, path: &Path) -> Result<(), String> {
        let missing: Vec<&Path> = path
            .ancestors()
            .skip(1)
            .take_while(|folder| {
                !folder.as_os_str().is_empty() && self.dir.symlink_metadata(folder).is_err()
            })
            .collect();
        for folder in missing.into_iter().rev() {
            self.step(|dir| dir.create_dir(folder)).map_err(|error| {
                denied(
                    &error,
                    &tf!(
                        "创建目录失败：{error}",
                        "Failed to create the directory: {error}"
                    ),
                )
            })?;
            self.done.push(Step::Folder(folder.to_path_buf()));
        }
        Ok(())
    }

    /// Writes `text` beside `file`, with the permissions of the file at `like`.
    fn stage(&mut self, file: &File, like: &Path, text: &str) -> Result<PathBuf, String> {
        let staged = self
            .step(|dir| Ok(files::stage_like(dir, &file.path, like, text)))
            .map_err(|error| error.to_string())
            .and_then(|staged| staged)
            .map_err(|error| tf!("{}：{error}", "{}: {error}", file.name))?;
        self.done.push(Step::Staged(staged.clone()));
        Ok(staged)
    }

    fn set_aside(&mut self, file: &File) -> Result<PathBuf, String> {
        let aside = files::staging(&file.path)?;
        self.step(|dir| dir.rename(&file.path, dir, &aside))
            .map_err(|error| {
                tf!(
                    "无法移动或删除 {}：{error}",
                    "Cannot move or delete {}: {error}",
                    file.name
                )
            })?;
        self.done
            .push(Step::Aside(file.path.clone(), aside.clone()));
        Ok(aside)
    }

    /// Puts the file at `source` in the place of `file`, where nothing is.
    fn put(&mut self, file: &File, source: &Path) -> Result<(), String> {
        self.step(|dir| rename_exclusive(dir, source, &file.path))
            .map_err(|error| cannot_write(file, &error))?;
        let source = source.to_path_buf();
        self.done.push(Step::Put(source, file.path.clone()));
        Ok(())
    }

    fn replace(
        &mut self,
        file: &File,
        source: &Path,
        backup: Option<&PathBuf>,
    ) -> Result<(), String> {
        self.step(|dir| dir.rename(source, dir, &file.path))
            .map_err(|error| cannot_write(file, &error))?;
        if let Some(backup) = backup {
            self.done
                .push(Step::Replaced(file.path.clone(), backup.clone()));
        }
        Ok(())
    }

    fn step<T>(&self, step: impl FnOnce(&Dir) -> io::Result<T>) -> io::Result<T> {
        #[cfg(test)]
        if tests::fails() {
            return Err(io::Error::other("failed for a test"));
        }
        step(self.dir)
    }

    /// Removes what is no longer needed once all is written.
    fn finish(self) {
        for step in self.done {
            match step {
                Step::Staged(path) => {
                    let _ = self.dir.remove_file(&path);
                }
                // A link to a folder is removed as a folder on Windows.
                Step::Aside(_, aside) => {
                    let _ = (self.dir.remove_file(&aside)).or_else(|_| self.dir.remove_dir(&aside));
                }
                _ => {}
            }
        }
    }

    /// Takes back what was done, and adds to the error what could not be.
    fn back(self, error: String) -> String {
        let mut lost: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut rename = |from: PathBuf, to: PathBuf, exclusive: bool| {
            let renamed = match exclusive {
                true => rename_exclusive(self.dir, &from, &to),
                false => self.dir.rename(&from, self.dir, &to),
            };
            if renamed.is_err() {
                lost.push((to, from));
            }
        };
        let mut staged = Vec::new();
        for step in self.done.into_iter().rev() {
            match step {
                Step::Aside(path, aside) => rename(aside, path, true),
                Step::Put(source, path) => rename(path, source, true),
                Step::Replaced(path, backup) => rename(backup, path, false),
                Step::Staged(path) | Step::Folder(path) => staged.push(path),
            }
        }
        for path in staged {
            // Not the text of a file that could not be put back.
            if !lost.iter().any(|(_, at)| *at == path) {
                let _ = (self.dir.remove_file(&path)).or_else(|_| self.dir.remove_dir(&path));
            }
        }
        if lost.is_empty() {
            return error;
        }
        let named: Vec<String> = lost
            .iter()
            .map(|(path, at)| format!("{} ({})", path.display(), at.display()))
            .collect();
        tf!(
            "{error}。有文件没能放回原处，括号里是它们现在的位置：{}",
            "{error}. Files that could not be put back, and where they are now: {}",
            named.join(", ")
        )
    }
}

fn cannot_write(file: &File, error: &io::Error) -> String {
    tf!(
        "无法写入 {}：{error}",
        "Cannot write {}: {error}",
        file.name
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::Cell;

    thread_local! {
        /// How many more steps go well before one fails.
        pub(crate) static LEFT: Cell<Option<usize>> = const { Cell::new(None) };
    }

    pub(super) fn fails() -> bool {
        LEFT.with(|left| match left.get() {
            Some(0) => true,
            count => {
                left.set(count.map(|count| count - 1));
                false
            }
        })
    }
}
