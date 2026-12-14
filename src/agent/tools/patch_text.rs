//! Patches written as text for `apply_patch`, as models trained on other agents write
//! them: Codex's `*** Begin Patch` format and unified diffs. Each hunk becomes an exact
//! replacement of its context and removed lines by its context and added lines, which
//! `apply_patch` checks against the files before it writes any.

use serde_json::{Value, json};

/// Whether a text is a patch in one of the formats taken.
pub(super) fn looks_like(text: &str) -> bool {
    let text = text.trim_start();
    text.starts_with("*** Begin Patch")
        || text.starts_with("*** Update File:")
        || text.starts_with("diff --git")
        || (text.starts_with("--- ") && text.contains("\n+++ "))
}

/// The arguments of an `apply_patch` call that gave a patch as text in place of edits:
/// the whole arguments, `edits` or the one text argument there is, under any name.
/// Whether they were.
pub(super) fn adopt(args: &mut Value) -> Result<bool, String> {
    let text = match args.get("edits") {
        Some(Value::String(text)) => Some(text.clone()),
        Some(_) => None,
        None => {
            let texts: Vec<&str> = args
                .as_object()
                .into_iter()
                .flat_map(|object| object.values())
                .filter_map(Value::as_str)
                .collect();
            match texts.as_slice() {
                [text] => Some((*text).to_owned()),
                _ => None,
            }
        }
    };
    let Some(text) = text.filter(|text| looks_like(text)) else {
        return Ok(false);
    };
    *args = json!({ "edits": edits(&text)? });
    Ok(true)
}

fn edits(text: &str) -> Result<Vec<Value>, String> {
    let other_tool = |tool: &str, path: &str| {
        tf!(
            "补丁要对 {path} 做的事 apply_patch 做不了；请用 {tool}，并把其余改动作为 edits 传给 apply_patch",
            "apply_patch cannot do what the patch does to {path}; use {tool} for it, and pass the other changes to apply_patch as edits"
        )
    };
    let codex = text.trim_start().starts_with("*** ");
    let mut edits = Vec::new();
    let mut hunk = Hunk::default();
    let mut path: Option<String> = None;
    // Whether a hunk of the file has begun: its lines, which may read as anything, are
    // then taken as lines, and only a new file's header or hunk ends them.
    let mut in_hunk = false;
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        if codex {
            if let Some(name) = line.strip_prefix("*** Update File:") {
                hunk.close(path.as_deref(), &mut edits)?;
                path = Some(name.trim().to_owned());
                continue;
            }
            for (mark, tool) in [
                ("*** Add File:", "write_file"),
                ("*** Delete File:", "delete_file"),
                ("*** Move to:", "move_path"),
            ] {
                if let Some(name) = line.strip_prefix(mark) {
                    return Err(other_tool(tool, name.trim()));
                }
            }
            if line.starts_with("*** ") {
                hunk.close(path.as_deref(), &mut edits)?;
                continue;
            }
        } else {
            if line.starts_with("diff --git") {
                hunk.close(path.as_deref(), &mut edits)?;
                in_hunk = false;
                continue;
            }
            if !in_hunk {
                for (mark, tool) in [("rename from ", "move_path"), ("copy from ", "copy_file")] {
                    if let Some(name) = line.strip_prefix(mark) {
                        return Err(other_tool(tool, name.trim()));
                    }
                }
                if [
                    "index ",
                    "similarity index",
                    "dissimilarity index",
                    "rename ",
                    "new file mode",
                    "deleted file mode",
                    "old mode",
                    "new mode",
                ]
                .iter()
                .any(|header| line.starts_with(header))
                {
                    hunk.close(path.as_deref(), &mut edits)?;
                    continue;
                }
            }
            // A header pair; a removed line that starts with `--` has no `+++` after it.
            if let Some(from) = line.strip_prefix("--- ")
                && let Some(to) = lines.peek().and_then(|next| next.strip_prefix("+++ "))
            {
                hunk.close(path.as_deref(), &mut edits)?;
                let (from, to) = (file_name(from), file_name(to));
                // git's `a/` and `b/`, taken off only where both names have theirs: a
                // plain diff's `b/` may be a folder.
                let git = (from.is_some() || to.is_some())
                    && from.as_deref().is_none_or(|name| name.starts_with("a/"))
                    && to.as_deref().is_none_or(|name| name.starts_with("b/"));
                let (from, to) = match git {
                    true => (
                        from.map(|n| n[2..].to_owned()),
                        to.map(|n| n[2..].to_owned()),
                    ),
                    false => (from, to),
                };
                lines.next();
                in_hunk = false;
                match (from, to) {
                    (None, Some(to)) => return Err(other_tool("write_file", &to)),
                    (Some(from), None) => return Err(other_tool("delete_file", &from)),
                    (Some(from), Some(to)) if from != to => {
                        return Err(other_tool("move_path", &from));
                    }
                    (_, to) => path = to,
                }
                continue;
            }
        }
        if line.starts_with("@@") {
            hunk.close(path.as_deref(), &mut edits)?;
            in_hunk = true;
            continue;
        }
        match line.chars().next() {
            Some('+') => hunk.push(&line[1..], Side::New),
            Some('-') => hunk.push(&line[1..], Side::Old),
            // `\ No newline at end of file`: the line before ends the file.
            Some('\\') => hunk.unterminated(),
            None => hunk.blank(),
            // A context line, as written or with its leading space left out.
            _ => hunk.push(line.strip_prefix(' ').unwrap_or(line), Side::Both),
        }
    }
    hunk.close(path.as_deref(), &mut edits)?;
    if edits.is_empty() {
        return Err(t!("补丁里没有要做的改动", "The patch holds no changes to make").into());
    }
    Ok(edits)
}

