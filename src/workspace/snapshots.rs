//! Snapshots of the workspace taken around each command, so the text files a command
//! changed can be shown and undone like the file tools' changes. They live in a Git
//! repository of Janus's own, outside the workspace and out of the commands' reach, and
//! only need to last from before a command to after it: the changes found between the
//! two are kept with the chat.
use super::Workspace;
use crate::domain::changes::FileChange;
use std::{
    collections::{BTreeSet, HashMap},
    ffi::OsString,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, MutexGuard, OnceLock},
    time::{Duration, Instant, SystemTime},
};

/// Files larger than this are left out, as the file tools leave them.
const MAX_FILE: u64 = super::tools::MAX_FILE_BYTES as u64;
/// A workspace with more files than this to take in at once is not snapshotted.
const MAX_FILES: usize = if cfg!(test) { 300 } else { 20_000 };
/// At most this many changes, holding at most this much text, are kept per command.
const MAX_CHANGES: usize = 200;
const MAX_TEXT: usize = 8 * 1_048_576;
/// How much more is read for copies of what a command overwrote past those limits.
const MAX_KEPT: usize = 64 * 1_048_576;
const TIMEOUT: Duration = Duration::from_secs(20);
/// A snapshot after the first that takes this long is not taken again in the workspace
/// for a while.
const SLOW: Duration = Duration::from_secs(10);
/// The repository starts over after a day, so contents from old commands go with it.
const LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);
/// Folders of installed packages and caches, which a workspace without a `.gitignore`
/// may still hold.
const EXCLUDE: &str = "node_modules/\n.venv/\nvenv/\n__pycache__/\n.tox/\n.mypy_cache/\n.pytest_cache/\n.gradle/\n.DS_Store\n";
/// Contents go in and come back byte for byte, whatever the workspace's own
/// `.gitattributes` say: no line-ending, filter or encoding changes.
const ATTRIBUTES: &str = "* -text -filter -ident -working-tree-encoding\n";
const NULL_DEVICE: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };
/// How long a workspace found too large is left alone before it is tried again.
const TOO_LARGE_FOR: Duration = Duration::from_secs(60 * 60);
/// The files and folders left out of a snapshot that are noted, at most.
const MAX_OUTSIDE: usize = 2_000;

pub(crate) struct Snapshots {
    git: PathBuf,
    store: PathBuf,
    root: PathBuf,
    /// Held while Git works in the store: its index takes one writer, and a lock left
    /// by a stopped Git is only cleared while no other is at work there.
    writing: Arc<Mutex<()>>,
    /// The files the last snapshot left out as too large or unreadable, as they were.
    left_out: Mutex<Vec<(String, Noted)>>,
}

/// A file or folder as it was when noted.
#[derive(Clone, Copy, PartialEq)]
enum Noted {
    File(u64, Option<SystemTime>),
    Folder,
}

impl Noted {
    fn of(path: &Path) -> Option<Self> {
        let metadata = std::fs::symlink_metadata(path).ok()?;
        if metadata.is_dir() {
            Some(Noted::Folder)
        } else if metadata.is_file() {
            Some(Noted::File(metadata.len(), metadata.modified().ok()))
        } else {
            None
        }
    }
}

/// What snapshots leave out and a command can still change or delete: files past the
/// size limit, files the workspace's ignore rules hide, such as `.env`, and folders they
/// hide whole, such as `node_modules`. Undo cannot put these back, but one a command
/// changed or removed is still counted among what it cannot, rather than not at all.
#[derive(Default)]
pub(crate) struct Outside(Vec<(String, Noted)>);

impl Outside {
    /// Those under `root` changed or gone since they were noted, by path; a folder
    /// counts only once it is gone.
    pub(crate) fn changed(&self, root: &Path) -> Vec<String> {
        self.0
            .iter()
            .filter(|(path, noted)| match (noted, Noted::of(&root.join(path))) {
                (Noted::Folder, now) => now != Some(Noted::Folder),
                (noted, now) => now != Some(*noted),
            })
            .map(|(path, _)| path.clone())
            .collect()
    }
}

