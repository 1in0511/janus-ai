mod globs;
mod walk;

use super::{MAX_FILE_BYTES, Stop, flag, ignore::Ignores, page::Page, string};
use crate::workspace::{Workspace, paths::is_entry_link};
use cap_std::fs::Dir;
use globs::Globs;
use janus::core::Lock;
use regex::{Regex, RegexBuilder};
use serde_json::{Value, json};
use std::{
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use walk::{DEPENDENCIES, Skipped, Until, Visit, Walk, Walked};

/// How long a search looks before it answers with what it has found.
const TIME: Duration = Duration::from_secs(10);
/// Files longer than this are read one at a time, whatever the number of threads: read
/// and decoded one takes several times its size of memory.
const ALONE_BYTES: u64 = 8 << 20;
/// Text is looked through in pieces of about this many bytes, so that a search ends in the
/// middle of a long file when it is stopped.
const PIECE_BYTES: usize = 1 << 20;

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

/// A line that a pattern is found in, or several where the match spans them, and the
/// match in it, as bytes of the text.
struct Hit {
    lines: Range<usize>,
    found: Range<usize>,
}

/// A pattern as it is looked for.
#[derive(Clone)]
struct Matcher {
    regex: Regex,
    /// Whether a match may span lines.
    spans: bool,
}

impl Matcher {
    /// Hands `hit` each line the pattern is found in, once, until it returns false.
    /// Returns false when the time was up before the end of the text.
    fn each(&self, text: &str, until: &Until, mut hit: impl FnMut(Hit) -> bool) -> bool {
        let line_start = |at: usize| text[..at].rfind('\n').map_or(0, |at| at + 1);
        let line_end = |at: usize| text[at..].find('\n').map_or(text.len(), |more| at + more);
        let mut at = 0;
        if self.spans {
            while let Some(found) = self.regex.find_at(text, at) {
                let start = line_start(found.start());
                if start == text.len() {
                    break;
                }
                let end = match found.as_str().ends_with('\n') {
                    true => found.end() - 1,
                    false => line_end(found.end()),
                };
                let lines = Hit {
                    lines: start..end,
                    found: found.range(),
                };
                if !hit(lines) || end == text.len() {
                    break;
                }
                if until.passed() {
                    return false;
                }
                at = end + 1;
            }
            return true;
        }
        // Whole pieces are searched at once, which is many times faster than line by
        // line. A match found so may run over the end of its line, though: from there on
        // the lines of the piece are looked at one by one.
        while at < text.len() {
            let piece = match text.as_bytes().get(at + PIECE_BYTES..) {
                Some(rest) => {
                    let line = rest.iter().position(|byte| *byte == b'\n');
                    &text[..line.map_or(text.len(), |line| at + PIECE_BYTES + line + 1)]
                }
                None => text,
            };
            let mut one_by_one = false;
            while at < piece.len() {
                if until.passed() {
                    return false;
                }
                let mut start = at;
                if !one_by_one {
                    let Some(found) = self.regex.find_at(piece, at) else {
                        break;
                    };
                    start = line_start(found.start());
                    one_by_one = found.end() > line_end(start);
                }
                if start == piece.len() {
                    break;
                }
                let end = line_end(start);
                let line = text[start..end].trim_end_matches('\r');
                if let Some(found) = self.regex.find(line)
                    && !hit(Hit {
                        lines: start..start + line.len(),
                        found: start + found.start()..start + found.end(),
                    })
                {
                    return true;
                }
                at = end + 1;
            }
            at = piece.len();
        }
        true
    }

    /// In how many lines the pattern is found; `None` when the time was up first.
    fn count(&self, text: &str, until: &Until) -> Option<usize> {
        let mut count = 0;
        self.each(text, until, |_| {
            count += 1;
            true
        })
        .then_some(count)
    }

    /// The text of a file as the pattern is looked for in it. Text in another encoding,
    /// as GBK, is searched as read_file reads it.
    fn read(&self, dir: &Dir, path: &Path) -> Result<String, String> {
        let text = super::files::read_long_text(dir, path)?;
        // Where a match may span lines, `\n` stands for the end of a line in any file.
        Ok(match self.spans && text.contains("\r\n") {
            true => text.replace("\r\n", "\n"),
            false => text,
        })
    }
}

/// The ways a pattern is read.
struct Readings {
    /// As a regular expression, which it is unless it cannot be one.
    expression: Option<Matcher>,
    /// As the text it is, where that is something else.
    plain: Option<Matcher>,
    /// Why it is not read as an expression, for the model.
    why: Option<String>,
    /// It has an empty group, `()`, which is nothing in an expression and a call in
    /// code: where the text is found as it stands, that is what was meant.
    call: bool,
}

impl Readings {
    fn of(args: &Value) -> Result<Self, String> {
        let pattern = string(args, "pattern")?;
        if pattern.is_empty() {
            return Err(t!("搜索内容不能为空", "The search pattern is empty").into());
        }
        if pattern.len() > 4096 {
            return Err(t!("搜索表达式过长", "The search expression is too long").into());
        }
        let multiline = flag(args, "multiline");
        // A pattern with a line break in it is only found across lines.
        let spans = multiline || breaks_a_line(pattern);
        let matcher = |expression: &str| {
            RegexBuilder::new(expression)
                .case_insensitive(flag(args, "case_insensitive"))
                .multi_line(true)
                .crlf(!spans)
                .dot_matches_new_line(multiline)
                .size_limit(10 * MAX_FILE_BYTES)
                .build()
                .map(|regex| Matcher { regex, spans })
        };
        let plain = matcher(&regex::escape(pattern))
            .map_err(|e| tf!("搜索表达式无效：{e}", "Invalid search expression: {e}"))?;
        let mut readings = Self {
            expression: None,
            plain: Some(plain),
            why: None,
            call: pattern.contains("()"),
        };
        if args.get("regex").and_then(super::boolean) == Some(false) {
            return Ok(readings);
        }
        match matcher(pattern) {
            Ok(expression) if !finds_nothing_everywhere(&expression.regex) => {
                readings.expression = Some(expression);
                if regex::escape(pattern) == pattern {
                    readings.plain = None;
                }
            }
            Ok(_) => {
                readings.why = Some("As a regular expression the pattern is found in every line, because a part of it can be empty; it was searched as plain text.".into());
            }
            Err(error) => {
                let error = error.to_string();
                let error = error.lines().last().unwrap_or_default();
                readings.why = Some(format!(
                    "The pattern is not a valid regular expression ({}); it was searched as plain text.",
                    error.trim_start_matches("error: ")
                ));
            }
        }
        Ok(readings)
    }
}

/// Whether a pattern holds a line break: one as it is, or `\n` as an expression has it.
fn breaks_a_line(pattern: &str) -> bool {
    let mut characters = pattern.chars();
    while let Some(character) = characters.next() {
        if character == '\n' || character == '\\' && characters.next() == Some('n') {
            return true;
        }
    }
    false
}

/// Whether an expression matches where there is nothing of what it asks for, as `a || b`
/// and `x*` do, and so every line there is.
fn finds_nothing_everywhere(regex: &Regex) -> bool {
    regex.find("\u{1}").is_some_and(|found| found.is_empty())
}

pub(super) fn execute(
    workspace: &Workspace,
    name: &str,
    args: &Value,
    stop: &Stop,
) -> Result<Value, String> {
    let until = Until {
        stop,
        time: Instant::now() + TIME,
    };
    search(workspace, name, args, &until, Ignores::of_user())
}

/// Searches until `until`, leaving out what `rules` and those of the workspace do.
fn search(
    workspace: &Workspace,
    name: &str,
    args: &Value,
    until: &Until,
    rules: Ignores,
) -> Result<Value, String> {
    let dir = workspace.dir()?;
    let path = args.get("path").and_then(Value::as_str).unwrap_or(".");
    let root = workspace.locate(&dir, path, false)?;
    if dir.is_dir(&root) && dir.read_dir(&root).is_err() {
        return Err(t!("无法搜索目录", "Cannot search the directory").into());
    }
    let limit = super::number(args, "limit").unwrap_or(100).clamp(1, 500) as usize;
    let offset = super::number(args, "offset").unwrap_or(0) as usize;
    let contents = name == "search_files";
    let glob = if contents { "glob" } else { "pattern" };
    let glob = args.get(glob).and_then(Value::as_str);
    let globs = glob.map_or(Ok(Globs::default()), |glob| Globs::parse(workspace, glob))?;
    let everything = flag(args, "include_hidden");
    let walk = Walk {
        dir: &dir,
        root: match root.as_path() {
            all if all == Path::new(".") => Path::new(""),
            root => root,
        },
        globs: &globs,
        everything,
        ignores: match everything {
            true => Ignores::default(),
            false => rules.above(&dir, &root),
        },
        until,
    };
    let mut page = Page::of(limit);
    let (mut result, notes, total, skipped, left) = if contents {
        let found = Found::look(&walk, args)?;
        let total = found.fill(&walk, args, offset, &mut page)?;
        let mut notes: Vec<String> = found.reading.into_iter().collect();
        if let Some(glob) = glob.filter(|_| found.searched == 0 && found.walked.left.is_none()) {
            notes.push(format!(
                "No file that could be searched matches the glob {glob}."
            ));
        }
        let result = json!({
            "total_matches": found.walked.found.iter().map(|(_, count)| count).sum::<usize>(),
            "total_files": found.walked.found.len(),
        });
        (
            result,
            notes,
            total,
            found.walked.skipped,
            found.walked.left,
        )
    } else {
        let walked = walk.run(|| |_: &Path, _, _: &mut Skipped| Visit::Found(()));
        for (path, ()) in walked.found.iter().skip(offset) {
            if !page.add(json!(shown(path))) {
                break;
            }
        }
        let total = walked.found.len();
        (
            json!({"total": total}),
            Vec::new(),
            total,
            walked.skipped,
            walked.left,
        )
    };
    until.stop.check()?;
    let mut notes = notes;
    let next = offset + page.entries.len();
    if next < total {
        result["next_offset"] = json!(next);
    } else if page.entries.is_empty() && total > 0 {
        notes.push(format!(
            "offset {offset} is past the last of the {total} results."
        ));
    }
    if let Some((count, first)) = &left {
        let first = if first.is_empty() { "." } else { first };
        notes.push(format!(
            "The search ended when its {} seconds were up, so the results are not all there are: {count} files or folders were not looked at, the first of them {first}. Give a path or a narrower glob to look in fewer.",
            TIME.as_secs()
        ));
    }
    let passed_over = skipped.links + skipped.unreadable + skipped.binary + skipped.large;
    result["truncated"] = json!(next < total || left.is_some());
    result["matches"] = json!(page.entries);
    result["skipped_files"] = json!(passed_over);
    if skipped.ignored > 0 {
        result["gitignored_entries"] = json!(skipped.ignored);
    }
    notes.extend(left_out(&skipped));
    if !notes.is_empty() {
        result["note"] = json!(notes.join(" "));
    }
    Ok(result)
}

/// What a search passed over, in a sentence each for what include_hidden brings back and
/// for what it does not. Files that are left out may be just the ones asked for.
fn left_out(skipped: &Skipped) -> Vec<String> {
    let listed = |counts: &[(usize, &str)]| {
        let counts: Vec<_> = counts
            .iter()
            .filter(|(count, _)| *count > 0)
            .map(|(count, what)| format!("{count} {what}"))
            .collect();
        (!counts.is_empty()).then(|| counts.join(", "))
    };
    let unlooked = listed(&[
        (skipped.hidden, "hidden"),
        (skipped.ignored, "ignored by Git (.gitignore)"),
        (
            skipped.dependencies,
            "dependency folders (node_modules, target)",
        ),
    ]);
    let unread = listed(&[
        (skipped.binary, "binary"),
        (skipped.links, "links"),
        (skipped.large, "over 50 MiB"),
        (skipped.unreadable, "unreadable"),
    ]);
    [
        unlooked.map(|what| format!("Not looked in: {what}; include_hidden brings them in.")),
        unread.map(|what| format!("Skipped: {what}.")),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The files a pattern is found in.
struct Found {
    /// Each with the number of lines the pattern is found in.
    walked: Walked<usize>,
    /// As it was found.
    matcher: Matcher,
    /// What the model is told of how the pattern was read, where that was not as a
    /// regular expression.
    reading: Option<String>,
    /// How many files were searched.
    searched: usize,
}

impl Found {
    /// Looks for the pattern in every file of the walk, both ways it can be read at once,
    /// and keeps the reading that finds something.
    fn look(walk: &Walk, args: &Value) -> Result<Self, String> {
        let readings = Readings::of(args)?;
        // Once the expression is found anywhere, the plain text need not be looked for.
        let settled = AtomicBool::new(false);
        let searched = AtomicUsize::new(0);
        let alone = Mutex::new(());
        let walked = walk.run(|| {
            // Copies share no working memory, which threads would wait for each other over.
            let (expression, plain) = (readings.expression.clone(), readings.plain.clone());
            let (settled, alone, searched) = (&settled, &alone, &searched);
            let call = readings.call;
            move |path: &Path, late: bool, skipped: &mut Skipped| {
                let Ok(metadata) = walk.dir.symlink_metadata(path) else {
                    skipped.unreadable += 1;
                    return Visit::Nothing;
                };
                if is_entry_link(&metadata) {
                    skipped.links += 1;
                    return Visit::Nothing;
                }
                if !metadata.is_file() {
                    return Visit::Nothing;
                }
                if metadata.len() > super::files::MAX_DOCUMENT_BYTES {
                    skipped.large += 1;
                    return Visit::Nothing;
                }
                // Logs and data come last, so that they do not take the time the
                // project's own files need.
                if !late && metadata.len() > MAX_FILE_BYTES as u64 {
                    return Visit::Later;
                }
                let _alone = (metadata.len() > ALONE_BYTES).then(|| alone.locked());
                let Some(either) = expression.as_ref().or(plain.as_ref()) else {
                    return Visit::Nothing;
                };
                let Ok(text) = either.read(walk.dir, path) else {
                    match super::files::starts_binary(walk.dir, path) {
                        true => skipped.binary += 1,
                        false => skipped.unreadable += 1,
                    }
                    return Visit::Nothing;
                };
                searched.fetch_add(1, Ordering::Relaxed);
                let mut counts = (0, 0);
                if let Some(expression) = &expression {
                    match expression.count(&text, walk.until) {
                        Some(count) => counts.0 = count,
                        None => return Visit::Unfinished,
                    }
                    if counts.0 > 0 {
                        settled.store(true, Ordering::Relaxed);
                    }
                }
                if let Some(plain) = &plain
                    && (call || !settled.load(Ordering::Relaxed))
                {
                    match plain.count(&text, walk.until) {
                        Some(count) => counts.1 = count,
                        None => return Visit::Unfinished,
                    }
                }
                match counts {
                    (0, 0) => Visit::Nothing,
                    counts => Visit::Found(counts),
                }
            }
        });
        let found = |which: fn(&(usize, usize)) -> usize| {
            walked.found.iter().any(|(_, counts)| which(counts) > 0)
        };
        let as_expression = found(|counts| counts.0);
        let as_plain = found(|counts| counts.1) && (readings.call || !as_expression);
        let reading = readings.why.or_else(|| {
            let why = match as_expression {
                true => "'()' is nothing in a regular expression",
                false => "As a regular expression the pattern finds nothing",
            };
            (as_plain && readings.expression.is_some())
                .then(|| format!("{why}, so these are the lines that hold it as plain text."))
        });
        let matcher = match as_plain {
            true => readings.plain.or(readings.expression),
            false => readings.expression.or(readings.plain),
        };
        let count = |counts: (usize, usize)| if as_plain { counts.1 } else { counts.0 };
        Ok(Self {
            walked: Walked {
                found: walked
                    .found
                    .into_iter()
                    .map(|(path, counts)| (path, count(counts)))
                    .filter(|(_, count)| *count > 0)
                    .collect(),
                skipped: walked.skipped,
                left: walked.left,
            },
            matcher: matcher.ok_or(t!("搜索表达式无效", "Invalid search expression"))?,
            reading,
            searched: searched.into_inner(),
        })
    }

    /// Fills `page` with what `output` asks for, from the entry numbered `offset` on, and
    /// says how many there are of them in all.
    fn fill(
        &self,
        walk: &Walk,
        args: &Value,
        offset: usize,
        page: &mut Page,
    ) -> Result<usize, String> {
        let found = &self.walked.found;
        match args["output"].as_str().unwrap_or("lines") {
            "files" => {
                for (path, _) in found.iter().skip(offset) {
                    if !page.add(json!(shown(path))) {
                        break;
                    }
                }
                Ok(found.len())
            }
            "count" => {
                for (path, count) in found.iter().skip(offset) {
                    if !page.add(json!({"path":shown(path),"count":count})) {
                        break;
                    }
                }
                Ok(found.len())
            }
            "lines" => {
                let context = super::number(args, "context_lines").unwrap_or(0).min(10) as usize;
                // Only the files on the page are read again, for the lines themselves,
                // also when the search used up its time.
                let until = Until {
                    time: Instant::now() + TIME,
                    ..*walk.until
                };
                let mut before = 0;
                for (path, count) in found {
                    let skip = offset.saturating_sub(before);
                    before += count;
                    if skip < *count
                        && let Ok(text) = self.matcher.read(walk.dir, path)
                        && !self.lines(&shown(path), &text, context, skip, &until, page)
                    {
                        break;
                    }
                }
                Ok(found.iter().map(|(_, count)| count).sum())
            }
            other => Err(tf!(
                "output 只能是 lines、files 或 count，不能是 {other}",
                "output is lines, files or count, not {other}"
            )),
        }
    }

    /// Adds to `page` the matches in the text of the file at `path`, from the one numbered
    /// `skip` on; whether they all fit.
    fn lines(
        &self,
        path: &str,
        text: &str,
        context: usize,
        skip: usize,
        until: &Until,
        page: &mut Page,
    ) -> bool {
        // Also the match before the first wanted, whose lines after it are not shown
        // twice, and the one past the last, which ends the lines after that.
        let mut hits = Vec::new();
        let (mut seen, wanted) = (0, skip + page.room() + 1);
        self.matcher.each(text, until, |hit| {
            seen += 1;
            if seen >= skip {
                hits.push(hit);
            }
            seen < wanted
        });
        let (mut line, mut counted) = (0, 0);
        let numbered: Vec<(usize, usize)> = hits
            .iter()
            .map(|hit| {
                let breaks = |range: Range<usize>| text[range].matches('\n').count();
                line += breaks(counted..hit.lines.start);
                counted = hit.lines.start;
                (line, line + breaks(hit.lines.clone()))
            })
            .collect();
        // The lines are kept only for the context around matches.
        let lines: Vec<&str> = match context {
            0 => Vec::new(),
            _ => text.lines().collect(),
        };
        let near = |range: Range<usize>| -> Vec<String> {
            lines[range]
                .iter()
                .map(|line| around(line, 0, 0).into_owned())
                .collect()
        };
        // Lines before this one were already shown with an earlier match.
        let mut shown_until = 0;
        for (index, (hit, &(first, last))) in hits.iter().zip(&numbered).enumerate() {
            let next = numbered.get(index + 1).map_or(lines.len(), |next| next.0);
            let to = (last + 1 + context).min(next);
            if skip == 0 || index > 0 {
                let start = hit.lines.start;
                let text = around(
                    &text[hit.lines.clone()],
                    hit.found.start - start,
                    hit.found.end - start,
                );
                let mut entry = json!({"path":path,"line":first+1,"text":text});
                // A long match is cut, so its text does not tell where it ends.
                if last > first {
                    entry["end_line"] = json!(last + 1);
                }
                if context > 0 {
                    let before = near(first.saturating_sub(context).max(shown_until)..first);
                    let after = near(last + 1..to);
                    if !before.is_empty() {
                        entry["before"] = json!(before);
                    }
                    if !after.is_empty() {
                        entry["after"] = json!(after);
                    }
                }
                if !page.add(entry) {
                    return false;
                }
            }
            shown_until = to;
        }
        true
    }
}

#[cfg(test)]
pub(crate) fn may_hold_for_tests(glob: &str, folder: &str) -> bool {
    let workspace = Workspace {
        root: "/".into(),
        network: Default::default(),
        guest: None,
        snapshots: None,
        outputs: None,
        seen: Default::default(),
    };
    Globs::parse(&workspace, glob).unwrap().reach_into(folder)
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
        let mut folders =
            std::collections::VecDeque::from([(PathBuf::from("."), Ignores::of_user())]);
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
                if name.starts_with('.') || DEPENDENCIES.contains(&name.as_ref()) {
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
mod tests;
