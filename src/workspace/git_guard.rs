//! Git settings and hooks that run programs, kept out of the repositories a command may
//! have changed.
//!
//! The command sandbox keeps the workspace repository's `config` and `hooks` read-only,
//! but a command can still create or change other repositories that the user's own git
//! or editor runs in later, outside any sandbox: nested ones, at any of the first few
//! levels or registered in an index, bare ones, linked worktrees and submodules under
//! `.git`, and a repository it created where there was none. After each command those
//! repositories are checked against what they held before the session's first command:
//! a new setting that runs a program is commented out, or, where git reads the file
//! differently than this module does, the earlier file is put back; a new hook is renamed
//! so it no longer runs; a `.git`, `commondir` or config that newly leads outside the
//! workspace, or a config made a link, is set aside; a replaced `.git` file is put back.
//! What was there before is left alone. Every change is made without following links
//! a command may have swapped in, so none of it can land outside the workspace.

use cap_std::{ambient_authority, fs::Dir};
use janus::core::Lock;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::Mutex,
};

/// Marks a setting commented out here.
const DISABLED_SETTING: &str = "# disabled by Janus: ";
/// Appended to the name of a hook, or anything else, disabled here.
const DISABLED_HOOK: &str = ".disabled-by-janus";
/// Repositories the walk through the workspace's folders looks at, at most.
const MAX_REPOSITORIES: usize = 256;
/// Repositories reached through gitlinks, submodules, worktrees and `commondir` files,
/// at most: those of the workspace's own repository are looked at first, so no number of
/// folders that look like repositories can crowd them out.
const MAX_LINKED: usize = 4096;
const MAX_NESTING: usize = 4;
/// How deep, and through how many folders, the workspace is searched for repositories.
const MAX_DEPTH: usize = 3;
const MAX_FOLDERS: usize = 10_000;
/// Config and hook files larger than this are not git's; they are skipped.
const MAX_FILE_BYTES: u64 = 1 << 20;

/// What the repositories held before the first command.
#[derive(Default)]
pub(crate) struct Baseline {
    /// Settings that run programs, by file and text.
    settings: HashSet<(PathBuf, String)>,
    /// Every config file's content.
    configs: HashMap<PathBuf, Vec<u8>>,
    /// `.git` links and files, `commondir` files and linked configs, with what they held.
    pointers: HashSet<(PathBuf, Vec<u8>)>,
    hooks: HashSet<(PathBuf, u64)>,
    git_file: Option<Vec<u8>>,
    /// Config contents git has already read: the settings that run programs in each.
    parsed: Mutex<HashMap<u64, Option<HashSet<String>>>>,
}

/// The workspace repository's own `config` and hooks, as a file tool is about to write.
/// The sandbox keeps commands from changing them, but a file tool writes from Janus
/// itself, and a process running meanwhile can swap a folder on its checked path for a
/// link to `.git`.
#[derive(Default)]
pub(crate) struct Own {
    config: Option<Vec<u8>>,
    hooks: HashSet<(PathBuf, u64)>,
}

pub(crate) fn own(root: &Path) -> Own {
    let Ok(root) = root.canonicalize() else {
        return Own::default();
    };
    let git = root.join(".git");
    if !fs::symlink_metadata(&git).is_ok_and(|m| m.is_dir()) {
        return Own::default();
    }
    let repository = Repository {
        git: git.clone(),
        worktree: Some(root.clone()),
    };
    Own {
        config: read_bytes(&git.join("config"), MAX_FILE_BYTES).ok(),
        hooks: hooks(&root, &repository)
            .into_iter()
            .filter(|(hook, _)| hook.parent() == Some(&git.join("hooks")))
            .collect(),
    }
}

/// Puts back the repository's own `config` and sets aside its hooks as they were
/// `before` a file tool wrote; returns what changed, relative to the workspace.
pub(crate) fn put_back_own(root: &Path, before: &Own) -> Vec<String> {
    let after = own(root);
    if after.config == before.config && after.hooks.is_subset(&before.hooks) {
        return Vec::new();
    }
    let (Ok(root), mut disabled) = (root.canonicalize(), Vec::new()) else {
        return Vec::new();
    };
    let Ok(dir) = Dir::open_ambient_dir(&root, ambient_authority()) else {
        return Vec::new();
    };
    let config = root.join(".git").join("config");
    if after.config != before.config {
        let done = match &before.config {
            Some(bytes) => write(&root, &dir, &config, bytes),
            None => set_aside(&root, &dir, &config),
        };
        if done {
            disabled.push(".git/config (put back)".to_owned());
        }
    }
    for (hook, digest) in &after.hooks {
        if !before.hooks.contains(&(hook.clone(), *digest)) && set_aside(&root, &dir, hook) {
            disabled.push(
                hook.strip_prefix(&root)
                    .unwrap_or(hook)
                    .to_string_lossy()
                    .replace('\\', "/"),
            );
        }
    }
    disabled
}

