//! Patches written as text, as models trained on other agents write them: Codex's
//! `*** Begin Patch` format and unified diffs, read into what each does to every file.

const BEGIN: &str = "*** Begin Patch";
const END: &str = "*** End Patch";
const ADD: &str = "*** Add File:";
const DELETE: &str = "*** Delete File:";
const UPDATE: &str = "*** Update File:";
const MOVE_TO: &str = "*** Move to:";
const END_OF_FILE: &str = "*** End of File";

/// How many places a patch may change: each is looked for in the whole file.
const MAX_PLACES: usize = 256;

/// What a patch does to one file.
#[derive(Debug, PartialEq)]
pub(super) enum Section<'a> {
    Add {
        path: &'a str,
        text: String,
    },
    Delete {
        path: &'a str,
    },
    Update {
        path: &'a str,
        to: Option<&'a str>,
        hunks: Vec<Hunk<'a>>,
    },
}

/// One place in a file that a patch changes.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Hunk<'a> {
    /// Lines somewhere before it in the file, as the class and the function it is in,
    /// written after `@@`.
    pub anchors: Vec<&'a str>,
    pub lines: Vec<Line<'a>>,
    /// Whether its last line is said to be the file's last.
    pub at_end: bool,
    /// The line it starts at in the file as it was, and how many it takes there, as a
    /// unified diff counts them.
    pub counted: Option<(usize, usize)>,
}

#[derive(Debug, PartialEq)]
pub(super) struct Line<'a> {
    pub side: Side,
    pub text: &'a str,
    /// Whether it is said to end the file without a line break.
    pub unterminated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Side {
    Old,
    New,
    Both,
}

impl Line<'_> {
    pub(super) fn on(&self, side: Side) -> bool {
        self.side == side || self.side == Side::Both
    }
}

/// Whether a text is a patch in one of the formats taken.
pub(crate) fn looks_like(text: &str) -> bool {
    let text = unwrapped(text);
    [BEGIN, ADD, DELETE, UPDATE, "diff --git "]
        .iter()
        .any(|start| text.starts_with(start))
        || (text.starts_with("--- ") && text.contains("\n+++ "))
}

/// The patch in a shell command that does nothing but hand one to Codex's `apply_patch`
/// program; none in any other command.
pub(crate) fn in_command(command: &str) -> Option<&str> {
    let rest = command.trim().strip_prefix("apply_patch")?;
    let patch = unwrapped(rest);
    let (_, mark) = rest.lines().next()?.split_once("<<")?;
    let whole = patch.len() < rest.trim().len() && command.trim().ends_with(here_mark(mark));
    (whole && patch.starts_with(BEGIN) && patch.trim_end().ends_with(END)).then_some(patch)
}

/// The word that ends a here-document, by what follows `<<`.
fn here_mark(after: &str) -> &str {
    after
        .trim()
        .trim_start_matches('-')
        .trim_matches(['\'', '"'])
}

/// A patch without what may stand around it: a code fence, or the command and the
/// here-document it is given to a shell in.
fn unwrapped(text: &str) -> &str {
    let mut text = text.trim();
    while let Some((first, rest)) = text.split_once('\n') {
        let first = first.trim();
        let end = match first.split_once("<<") {
            _ if first.starts_with("```") => "```",
            Some((command, mark)) if matches!(command.trim(), "" | "apply_patch") => {
                here_mark(mark)
            }
            _ => break,
        };
        let rest = rest.trim();
        text = rest.strip_suffix(end).map_or(rest, str::trim_end);
    }
    text
}

/// What a patch does, file by file, in its order.
pub(super) fn parse(text: &str) -> Result<Vec<Section<'_>>, String> {
    let mut lines: Vec<&str> = unwrapped(text).lines().collect();
    // Its end, also written with a space before it, which would make it a line of context.
    while lines
        .last()
        .is_some_and(|line| line.trim().is_empty() || line.trim() == END)
    {
        lines.pop();
    }
    let marked = lines
        .iter()
        .map(|line| line.trim())
        .find(|line| !line.is_empty() && *line != BEGIN)
        .is_some_and(|line| line.starts_with("*** "));
    let sections = match marked {
        true => codex(&lines)?,
        false => unified(&lines)?,
    };
    let places = sections.iter().map(|section| match section {
        Section::Update { hunks, .. } => hunks.len().max(1),
        _ => 1,
    });
    if sections.is_empty() {
        return Err(tf!(
            "补丁里没有要做的改动。它应该是 {BEGIN} 格式，或 unified diff",
            "The patch holds no changes to make. It takes the {BEGIN} format or a unified diff"
        ));
    }
    if places.sum::<usize>() > MAX_PLACES {
        return Err(tf!(
            "一个补丁最多改 {MAX_PLACES} 处，请拆成几个",
            "A patch changes at most {MAX_PLACES} places; split it into several"
        ));
    }
    Ok(sections)
}

