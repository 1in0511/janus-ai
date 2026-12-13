use super::{MAX_FILE_BYTES, MAX_OUTPUT_BYTES, flag, string};
use crate::workspace::{Workspace, paths::is_entry_link};
use glob::{MatchOptions, Pattern};
use regex::RegexBuilder;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Most bytes of files over 1 MiB one search reads.
const MAX_LONG_TOTAL: u64 = 256 << 20;

/// A walked path as the model writes it: relative, `/`-separated, without `./`.
fn shown(path: &Path) -> String {
    path.components()
        .filter(|c| !matches!(c, std::path::Component::CurDir))
        .collect::<PathBuf>()
        .to_string_lossy()
        .replace('\\', "/")
}

/// A matching line as shown: whole, or when it is long (minified code, data on one
/// line) the part around the match, so one line cannot crowd out the rest.
fn around(line: &str, start: usize, end: usize) -> std::borrow::Cow<'_, str> {
    const LONG: usize = 400;
    const CONTEXT: usize = 150;
    if line.len() <= LONG {
        return line.into();
    }
    let mut from = start.saturating_sub(CONTEXT);
    while !line.is_char_boundary(from) {
        from -= 1;
    }
    // A long match, such as `a.*b` across minified code, shows only its start.
    let end = end.max(start + 1).min(start + LONG);
    let mut to = end.saturating_add(CONTEXT).min(line.len());
    while !line.is_char_boundary(to) {
        to += 1;
    }
    format!(
        "{}{}{}",
        if from > 0 { "…" } else { "" },
        &line[from..to],
        if to < line.len() { "…" } else { "" }
    )
    .into()
}

/// The glob as several patterns: `{a,b}` alternatives spelled out, a leading `./`
/// dropped, and, where it has brackets, also a reading that takes them as they are, as
/// folders like Next.js's `[id]` need.
fn globs(source: &str) -> Result<Vec<Pattern>, String> {
    let mut patterns = Vec::new();
    let mut error = None;
    for source in alternatives(source) {
        let mut source = source.as_str();
        while let Some(rest) = source.strip_prefix("./") {
            source = rest;
        }
        let literal: String = source
            .chars()
            .map(|c| match c {
                '[' => "[[]".to_owned(),
                ']' => "[]]".to_owned(),
                c => c.to_string(),
            })
            .collect();
        for source in [source.to_owned(), literal] {
            match Pattern::new(&source) {
                Ok(pattern) if !patterns.contains(&pattern) => patterns.push(pattern),
                Ok(_) => {}
                Err(e) => error = Some(tf!("无效的 glob：{e}", "Invalid glob: {e}")),
            }
        }
    }
    match (patterns.is_empty(), error) {
        (true, Some(error)) => Err(error),
        _ => Ok(patterns),
    }
}

/// `a/{b,c}/*.{ts,tsx}` as each of the paths it stands for, at most 64.
fn alternatives(source: &str) -> Vec<String> {
    let bytes = source.as_bytes();
    let Some(open) = source.find('{') else {
        return vec![source.to_owned()];
    };
    let (mut depth, mut close, mut commas) = (0, None, Vec::new());
    for (index, &byte) in bytes.iter().enumerate().skip(open) {
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(index);
                    break;
                }
            }
            b',' if depth == 1 => commas.push(index),
            _ => {}
        }
    }
    let Some(close) = close.filter(|_| !commas.is_empty()) else {
        return vec![source.to_owned()];
    };
    let mut bounds = vec![open];
    bounds.extend(commas);
    bounds.push(close);
    let mut out = Vec::new();
    for pair in bounds.windows(2) {
        // Spelling out more than the 64 kept would take as long as there are ways to
        // choose: a billion for `{a,b}` thirty times over.
        if out.len() >= 64 {
            break;
        }
        let choice = &source[pair[0] + 1..pair[1]];
        let spelled = format!("{}{choice}{}", &source[..open], &source[close + 1..]);
        for expanded in alternatives(&spelled) {
            if out.len() < 64 {
                out.push(expanded);
            }
        }
    }
    out
}

pub(super) fn execute(workspace: &Workspace, name: &str, args: &Value) -> Result<Value, String> {
    let result = search(workspace, name, args)?;
    let found = |result: &Value| result["matches"].as_array().is_some_and(|m| !m.is_empty());
    // A regular expression written without `regex`, as models often write one, finds
    // nothing as plain text; it is searched as one then.
    let pattern = args["pattern"].as_str().unwrap_or_default();
    if name == "search_files" && !flag(args, "regex") && !found(&result) && like_regex(pattern) {
        let mut again = args.clone();
        again["regex"] = json!(true);
        if let Ok(mut again) = search(workspace, name, &again)
            && found(&again)
        {
            let note = "No line holds the pattern as plain text, so it was searched as a regular expression (regex: true).";
            again["note"] = json!(match again["note"].as_str() {
                Some(more) => format!("{note} {more}"),
                None => note.to_owned(),
            });
            return Ok(again);
        }
    }
    Ok(result)
}