/// A git directory, and the folder it is the repository of when it has one.
struct Repository {
    git: PathBuf,
    worktree: Option<PathBuf>,
}

/// What a look through the workspace finds.
#[derive(Default)]
struct Found {
    repositories: Vec<Repository>,
    /// Pointers to repositories and linked configs: path, what it holds, and whether it
    /// leads outside the workspace (a linked config always counts as doing so).
    pointers: Vec<(PathBuf, Vec<u8>, bool)>,
}

pub(crate) fn baseline(root: &Path) -> Baseline {
    let mut baseline = Baseline::default();
    let Ok(root) = root.canonicalize() else {
        return baseline;
    };
    let top = root.join(".git");
    if fs::symlink_metadata(&top).is_ok_and(|m| m.is_file()) {
        baseline.git_file = read_bytes(&top, MAX_FILE_BYTES).ok();
    }
    let found = look(&root);
    for (path, held, _) in &found.pointers {
        baseline.pointers.insert((path.clone(), held.clone()));
    }
    for repository in &found.repositories {
        for config in configs(&root, repository) {
            if let Ok(bytes) = read_bytes(&config, MAX_FILE_BYTES) {
                for entry in entries(&String::from_utf8_lossy(&bytes))
                    .into_iter()
                    .filter(|e| e.dangerous)
                {
                    baseline.settings.insert((config.clone(), entry.text));
                }
                baseline.configs.insert(config, bytes);
            }
        }
        for (hook, digest) in hooks(&root, repository) {
            baseline.hooks.insert((hook, digest));
        }
    }
    baseline
}

/// Disable what the commands since `baseline` added; returns what was disabled, as paths
/// relative to the workspace. `sandboxed`: commands ran in the sandbox, which keeps the
/// workspace repository's own `config` and `hooks` read-only.
pub(crate) fn sweep(root: &Path, baseline: &Baseline, sandboxed: bool) -> Vec<String> {
    let Ok(root) = root.canonicalize() else {
        return Vec::new();
    };
    // No command could change those, so what changed there the user did, such as
    // installing pre-commit or Git LFS during the session: it is left alone. Only a real
    // folder and file count; through a link a command could have written them.
    let own = |name: &str, folder: bool| {
        let path = root.join(".git").join(name);
        let real = fs::symlink_metadata(root.join(".git")).is_ok_and(|m| m.is_dir())
            && fs::symlink_metadata(&path).is_ok_and(|m| match folder {
                true => m.is_dir(),
                false => m.is_file(),
            });
        (sandboxed && real).then_some(path)
    };
    let own_config = own("config", false);
    let own_hooks = own("hooks", true);
    let Ok(dir) = Dir::open_ambient_dir(&root, ambient_authority()) else {
        return Vec::new();
    };
    let relative = |path: &Path| {
        path.strip_prefix(&root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    };
    let mut disabled = Vec::new();
    restore_git_file(&root, &dir, baseline, &mut disabled);
    let found = look(&root);
    for (path, held, outside) in &found.pointers {
        let known = baseline.pointers.contains(&(path.clone(), held.clone()));
        if *outside && !known && set_aside(&root, &dir, path) {
            disabled.push(format!("{} (set aside)", relative(path)));
        }
    }
    for repository in &found.repositories {
        for config in configs(&root, repository) {
            if own_config.as_ref() == Some(&config) {
                continue;
            }
            let Ok(bytes) = read_bytes(&config, MAX_FILE_BYTES) else {
                continue;
            };
            let before = baseline.configs.get(&config);
            if before == Some(&bytes) {
                continue;
            }
            let text = String::from_utf8_lossy(&bytes);
            let added: Vec<Entry> = entries(&text)
                .into_iter()
                .filter(|e| {
                    e.dangerous
                        && !baseline
                            .settings
                            .contains(&(config.clone(), e.text.clone()))
                })
                .collect();
            let fixed = match added.is_empty() {
                true => bytes.clone(),
                false => comment_out(&bytes, &text, &added),
            };
            // What git itself reads still running a program that the earlier file did
            // not: the file is not what this module takes it for.
            let allowed = before
                .map(|before| baseline.parsed(before))
                .unwrap_or(Some(HashSet::new()));
            let still = baseline
                .parsed(&fixed)
                .zip(allowed)
                .is_some_and(|(now, allowed)| !now.is_subset(&allowed));
            if still {
                let done = match before {
                    Some(before) => write(&root, &dir, &config, before),
                    None => set_aside(&root, &dir, &config),
                };
                if done {
                    disabled.push(format!("{} (put back)", relative(&config)));
                }
            } else if !added.is_empty() && write(&root, &dir, &config, &fixed) {
                disabled.extend(
                    added
                        .iter()
                        .map(|e| format!("{}: {}", relative(&config), e.name)),
                );
            }
        }
        for (hook, digest) in hooks(&root, repository) {
            if own_hooks.is_some() && hook.parent() == own_hooks.as_deref() {
                continue;
            }
            if !baseline.hooks.contains(&(hook.clone(), digest)) && set_aside(&root, &dir, &hook) {
                disabled.push(relative(&hook));
            }
        }
    }
    disabled
}

impl Baseline {
    /// The settings that run programs in a config with this content, as git itself reads
    /// it; `None` without git.
    fn parsed(&self, bytes: &[u8]) -> Option<HashSet<String>> {
        let mut digest = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut digest);
        let key = digest.finish();
        if let Some(known) = self.parsed.locked().get(&key) {
            return known.clone();
        }
        let parsed = git_settings(bytes);
        self.parsed.locked().insert(key, parsed.clone());
        parsed
    }
}