/// Codex's format: a heading for each file, and its lines below it.
fn codex<'a>(lines: &[&'a str]) -> Result<Vec<Section<'a>>, String> {
    let mut sections = Vec::new();
    let mut at = 0;
    while let Some(line) = lines.get(at) {
        let heading = line.trim();
        at += 1;
        // Newer versions may name where the files are, which is always here.
        if heading.is_empty()
            || [BEGIN, END, END_OF_FILE].contains(&heading)
            || heading.starts_with("*** Environment ID:")
        {
            continue;
        }
        let named = |mark: &str| {
            let name = heading.strip_prefix(mark)?.trim();
            (!name.is_empty()).then_some(name)
        };
        if let Some(path) = named(ADD) {
            let mut text = String::new();
            // Empty lines of the file may have lost their `+`; those after its last
            // line are none of it.
            let mut blank = 0;
            while let Some(line) = lines.get(at) {
                if let Some(added) = line.strip_prefix('+') {
                    text.push_str(&"\n".repeat(std::mem::take(&mut blank)));
                    text.push_str(added);
                    text.push('\n');
                } else if line.trim().is_empty() {
                    blank += 1;
                } else {
                    break;
                }
                at += 1;
            }
            sections.push(Section::Add { path, text });
        } else if let Some(path) = named(DELETE) {
            sections.push(Section::Delete { path });
        } else if let Some(path) = named(UPDATE) {
            let mut to = None;
            let mut hunks = Hunks::default();
            while let Some(line) = lines.get(at) {
                if let Some(name) = line.strip_prefix(MOVE_TO) {
                    to = Some(name.trim()).filter(|name| !name.is_empty());
                } else if line.trim_end() == END_OF_FILE {
                    hunks.end_of_file();
                } else if line.starts_with("*** ") {
                    break;
                } else {
                    hunks.line(line);
                }
                at += 1;
            }
            let hunks = hunks.all();
            if hunks.is_empty() && to.is_none() {
                return Err(changes_nothing(path));
            }
            sections.push(Section::Update { path, to, hunks });
        } else {
            let added = matches!(sections.last(), Some(Section::Add { .. }));
            let read: String = line.chars().take(80).collect();
            return Err(tf!(
                "补丁第 {at} 行是“{read}”，这里应该是一个文件的标题：{ADD} <路径>、{DELETE} <路径> 或 {UPDATE} <路径>{}",
                "Line {at} of the patch reads \"{read}\", where a file's heading belongs: {ADD} <path>, {DELETE} <path> or {UPDATE} <path>{}",
                match added {
                    true => t!(
                        "；新文件的每一行都以 + 开头",
                        "; each line of a file to add starts with +"
                    ),
                    false => "",
                }
            ));
        }
    }
    Ok(sections)
}

fn changes_nothing(path: &str) -> String {
    tf!(
        "补丁对 {path} 没有任何改动",
        "The patch changes nothing in {path}"
    )
}

/// One file of a unified diff, as its headers tell.
#[derive(Default)]
struct File<'a> {
    /// Its names before and after; one is missing where the file is new or deleted.
    from: Option<&'a str>,
    to: Option<&'a str>,
    created: bool,
    deleted: bool,
    /// Whether two names mean that the file is moved, as they do in git's diffs.
    git: bool,
    /// Whether its `---` and `+++` lines were read.
    named: bool,
    hunks: Hunks<'a>,
}

