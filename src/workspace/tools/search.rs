use super::{MAX_FILE_BYTES, MAX_OUTPUT_BYTES, flag, string};
use crate::workspace::{Workspace, paths::is_entry_link};
use glob::{MatchOptions, Pattern};
use regex::RegexBuilder;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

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

pub(super) fn execute(workspace: &Workspace, name: &str, args: &Value) -> Result<Value, String> {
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
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(100)
        .clamp(1, 500) as usize;
    let context = args
        .get("context_lines")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(10) as usize;
    let glob_source = if name == "glob_files" {
        pattern
    } else {
        args.get("glob").and_then(Value::as_str).unwrap_or("**/*")
    };
    let glob =
        Pattern::new(glob_source).map_err(|e| tf!("无效的 glob：{e}", "Invalid glob: {e}"))?;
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
    let ignored = if everything {
        super::ignore::Ignored::default()
    } else {
        super::ignore::Ignored::load(&dir)
    };
    let mut stack: Vec<(PathBuf, usize)> = vec![(root, 0)];
    let mut matches = Vec::new();
    let mut visited = 0;
    let mut bytes = 0;
    let mut skipped = 0;
    let mut gitignored = 0;
    let mut truncated = false;
    'walk: while let Some((path, depth)) = stack.pop() {
        visited += 1;
        if visited > 20_000 || depth > 64 {
            truncated = true;
            break;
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
            let mut entries = Vec::new();
            for entry in dir
                .read_dir(&path)
                .map_err(|_| t!("无法搜索目录", "Cannot search the directory"))?
            {
                if entries.len() + visited > 20_000 {
                    truncated = true;
                    break;
                }
                let entry =
                    entry.map_err(|_| t!("无法读取目录项", "Cannot read a directory entry"))?;
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if !everything
                    && (name.starts_with('.')
                        || ["node_modules", "target"].contains(&name.as_ref()))
                {
                    continue;
                }
                let path = path.join(entry.file_name());
                if !everything
                    && ignored.ignores(
                        &shown(&path),
                        entry.file_type().is_ok_and(|kind| kind.is_dir()),
                    )
                {
                    gitignored += 1;
                    continue;
                }
                entries.push(path);
            }
            entries.sort();
            stack.extend(entries.into_iter().rev().map(|p| (p, depth + 1)));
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
        if !glob.matches_with(&search_relative, options)
            && !glob.matches_with(
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .as_ref(),
                options,
            )
        {
            continue;
        }
        if let Some(matcher) = &matcher {
            if metadata.len() > MAX_FILE_BYTES as u64 {
                skipped += 1;
                continue;
            }
            let text = match super::files::read_text(&dir, &path) {
                Ok(t) => t,
                Err(_) => {
                    skipped += 1;
                    continue;
                }
            };
            let lines: Vec<&str> = text.lines().collect();
            let hits: Vec<usize> = (0..lines.len())
                .filter(|&index| matcher.is_match(lines[index]))
                .collect();
            // Lines before this one were already shown with an earlier match.
            let mut shown_until = 0;
            for (k, &index) in hits.iter().enumerate() {
                let Some(found) = matcher.find(lines[index]) else {
                    continue;
                };
                let line = around(lines[index], found.start(), found.end());
                let mut entry = json!({"path":relative,"line":index+1,"text":line});
                let mut size = line.len() + relative.len();
                if context > 0 {
                    let from = index.saturating_sub(context).max(shown_until);
                    let next = hits.get(k + 1).copied().unwrap_or(lines.len());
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
    if gitignored > 0 {
        result["gitignored_entries"] = json!(gitignored);
        if found_none {
            result["note"] = json!(format!(
                "{gitignored} files or folders listed in the workspace's .gitignore were not looked in; give one as path, or set include_hidden, to search them."
            ));
        }
    }
    Ok(result)
}

impl Workspace {
    /// The workspace's files, for `@` in the message field: relative, `/`-separated,
    /// shallower ones first, skipping what searches skip; at most `limit`, looking at no
    /// more than 20,000 entries.
    pub(crate) fn files(&self, limit: usize) -> Vec<String> {
        let Ok(dir) = self.dir() else {
            return Vec::new();
        };
        let ignored = super::ignore::Ignored::load(&dir);
        let mut files = Vec::new();
        let mut folders = std::collections::VecDeque::from([PathBuf::from(".")]);
        let mut visited = 0;
        while let Some(folder) = folders.pop_front() {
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
                if kind.is_symlink() || ignored.ignores(&relative, kind.is_dir()) {
                    continue;
                }
                if kind.is_dir() {
                    folders.push_back(path);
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