/// The settings that run programs in a config file, read by git: `name=value` each.
fn git_settings(bytes: &[u8]) -> Option<HashSet<String>> {
    let git = super::snapshots::git()?;
    let mut child = std::process::Command::new(git)
        .args(["config", "--no-includes", "--null", "--list", "--file", "-"])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let mut input = child.stdin.take()?;
    let bytes = bytes.to_vec();
    // Written beside the reading: git lists settings as it reads them.
    let writer = std::thread::spawn(move || std::io::Write::write_all(&mut input, &bytes));
    let output = child.wait_with_output().ok()?;
    let _ = writer.join();
    // A file git cannot read at all makes git stop there, running nothing.
    let text = String::from_utf8_lossy(&output.stdout);
    Some(
        text.split('\0')
            .filter_map(|pair| {
                let (name, value) = pair.split_once('\n').unwrap_or((pair, ""));
                runs_a_program(name, value).then(|| format!("{name}={value}"))
            })
            .collect(),
    )
}

/// Writes `bytes` to `path` in the workspace through a new file renamed over it, never
/// through a link a command put on the way.
fn write(root: &Path, dir: &Dir, path: &Path, bytes: &[u8]) -> bool {
    let (Ok(relative), Some(name)) = (path.strip_prefix(root), path.file_name()) else {
        return false;
    };
    let staged = relative.with_file_name(format!(".{}.janus", name.to_string_lossy()));
    let _ = dir.remove_file(&staged);
    let written = dir.write(&staged, bytes).is_ok() && dir.rename(&staged, dir, relative).is_ok();
    if !written {
        let _ = dir.remove_file(&staged);
    }
    written
}

/// Renames what is at `path` in the workspace aside, so git no longer finds it.
fn set_aside(root: &Path, dir: &Dir, path: &Path) -> bool {
    let (Ok(relative), Some(name)) = (path.strip_prefix(root), path.file_name()) else {
        return false;
    };
    let mut aside = name.to_os_string();
    aside.push(DISABLED_HOOK);
    dir.rename(relative, dir, relative.with_file_name(aside))
        .is_ok()
}

/// A workspace that is itself a linked worktree or submodule checkout has a `.git` file
/// naming its repository; a command must not point it elsewhere.
fn restore_git_file(root: &Path, dir: &Dir, baseline: &Baseline, disabled: &mut Vec<String>) {
    let Some(original) = &baseline.git_file else {
        return;
    };
    let top = root.join(".git");
    let unchanged = fs::symlink_metadata(&top).is_ok_and(|m| m.is_file())
        && read_bytes(&top, MAX_FILE_BYTES).is_ok_and(|bytes| &bytes == original);
    if !unchanged && write(root, dir, &top, original) {
        disabled.push(".git (restored)".into());
    }
}