/// Whether a pattern reads as a regular expression: it uses alternation, a repeat or a
/// class escape, and as one it cannot match an empty line, which would match them all.
fn like_regex(pattern: &str) -> bool {
    let marks = [
        "|", ".*", ".+", "\\b", "\\d", "\\w", "\\s", "\\(", "\\.", "[^", "(?",
    ];
    (marks.iter().any(|mark| pattern.contains(mark))
        || pattern.starts_with('^')
        || pattern.ends_with('$'))
        && regex::Regex::new(pattern).is_ok_and(|regex| !regex.is_match(""))
}

fn search(workspace: &Workspace, name: &str, args: &Value) -> Result<Value, String> {
    let dir = workspace.dir()?;
    let root = workspace.locate(
        &dir,
        args.get("path").and_then(Value::as_str).unwrap_or("."),
        false,
    )?;
    let pattern = args
        .get("pattern")
        .and_then(Value::as_str)
        .unwrap_or("**/*");
    if pattern.len() > 4096 {
        return Err(t!("搜索表达式过长", "The search expression is too long").into());
    }
    let limit = super::number(args, "limit").unwrap_or(100).clamp(1, 500) as usize;
    let context = super::number(args, "context_lines").unwrap_or(0).min(10) as usize;
    let glob_source = if name == "glob_files" {
        pattern
    } else {
        args.get("glob").and_then(Value::as_str).unwrap_or("**/*")
    };
    let globs = globs(glob_source)?;
    // Hidden files and folders are left out, unless the glob names one, as
    // `.github/**/*.yml` or `**/.env*` do.
    let names_hidden = globs.iter().any(|glob| {
        glob.as_str()
            .split('/')
            .any(|part| part.starts_with('.') && part != "." && part != "..")
    });
    let matcher = if name == "search_files" {
        let pattern = string(args, "pattern")?;
        let pattern = if flag(args, "regex") {
            pattern.to_owned()
        } else {
            regex::escape(pattern)
        };
        Some(
            RegexBuilder::new(&pattern)
                .case_insensitive(flag(args, "case_insensitive"))
                .size_limit(2 * MAX_FILE_BYTES)
                .build()
                .map_err(|e| tf!("搜索表达式无效：{e}", "Invalid search expression: {e}"))?,
        )
    } else {
        None
    };
    let search_root = if dir.is_dir(&root) {
        root.clone()
    } else {
        root.parent().unwrap_or(Path::new("")).to_path_buf()
    };
    let everything = flag(args, "include_hidden");
    let ignores = if everything {
        super::ignore::Ignores::default()
    } else {
        super::ignore::Ignores::above(&dir, &root)
    };
    // Listing names is cheap; searching reads each file.
    let walk_limit = if matcher.is_some() { 20_000 } else { 100_000 };
    let mut walk_stopped = false;
    let mut stack: Vec<(PathBuf, usize, super::ignore::Ignores)> = vec![(root, 0, ignores)];
    let mut matches = Vec::new();
    let mut visited = 0;
    let mut bytes = 0;
    let mut skipped = 0;
    let mut long_read = 0;
    let mut gitignored = 0;
    let mut hidden = 0;
    let mut truncated = false;
    let mut left_out = 0;
    'walk: while let Some((path, depth, ignores)) = stack.pop() {
        visited += 1;
        if visited > walk_limit {
            truncated = true;
            walk_stopped = true;
            break;
        }
        // A folder this deep is most likely a link loop's copies: the rest goes on.
        if depth > 64 {
            skipped += 1;
            continue;
        }
        let metadata = match dir.symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        if is_entry_link(&metadata) {
            skipped += 1;
            continue;
        }
        if metadata.is_dir() {
            let ignores = match everything {
                true => ignores,
                false => ignores.within(&dir, &path),
            };
            let mut entries = Vec::new();
            // A folder that cannot be read, as another user's database files, is left
            // out; only the folder searched must be readable.
            let listing = match dir.read_dir(&path) {
                Ok(listing) => listing,
                Err(_) if depth > 0 => {
                    skipped += 1;
                    continue;
                }
                Err(_) => return Err(t!("无法搜索目录", "Cannot search the directory").into()),
            };
            for entry in listing {
                if entries.len() + visited > walk_limit {
                    truncated = true;
                    walk_stopped = true;
                    break;
                }
                let Ok(entry) = entry else {
                    skipped += 1;
                    continue;
                };
                let name = entry.file_name();
                let name = name.to_string_lossy();
                // A repository's own store is never what is looked for.
                if name == ".git" {
                    continue;
                }
                if !everything && ["node_modules", "target"].contains(&name.as_ref()) {
                    left_out += 1;
                    continue;
                }
                if !everything && !names_hidden && name.starts_with('.') {
                    hidden += 1;
                    continue;
                }
                let path = path.join(entry.file_name());
                let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
                if !everything && ignores.ignores(&shown(&path), is_dir) {
                    gitignored += 1;
                    continue;
                }
                // Folders no glob can reach into are not walked, so a narrow glob such as
                // 'src/app/**/*.ts' does not use up the walk on the rest of the tree.
                if is_dir
                    && let Ok(below) = path.strip_prefix(&search_root)
                    && !may_hold(&globs, &shown(below))
                    && !may_hold(&globs, &shown(&path))
                {
                    continue;
                }
                entries.push(path);
            }
            entries.sort();
            stack.extend(
                entries
                    .into_iter()
                    .rev()
                    .map(|p| (p, depth + 1, ignores.clone())),
            );
            continue;
        }
        if !metadata.is_file() {
            continue;
        }
        let relative = shown(&path);
        let options = MatchOptions {
            case_sensitive: true,
            require_literal_separator: true,
            require_literal_leading_dot: false,
        };
        let search_relative = shown(
            path.strip_prefix(&search_root)
                .map_err(|_| t!("搜索路径超出范围", "The search path is out of range"))?,
        );
        let file_name = path.file_name().unwrap_or_default().to_string_lossy();
        // A glob may also spell the path from the workspace root, as 'src/**/*.ts' with
        // path 'src' does.
        if !globs.iter().any(|glob| {
            glob.matches_with(&search_relative, options)
                || glob.matches_with(&relative, options)
                || glob.matches_with(file_name.as_ref(), options)
        }) {
            continue;
        }
        if let Some(matcher) = &matcher {
            // Long files, such as logs, are searched as read_file reads them, up to a
            // total that keeps a folder of data files from taking minutes.
            let long = metadata.len() > MAX_FILE_BYTES as u64;
            if metadata.len() > super::files::MAX_DOCUMENT_BYTES
                || long && long_read + metadata.len() > MAX_LONG_TOTAL
                || long && super::files::starts_binary(&dir, &path)
            {
                skipped += 1;
                continue;
            }
            if long {
                long_read += metadata.len();
            }
            // Text in another encoding, as GBK, is searched as read_file reads it.
            let text = match super::files::read_long_text(&dir, &path) {
                Ok(t) => t,
                Err(_) => {
                    skipped += 1;
                    continue;
                }
            };
            // The lines are kept only for the context around matches.
            let lines: Vec<&str> = if context > 0 {
                text.lines().collect()
            } else {
                Vec::new()
            };
            // One past the matches still wanted, which ends the context of the last.
            let hits: Vec<(usize, &str)> = text
                .lines()
                .enumerate()
                .filter(|(_, line)| matcher.is_match(line))
                .take(limit.saturating_sub(matches.len()) + 1)
                .collect();
            // Lines before this one were already shown with an earlier match.
            let mut shown_until = 0;
            for (k, &(index, text)) in hits.iter().enumerate() {
                let Some(found) = matcher.find(text) else {
                    continue;
                };
                let line = around(text, found.start(), found.end());
                let mut entry = json!({"path":relative,"line":index+1,"text":line});
                let mut size = line.len() + relative.len();
                if context > 0 {
                    let from = index.saturating_sub(context).max(shown_until);
                    let next = hits.get(k + 1).map_or(lines.len(), |&(next, _)| next);
                    let to = (index + 1 + context).min(next);
                    shown_until = to;
                    let near = |range: std::ops::Range<usize>| -> Vec<String> {
                        lines[range]
                            .iter()
                            .map(|line| around(line, 0, 0).into_owned())
                            .collect()
                    };
                    let (before, after) = (near(from..index), near(index + 1..to));
                    size += before
                        .iter()
                        .chain(&after)
                        .map(|l| l.len() + 4)
                        .sum::<usize>();
                    if !before.is_empty() {
                        entry["before"] = json!(before);
                    }
                    if !after.is_empty() {
                        entry["after"] = json!(after);
                    }
                }
                if matches.len() >= limit || bytes + size > MAX_OUTPUT_BYTES {
                    truncated = true;
                    break 'walk;
                }
                bytes += size;
                matches.push(entry);
            }
        } else {
            if matches.len() >= limit || bytes + relative.len() > MAX_OUTPUT_BYTES {
                truncated = true;
                break;
            }
            bytes += relative.len();
            matches.push(json!(relative));
        }
    }
    let found_none = matches.is_empty();
    let mut result = json!({"matches":matches,"truncated":truncated,"skipped_files":skipped});
    // What .gitignore lists may be just what was asked for, such as logs: say it is there.
    let mut notes = Vec::new();
    if gitignored > 0 {
        result["gitignored_entries"] = json!(gitignored);
        notes.push(format!(
            "{gitignored} files or folders listed in the workspace's .gitignore were not looked in; set include_hidden to search them too."
        ));
    }
    if hidden > 0 {
        notes.push(format!(
            "{hidden} hidden files or folders (names starting with '.') were not looked in; name them in the glob, as '**/.eslintrc*' or '.github/**', or set include_hidden."
        ));
    }
    if name == "search_files"
        && args["pattern"]
            .as_str()
            .is_some_and(|pattern| pattern.contains('\n'))
    {
        notes.push(
            "The pattern holds a line break, but files are searched line by line; search for one line of the text."
                .to_owned(),
        );
    }
    if left_out > 0 {
        notes.push(format!(
            "{left_out} folders named node_modules or target were not looked in; set include_hidden to search them too."
        ));
    }
    if skipped > 0 {
        notes.push(format!(
            "{skipped} files or folders could not be searched: links, binary files, files over 50 MiB (or past 256 MiB of files over 1 MiB in one search), or ones that cannot be read."
        ));
    }
    if found_none && !notes.is_empty() {
        result["note"] = json!(notes.join(" "));
    }
    if walk_stopped {
        result["note"] = json!(format!(
            "The search stopped after looking at {walk_limit} files and folders, so files further on were not looked at; give a path inside the workspace, or a glob that starts with folder names, to look in fewer."
        ));
    }
    Ok(result)
}