/// A unified diff's file name, or none for `/dev/null`.
fn file_name(header: &str) -> Option<String> {
    // A date may follow the name after a tab.
    let name = header.split('\t').next().unwrap_or(header).trim();
    (name != "/dev/null").then(|| name.to_owned())
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Side {
    Old,
    New,
    #[default]
    Both,
}

/// A hunk's text before and after, whole lines each, so an edit made of it replaces
/// lines and never part of one.
#[derive(Default)]
struct Hunk {
    old: String,
    new: String,
    last: Side,
    /// How many lines at the end were empty, without the space a context line starts
    /// with: the blank line after a hunk, or between files, rather than one of it.
    blank: usize,
}

impl Hunk {
    fn push(&mut self, line: &str, side: Side) {
        for (text, on) in [(&mut self.old, Side::Old), (&mut self.new, Side::New)] {
            if side == on || side == Side::Both {
                text.push_str(line);
                text.push('\n');
            }
        }
        self.last = side;
        self.blank = 0;
    }
    fn blank(&mut self) {
        let blank = self.blank;
        self.push("", Side::Both);
        self.blank = blank + 1;
    }
    fn unterminated(&mut self) {
        self.blank = 0;
        for (text, on) in [(&mut self.old, Side::Old), (&mut self.new, Side::New)] {
            if (self.last == on || self.last == Side::Both) && text.ends_with('\n') {
                text.pop();
            }
        }
    }
    fn close(&mut self, path: Option<&str>, edits: &mut Vec<Value>) -> Result<(), String> {
        let blank = std::mem::take(&mut self.blank);
        for text in [&mut self.old, &mut self.new] {
            text.truncate(text.len().saturating_sub(blank));
        }
        let (old, new) = (std::mem::take(&mut self.old), std::mem::take(&mut self.new));
        if old == new {
            return Ok(());
        }
        let Some(path) = path else {
            return Err(t!(
                "补丁没有说明要改哪个文件",
                "The patch does not say which file it changes"
            )
            .into());
        };
        if old.trim().is_empty() {
            return Err(tf!(
                "补丁中对 {path} 的一段只有新增的行，没有上下文，无法确定位置；请带上它前后的几行",
                "A hunk for {path} only adds lines and has no context to place them by; include a few lines around it"
            ));
        }
        edits.push(json!({ "path": path, "old_text": old, "new_text": new }));
        Ok(())
    }
}
