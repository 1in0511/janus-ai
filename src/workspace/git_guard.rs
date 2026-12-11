//! Git settings and hooks that run programs, kept out of the repositories a command may
//! have changed.
//!
//! The command sandbox keeps the workspace repository's `config` and `hooks` read-only,
//! but a command can still create or change other repositories that the user's own git
//! or editor runs in later, outside any sandbox: a nested repository registered in the
//! index (`git status` descends into it), one directly under the workspace (editors open
//! those on their own), a repository it created where there was none, or one under
//! `.git/modules`. After each command those repositories are checked against what they
//! held before the session's first command: a new setting that runs a program is
//! commented out, a new hook is renamed so it no longer runs, and a replaced `.git` file
//! is put back. What was there before is left alone.

use std::{
    collections::HashSet,
    fs,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
};

/// Marks a setting commented out here.
const DISABLED_SETTING: &str = "# disabled by Janus: ";
/// Appended to the name of a hook disabled here.
const DISABLED_HOOK: &str = ".disabled-by-janus";
/// Repositories looked at, at most; bounds a walk through nested gitlinks.
const MAX_REPOSITORIES: usize = 256;
const MAX_NESTING: usize = 4;
/// Config and hook files larger than this are not git's; they are skipped.
const MAX_FILE_BYTES: u64 = 1 << 20;

/// The settings that run programs and the hooks found before the first command.
#[derive(Default)]
pub(crate) struct Baseline {
    settings: HashSet<(PathBuf, String)>,
    hooks: HashSet<(PathBuf, u64)>,
    git_file: Option<Vec<u8>>,
}

pub(crate) fn baseline(root: &Path) -> Baseline {
    let mut baseline = Baseline::default();
    let Ok(root) = root.canonicalize() else {
        return baseline;
    };
    let top = root.join(".git");
    if fs::symlink_metadata(&top).is_ok_and(|m| m.is_file()) {
        baseline.git_file = fs::read(&top).ok();
    }
    for git in repositories(&root) {
        for config in configs(&root, &git) {
            if let Ok(text) = read(&config) {
                for entry in entries(&text).into_iter().filter(|e| e.dangerous) {
                    baseline.settings.insert((config.clone(), entry.text));
                }
            }
        }
        for (hook, digest) in hooks(&git) {
            baseline.hooks.insert((hook, digest));
        }
    }
    baseline
}

/// Disable what the commands since `baseline` added; returns what was disabled, as paths
/// relative to the workspace.
pub(crate) fn sweep(root: &Path, baseline: &Baseline) -> Vec<String> {
    let Ok(root) = root.canonicalize() else {
        return Vec::new();
    };
    let relative = |path: &Path| {
        path.strip_prefix(&root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    };
    let mut disabled = Vec::new();
    restore_git_file(&root, baseline, &mut disabled);
    for git in repositories(&root) {
        for config in configs(&root, &git) {
            let Ok(text) = read(&config) else {
                continue;
            };
            let added: Vec<Entry> = entries(&text)
                .into_iter()
                .filter(|e| {
                    e.dangerous
                        && !baseline
                            .settings
                            .contains(&(config.clone(), e.text.clone()))
                })
                .collect();
            if added.is_empty() {
                continue;
            }
            if fs::write(&config, comment_out(&text, &added)).is_ok() {
                disabled.extend(
                    added
                        .iter()
                        .map(|e| format!("{}: {}", relative(&config), e.name)),
                );
            }
        }
        for (hook, digest) in hooks(&git) {
            if baseline.hooks.contains(&(hook.clone(), digest)) {
                continue;
            }
            let mut target = hook.clone().into_os_string();
            target.push(DISABLED_HOOK);
            if fs::rename(&hook, &target).is_ok() {
                disabled.push(relative(&hook));
            }
        }
    }
    disabled
}

/// A workspace that is itself a linked worktree or submodule checkout has a `.git` file
/// naming its repository; a command must not point it elsewhere.
fn restore_git_file(root: &Path, baseline: &Baseline, disabled: &mut Vec<String>) {
    let Some(original) = &baseline.git_file else {
        return;
    };
    let top = root.join(".git");
    let current = fs::symlink_metadata(&top);
    let unchanged = current.as_ref().is_ok_and(|m| m.is_file())
        && fs::read(&top).is_ok_and(|bytes| &bytes == original);
    if unchanged {
        return;
    }
    if current.is_ok() {
        let mut aside = top.clone().into_os_string();
        aside.push(DISABLED_HOOK);
        if fs::rename(&top, &aside).is_err() {
            return;
        }
    }
    if fs::write(&top, original).is_ok() {
        disabled.push(".git (restored)".into());
    }
}

/// The git directories a user's git or editor may run in: the workspace's own, those
/// directly under it, those its index (and theirs, a few levels deep) registers as
/// gitlinks, and submodule repositories under `.git/modules`. Only directories inside
/// the workspace are returned.
fn repositories(root: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    let mut seen = HashSet::new();
    let mut pending: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    if let Ok(children) = fs::read_dir(root) {
        let mut children: Vec<PathBuf> = children
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.path())
            .filter(|path| path.file_name().is_some_and(|name| name != ".git"))
            .collect();
        children.sort();
        pending.extend(children.into_iter().map(|child| (child, 1)));
    }
    while let Some((worktree, depth)) = pending.pop() {
        if found.len() >= MAX_REPOSITORIES {
            break;
        }
        let Some(git) = git_dir(root, &worktree) else {
            continue;
        };
        if !seen.insert(git.clone()) {
            continue;
        }
        if depth < MAX_NESTING {
            let format = object_format(root, &git);
            if let Ok(index) = read_bytes(&git.join("index"), 64 << 20) {
                for link in gitlinks(&index, format) {
                    pending.push((worktree.join(link), depth + 1));
                }
            }
        }
        found.push(git);
    }
    modules(root, &root.join(".git/modules"), 0, &mut found);
    found
}