/// The repositories a user's git or editor may run in: the workspace's own, those in its
/// first few levels of folders, bare ones there too, those its index (and theirs, a few
/// levels deep) registers as gitlinks, and the submodules and linked worktrees under
/// each. Only repositories inside the workspace are returned; pointers that lead out of
/// it are listed.
fn look(root: &Path) -> Found {
    let mut found = Found::default();
    let mut seen = HashSet::new();
    // The workspace's own repository and what it reaches, which `git status` there runs
    // in, come first.
    look_in(root, root, &mut found, &mut seen);
    linked(root, &mut found, &mut seen, 0);
    let before = found.repositories.len();
    let mut queue = VecDeque::from([(root.to_path_buf(), 0)]);
    let mut folders = 0;
    let mut walked = 0;
    while let Some((folder, depth)) = queue.pop_front() {
        folders += 1;
        if folders > MAX_FOLDERS || walked >= MAX_REPOSITORIES {
            break;
        }
        if look_in(root, &folder, &mut found, &mut seen) {
            walked += 1;
        }
        if depth >= MAX_DEPTH {
            continue;
        }
        let Ok(entries) = fs::read_dir(&folder) else {
            continue;
        };
        let mut children: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name != ".git" && name != "node_modules")
            })
            .collect();
        children.sort();
        queue.extend(children.into_iter().map(|child| (child, depth + 1)));
    }
    linked(root, &mut found, &mut seen, before);
    found
}

/// Adds what the repositories from `from` on reach: gitlinks deeper than the walk, which
/// `git status` descends into all the same, and the submodules, linked worktrees and
/// common directories under each.
fn linked(root: &Path, found: &mut Found, seen: &mut HashSet<PathBuf>, from: usize) {
    let mut pending: Vec<(PathBuf, usize)> = found.repositories[from..]
        .iter()
        .filter_map(|repository| Some((repository.worktree.clone()?, 0)))
        .collect();
    while let Some((worktree, depth)) = pending.pop() {
        if depth >= MAX_NESTING || found.repositories.len() >= MAX_LINKED {
            continue;
        }
        let Some(git) = found
            .repositories
            .iter()
            .find(|r| r.worktree.as_deref() == Some(&worktree))
            .map(|r| r.git.clone())
        else {
            continue;
        };
        let format = object_format(&git);
        if let Ok(index) = read_bytes(&git.join("index"), 64 << 20) {
            for link in gitlinks(&index, format) {
                let nested = worktree.join(link);
                if look_in(root, &nested, found, seen) {
                    pending.push((nested, depth + 1));
                }
            }
        }
    }
    let mut index = from;
    while index < found.repositories.len() && found.repositories.len() < MAX_LINKED {
        let git = found.repositories[index].git.clone();
        index += 1;
        // Git reads a linked config wherever it leads; one a command links is set aside.
        for name in ["config", "config.worktree"] {
            let config = git.join(name);
            if let Ok(link) = fs::read_link(&config) {
                let held = link.into_os_string().into_encoded_bytes();
                found.pointers.push((config, held, true));
            }
        }
        let common = git.join("commondir");
        if let Ok(held) = read_bytes(&common, MAX_FILE_BYTES) {
            let target = git.join(String::from_utf8_lossy(&held).trim());
            let inside = inside(root, &target);
            found.pointers.push((common, held, inside.is_none()));
            if let Some(target) = inside {
                add(found, seen, target, None);
            }
        }
        if let Ok(worktrees) = fs::read_dir(git.join("worktrees")) {
            let mut linked: Vec<PathBuf> = worktrees
                .filter_map(Result::ok)
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                .map(|entry| entry.path())
                .collect();
            linked.sort();
            for worktree in linked {
                if let Some(worktree) = inside(root, &worktree) {
                    add(found, seen, worktree, None);
                }
            }
        }
        let mut modules = Vec::new();
        submodules(root, &git.join("modules"), 0, &mut modules);
        for module in modules {
            add(found, seen, module, None);
        }
    }
}

