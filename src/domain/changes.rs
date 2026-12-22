use serde::{Deserialize, Serialize};
use similar::{ChangeTag, DiffTag, TextDiff};
use std::{ops::Range, time::Duration};

#[derive(Clone, Debug, Serialize, Deserialize, Hash)]
pub(crate) struct FileChange {
    pub path: String,
    pub before: Option<String>,
    pub after: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum LineKind {
    Context,
    Added,
    Removed,
}

pub(crate) struct DiffLine {
    pub range: Range<usize>,
    pub kind: LineKind,
}

pub(crate) struct Diff {
    pub source: String,
    pub lines: Vec<DiffLine>,
    pub added: usize,
    pub removed: usize,
}

fn compared<'a>(before: &'a str, after: &'a str) -> TextDiff<'a, 'a, 'a, str> {
    TextDiff::configure()
        .timeout(Duration::from_millis(100))
        .diff_lines(before, after)
}

/// How many lines a change adds and removes, as its diff shows them.
pub(crate) fn line_counts(before: &str, after: &str) -> (usize, usize) {
    compared(before, after)
        .ops()
        .iter()
        .filter(|op| op.tag() != DiffTag::Equal)
        .fold((0, 0), |(added, removed), op| {
            (added + op.new_range().len(), removed + op.old_range().len())
        })
}

impl Diff {
    pub(crate) fn between(before: &str, after: &str) -> Self {
        let changes = compared(before, after);
        let mut source = String::new();
        let mut lines = Vec::new();
        let mut added = 0;
        let mut removed = 0;
        for change in changes.iter_all_changes() {
            let (prefix, kind) = match change.tag() {
                ChangeTag::Equal => (' ', LineKind::Context),
                ChangeTag::Insert => {
                    added += 1;
                    ('+', LineKind::Added)
                }
                ChangeTag::Delete => {
                    removed += 1;
                    ('-', LineKind::Removed)
                }
            };
            let start = source.len();
            source.push(prefix);
            source.push_str(change.value());
            let unterminated = !change.value().ends_with('\n');
            if unterminated {
                source.push('\n');
            }
            lines.push(DiffLine {
                range: start..source.len(),
                kind,
            });
            // The last line, removed or added only for its line break, would read the
            // same on both sides: as in git, a note says which one has none.
            if unterminated && kind != LineKind::Context {
                let start = source.len();
                source.push_str(t!(
                    "\\ 文件末尾没有换行\n",
                    "\\ No newline at end of file\n"
                ));
                lines.push(DiffLine {
                    range: start..source.len(),
                    kind: LineKind::Context,
                });
            }
        }
        Self {
            source,
            lines,
            added,
            removed,
        }
    }

