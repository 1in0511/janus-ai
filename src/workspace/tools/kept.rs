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
/// The largest file kept, and the most one tool call keeps, in bytes and in files.
const MAX_FILE: u64 = 256 << 20;
const MAX_CALL: u64 = 1 << 30;
const MAX_COPIES: usize = 2000;
/// The most all copies take together: past it, the oldest go first.
const MAX_TOTAL: u64 = 2 << 30;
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

/// What a result says of the files that it counts in `not_kept`.
pub(super) fn without_a_copy() -> String {
    format!(
        "Neither undo nor a copy brings back the files counted in not_kept: each was over {} MiB, in a folder that is made again such as node_modules or target, past the {} GiB or {MAX_COPIES} files kept for one call, or could not be read.",
        MAX_FILE >> 20,
        MAX_CALL >> 30,
    )
}

/// Where kept files are, a folder for each tool call that kept some.
pub(crate) fn folder() -> PathBuf {
    #[cfg(test)]
    return std::env::temp_dir().join(format!("janus-test-deleted-files-{}", std::process::id()));
    #[cfg(not(test))]
    janus::paths::data_directory().join("deleted-files")
}

/// Removes what was kept longer ago than `KEPT_FOR`, and the oldest of the rest while
/// they take more than `MAX_TOTAL` together.
pub(crate) fn prune() {
    prune_in(&folder(), MAX_TOTAL);
}

fn prune_in(base: &Path, most: u64) {
    let Ok(entries) = std::fs::read_dir(base) else {
        return;
    };
    let mut left = Vec::new();
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok();
        let old = modified
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age > KEPT_FOR);
        if old {
            let _ = std::fs::remove_dir_all(entry.path());
        } else {
            let path = entry.path();
            left.push((modified, size_of(&path), path));
        }
    }
    left.sort();
    let mut total: u64 = left.iter().map(|(_, size, _)| size).sum();
    for (_, size, path) in left {
        if total <= most {
            break;
        }
        if std::fs::remove_dir_all(path).is_ok() {
            total -= size;
        }
    }
}

/// What the files in a folder take, its folders' included; links are not followed.
fn size_of(path: &Path) -> u64 {
    let mut total = 0;
    let mut folders = vec![path.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => folders.push(entry.path()),
                Ok(kind) if kind.is_file() => {
                    total += entry.metadata().map_or(0, |metadata| metadata.len());
                }
                _ => {}
            }
        }
    }
    total
}

/// The copies one tool call keeps, in a folder named for when and in which workspace.
pub(crate) struct Keeper<'a> {
    root: &'a Path,
    place: Option<PathBuf>,
    room: u64,
    copies_left: usize,
    pub kept: usize,
    /// Files it was asked to keep that it did not.
    pub missed: usize,
}

impl<'a> Keeper<'a> {
    pub(crate) fn new(root: &'a Path) -> Self {
        Self {
            root,
            place: None,
            room: MAX_CALL,
            copies_left: MAX_COPIES,
            kept: 0,
            missed: 0,
        }
    }

    /// Copies the file at `path`, relative to the workspace root, before it is deleted
    /// or written over; whether it was. One too large, or past what a call keeps, is not.
    pub(crate) fn keep(&mut self, dir: &Dir, path: &Path) -> bool {
        let kept = self.copy(dir, path).unwrap_or(false);
        if !kept {
            self.missed += 1;
        }
        kept
    }

    /// Throws the copies away, when what they were kept for did not happen.
    pub(crate) fn discard(&mut self) {
        if let Some(place) = self.place.take() {
            let _ = std::fs::remove_dir_all(place);
        }
        self.kept = 0;
        self.missed = 0;
    }

    /// Keeps `bytes`, what the file at `path` held before a command deleted or changed
    /// it; whether it was.
    pub(crate) fn keep_bytes(&mut self, path: &Path, bytes: &[u8]) -> bool {
        let kept = relative(path).is_some_and(|relative| {
            self.write(&relative, bytes.len() as u64, &mut &*bytes)
                .unwrap_or(false)
        });
        if !kept {
            self.missed += 1;
        }
        kept
    }

    fn copy(&mut self, dir: &Dir, path: &Path) -> io::Result<bool> {
        let Some(relative) = relative(path) else {
            return Ok(false);
        };
        let mut source = crate::workspace::open_to_read(dir, path)?;
        let size = source.metadata()?.len();
        self.write(&relative, size, &mut source)
    }