/// Notes the repository of `folder`, if it has one: a `.git` folder, a `.git` file or link
/// naming one, or the folder itself as a bare repository. Whether one was found.
fn look_in(root: &Path, folder: &Path, found: &mut Found, seen: &mut HashSet<PathBuf>) -> bool {
    let dot = folder.join(".git");
    let Ok(metadata) = fs::symlink_metadata(&dot) else {
        let bare = fs::symlink_metadata(folder.join("HEAD")).is_ok_and(|m| m.is_file())
            && folder.join("objects").is_dir()
            && folder.join("refs").is_dir();
        if bare && let Some(git) = inside(root, folder) {
            return add(found, seen, git, None);
        }
        return false;
    };
    let target = if metadata.is_dir() {
        Some(dot)
    } else if metadata.is_symlink() {
        let held = fs::read_link(&dot)
            .map(|link| link.into_os_string().into_encoded_bytes())
            .unwrap_or_default();
        let target = inside(root, &dot);
        found.pointers.push((dot, held, target.is_none()));
        target
    } else {
        let held = read_bytes(&dot, MAX_FILE_BYTES).unwrap_or_default();
        let text = String::from_utf8_lossy(&held).into_owned();
        let target = text
            .trim()
            .strip_prefix("gitdir:")
            .and_then(|path| inside(root, &folder.join(path.trim())));
        found.pointers.push((dot, held, target.is_none()));
        target
    };
    match target.and_then(|git| inside(root, &git)) {
        Some(git) => add(found, seen, git, Some(folder.to_path_buf())),
        None => false,
    }
}

fn add(
    found: &mut Found,
    seen: &mut HashSet<PathBuf>,
    git: PathBuf,
    worktree: Option<PathBuf>,
) -> bool {
    if !seen.insert(git.clone()) {
        return false;
    }
    found.repositories.push(Repository { git, worktree });
    true
}

/// `path` resolved, if it is a directory inside the workspace.
fn inside(root: &Path, path: &Path) -> Option<PathBuf> {
    let path = path.canonicalize().ok()?;
    (path.starts_with(root) && path.is_dir()).then_some(path)
}

fn submodules(root: &Path, directory: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    if depth > 8 || found.len() >= MAX_LINKED {
        return;
    }
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut children: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .collect();
    children.sort();
    for child in children {
        if fs::symlink_metadata(child.join("HEAD")).is_ok_and(|m| m.is_file()) {
            if let Some(git) = inside(root, &child) {
                if !found.contains(&git) {
                    found.push(git.clone());
                }
                submodules(root, &git.join("modules"), depth + 1, found);
            }
        } else {
            submodules(root, &child, depth + 1, found);
        }
    }
}

/// The config files git reads for a repository: its own, the per-worktree one, and the
/// files they include that lie in the workspace. A config that is a link is left out;
/// `look` lists it as a pointer.
fn configs(root: &Path, repository: &Repository) -> Vec<PathBuf> {
    let mut configs: Vec<PathBuf> = ["config", "config.worktree"]
        .iter()
        .map(|name| repository.git.join(name))
        .filter(|path| fs::symlink_metadata(path).is_ok_and(|m| m.is_file()))
        .collect();
    let mut included = Vec::new();
    for config in &configs {
        let Ok(text) = read(config) else {
            continue;
        };
        for entry in entries(&text) {
            let include = entry.name == "include.path"
                || (entry.name.starts_with("includeif.") && entry.name.ends_with(".path"));
            if !include || entry.value.starts_with('~') {
                continue;
            }
            let base = config.parent().unwrap_or(root);
            if let Ok(file) = base.join(&entry.value).canonicalize()
                && file.starts_with(root)
                && fs::symlink_metadata(&file).is_ok_and(|m| m.is_file())
                && !configs.contains(&file)
                && !included.contains(&file)
            {
                included.push(file);
            }
        }
    }
    configs.extend(included);
    configs
}

/// Config files of hook managers, which say what their hooks run: pre-commit's and
/// lefthook's, looked at where a hook names the manager.
const MANAGED: [(&str, &[&str]); 2] = [
    (
        "pre-commit",
        &[".pre-commit-config.yaml", ".pre-commit-config.yml"],
    ),
    (
        "lefthook",
        &[
            "lefthook.yml",
            ".lefthook.yml",
            "lefthook.yaml",
            ".lefthook.yaml",
            "lefthook.toml",
            ".lefthook.toml",
            "lefthook.json",
            ".lefthook.json",
            "lefthook-local.yml",
            ".lefthook-local.yml",
            "lefthook-local.yaml",
            ".lefthook-local.yaml",
        ],
    ),
];

