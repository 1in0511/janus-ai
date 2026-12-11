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
    sync::OnceLock,
    time::{Duration, Instant},
};

/// Files larger than this are left out, as the file tools leave them.
const MAX_FILE: u64 = super::tools::MAX_FILE_BYTES as u64;
/// A workspace with more files than this to take in at once is not snapshotted.
const MAX_FILES: usize = 20_000;
/// At most this many changes, holding at most this much text, are kept per command.
const MAX_CHANGES: usize = 200;
const MAX_TEXT: usize = 8 * 1_048_576;
const TIMEOUT: Duration = Duration::from_secs(20);
/// The repository starts over after a day, so contents from old commands go with it.
const LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);
/// Folders of installed packages and caches, which a workspace without a `.gitignore`
/// may still hold.
const EXCLUDE: &str = "node_modules/\n.venv/\nvenv/\n__pycache__/\n.tox/\n.mypy_cache/\n.pytest_cache/\n.gradle/\n.DS_Store\n";
/// Contents go in and come back byte for byte, whatever the workspace's own
/// `.gitattributes` say: no line-ending, filter or encoding changes.
const ATTRIBUTES: &str = "* -text -filter -ident -working-tree-encoding\n";
const NULL_DEVICE: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };

pub(crate) struct Snapshots {
    git: PathBuf,
    store: PathBuf,
    root: PathBuf,
}

#[derive(Default)]
pub(crate) struct Changed {
    pub changes: Vec<FileChange>,
    /// Changed files that could not be kept: binary, too large or past the limits.
    pub untracked: usize,
}

impl Snapshots {
    /// `None` when the workspace has no place for snapshots or Git is not installed.
    pub(crate) fn open(workspace: &Workspace) -> Option<Self> {
        let store = workspace.snapshots.clone()?;
        if store.starts_with(&workspace.root) {
            return None;
        }
        let snapshots = Self {
            git: git()?,
            store,
            root: workspace.root.clone(),
        };
        snapshots.prepare().then_some(snapshots)
    }

    fn prepare(&self) -> bool {
        let marker = self.store.join("janus-created");
        let fresh = std::fs::metadata(&marker)
            .and_then(|metadata| metadata.modified())
            .is_ok_and(|created| created.elapsed().is_ok_and(|age| age < LIFETIME));
        if fresh && self.store.join("HEAD").is_file() {
            return true;
        }
        let _ = std::fs::remove_dir_all(&self.store);
        if std::fs::create_dir_all(&self.store).is_err() {
            return false;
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

    /// Takes in the workspace as it is now and names the snapshot, or `None` when it
    /// is too large or Git failed.
    pub(crate) fn take(&self) -> Option<String> {
        let listed = self.run(
            &[
                "ls-files",
                "-z",
                "--others",
                "--modified",
                "--deleted",
                "--exclude-standard",
            ],
            None,
        )?;
        // A nested repository is listed as its folder, ending in a slash; it is left out.
        let paths: BTreeSet<&[u8]> = listed
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty() && !path.ends_with(b"/"))
            .collect();
        if paths.len() > MAX_FILES {
            return None;
        }
        let mut update = Vec::new();
        let mut leave_out = Vec::new();
        for path in paths {
            let Some(relative) = std::str::from_utf8(path).ok() else {
                continue;
            };
            let target = match std::fs::symlink_metadata(self.root.join(relative)) {
                Ok(metadata) if metadata.is_symlink() => &mut update,
                Ok(metadata) if metadata.is_file() && metadata.len() <= MAX_FILE => &mut update,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => &mut update,
                _ => &mut leave_out,
            };
            target.extend_from_slice(path);
            target.push(0);
        }
        if !update.is_empty() {
            self.run(
                &["update-index", "-z", "--add", "--remove", "--stdin"],
                Some(&update),
            )?;
        }
        if !leave_out.is_empty() {
            self.run(
                &["update-index", "-z", "--force-remove", "--stdin"],
                Some(&leave_out),
            )?;
        }
        let tree = self.run(&["write-tree"], None)?;
        Some(String::from_utf8(tree).ok()?.trim().to_owned())
    }

    /// What changed in the text files between two snapshots, as file changes.
    pub(crate) fn changes(&self, before: &str, after: &str) -> Changed {
        let mut changed = Changed::default();
        if before == after {
            return changed;
        }
        let Some(raw) = self.run(
            &["diff-tree", "-r", "-z", "--no-renames", before, after],
            None,
        ) else {
            return changed;
        };
        // Each entry is `:old-mode new-mode old-id new-id status`, then the path.
        let mut fields = raw.split(|byte| *byte == 0);
        let mut entries = Vec::new();
        while let (Some(meta), Some(path)) = (fields.next(), fields.next()) {
            let meta = String::from_utf8_lossy(meta);
            let parts: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
            let [old_mode, new_mode, old_id, new_id, ..] = parts[..] else {
                break;
            };
            let kept = |mode: &str| matches!(mode, "100644" | "100755" | "000000");
            match std::str::from_utf8(path) {
                Ok(path)
                    if kept(old_mode)
                        && kept(new_mode)
                        && entries.len() < MAX_CHANGES
                        && self.consistent(path, new_mode) =>
                {
                    let id = |mode: &str, id: &str| (mode != "000000").then(|| id.to_owned());
                    entries.push((path.to_owned(), id(old_mode, old_id), id(new_mode, new_id)));
                }
                _ => changed.untracked += 1,
            }
        }
        let ids: Vec<&str> = entries
            .iter()
            .flat_map(|(_, old, new)| [old.as_deref(), new.as_deref()])
            .flatten()
            .collect();
        let contents = self.contents(&ids).unwrap_or_default();
        let text = |id: &Option<String>| match id {
            None => Some(None),
            Some(id) => contents
                .get(id.as_str())
                .and_then(|bytes| String::from_utf8(bytes.clone()).ok())
                .map(Some),
        };
        let mut total = 0;
        for (path, old, new) in &entries {
            match (text(old), text(new)) {
                (Some(before), Some(after))
                    if total
                        + before.as_ref().map_or(0, String::len)
                        + after.as_ref().map_or(0, String::len)
                        <= MAX_TEXT =>
                {
                    total += before.as_ref().map_or(0, String::len)
                        + after.as_ref().map_or(0, String::len);
                    changed.changes.push(FileChange {
                        path: path.clone(),
                        before,
                        after: after.unwrap_or_default(),
                    });
                }
                _ => changed.untracked += 1,
            }
        }
        changed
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
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", NULL_DEVICE)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C");
    for variable in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_COMMON_DIR",
    ] {
        command.env_remove(variable);
    }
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
fn git() -> Option<PathBuf> {
    static GIT: OnceLock<Option<PathBuf>> = OnceLock::new();
    GIT.get_or_init(|| {
        let name = if cfg!(windows) { "git.exe" } else { "git" };
        let mut directories: Vec<PathBuf> = std::env::var_os("PATH")
            .map(|path| std::env::split_paths(&path).collect())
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

#[cfg(test)]
mod tests;