#[derive(Default)]
pub(crate) struct Changed {
    /// Files the command changed or deleted, which undo can put back.
    pub changes: Vec<FileChange>,
    /// Files that are new since the first snapshot. Undo leaves them: the first
    /// snapshot leaves out ignored, large and unreadable files and nested repositories,
    /// so a file new to the snapshots may still have been there before.
    pub created: Vec<String>,
    /// Changed files that could not be kept: binary, too large or past the limits.
    pub untracked: Vec<String>,
    /// What those of them that were read held before the command, when no file in the
    /// workspace holds it now, for a copy to be kept.
    pub lost: Vec<(String, Vec<u8>)>,
    /// The two snapshots could not be compared, so what changed is not known.
    pub unknown: bool,
}

/// Held while stores are opened, started over or pruned, which is quick; taking a
/// snapshot holds only its own store's lock, so a slow workspace keeps no other waiting.
fn lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The lock of one store, shared by every command using it.
fn writing(store: &Path) -> Arc<Mutex<()>> {
    static STORES: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    STORES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .entry(store.to_path_buf())
        .or_default()
        .clone()
}

/// Workspaces found too large to snapshot, and when; they are not walked again for a
/// while.
fn too_large() -> MutexGuard<'static, HashMap<PathBuf, Instant>> {
    static TOO_LARGE: OnceLock<Mutex<HashMap<PathBuf, Instant>>> = OnceLock::new();
    TOO_LARGE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The stores commands are using now, by how many: one is never started over, or
/// pruned, while a command still has to take its second snapshot there.
fn in_use() -> MutexGuard<'static, HashMap<PathBuf, usize>> {
    static IN_USE: OnceLock<Mutex<HashMap<PathBuf, usize>>> = OnceLock::new();
    IN_USE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Removes the stores in `base` no command has opened for a day or more. Each holds
/// copies of a workspace's text files, and one for a workspace not used again would
/// otherwise stay for good; a store in use starts over after a day, so its marker is
/// never older than that.
pub(crate) fn prune(base: &Path) {
    let Ok(entries) = std::fs::read_dir(base) else {
        return;
    };
    for entry in entries.flatten() {
        let store = entry.path();
        let age = std::fs::metadata(store.join("janus-created"))
            .or_else(|_| entry.metadata())
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok());
        if !age.is_some_and(|age| age > 2 * LIFETIME) {
            continue;
        }
        let _lock = lock();
        if !in_use().contains_key(&store) {
            // A link is removed itself, never what it leads to.
            let _ = std::fs::remove_dir_all(&store);
        }
    }
}

impl Drop for Snapshots {
    fn drop(&mut self) {
        let mut used = in_use();
        if let Some(count) = used.get_mut(&self.store) {
            *count -= 1;
            if *count == 0 {
                used.remove(&self.store);
            }
        }
    }
}

impl Snapshots {
    /// `None` when the workspace has no place for snapshots or Git is not installed.
    pub(crate) fn open(workspace: &Workspace) -> Option<Self> {
        let store = workspace.snapshots.clone()?;
        if store.starts_with(&workspace.root)
            || too_large()
                .get(&workspace.root)
                .is_some_and(|found| found.elapsed() < TOO_LARGE_FOR)
        {
            return None;
        }
        let git = git()?;
        let _lock = lock();
        let busy = {
            let mut used = in_use();
            let count = used.entry(store.clone()).or_default();
            *count += 1;
            *count > 1
        };
        let snapshots = Self {
            git,
            writing: writing(&store),
            store,
            root: workspace.root.clone(),
            left_out: Mutex::default(),
        };
        snapshots.prepare(busy).then_some(snapshots)
    }