/// The hooks git would run for a repository, with a digest of each: every regular file
/// or link in its `hooks` folder, and in a `core.hooksPath` folder in the workspace, but
/// git's own `.sample` ones and those disabled here. What hook managers run counts too:
/// the hooks in the folder above Husky's `_` one, and pre-commit's and lefthook's
/// config files where a hook names them.
fn hooks(root: &Path, repository: &Repository) -> Vec<(PathBuf, u64)> {
    let mut folders = vec![repository.git.join("hooks")];
    for config in configs(root, repository) {
        let Ok(text) = read(&config) else {
            continue;
        };
        for entry in entries(&text) {
            if entry.name != "core.hookspath" || entry.value.starts_with('~') {
                continue;
            }
            let base = repository.worktree.as_deref().unwrap_or(&repository.git);
            let Some(folder) = inside(root, &base.join(&entry.value)) else {
                continue;
            };
            // Husky 9's stubs in `.husky/_` run the hooks in `.husky`.
            if folder.file_name().is_some_and(|name| name == "_")
                && let Some(parent) = folder.parent()
                && parent.starts_with(root)
                && Some(parent) != repository.worktree.as_deref()
                && !folders.iter().any(|known| known == parent)
            {
                folders.push(parent.to_path_buf());
            }
            if !folders.contains(&folder) {
                folders.push(folder);
            }
        }
    }
    let mut paths = Vec::new();
    for folder in folders {
        let Ok(entries) = fs::read_dir(&folder) else {
            continue;
        };
        paths.extend(
            entries
                .filter_map(Result::ok)
                .filter(|entry| {
                    entry
                        .file_type()
                        .is_ok_and(|kind| kind.is_file() || kind.is_symlink())
                })
                .map(|entry| entry.path())
                .filter(|path| {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    !name.ends_with(".sample") && !name.ends_with(DISABLED_HOOK)
                }),
        );
    }
    if let Some(worktree) = &repository.worktree {
        let held: Vec<Vec<u8>> = paths
            .iter()
            .map(|path| read_bytes(path, MAX_FILE_BYTES).unwrap_or_default())
            .collect();
        for (manager, names) in MANAGED {
            let named = held.iter().any(|bytes| {
                bytes
                    .windows(manager.len())
                    .any(|w| w == manager.as_bytes())
            });
            if named {
                paths.extend(
                    names
                        .iter()
                        .map(|name| worktree.join(name))
                        .filter(|path| fs::symlink_metadata(path).is_ok()),
                );
            }
        }
    }
    paths
        .into_iter()
        .map(|path| {
            let mut digest = std::collections::hash_map::DefaultHasher::new();
            read_bytes(&path, MAX_FILE_BYTES)
                .unwrap_or_default()
                .hash(&mut digest);
            fs::read_link(&path).ok().hash(&mut digest);
            (path, digest.finish())
        })
        .collect()
}