    pub(crate) fn from_patch(source: String) -> Self {
        let mut added = 0;
        let mut removed = 0;
        let mut offset = 0;
        let mut in_hunk = false;
        // The hunk's lines still to come, old and new, as its header counts them: once
        // both run out, a `---` line starts the next file's header even without a
        // `diff` line before it. None when the header gives no counts.
        let mut left: Option<(usize, usize)> = None;
        let parts: Vec<&str> = source.split_inclusive('\n').collect();
        let mut named_old = false;
        let lines = parts
            .iter()
            .enumerate()
            .map(|(index, line)| {
                if line.starts_with("diff ") {
                    in_hunk = false;
                } else if line.starts_with("@@") {
                    in_hunk = true;
                    left = hunk_lengths(line);
                }
                // A file's header names it twice, `---` and then `+++`: either alone,
                // past a hunk whose header counted too few lines, was taken out or put in.
                let header = !in_hunk
                    && if line.starts_with("--- ") {
                        parts
                            .get(index + 1)
                            .is_some_and(|next| next.starts_with("+++ "))
                    } else {
                        named_old && line.starts_with("+++ ")
                    };
                named_old = header && line.starts_with("--- ");
                let kind = if line.starts_with('+') && !header {
                    added += 1;
                    LineKind::Added
                } else if line.starts_with('-') && !header {
                    removed += 1;
                    LineKind::Removed
                } else {
                    LineKind::Context
                };
                if in_hunk
                    && !line.starts_with("@@")
                    && let Some((old, new)) = &mut left
                {
                    match line.as_bytes().first() {
                        Some(b'-') => *old = old.saturating_sub(1),
                        Some(b'+') => *new = new.saturating_sub(1),
                        Some(b'\\') => {}
                        _ => {
                            *old = old.saturating_sub(1);
                            *new = new.saturating_sub(1);
                        }
                    }
                    in_hunk = (*old, *new) != (0, 0);
                }
                let range = offset..offset + line.len();
                offset += line.len();
                DiffLine { range, kind }
            })
            .collect();
        Self {
            source,
            lines,
            added,
            removed,
        }
    }
}

/// The old and new line counts of a hunk header such as `@@ -1,3 +1,4 @@`, where a
/// count left out is 1.
fn hunk_lengths(header: &str) -> Option<(usize, usize)> {
    let mut parts = header.strip_prefix("@@ ")?.split(' ');
    let mut length = |sign: char| -> Option<usize> {
        let range = parts.next()?.strip_prefix(sign)?;
        match range.split_once(',') {
            Some((_, length)) => length.parse().ok(),
            None => range.parse::<usize>().ok().map(|_| 1),
        }
    };
    let old = length('-')?;
    Some((old, length('+')?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_diffs_preserve_context_unicode_and_change_kinds() {
        let diff = Diff::between("保留\n旧值\n相同\n-- 注释\n", "保留\n新值\n相同\n++ 操作\n");
        assert_eq!((diff.added, diff.removed), (2, 2));
        assert_eq!(
            diff.lines
                .iter()
                .filter(|line| line.kind == LineKind::Context)
                .count(),
            2
        );
        assert!(diff.lines.iter().any(|line| line.kind == LineKind::Removed
            && &diff.source[line.range.clone()] == "--- 注释\n"));
        assert!(
            diff.lines.iter().any(|line| line.kind == LineKind::Added
                && &diff.source[line.range.clone()] == "+++ 操作\n")
        );
        assert_eq!(
            (
                Diff::between("", "新文件").added,
                Diff::between("旧文件", "").removed
            ),
            (1, 1)
        );
        let unchanged = Diff::between("same\n", "same\n");
        assert_eq!((unchanged.added, unchanged.removed), (0, 0));
        let newline = Diff::between("same", "same\n");
        assert_eq!((newline.added, newline.removed), (1, 1));
        // Lines that differ only in the line break the old last one lacked say so.
        let appended = Diff::between("a\nb", "a\nb\nc");
        assert_eq!((appended.added, appended.removed), (2, 1));
        let shown: Vec<_> = appended
            .lines
            .iter()
            .map(|line| &appended.source[line.range.clone()])
            .collect();
        assert_eq!(
            shown,
            [
                " a\n",
                "-b\n",
                "\\ 文件末尾没有换行\n",
                "+b\n",
                "+c\n",
                "\\ 文件末尾没有换行\n"
            ]
        );
        assert_eq!(appended.lines[2].kind, LineKind::Context);
        // Unchanged, a last line without one needs no note.
        assert_eq!(Diff::between("a\nb", "x\nb").lines.len(), 3);
    }

    #[test]
    fn patch_headers_are_neutral_and_hunk_lines_keep_their_colors() {
        let diff = Diff::from_patch(
            "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n--- old\n+++ new\ndiff --git a/b b/b\n--- a/b\n+++ b/b\n@@ -1 +1 @@\n-old\n+new\n".into(),
        );
        assert_eq!((diff.added, diff.removed), (2, 2));
        assert_eq!(diff.lines[1].kind, LineKind::Context);
        assert_eq!(diff.lines[4].kind, LineKind::Removed);
        assert_eq!(diff.lines[5].kind, LineKind::Added);
        assert_eq!(diff.lines[7].kind, LineKind::Context);
        // A file's header right after the last hunk of the one before, with no `diff`
        // line, is a header still, as the hunk's counts tell.
        let diff = Diff::from_patch(
            "--- a/a.rs\n+++ b/a.rs\n@@ -1,2 +1,2 @@\n same\n-old\n+new\n--- a/b.rs\n+++ b/b.rs\n@@ -1 +1 @@\n-x\n+y\n".into(),
        );
        assert_eq!((diff.added, diff.removed), (2, 2));
        assert_eq!(diff.lines[6].kind, LineKind::Context);
        assert_eq!(diff.lines[7].kind, LineKind::Context);
        assert_eq!(diff.lines[9].kind, LineKind::Removed);
        // A hunk with more lines than its header counts: a SQL comment taken out and a
        // line put in that start as a header would are what they are.
        let diff = Diff::from_patch(
            "--- a/q.sql\n+++ b/q.sql\n@@ -1 +1 @@\n-a\n+b\n--- old note\n x\n+++ new note\n"
                .into(),
        );
        assert_eq!((diff.added, diff.removed), (2, 2));
        assert_eq!(diff.lines[5].kind, LineKind::Removed);
        assert_eq!(diff.lines[7].kind, LineKind::Added);
        assert_eq!(hunk_lengths("@@ -3,0 +4,12 @@ fn main"), Some((0, 12)));
        assert_eq!(hunk_lengths("@@ @@"), None);
    }
}