    /// Makes the store ready, starting it over once it is a day old unless another
    /// command is using it.
    fn prepare(&self, busy: bool) -> bool {
        let marker = self.store.join("janus-created");
        let fresh = std::fs::metadata(&marker)
            .and_then(|metadata| metadata.modified())
            .is_ok_and(|created| created.elapsed().is_ok_and(|age| age < LIFETIME));
        if (fresh || busy) && self.store.join("HEAD").is_file() {
            return true;
        }
        let _ = std::fs::remove_dir_all(&self.store);
        if std::fs::create_dir_all(&self.store).is_err() {
            return false;
        }
        // The copies of the user's files are theirs alone to read.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let private = std::fs::Permissions::from_mode(0o700);
            if std::fs::set_permissions(&self.store, private).is_err() {
                return false;
            }
        }
        let mut init = base(&self.git);
        init.args(["init", "--bare", "-q"])
            .arg(janus::paths::plain(&self.store));
        let info = self.store.join("info");
        finish(init, None).is_some()
            && std::fs::create_dir_all(&info).is_ok()
            && std::fs::write(info.join("exclude"), EXCLUDE).is_ok()
            && std::fs::write(info.join("attributes"), ATTRIBUTES).is_ok()
            && std::fs::write(marker, "").is_ok()
    }

    /// What the snapshot taken last left out, and what the workspace's ignore rules
    /// hide, as it is now; see [`Outside`].
    pub(crate) fn outside(&self) -> Outside {
        let mut noted = std::mem::take(
            &mut *self
                .left_out
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
        let listed = self.run(
            &[
                "ls-files",
                "-z",
                "--others",
                "--ignored",
                "--exclude-standard",
                "--directory",
            ],
            None,
        );
        for path in listed
            .iter()
            .flat_map(|listed| listed.split(|byte| *byte == 0))
        {
            if noted.len() >= MAX_OUTSIDE {
                break;
            }
            let Ok(path) = std::str::from_utf8(path) else {
                continue;
            };
            let path = path.trim_end_matches('/');
            // The Finder rewrites these whenever a folder is looked at.
            if path.is_empty() || path.rsplit('/').next() == Some(".DS_Store") {
                continue;
            }
            if let Some(now) = Noted::of(&self.root.join(path)) {
                noted.push((path.to_owned(), now));
            }
        }
        Outside(noted)
    }

    /// Takes in the workspace as it is now and names the snapshot, or `None` when it
    /// is too large or Git failed.
    pub(crate) fn take(&self) -> Option<String> {
        let _lock = self.write();
        // The first snapshot reads every file; later ones only what changed.
        let limit = match self.store.join("index").is_file() {
            true => SLOW,
            false => TIMEOUT,
        };
        let indexed = limit == SLOW;
        let started = Instant::now();
        let taken = match self.take_once() {
            // Git's index can be left where a later update cannot go on from it: a lock
            // from a Git that was stopped, or a file that became a folder. Starting it
            // over only costs reading the files in again, unless reading them is what
            // took too long. An index grown over many snapshots can also list more
            // changes than the workspace now holds files, after most were removed.
            Taken::Failed if started.elapsed() < limit => self.start_over(),
            Taken::TooLarge if indexed && started.elapsed() < limit => self.start_over(),
            taken => taken,
        };
        // Every command waits for two snapshots, so a workspace that is slow to take in
        // goes without them for a while, as one with too many files does.
        if matches!(taken, Taken::TooLarge) || started.elapsed() >= limit {
            too_large().insert(self.root.clone(), Instant::now());
        }
        match taken {
            Taken::Tree(tree) => Some(tree),
            _ => None,
        }
    }

    fn write(&self) -> MutexGuard<'_, ()> {
        self.writing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn start_over(&self) -> Taken {
        let _ = std::fs::remove_file(self.store.join("index.lock"));
        let _ = std::fs::remove_file(self.store.join("index"));
        self.take_once()
    }

    fn take_once(&self) -> Taken {
        let Some(listed) = self.run(
            &[
                "ls-files",
                "-z",
                "--others",
                "--modified",
                "--deleted",
                "--exclude-standard",
            ],
            None,
        ) else {
            return Taken::Failed;
        };
        // A nested repository is listed as its folder, ending in a slash; it is left out.
        let paths: BTreeSet<&[u8]> = listed
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty() && !path.ends_with(b"/"))
            .collect();
        if paths.len() > MAX_FILES {
            return Taken::TooLarge;
        }
        let mut update = Vec::new();
        let mut leave_out = Vec::new();
        let mut noted = Vec::new();
        for path in paths {
            let Some(relative) = std::str::from_utf8(path).ok() else {
                continue;
            };
            let path_here = self.root.join(relative);
            let metadata = std::fs::symlink_metadata(&path_here);
            if let Ok(metadata) = &metadata
                && metadata.is_file()
                && metadata.len() > MAX_FILE
                && noted.len() < MAX_OUTSIDE
            {
                noted.push((
                    relative.to_owned(),
                    Noted::File(metadata.len(), metadata.modified().ok()),
                ));
            }
            let target = match metadata {
                Ok(metadata) if metadata.is_symlink() => &mut update,
                // A file Git cannot read would stop the whole update.
                Ok(metadata)
                    if metadata.is_file()
                        && metadata.len() <= MAX_FILE
                        && std::fs::File::open(&path_here).is_ok() =>
                {
                    &mut update
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => &mut update,
                _ => &mut leave_out,
            };
            target.extend_from_slice(path);
            target.push(0);
        }
        *self
            .left_out
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = noted;
        if !leave_out.is_empty()
            && self
                .run(
                    &["update-index", "-z", "--force-remove", "--stdin"],
                    Some(&leave_out),
                )
                .is_none()
        {
            return Taken::Failed;
        }
        if !update.is_empty()
            && self
                .run(
                    &[
                        "update-index",
                        "-z",
                        "--add",
                        "--remove",
                        "--replace",
                        "--stdin",
                    ],
                    Some(&update),
                )
                .is_none()
        {
            return Taken::Failed;
        }
        match self
            .run(&["write-tree"], None)
            .and_then(|tree| String::from_utf8(tree).ok())
        {
            Some(tree) => Taken::Tree(tree.trim().to_owned()),
            None => Taken::Failed,
        }
    }

    /// What changed in the text files between two snapshots, as file changes.
    pub(crate) fn changes(&self, before: &str, after: &str) -> Changed {
        let mut changed = Changed::default();
        if before == after {
            return changed;
        }
        let _lock = self.write();
        let Some(raw) = self.run(
            &["diff-tree", "-r", "-z", "--no-renames", before, after],
            None,
        ) else {
            changed.unknown = true;
            return changed;
        };
        // Each entry is `:old-mode new-mode old-id new-id status`, then the path.
        let mut fields = raw.split(|byte| *byte == 0);
        let mut entries = Vec::new();
        // Files it changed past what can be shown or put back, with what they held.
        let mut beyond: Vec<(String, String)> = Vec::new();
        // Contents still in the workspace after the command, such as a moved file's.
        let mut present = std::collections::HashSet::new();
        while let (Some(meta), Some(path)) = (fields.next(), fields.next()) {
            let meta = String::from_utf8_lossy(meta);
            let parts: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
            let [old_mode, new_mode, old_id, new_id, ..] = parts[..] else {
                break;
            };
            let kept = |mode: &str| matches!(mode, "100644" | "100755" | "000000");
            if new_mode != "000000" {
                present.insert(new_id.to_owned());
            }
            match std::str::from_utf8(path) {
                // Only the mode changed: there is nothing to show or put back.
                Ok(_) if old_id == new_id => {}
                Ok(path) if old_mode == "000000" && changed.created.len() < MAX_CHANGES => {
                    changed.created.push(path.to_owned());
                }
                Ok(path)
                    if old_mode != "000000"
                        && kept(old_mode)
                        && kept(new_mode)
                        && self.consistent(path, new_mode) =>
                {
                    let new_id = (new_mode != "000000").then(|| new_id.to_owned());
                    entries.push((path.to_owned(), old_id.to_owned(), new_id));
                }
                // Grown too large, or made a link: what it held is in the snapshot.
                Ok(path) if old_mode != "000000" && kept(old_mode) => {
                    changed.untracked.push(path.to_owned());
                    beyond.push((path.to_owned(), old_id.to_owned()));
                }
                _ => changed
                    .untracked
                    .push(String::from_utf8_lossy(path).into_owned()),
            }
        }
        // Sizes first, so only contents that fit are read in.
        let ids: Vec<&str> = entries
            .iter()
            .flat_map(|(_, old, new)| [Some(old.as_str()), new.as_deref()])
            .flatten()
            .collect();
        let sizes = self.sizes(&ids).unwrap_or_default();
        let size = |id: Option<&str>| id.map_or(Some(0), |id| sizes.get(id).copied());
        // Binary files are only told apart once read, so more are read than are kept.
        let (mut total, mut count) = (0, 0);
        entries.retain(|(path, old, new)| {
            count += 1;
            let fits = count <= 4 * MAX_CHANGES
                && match (size(Some(old)), size(new.as_deref())) {
                    (Some(old), Some(new)) if total + old + new <= MAX_TEXT => {
                        total += old + new;
                        true
                    }
                    _ => false,
                };
            if !fits {
                changed.untracked.push(path.clone());
                beyond.push((path.clone(), old.clone()));
            }
            fits
        });
        let ids: Vec<&str> = entries
            .iter()
            .flat_map(|(_, old, new)| [Some(old.as_str()), new.as_deref()])
            .flatten()
            .collect();
        let contents = self.contents(&ids).unwrap_or_default();
        // Text undo can write back: UTF-8 without NUL bytes, as the file tools read it.
        let text = |id: &str| {
            contents
                .get(id)
                .and_then(|bytes| String::from_utf8(bytes.clone()).ok())
                .filter(|text| !text.contains('\0'))
        };
        for (path, old, new) in entries {
            let after = match &new {
                Some(id) => text(id),
                None => Some(String::new()),
            };
            match (text(&old), after) {
                (Some(before), Some(after)) if changed.changes.len() < MAX_CHANGES => {
                    changed.changes.push(FileChange {
                        path,
                        before: Some(before),
                        after,
                    });
                }
                _ => {
                    changed.untracked.push(path.clone());
                    if let Some(bytes) = contents.get(&old).filter(|_| !present.contains(&old)) {
                        changed.lost.push((path, bytes.clone()));
                    }
                }
            }
        }
        // A formatter run over the whole project, or a checkout of every file, changes
        // more than is read above: copies are kept of what no file holds now, as far as
        // they fit, before the store starts over and lets it go.
        beyond.retain(|(_, old)| !present.contains(old));
        if !beyond.is_empty() {
            let ids: Vec<&str> = beyond.iter().map(|(_, old)| old.as_str()).collect();
            let sizes = self.sizes(&ids).unwrap_or_default();
            let mut total = 0;
            beyond.retain(|(_, old)| {
                sizes.get(old).is_some_and(|&size| {
                    let fits = total + size <= MAX_KEPT;
                    total += if fits { size } else { 0 };
                    fits
                })
            });
            let ids: Vec<&str> = beyond.iter().map(|(_, old)| old.as_str()).collect();
            let read = self.contents(&ids).unwrap_or_default();
            for (path, old) in beyond {
                if let Some(bytes) = read.get(&old) {
                    changed.lost.push((path, bytes.clone()));
                }
            }
        }
        changed
    }

    /// The size of each blob in `ids` that is there.
    fn sizes(&self, ids: &[&str]) -> Option<HashMap<String, usize>> {
        let mut sizes = HashMap::new();
        if ids.is_empty() {
            return Some(sizes);
        }
        let mut input = ids.join("\n");
        input.push('\n');
        let output = self.run(&["cat-file", "--batch-check"], Some(input.as_bytes()))?;
        for line in String::from_utf8(output).ok()?.lines() {
            if let [id, "blob", size] = line.split(' ').collect::<Vec<_>>()[..] {
                sizes.insert(id.to_owned(), size.parse().ok()?);
            }
        }
        Some(sizes)
    }

    /// A file left out of a snapshot for growing too large reads there as deleted; only
    /// a file that is really gone counts as deleted.
    fn consistent(&self, path: &str, new_mode: &str) -> bool {
        new_mode != "000000"
            || std::fs::symlink_metadata(self.root.join(path))
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    }

    fn contents(&self, ids: &[&str]) -> Option<HashMap<String, Vec<u8>>> {
        let mut contents = HashMap::new();
        if ids.is_empty() {
            return Some(contents);
        }
        let mut input = ids.join("\n");
        input.push('\n');
        let output = self.run(&["cat-file", "--batch"], Some(input.as_bytes()))?;
        // Each answer is `id blob size`, a line break, the contents and a line break.
        let mut rest = output.as_slice();
        for id in ids {
            let end = rest.iter().position(|byte| *byte == b'\n')?;
            let header = std::str::from_utf8(&rest[..end]).ok()?;
            rest = &rest[end + 1..];
            let size: usize = match header.split(' ').collect::<Vec<_>>()[..] {
                [_, "blob", size] => size.parse().ok()?,
                _ => continue,
            };
            contents.insert((*id).to_owned(), rest.get(..size)?.to_vec());
            rest = rest.get(size + 1..)?;
        }
        Some(contents)
    }

    fn run(&self, args: &[&str], input: Option<&[u8]>) -> Option<Vec<u8>> {
        // Git takes no `\\?\` paths, which canonicalizing gives on Windows.
        let root = janus::paths::plain(&self.root);
        let mut git_dir = OsString::from("--git-dir=");
        git_dir.push(janus::paths::plain(&self.store));
        let mut work_tree = OsString::from("--work-tree=");
        work_tree.push(&root);
        let mut command = base(&self.git);
        command
            .arg(git_dir)
            .arg(work_tree)
            .args(args)
            .current_dir(root);
        finish(command, input)
    }
}