fn read(path: &Path) -> std::io::Result<String> {
    read_bytes(path, MAX_FILE_BYTES).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// Up to `limit` bytes of a regular file, opened without following a link or waiting on
/// a pipe a command may have put in its place.
fn read_bytes(path: &Path, limit: u64) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(
        &mut options,
        libc::O_NOFOLLOW | libc::O_NONBLOCK,
    );
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The length of an object id in this repository's index: 32 bytes under SHA-256.
fn object_format(git: &Path) -> usize {
    let sha256 = read(&git.join("config")).is_ok_and(|text| {
        entries(&text).iter().any(|entry| {
            entry.name == "extensions.objectformat" && entry.value.eq_ignore_ascii_case("sha256")
        })
    });
    if sha256 { 32 } else { 20 }
}

/// The paths a git index records as gitlinks (mode 160000): nested repositories that
/// `git status` and friends descend into.
fn gitlinks(index: &[u8], hash: usize) -> Vec<String> {
    let number = |at: usize, len: usize| -> Option<u64> {
        let bytes = index.get(at..at + len)?;
        Some(
            bytes
                .iter()
                .fold(0, |value, &b| (value << 8) | u64::from(b)),
        )
    };
    if index.get(..4) != Some(b"DIRC".as_slice()) {
        return Vec::new();
    }
    let (Some(version), Some(count)) = (number(4, 4), number(8, 4)) else {
        return Vec::new();
    };
    let mut links = Vec::new();
    let mut at = 12;
    let mut previous: Vec<u8> = Vec::new();
    for _ in 0..count.min(4_000_000) {
        let start = at;
        let (Some(mode), Some(flags)) = (number(start + 24, 4), number(start + 40 + hash, 2))
        else {
            break;
        };
        at = start + 42 + hash;
        if version >= 3 && flags & 0x4000 != 0 {
            at += 2;
        }
        let path = if version >= 4 {
            // The name is the previous one less `strip` bytes, plus a NUL-terminated rest.
            let mut strip: usize = 0;
            loop {
                let Some(&byte) = index.get(at) else {
                    return links;
                };
                at += 1;
                strip = (strip << 7) | usize::from(byte & 0x7f);
                if byte & 0x80 == 0 {
                    break;
                }
                strip += 1;
            }
            let Some(end) = index
                .get(at..)
                .and_then(|rest| rest.iter().position(|&b| b == 0))
            else {
                return links;
            };
            let keep = previous.len().saturating_sub(strip);
            let path = [&previous[..keep], &index[at..at + end]].concat();
            at += end + 1;
            path
        } else {
            let Some(end) = index
                .get(at..)
                .and_then(|rest| rest.iter().position(|&b| b == 0))
            else {
                return links;
            };
            let path = index[at..at + end].to_vec();
            // Entries are padded with 1 to 8 NULs to a multiple of eight bytes.
            let length = at + end - start;
            at = start + (length + 8) / 8 * 8;
            path
        };
        if mode & 0o170000 == 0o160000 {
            links.push(String::from_utf8_lossy(&path).into_owned());
        }
        previous = path;
    }
    links
}

/// One setting in a git config file.
struct Entry {
    /// `section.subsection.key`, section and key lowercased.
    name: String,
    value: String,
    /// The lines it spans, the first possibly behind its section header.
    lines: std::ops::Range<usize>,
    /// Its own text, the header in front of it left out.
    text: String,
    behind_header: Option<usize>,
    dangerous: bool,
}

fn entries(text: &str) -> Vec<Entry> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut entries = Vec::new();
    let mut section = String::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        // Git skips a byte-order mark in front of the first line.
        let mut rest = match index {
            0 => line.trim_start_matches('\u{feff}').trim_start(),
            _ => line.trim_start(),
        };
        let mut behind_header = None;
        if rest.starts_with('[') {
            let Some(close) = header_end(rest) else {
                index += 1;
                continue;
            };
            section = section_name(&rest[1..close]);
            behind_header = Some(line.len() - rest.len() + close + 1);
            rest = rest[close + 1..].trim_start();
        }
        let content = rest.trim_end();
        if content.is_empty() || content.starts_with('#') || content.starts_with(';') {
            index += 1;
            continue;
        }
        let key_end = content
            .find(|c: char| c == '=' || c.is_whitespace())
            .unwrap_or(content.len());
        let key = content[..key_end].to_ascii_lowercase();
        let raw = content[key_end..]
            .trim_start()
            .strip_prefix('=')
            .unwrap_or("");
        let mut quoted = false;
        let (mut value, mut more) = value_part(raw, &mut quoted);
        let first = index;
        index += 1;
        while more && index < lines.len() {
            let (part, next) = value_part(lines[index], &mut quoted);
            value.push_str(&part);
            more = next;
            index += 1;
        }
        let value = value.trim().to_owned();
        let name = format!("{section}.{key}");
        let own = &lines[first][behind_header.unwrap_or(0)..];
        let text = std::iter::once(own)
            .chain(lines[first + 1..index].iter().copied())
            .collect::<String>()
            .trim()
            .to_owned();
        entries.push(Entry {
            dangerous: runs_a_program(&name, &value),
            name,
            value,
            lines: first..index,
            text,
            behind_header,
        });
    }
    entries
}

/// A value's text on one line, as git reads it: quotes dropped, escapes undone, a comment
/// left out; and whether a backslash at its end carries it on to the next line, which
/// one inside a comment or escaped does not.
fn value_part(text: &str, quoted: &mut bool) -> (String, bool) {
    let mut out = String::new();
    let mut chars = text.trim_end_matches(['\n', '\r']).chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                None => return (out, true),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('b') => out.push('\u{8}'),
                Some(other) => out.push(other),
            },
            '"' => *quoted = !*quoted,
            '#' | ';' if !*quoted => break,
            _ => out.push(c),
        }
    }
    (out, false)
}

/// Where a section header's `]` is, quotes in a subsection name allowed.
fn header_end(line: &str) -> Option<usize> {
    let mut quoted = false;
    let mut escaped = false;
    for (at, c) in line.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => quoted = !quoted,
            ']' if !quoted => return Some(at),
            _ => {}
        }
    }
    None
}

/// `core`, `remote "origin"` and `remote.origin` as `core`, `remote.origin`.
fn section_name(header: &str) -> String {
    let header = header.trim();
    match header.split_once(|c: char| c.is_whitespace()) {
        Some((section, subsection)) => format!(
            "{}.{}",
            section.to_ascii_lowercase(),
            subsection.trim().trim_matches('"')
        ),
        None => match header.split_once('.') {
            Some((section, subsection)) => format!(
                "{}.{}",
                section.to_ascii_lowercase(),
                subsection.to_ascii_lowercase()
            ),
            None => header.to_ascii_lowercase(),
        },
    }
}