/// The git directory of a worktree: `.git` itself, or where a `.git` file points.
fn git_dir(root: &Path, worktree: &Path) -> Option<PathBuf> {
    let dot = worktree.join(".git");
    let metadata = fs::symlink_metadata(&dot).ok()?;
    let path = if metadata.is_dir() {
        dot
    } else if metadata.is_file() {
        let text = read(&dot).ok()?;
        let target = text.trim().strip_prefix("gitdir:")?.trim();
        worktree.join(target)
    } else {
        return None;
    };
    inside(root, &path)
}

/// `path` resolved, if it is a directory inside the workspace.
fn inside(root: &Path, path: &Path) -> Option<PathBuf> {
    let path = path.canonicalize().ok()?;
    (path.starts_with(root) && path.is_dir()).then_some(path)
}

fn modules(root: &Path, directory: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    if depth > 8 || found.len() >= MAX_REPOSITORIES {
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
                modules(root, &git.join("modules"), depth + 1, found);
            }
        } else {
            modules(root, &child, depth + 1, found);
        }
    }
}

/// The config files git reads for a repository: its own, the per-worktree one, and the
/// common directory's when `commondir` points to one inside the workspace.
fn configs(root: &Path, git: &Path) -> Vec<PathBuf> {
    let mut configs = vec![git.join("config"), git.join("config.worktree")];
    if let Ok(common) = read(&git.join("commondir")) {
        if let Some(common) = inside(root, &git.join(common.trim())) {
            configs.push(common.join("config"));
        }
    }
    configs
        .into_iter()
        .filter(|path| fs::symlink_metadata(path).is_ok_and(|m| m.is_file()))
        .collect()
}

/// The hooks in a repository's `hooks` directory that git would run, with a digest of
/// each: every regular file but git's own `.sample` ones and those disabled here.
fn hooks(git: &Path) -> Vec<(PathBuf, u64)> {
    let Ok(entries) = fs::read_dir(git.join("hooks")) else {
        return Vec::new();
    };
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
        })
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

fn read_bytes(path: &Path, limit: u64) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let file = fs::File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The length of an object id in this repository's index: 32 bytes under SHA-256.
fn object_format(root: &Path, git: &Path) -> usize {
    let sha256 = configs(root, git).iter().any(|config| {
        read(config).is_ok_and(|text| {
            entries(&text).iter().any(|entry| {
                entry.name == "extensions.objectformat"
                    && entry.value.eq_ignore_ascii_case("sha256")
            })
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
        let mut rest = line.trim_start();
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
        let mut value = content[key_end..]
            .trim_start()
            .strip_prefix('=')
            .unwrap_or("")
            .trim()
            .to_owned();
        let first = index;
        index += 1;
        // A value continues on the next line after an unquoted trailing backslash.
        while value.ends_with('\\') && index < lines.len() {
            value.pop();
            value.push_str(lines[index].trim());
            index += 1;
        }
        let value = value.trim_matches('"').to_owned();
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
        | ("pager", _) => true,
        ("alias", _) => value.trim_start().starts_with('!'),
        ("protocol", "allow") => subsection == Some("ext") && value != "never",
        ("remote", "url" | "pushurl") => value.starts_with("ext::"),
        _ => false,
    }
}

/// `text` with the lines of `added` commented out, keeping any section header that
/// shared a line with one of them.
fn comment_out(text: &str, added: &[Entry]) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut out = String::with_capacity(text.len() + added.len() * DISABLED_SETTING.len());
    let mut index = 0;
    while index < lines.len() {
        let Some(entry) = added.iter().find(|entry| entry.lines.start == index) else {
            out.push_str(lines[index]);
            index += 1;
            continue;
        };
        for (offset, line) in lines[entry.lines.clone()].iter().enumerate() {
            let line = match entry.behind_header.filter(|_| offset == 0) {
                Some(split) => {
                    out.push_str(&line[..split]);
                    out.push('\n');
                    &line[split..]
                }
                None => line,
            };
            out.push_str(DISABLED_SETTING);
            out.push_str(line.trim_start());
            if !line.ends_with('\n') {
                out.push('\n');
            }
        }
        index = entry.lines.end;
    }
    out
}

#[cfg(test)]
mod tests;