/// Git with none of the user's or the system's settings, so nothing configured there
/// runs or changes the contents.
fn base(git: &Path) -> Command {
    let mut command = Command::new(git);
    for setting in [
        "core.autocrlf=false",
        "core.safecrlf=false",
        "core.fsmonitor=false",
        "core.untrackedCache=false",
        "gc.auto=0",
    ] {
        command.arg("-c").arg(setting);
    }
    // Git reads settings, paths and programs to run from its own variables in Janus's
    // environment as well; none of them apply here.
    for (variable, _) in std::env::vars_os() {
        if variable
            .to_str()
            .is_some_and(|name| name.to_ascii_uppercase().starts_with("GIT_"))
        {
            command.env_remove(variable);
        }
    }
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", NULL_DEVICE)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command
}

fn finish(mut command: Command, input: Option<&[u8]>) -> Option<Vec<u8>> {
    command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command.spawn().ok()?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        let input = input.to_vec();
        std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
    }
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut output = Vec::new();
        let _ = stdout.read_to_end(&mut output);
        output
    });
    let deadline = Instant::now() + TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(2)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let output = reader.join().ok()?;
    status.success().then_some(output)
}

/// Where Git is installed, looked up once.
pub(crate) fn git() -> Option<PathBuf> {
    static GIT: OnceLock<Option<PathBuf>> = OnceLock::new();
    GIT.get_or_init(|| {
        let name = if cfg!(windows) { "git.exe" } else { "git" };
        // A relative entry would find a `git` in whatever folder Git is run from.
        let mut directories: Vec<PathBuf> = std::env::var_os("PATH")
            .map(|path| {
                std::env::split_paths(&path)
                    .filter(|directory| directory.is_absolute())
                    .collect()
            })
            .unwrap_or_default();
        if cfg!(unix) {
            directories
                .extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from));
        }
        if let Some(programs) = std::env::var_os("ProgramFiles").filter(|_| cfg!(windows)) {
            directories.push(PathBuf::from(programs).join("Git").join("cmd"));
        }
        let found = directories
            .iter()
            .map(|directory| directory.join(name))
            .find(|path| path.is_file())?;
        // Until the developer tools are installed, /usr/bin/git on macOS only offers to
        // install them.
        #[cfg(target_os = "macos")]
        if found == Path::new("/usr/bin/git")
            && !Command::new("/usr/bin/xcode-select")
                .arg("-p")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        {
            return None;
        }
        Some(found)
    })
    .clone()
}

enum Taken {
    Tree(String),
    TooLarge,
    Failed,
}

#[cfg(test)]
mod tests;