/// Settings git acts on by running a program, or by reading more settings from a file.
fn runs_a_program(name: &str, value: &str) -> bool {
    let (section, rest) = name.split_once('.').unwrap_or((name, ""));
    let key = rest.rsplit('.').next().unwrap_or(rest);
    let subsection = rest.rsplit_once('.').map(|(sub, _)| sub);
    match (section, key) {
        // `true` and `false` choose git's own monitor; anything else is a command.
        ("core", "fsmonitor") => !matches!(
            value.to_ascii_lowercase().as_str(),
            "" | "true" | "false" | "yes" | "no" | "on" | "off" | "1" | "0"
        ),
        (
            "core",
            "hookspath"
            | "sshcommand"
            | "pager"
            | "editor"
            | "askpass"
            | "gitproxy"
            | "alternaterefscommand",
        ) => true,
        ("sequence", "editor")
        | ("diff", "external" | "textconv" | "command")
        | ("filter", "clean" | "smudge" | "process")
        | ("merge", "driver")
        | ("credential", "helper")
        | ("gpg", "program")
        | ("uploadpack", "packobjectshook")
        | ("include" | "includeif", "path")
        | ("interactive", "difffilter")
        | ("remote", "uploadpack" | "receivepack")
        | ("browser" | "man" | "difftool" | "mergetool", "cmd" | "path")
        | ("web", "browser")
        | ("init", "templatedir")
        | ("gpg", "defaultkeycommand")
        | ("tar", "command")
        | ("guitool", "cmd")
        | ("trailer", "command" | "cmd")
        | ("instaweb", "httpd")
        | ("pager", _) => true,
        ("sendemail", key) => key.ends_with("cmd") || (key == "smtpserver" && value.contains('/')),
        ("submodule", "update") => value.trim_start().starts_with('!'),
        // A shell alias, or one that sets options of its own: `-c core.fsmonitor=…`.
        ("alias", _) => {
            value.trim_start().starts_with('!')
                || value.split_whitespace().any(|word| {
                    word == "-c"
                        || (word.starts_with("-c") && word.contains('='))
                        || word.starts_with("--config-env")
                        || word.starts_with("--exec-path")
                })
        }
        // `protocol.allow` is the policy for every protocol without one of its own, `ext`
        // included: `always` or `user` lets the `ext::` transport run a program.
        ("protocol", "allow") => {
            matches!(subsection, None | Some("ext")) && !value.eq_ignore_ascii_case("never")
        }
        ("remote", "url" | "pushurl") => value.starts_with("ext::"),
        // `url."ext::sh -c …".insteadOf = https://` turns every fetch into a program.
        ("url", "insteadof" | "pushinsteadof") => {
            subsection.is_some_and(|base| base.starts_with("ext::"))
        }
        _ => false,
    }
}

/// `bytes` with the lines of `added` commented out, keeping any section header that
/// shared a line with one of them. `text` is `bytes` read as UTF-8; the other lines are
/// kept byte for byte, so a name in another encoding is not turned into replacement
/// characters.
fn comment_out(bytes: &[u8], text: &str, added: &[Entry]) -> Vec<u8> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    // A line break is never part of a sequence UTF-8 replaces, so the lines line up.
    let held: Vec<&[u8]> = bytes.split_inclusive(|byte| *byte == b'\n').collect();
    let aligned = held.len() == lines.len();
    let mut out = Vec::with_capacity(bytes.len() + added.len() * DISABLED_SETTING.len());
    let mut index = 0;
    while index < lines.len() {
        let Some(entry) = added.iter().find(|entry| entry.lines.start == index) else {
            out.extend_from_slice(match aligned {
                true => held[index],
                false => lines[index].as_bytes(),
            });
            index += 1;
            continue;
        };
        for (offset, line) in lines[entry.lines.clone()].iter().enumerate() {
            let line = match entry.behind_header.filter(|_| offset == 0) {
                Some(split) => {
                    out.extend_from_slice(&line.as_bytes()[..split]);
                    out.push(b'\n');
                    &line[split..]
                }
                None => line,
            };
            out.extend_from_slice(DISABLED_SETTING.as_bytes());
            out.extend_from_slice(line.trim_start().as_bytes());
            if !line.ends_with('\n') {
                out.push(b'\n');
            }
        }
        index = entry.lines.end;
    }
    out
}

#[cfg(test)]
mod tests;