    fn write(
        &mut self,
        relative: &Path,
        size: u64,
        source: &mut impl io::Read,
    ) -> io::Result<bool> {
        if self.copies_left == 0 || size > MAX_FILE || size > self.room {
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
        // Not synced file by file: on macOS that is a full flush each, and a folder of
        // many files would hold the call up for minutes.
        let copied = io::copy(&mut io::Read::take(source, MAX_FILE + 1), &mut file);
        match copied {
            Ok(copied) if copied <= MAX_FILE.min(self.room) => {
                self.room -= copied;
                self.copies_left -= 1;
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

impl Drop for Keeper<'_> {
    /// A folder made for copies none of which could be made is not left behind.
    fn drop(&mut self) {
        if self.kept == 0 {
            self.discard();
        }
    }
}

/// Where a file goes among the copies: its place in the workspace, nothing above it,
/// and nothing in a folder that is made again rather than kept.
fn relative(path: &Path) -> Option<PathBuf> {
    let mut relative = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Normal(part) if REBUILT.iter().any(|name| part == *name) => return None,
            Component::Normal(part) => relative.push(part),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (!relative.as_os_str().is_empty()).then_some(relative)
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
    private_folder(&base, true)?;
    for attempt in 1..100 {
        let mut label = format!("{stamp} {name}").trim().to_owned();
        if attempt > 1 {
            label.push_str(&format!(" ({attempt})"));
        }
        let place = base.join(label);
        match private_folder(&place, false) {
            Ok(()) => return Ok(place),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// A folder only the user can open, with the folders above it when `parents` is true.
pub(in crate::workspace) fn private_folder(path: &Path, parents: bool) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(parents);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

/// A new file readable and writable by the user only.
pub(in crate::workspace) fn private_file(path: &Path) -> io::Result<std::fs::File> {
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
    #[cfg(unix)]
    fn the_oldest_copies_go_first_once_all_take_too_much() {
        let base = crate::workspace::fixture();
        let hour = Duration::from_secs(60 * 60);
        for (name, hours, size) in [("a", 3, 400), ("b", 2, 400), ("c", 1, 400)] {
            let place = base.join(name).join("deep");
            std::fs::create_dir_all(&place).unwrap();
            std::fs::write(place.join("file"), vec![0u8; size]).unwrap();
            let at = std::time::SystemTime::now() - hour * hours;
            std::fs::File::open(base.join(name))
                .unwrap()
                .set_modified(at)
                .unwrap();
        }
        std::fs::write(base.join(".DS_Store"), [0u8; 4000]).unwrap();
        prune_in(&base, 1000);
        assert!(!base.join("a").exists(), "the oldest went");
        assert!(base.join("b/deep/file").exists() && base.join("c/deep/file").exists());
        prune_in(&base, 1000);
        assert!(base.join("b").exists(), "nothing more once they fit");
        std::fs::remove_dir_all(base).unwrap();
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
        // What it did not keep is counted, for the tool's result to say.
        assert_eq!((keeper.kept, keeper.missed), (1, 3));
        // Copies of what was not deleted after all are thrown away.
        keeper.discard();
        assert!(!place.exists());
        assert!(keeper.place().is_none());
        drop(keeper);
        // So many files a call, and no more.
        let mut keeper = Keeper::new(&root);
        keeper.copies_left = 1;
        assert!(keeper.keep(&dir, Path::new("a.bin")));
        assert!(
            !keeper.keep(&dir, Path::new("b.bin")),
            "past the files a call keeps"
        );
        let place = keeper.place().unwrap().to_path_buf();
        drop(keeper);
        assert!(place.join("a.bin").exists(), "what was kept stays");
        std::fs::remove_dir_all(place).unwrap();
        // Windows does not remove a folder that is still open.
        drop(dir);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_folder_none_of_whose_copies_could_be_made_is_not_left() {
        let root = crate::workspace::fixture();
        std::fs::write(root.join("a.bin"), [0u8; 8]).unwrap();
        let dir = Dir::open_ambient_dir(&root, cap_std::ambient_authority()).unwrap();
        let mut keeper = Keeper::new(&root);
        // The folder for this call's copies is made, then the copy cannot be written.
        let place = new_place(&root).unwrap();
        std::fs::write(place.join("a.bin"), "already here").unwrap();
        keeper.place = Some(place.clone());
        assert!(!keeper.keep(&dir, Path::new("a.bin")));
        drop(keeper);
        assert!(!place.exists());
        drop(dir);
        std::fs::remove_dir_all(root).unwrap();
    }
}