fn unified<'a>(lines: &[&'a str]) -> Result<Vec<Section<'a>>, String> {
    let mut sections = Vec::new();
    let mut file = File::default();
    let mut at = 0;
    while let Some(&line) = lines.get(at) {
        at += 1;
        if let Some(names) = line.strip_prefix("diff --git ") {
            sections.extend(std::mem::take(&mut file).section()?);
            let name = git_name(names);
            (file.from, file.to) = (name, name);
            continue;
        }
        // The lines of a hunk may read as anything; only the next file's header, or a
        // hunk, ends them.
        if !file.hunks.begun() {
            if let Some(name) = line.strip_prefix("rename from ") {
                (file.from, file.git) = (Some(name.trim()), true);
                continue;
            }
            if let Some(name) = line.strip_prefix("rename to ") {
                (file.to, file.git) = (Some(name.trim()), true);
                continue;
            }
            if let Some(name) = line.strip_prefix("copy from ") {
                return Err(tf!(
                    "补丁复制了 {name}，这里做不到：请用 copy_file 复制，其余改动仍用 apply_patch",
                    "The patch copies {name}, which cannot be done here: copy it with copy_file, and make the other changes with apply_patch"
                ));
            }
            if line.starts_with("GIT binary patch") || line.starts_with("Binary files ") {
                return Err(tf!(
                    "补丁里 {} 的改动是二进制的，不能这样应用",
                    "The patch changes {} as binary data, which cannot be applied this way",
                    file.to.or(file.from).unwrap_or_default()
                ));
            }
            file.created |= line.starts_with("new file mode");
            file.deleted |= line.starts_with("deleted file mode");
        }
        // A header pair. Lines of a hunk that take out `-- …` and add `++ …` read the
        // same, but no hunk starts after them.
        if let Some(from) = line.strip_prefix("--- ")
            && let Some(to) = lines.get(at).and_then(|next| next.strip_prefix("+++ "))
            && (!file.hunks.begun() || lines.get(at + 1).is_some_and(|next| next.starts_with("@@")))
        {
            at += 1;
            if file.named || file.hunks.begun() {
                sections.extend(std::mem::take(&mut file).section()?);
            }
            let (from, to) = (file_name(from), file_name(to));
            // git's `a/` and `b/`, taken off only where both names have theirs: a
            // plain diff's `b/` may be a folder.
            let git = from.is_none_or(|name| name.starts_with("a/"))
                && to.is_none_or(|name| name.starts_with("b/"));
            let bare = |name: &'a str| if git { &name[2..] } else { name };
            (file.from, file.to) = (from.map(bare), to.map(bare));
            file.created |= from.is_none();
            file.deleted |= to.is_none();
            file.git |= git;
            file.named = true;
        } else if line.starts_with("@@") || file.named || file.hunks.begun() {
            file.hunks.line(line);
        }
    }
    sections.extend(file.section()?);
    Ok(sections)
}

impl<'a> File<'a> {
    /// What the diff does to it; none for what is before the first file.
    fn section(self) -> Result<Option<Section<'a>>, String> {
        let hunks = self.hunks.all();
        let (from, to) = match (self.from, self.to) {
            (Some(from), Some(to)) => (from, to),
            (Some(name), None) | (None, Some(name)) => (name, name),
            (None, None) if hunks.is_empty() => return Ok(None),
            (None, None) => {
                return Err(t!(
                    "补丁没有说明要改哪个文件",
                    "The patch does not say which file it changes"
                )
                .into());
            }
        };
        if self.deleted {
            return Ok(Some(Section::Delete { path: from }));
        }
        if self.created {
            let mut text = String::new();
            for line in hunks.iter().flat_map(|hunk| &hunk.lines) {
                if line.on(Side::New) {
                    text.push_str(line.text);
                    if !line.unterminated {
                        text.push('\n');
                    }
                }
            }
            return Ok(Some(Section::Add { path: to, text }));
        }
        let to = (from != to).then_some(to);
        if let Some(to) = to
            && !self.git
        {
            return Err(tf!(
                "补丁的 --- 和 +++ 两行写了不同的文件：{from} 和 {to}。只改内容时两行写同一个路径；要改名请加上 rename from 和 rename to",
                "The --- and +++ lines of the patch name two files, {from} and {to}. Give the same path in both to change a file; add rename from and rename to lines to move it"
            ));
        }
        if hunks.is_empty() && to.is_none() {
            return Err(changes_nothing(from));
        }
        Ok(Some(Section::Update {
            path: from,
            to,
            hunks,
        }))
    }
}

