//! Files the tools delete, or write over, that undo cannot put back (binary, large or not
//! UTF-8 text): copied first to a folder of Janus's own and kept there for a week, so a
//! picture, document or data file the model should not have deleted can still be had.
use cap_std::fs::Dir;
use std::{
    io,
    path::{Component, Path, PathBuf},
    time::Duration,
};

/// How long kept files stay.
pub(crate) const KEPT_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// The largest file kept, and the most one tool call keeps.
const MAX_FILE: u64 = 256 << 20;
const MAX_CALL: u64 = 1 << 30;
/// Folders of installed packages, build output and caches, which are made again rather
/// than kept.
const REBUILT: &[&str] = &[
    "node_modules",
    "target",
    ".venv",
    "venv",
    "__pycache__",
    ".tox",
    ".mypy_cache",
    ".pytest_cache",
    ".gradle",
    ".next",
    ".cache",
];

/// Where kept files are, a folder for each tool call that kept some.
pub(crate) fn folder() -> PathBuf {
    #[cfg(test)]
    return std::env::temp_dir().join(format!("janus-test-deleted-files-{}", std::process::id()));
    #[cfg(not(test))]
    janus::paths::data_directory().join("deleted-files")
}

/// Removes what was kept longer ago than `KEPT_FOR`.
pub(crate) fn prune() {
    let Ok(entries) = std::fs::read_dir(folder()) else {
        return;
    };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age > KEPT_FOR);
        if old && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// The copies one tool call keeps, in a folder named for when and in which workspace.
pub(crate) struct Keeper<'a> {
    root: &'a Path,
    place: Option<PathBuf>,
    room: u64,
    pub kept: usize,
}

impl<'a> Keeper<'a> {
    pub(crate) fn new(root: &'a Path) -> Self {
        Self {
            root,
            place: None,
            room: MAX_CALL,
            kept: 0,
        }
    }

    /// Copies the file at `path`, relative to the workspace root, before it is deleted
    /// or written over; whether it was. One too large, or past what a call keeps, is not.
    pub(crate) fn keep(&mut self, dir: &Dir, path: &Path) -> bool {
        self.copy(dir, path).unwrap_or(false)
    }

    fn copy(&mut self, dir: &Dir, path: &Path) -> io::Result<bool> {
        // Where it goes among the copies: its place in the workspace, nothing above it.
        let mut relative = PathBuf::new();
        for part in path.components() {
            match part {
                Component::Normal(part) if REBUILT.iter().any(|name| part == *name) => {
                    return Ok(false);
                }
                Component::Normal(part) => relative.push(part),
                Component::CurDir => {}
                _ => return Ok(false),
            }
        }
        if relative.as_os_str().is_empty() {
            return Ok(false);
        }
        let mut source = dir.open(path)?;
        let size = source.metadata()?.len();
        if size > MAX_FILE || size > self.room {
            return Ok(false);
        }
        let place = match &self.place {
            Some(place) => place.clone(),
            None => {
                prune();
                let place = new_place(self.root)?;
                self.place = Some(place.clone());
                place
            }
        };
        let target = place.join(relative);
        std::fs::create_dir_all(target.parent().unwrap_or(&place))?;
        let mut file = private_file(&target)?;
        let copied = io::copy(&mut io::Read::take(&mut source, MAX_FILE + 1), &mut file)
            .and_then(|copied| file.sync_all().map(|()| copied));
        match copied {
            Ok(copied) if copied <= MAX_FILE.min(self.room) => {
                self.room -= copied;
                self.kept += 1;
                Ok(true)
            }
            _ => {
                drop(file);
                let _ = std::fs::remove_file(&target);
                Ok(false)
            }
        }
    }

    /// The folder the copies are in, once one is kept.
    pub(crate) fn place(&self) -> Option<&Path> {
        self.place.as_deref().filter(|_| self.kept > 0)
    }
}

/// A new folder for one call's copies: the local date and time, then the workspace's name.
fn new_place(root: &Path) -> io::Result<PathBuf> {
    let local = crate::domain::now() as i64 + crate::domain::date::utc_offset();
    let seconds = local.rem_euclid(86_400);
    let stamp = format!(
        "{} {:02}.{:02}.{:02}",
        crate::domain::date::date(local.div_euclid(86_400)),
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    );
    let name: String = root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | ':'))
        .take(60)
        .collect();
    let base = folder();
    std::fs::create_dir_all(&base)?;
    for attempt in 1..100 {
        let mut label = format!("{stamp} {name}").trim().to_owned();
        if attempt > 1 {
            label.push_str(&format!(" ({attempt})"));
        }
        let place = base.join(label);
        match std::fs::create_dir(&place) {
            Ok(()) => return Ok(place),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// A new file readable and writable by the user only.
fn private_file(path: &Path) -> io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn copies_go_after_a_week() {
        let base = folder();
        std::fs::create_dir_all(&base).unwrap();
        let old = base.join("old copies");
        let new = base.join("new copies");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        let week_ago = std::time::SystemTime::now() - KEPT_FOR - Duration::from_secs(60);
        std::fs::File::open(&old)
            .unwrap()
            .set_modified(week_ago)
            .unwrap();
        prune();
        assert!(!old.exists());
        assert!(new.exists());
        std::fs::remove_dir_all(new).unwrap();
    }

    #[test]
    fn nothing_above_the_workspace_is_kept_and_one_call_keeps_only_so_much() {
        let root = crate::workspace::fixture();
        std::fs::write(root.join("a.bin"), [0u8; 64]).unwrap();
        std::fs::write(root.join("b.bin"), [1u8; 64]).unwrap();
        let dir = Dir::open_ambient_dir(&root, cap_std::ambient_authority()).unwrap();
        let mut keeper = Keeper::new(&root);
        assert!(!keeper.keep(&dir, Path::new("../a.bin")));
        std::fs::create_dir_all(root.join("node_modules/x")).unwrap();
        std::fs::write(root.join("node_modules/x/c.bin"), [2u8; 8]).unwrap();
        assert!(!keeper.keep(&dir, Path::new("node_modules/x/c.bin")));
        assert!(keeper.place().is_none());
        keeper.room = 100;
        assert!(keeper.keep(&dir, Path::new("./a.bin")));
        assert!(
            !keeper.keep(&dir, Path::new("b.bin")),
            "past what a call keeps"
        );
        let place = keeper.place().unwrap().to_path_buf();
        assert_eq!(std::fs::read(place.join("a.bin")).unwrap(), [0u8; 64]);
        assert!(!place.join("b.bin").exists());
        std::fs::remove_dir_all(place).unwrap();
        // Windows does not remove a folder that is still open.
        drop(dir);
        std::fs::remove_dir_all(root).unwrap();
    }
}
