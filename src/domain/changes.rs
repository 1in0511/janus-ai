use serde::{Deserialize, Serialize};
use similar::{ChangeTag, TextDiff};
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

impl Diff {
    pub(crate) fn between(before: &str, after: &str) -> Self {
        let changes = TextDiff::configure()
            .timeout(Duration::from_millis(100))
            .diff_lines(before, after);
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
            if !change.value().ends_with('\n') {
                source.push('\n');
            }
            lines.push(DiffLine {
                range: start..source.len(),
                kind,
            });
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
        let lines = source
            .split_inclusive('\n')
            .map(|line| {
                if line.starts_with("diff ") {
                    in_hunk = false;
                } else if line.starts_with("@@") {
                    in_hunk = true;
                }
                let header = !in_hunk && (line.starts_with("+++ ") || line.starts_with("--- "));
                let kind = if line.starts_with('+') && !header {
                    added += 1;
                    LineKind::Added
                } else if line.starts_with('-') && !header {
                    removed += 1;
                    LineKind::Removed
                } else {
                    LineKind::Context
                };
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
    }
}