/// The name in `a/name b/name`, for a file that has no other header with it, as an empty
/// one.
fn git_name(names: &str) -> Option<&str> {
    let (from, to) = names.split_at_checked(names.len() / 2)?;
    let (from, to) = (from.strip_prefix("a/")?, to.strip_prefix(" b/")?);
    (from == to).then_some(from)
}

/// A unified diff's file name, or none for `/dev/null`.
fn file_name(header: &str) -> Option<&str> {
    // A date may follow the name after a tab.
    let name = header.split('\t').next().unwrap_or(header).trim();
    (name != "/dev/null").then_some(name)
}

/// The hunks of a file as their lines are read.
#[derive(Default)]
struct Hunks<'a> {
    done: Vec<Hunk<'a>>,
    open: Option<Hunk<'a>>,
    /// How many of the open one's last lines were empty, without the space a line of
    /// context starts with: they may as well be the blank lines after it, or between
    /// files.
    blank: usize,
}

impl<'a> Hunks<'a> {
    fn begun(&self) -> bool {
        self.open.is_some() || !self.done.is_empty()
    }

    fn line(&mut self, line: &'a str) {
        if let Some(heading) = line.strip_prefix("@@") {
            // One heading after another, with no lines between them, all lead to the
            // same place.
            if self
                .open
                .as_ref()
                .is_some_and(|hunk| !hunk.lines.is_empty())
            {
                self.close();
            }
            let hunk = self.open.get_or_insert_default();
            let (counted, anchor) = match counted(heading) {
                Some((counted, anchor)) => (Some(counted), anchor),
                None => {
                    let anchor = heading.strip_prefix(' ').unwrap_or(heading).trim_end();
                    (None, anchor.strip_suffix("@@").unwrap_or(anchor))
                }
            };
            hunk.counted = counted.or(hunk.counted);
            if !anchor.trim().is_empty() {
                hunk.anchors.push(anchor);
            }
            return;
        }
        let (side, text) = match line.as_bytes().first() {
            Some(b'+') => (Side::New, &line[1..]),
            Some(b'-') => (Side::Old, &line[1..]),
            Some(b' ') => (Side::Both, &line[1..]),
            // `\ No newline at end of file`, of the line before.
            Some(b'\\') if line.starts_with("\\ ") => {
                if let Some(last) = self.open.as_mut().and_then(|hunk| hunk.lines.last_mut()) {
                    last.unterminated = true;
                }
                return;
            }
            // A line of context with its leading space left out.
            _ => (Side::Both, line),
        };
        self.blank = match line.is_empty() {
            true => self.blank + 1,
            false => 0,
        };
        self.open.get_or_insert_default().lines.push(Line {
            side,
            text,
            unterminated: false,
        });
    }

    /// Said after its last line: that is the last of the file.
    fn end_of_file(&mut self) {
        if let Some(hunk) = &mut self.open {
            hunk.at_end = true;
        }
        self.close();
    }

    fn close(&mut self) {
        let blank = std::mem::take(&mut self.blank);
        if let Some(mut hunk) = self.open.take() {
            hunk.lines.truncate(hunk.lines.len() - blank);
            self.done.push(hunk);
        }
    }

    /// Those that change something.
    fn all(mut self) -> Vec<Hunk<'a>> {
        self.close();
        self.done.retain(|hunk| {
            let side = |side| {
                let lines = hunk.lines.iter().filter(move |line| line.on(side));
                lines.map(|line| (line.text, line.unterminated))
            };
            !side(Side::Old).eq(side(Side::New))
        });
        self.done
    }
}

/// The line and the count that a unified hunk's header, after its `@@`, gives for the file
/// as it was, and the line of the file named after it.
fn counted(heading: &str) -> Option<((usize, usize), &str)> {
    let (range, rest) = heading.trim_start().strip_prefix('-')?.split_once(' ')?;
    let rest = rest.trim_start().strip_prefix('+')?;
    let (_, anchor) = rest.split_once("@@").unwrap_or((rest, ""));
    let (line, count) = range.split_once(',').unwrap_or((range, "1"));
    Some(((line.parse().ok()?, count.parse().ok()?), anchor))
}
