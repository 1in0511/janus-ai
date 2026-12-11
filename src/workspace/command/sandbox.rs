use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub(super) use linux::Runtime;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(super) use macos::Runtime;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub(super) use windows::Job;
#[cfg(target_os = "windows")]
pub(super) use windows::Runtime;

pub(super) type Environment = BTreeMap<OsString, OsString>;

#[cfg(not(target_os = "macos"))]
const BUBBLEWRAP_OPTIONS: &str = "--unshare-user --unshare-pid --unshare-ipc --unshare-uts --disable-userns --die-with-parent --new-session --cap-drop ALL --clearenv --proc /proc --dev /dev --tmpfs /tmp";

/// Directories between `.git/modules` and the deepest submodule repository looked at.
const MAX_MODULE_DEPTH: usize = 8;
/// Guards listed at most, which bounds the walk through `.git/modules`.
const MAX_GUARDS: usize = 256;

/// How a command may treat one piece of git metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Guard {
    /// A git directory, or a directory on the way to one, kept where it is: it cannot be
    /// renamed away and replaced by a copy the command wrote.
    Pinned,
    /// A file a command may read but not change, delete or create.
    File,
    /// A directory a command may read but not change.
    Tree,
}

/// The git metadata a command may read but not change, relative to `root` and parents
/// first. Git runs what a repository's `config` and `hooks` name outside the sandbox the
/// next time the user or their editor runs git here (`core.fsmonitor` on every
/// `git status`), and `commondir` would point git at another config. That covers the
/// workspace repository and every submodule repository under `.git/modules`.
///
/// Only a real `.git` directory is guarded, so a workspace without a repository can still
/// `git init`. Symlinks are never followed or listed; a missing `hooks` directory is
/// created empty so that it can be guarded.
pub(super) fn git_guards(root: &Path) -> Vec<(Guard, PathBuf)> {
    let mut guards = Vec::new();
    let git = Path::new(".git");
    if is_directory(&root.join(git)) {
        repository(root, git, 0, &mut guards);
    }
    guards
}

fn repository(root: &Path, git: &Path, depth: usize, guards: &mut Vec<(Guard, PathBuf)>) {
    guards.push((Guard::Pinned, git.to_owned()));
    guards.push((Guard::File, git.join("config")));
    guards.push((Guard::File, git.join("commondir")));
    let hooks = git.join("hooks");
    if fs::symlink_metadata(root.join(&hooks)).is_err() {
        let _ = fs::create_dir(root.join(&hooks));
    }
    guards.push((Guard::Tree, hooks));
    modules(root, &git.join("modules"), depth, guards);
}

/// The submodule repositories in `directory`. A submodule named `a/b` keeps its
/// repository in `modules/a/b`, so a directory without `HEAD` is looked into as well.
fn modules(root: &Path, directory: &Path, depth: usize, guards: &mut Vec<(Guard, PathBuf)>) {
    if depth >= MAX_MODULE_DEPTH
        || guards.len() >= MAX_GUARDS
        || !is_directory(&root.join(directory))
    {
        return;
    }
    guards.push((Guard::Pinned, directory.to_owned()));
    let Ok(entries) = fs::read_dir(root.join(directory)) else {
        return;
    };
    let mut children: Vec<_> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| directory.join(entry.file_name()))
        .collect();
    children.sort();
    for child in children {
        if guards.len() >= MAX_GUARDS {
            return;
        }
        if fs::symlink_metadata(root.join(&child).join("HEAD")).is_ok_and(|head| head.is_file()) {
            repository(root, &child, depth + 1, guards);
        } else {
            modules(root, &child, depth + 1, guards);
        }
    }
}

fn is_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

/// `git_guards` as Bubblewrap mounts, in order, to follow the workspace's own: a pinned
/// directory is bound onto itself, which makes it a mount point that cannot be renamed
/// or removed, and the rest are bound read-only. A mount needs something to mount, so a
/// guarded file that does not exist is left out; in a working repository that is only
/// `commondir`.
#[cfg(not(target_os = "macos"))]
pub(super) fn git_mounts(root: &Path) -> Vec<(&'static str, PathBuf)> {
    git_guards(root)
        .into_iter()
        .filter_map(|(guard, path)| {
            let metadata = fs::symlink_metadata(root.join(&path)).ok()?;
            match guard {
                Guard::Pinned if metadata.is_dir() => Some(("--bind", path)),
                Guard::File if metadata.is_file() => Some(("--ro-bind", path)),
                Guard::Tree if metadata.is_dir() => Some(("--ro-bind", path)),
                _ => None,
            }
        })
        .collect()
}
