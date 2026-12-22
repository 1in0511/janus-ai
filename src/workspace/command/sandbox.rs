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

#[cfg(unix)]
mod user;
#[cfg(all(test, unix))]
pub(in crate::workspace) use user::{MANAGERS, MIRROR_VARIABLES};

pub(super) type Environment = BTreeMap<OsString, OsString>;

/// The home and cache directories `workspace` keeps from one command to the next, so
/// that what a command installs or downloads there is still there for the next one, or
/// `None` when every command starts with empty ones. They are created on first use.
fn kept_directories(
    workspace: &crate::workspace::Workspace,
) -> Result<Option<[PathBuf; 2]>, String> {
    let Some(guest) = &workspace.guest else {
        return Ok(None);
    };
    let failed = |_| {
        t!(
            "无法创建命令的主目录",
            "Could not create the command's home directory"
        )
    };
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(guest).map_err(failed)?;
    let guest = guest.canonicalize().map_err(failed)?;
    builder.recursive(false);
    let kept = ["home", "cache"].map(|name| guest.join(name));
    for directory in &kept {
        // Commands write inside these, so one may have been swapped for a link to
        // somewhere else; the link goes, not what it leads to.
        match fs::symlink_metadata(directory) {
            Ok(entry) if entry.is_dir() => continue,
            Ok(_) => fs::remove_file(directory).map_err(failed)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(failed(error).into()),
        }
        builder.create(directory).map_err(failed)?;
    }
    Ok(Some(kept))
}

#[cfg(not(target_os = "macos"))]
const BUBBLEWRAP_OPTIONS: &str = "--unshare-user --unshare-pid --unshare-ipc --unshare-uts --die-with-parent --new-session --cap-drop ALL --clearenv --proc /proc --dev /dev --tmpfs /tmp";
/// Keeps a command from making user namespaces of its own, where it would hold
/// capabilities and reach more of the kernel. Bubblewrap gained it in 0.8, and older
/// ones (Ubuntu 22.04 ships 0.6) refuse to start when given it, so it is passed only
/// where the installed Bubblewrap lists it.
#[cfg(not(target_os = "macos"))]
const DISABLE_USERNS: &str = "--disable-userns";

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