#[cfg(test)]
pub(crate) fn may_hold_for_tests(glob: &str, folder: &str) -> bool {
    may_hold(&globs(glob).unwrap(), folder)
}

/// Whether files under the folder `folder` (relative, `/`-separated) can match one of
/// `globs`: a glob with no `/` matches file names anywhere, and one with folders
/// reaches only into folders its leading parts match.
fn may_hold(globs: &[Pattern], folder: &str) -> bool {
    let folders: Vec<&str> = folder
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    globs.iter().any(|glob| {
        let parts: Vec<&str> = glob.as_str().split('/').collect();
        if parts.len() == 1 {
            return true;
        }
        for (index, name) in folders.iter().enumerate() {
            let Some(part) = parts.get(index) else {
                return false;
            };
            if part.contains("**") {
                return true;
            }
            // The last part names files, not folders.
            if index + 1 == parts.len() {
                return false;
            }
            if !Pattern::new(part).map_or(true, |part| part.matches(name)) {
                return false;
            }
        }
        true
    })
}

impl Workspace {
    /// The workspace's files, for `@` in the message field: relative, `/`-separated,
    /// shallower ones first, skipping what searches skip; at most `limit`, looking at no
    /// more than 20,000 entries.
    pub(crate) fn files(&self, limit: usize) -> Vec<String> {
        let Ok(dir) = self.dir() else {
            return Vec::new();
        };
        let mut files = Vec::new();
        let mut folders = std::collections::VecDeque::from([(
            PathBuf::from("."),
            super::ignore::Ignores::default(),
        )]);
        let mut visited = 0;
        while let Some((folder, ignores)) = folders.pop_front() {
            let ignores = ignores.within(&dir, &folder);
            let Ok(entries) = dir.read_dir(&folder) else {
                continue;
            };
            let mut entries: Vec<_> = entries
                .flatten()
                .take(20_000_usize.saturating_sub(visited))
                .collect();
            visited += entries.len();
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.starts_with('.') || ["node_modules", "target"].contains(&name.as_ref()) {
                    continue;
                }
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                let path = folder.join(entry.file_name());
                let relative = shown(&path);
                if kind.is_symlink() || ignores.ignores(&relative, kind.is_dir()) {
                    continue;
                }
                if kind.is_dir() {
                    folders.push_back((path, ignores.clone()));
                } else if files.len() < limit {
                    files.push(relative);
                }
            }
            if visited >= 20_000 || files.len() >= limit {
                break;
            }
        }
        files
    }
}

#[cfg(test)]
mod brace_tests {
    #[test]
    fn many_brace_groups_are_spelled_out_no_further_than_kept() {
        let started = std::time::Instant::now();
        let pattern = "{a,b}".repeat(30);
        let spelled = super::alternatives(&pattern);
        assert_eq!(spelled.len(), 64);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(super::alternatives("x.{ts,tsx}"), ["x.ts", "x.tsx"]);
    }
}
