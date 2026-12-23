use super::*;
use crate::{domain::changes::FileChange, workspace::tools::patch::commit::tests::LEFT};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

/// Every file and folder there is, a folder as a name ending in `/`.
fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap().flatten() {
            let path = entry.path();
            let name = path.strip_prefix(root).unwrap().to_str().unwrap();
            let name = name.replace('\\', "/");
            if path.is_dir() {
                found.insert(format!("{name}/"), Vec::new());
                folders.push(path);
            } else {
                found.insert(name, fs::read(&path).unwrap());
            }
        }
    }
    found
}

/// The files alone, as text.
fn texts(root: &Path) -> Vec<(String, String)> {
    let files = tree(root)
        .into_iter()
        .filter(|(name, _)| !name.ends_with('/'));
    files
        .map(|(name, bytes)| (name, String::from_utf8(bytes).unwrap()))
        .collect()
}

fn files(given: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut files: Vec<_> = given
        .iter()
        .map(|(name, text)| (name.to_string(), text.to_string()))
        .collect();
    files.sort();
    files
}

struct Folder {
    root: PathBuf,
    workspace: Workspace,
}

impl Folder {
    fn with(files: &[(&str, &str)]) -> Self {
        let root = fixture();
        for (name, text) in files {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let workspace = Workspace::open(&root).unwrap();
        Self { root, workspace }
    }

    /// The result of a patch, and the changes it records.
    fn patch(&self, patch: &str) -> (Value, Vec<FileChange>) {
        let args = json!({ "patch": patch }).to_string();
        let result = self.workspace.execute("apply_patch", &args);
        let changes = result.change.into_iter().chain(result.additional_changes);
        (
            serde_json::from_str(&result.output).unwrap(),
            changes.collect(),
        )
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn codex(changes: &str) -> String {
    format!("*** Begin Patch\n{changes}\n*** End Patch")
}

/// The cases published with the format, and those it leaves open. Each is undone after.
#[test]
fn a_patch_adds_deletes_moves_and_updates_files_as_the_format_says() {
    let dash = "import asyncio  # local import \u{2013} avoids top\u{2011}level dep\n";
    let two =
        "class A:\n    def f(self):\n        x = 1\n\nclass B:\n    def f(self):\n        x = 1\n";
    for (case, before, patch, after) in [
        (
            "a file is added",
            &[][..],
            "*** Add File: bar.md\n+This is a new file",
            &[("bar.md", "This is a new file\n")][..],
        ),
        (
            "several files at once, in folders that are not there yet",
            &[
                ("modify.txt", "line1\nline2\n"),
                ("delete.txt", "obsolete\n"),
            ],
            "*** Add File: nested/new.txt\n+created\n*** Delete File: delete.txt\n*** Update File: modify.txt\n@@\n-line2\n+changed",
            &[
                ("modify.txt", "line1\nchanged\n"),
                ("nested/new.txt", "created\n"),
            ],
        ),
        (
            "several places in one file",
            &[("multi.txt", "line1\nline2\nline3\nline4\n")],
            "*** Update File: multi.txt\n@@\n-line2\n+changed2\n@@\n-line4\n+changed4",
            &[("multi.txt", "line1\nchanged2\nline3\nchanged4\n")],
        ),
        (
            "a file is moved to a new folder and changed on the way",
            &[
                ("old/name.txt", "old content\n"),
                ("old/other.txt", "unrelated\n"),
            ],
            "*** Update File: old/name.txt\n*** Move to: renamed/dir/name.txt\n@@\n-old content\n+new content",
            &[
                ("old/other.txt", "unrelated\n"),
                ("renamed/dir/name.txt", "new content\n"),
            ],
        ),
        (
            "a file is only moved",
            &[("a.txt", "a\n")],
            "*** Update File: a.txt\n*** Move to: b/a.txt",
            &[("b/a.txt", "a\n")],
        ),
        (
            "over a file that was deleted first",
            &[("old/name.txt", "from\n"), ("dir/name.txt", "existing\n")],
            "*** Delete File: dir/name.txt\n*** Update File: old/name.txt\n*** Move to: dir/name.txt\n@@\n-from\n+new",
            &[("dir/name.txt", "new\n")],
        ),
        (
            "two files trade places",
            &[("a.txt", "a\n"), ("b.txt", "b\n")],
            "*** Update File: a.txt\n*** Move to: c.txt\n*** Update File: b.txt\n*** Move to: a.txt\n*** Update File: c.txt\n*** Move to: b.txt",
            &[("a.txt", "b\n"), ("b.txt", "a\n")],
        ),
        (
            "a file that is there is written over",
            &[("duplicate.txt", "old content\n")],
            "*** Add File: duplicate.txt\n+new content",
            &[("duplicate.txt", "new content\n")],
        ),
        (
            "a last line without a line break gets one",
            &[("no_newline.txt", "no newline at end")],
            "*** Update File: no_newline.txt\n@@\n-no newline at end\n+first line\n+second line",
            &[("no_newline.txt", "first line\nsecond line\n")],
        ),
        (
            "lines without a place go to the end",
            &[("input.txt", "line1\nline2")],
            "*** Update File: input.txt\n@@\n+added line 1\n+added line 2",
            &[("input.txt", "line1\nline2\nadded line 1\nadded line 2\n")],
        ),
        (
            "the first place may come without its mark",
            &[("a.txt", "one\ntwo\n")],
            "*** Update File: a.txt\n one\n-two\n+three",
            &[("a.txt", "one\nthree\n")],
        ),
        (
            "spaces around the marks",
            &[("foo.txt", "old\n")],
            "  *** Update File: foo.txt  \n@@\n-old\n+new\n ",
            &[("foo.txt", "new\n")],
        ),
        (
            "characters that look like those given",
            &[("unicode.py", dash)],
            "*** Update File: unicode.py\n@@\n-import asyncio  # local import - avoids top-level dep\n+import asyncio  # HELLO",
            &[("unicode.py", "import asyncio  # HELLO\n")],
        ),
        (
            "a line is only taken out",
            &[("lines.txt", "line1\nline2\nline3\n")],
            "*** Update File: lines.txt\n@@\n line1\n-line2\n line3",
            &[("lines.txt", "line1\nline3\n")],
        ),
        (
            "the end of the file is meant",
            &[("tail.txt", "first\nsecond\nfirst\nsecond\n")],
            "*** Update File: tail.txt\n@@\n first\n-second\n+second updated\n*** End of File",
            &[("tail.txt", "first\nsecond\nfirst\nsecond updated\n")],
        ),
        (
            "Windows line endings stay",
            &[("crlf.txt", "one\r\ntwo\r\nthree\r\n")],
            "*** Update File: crlf.txt\n@@\n one\n-two\n+2\n+and more\n three",
            &[("crlf.txt", "one\r\n2\r\nand more\r\nthree\r\n")],
        ),
        (
            "and so does a mixture of both",
            &[("mixed.txt", "one\r\ntwo\nthree\r\nfour\n")],
            "*** Update File: mixed.txt\n@@\n-two\n-three\n+2\n+3",
            &[("mixed.txt", "one\r\n2\n3\r\nfour\n")],
        ),
        (
            "a class and a function lead to the place",
            &[("two.py", two)],
            "*** Update File: two.py\n@@ class B:\n@@     def f(self):\n-        x = 1\n+        x = 2",
            &[(
                "two.py",
                "class A:\n    def f(self):\n        x = 1\n\nclass B:\n    def f(self):\n        x = 2\n",
            )],
        ),
        (
            "one line that is part of the name is enough",
            &[("two.py", two)],
            "*** Update File: two.py\n@@ class A\n-        x = 1\n+        x = 2",
            &[(
                "two.py",
                "class A:\n    def f(self):\n        x = 2\n\nclass B:\n    def f(self):\n        x = 1\n",
            )],
        ),
        (
            "lines are put after the line that is named",
            &[("a.py", "def a():\n    pass\n\ndef b():\n    pass\n")],
            "*** Update File: a.py\n@@ def b():\n+    \"\"\"The second.\"\"\"",
            &[(
                "a.py",
                "def a():\n    pass\n\ndef b():\n    \"\"\"The second.\"\"\"\n    pass\n",
            )],
        ),
        (
            "of the same lines, those after the place before are meant",
            &[("a.txt", "x\na\nx\nb\nx\n")],
            "*** Update File: a.txt\n@@\n a\n x\n-b\n+B\n@@\n-x\n+X",
            &[("a.txt", "x\na\nx\nB\nX\n")],
        ),
        (
            "a place may show what the one before it made",
            &[("a.txt", "a\nb\nc\nd\n")],
            "*** Update File: a.txt\n@@\n a\n-b\n+B\n c\n@@\n B\n c\n-d\n+D",
            &[("a.txt", "a\nB\nc\nD\n")],
        ),
        (
            "blank lines of the patch's own around the change",
            &[("a.txt", "one\ntwo\n")],
            "*** Update File: a.txt\n@@\n \n one\n-two\n+2\n \n",
            &[("a.txt", "one\n2\n")],
        ),
        (
            "context that lost the space before it",
            &[("a.py", "if a:\n    b()\n    c()\n")],
            "*** Update File: a.py\n@@\nif a:\n    b()\n-    c()\n+    d()",
            &[("a.py", "if a:\n    b()\n    d()\n")],
        ),
        (
            "indentation left out throughout",
            &[("a.py", "if a:\n    b()\n\n    c()\n")],
            "*** Update File: a.py\n@@\n b()\n \n-c()\n+if d:\n+    c()",
            &[("a.py", "if a:\n    b()\n\n    if d:\n        c()\n")],
        ),
        (
            "an empty file, and one that becomes empty",
            &[("a.txt", "one\n"), ("b.txt", "")],
            "*** Update File: a.txt\n@@\n-one\n*** Update File: b.txt\n@@\n+two\n*** Add File: c.txt",
            &[("a.txt", ""), ("b.txt", "two\n"), ("c.txt", "")],
        ),
        (
            "a file changed in two sections",
            &[("a.txt", "one\ntwo\n")],
            "*** Update File: a.txt\n@@\n-one\n+1\n*** Update File: a.txt\n@@\n 1\n-two\n+2",
            &[("a.txt", "1\n2\n")],
        ),
    ] {
        let folder = Folder::with(before);
        let (output, changes) = folder.patch(&codex(patch));
        assert!(output.get("error").is_none(), "{case}: {output}");
        assert_eq!(texts(&folder.root), files(after), "{case}");
        let undone = folder.workspace.undo(&changes).unwrap();
        assert!(undone.skipped.is_empty(), "{case}: {:?}", undone.skipped);
        assert_eq!(texts(&folder.root), files(before), "{case}, undone");
    }
}

#[test]
fn a_patch_that_does_not_fit_says_why_and_changes_nothing() {
    crate::i18n::english_on_this_thread(true);
    let twice = "def a():\n    x = 1\n    return x\n\ndef b():\n    x = 1\n    return x\n";
    let before = &[
        ("a.txt", "one\ntwo\nthree\n"),
        ("dir/b.txt", "b\n"),
        ("twice.py", twice),
    ];
    let first = "*** Update File: a.txt\n@@\n-one\n+1\n";
    for (patch, told) in [
        (
            "*** Begin Patch\n*** End Patch".to_owned(),
            "holds no changes",
        ),
        (codex(""), "holds no changes"),
        ("fix the bug".to_owned(), "holds no changes"),
        // Each comes after a change that could be made.
        (
            codex(&format!(
                "{first}*** Update File: dir/b.txt\n@@\n-missing\n+changed"
            )),
            "dir/b.txt: hunk 1 was not found",
        ),
        (
            codex(&format!("{first}*** Delete File: missing.txt")),
            "missing.txt does not exist",
        ),
        (
            codex(&format!(
                "{first}*** Update File: missing.txt\n@@\n-old\n+new"
            )),
            "missing.txt does not exist",
        ),
        (
            codex(&format!("{first}*** Update File: dir/b.txt")),
            "changes nothing in dir/b.txt",
        ),
        (
            codex(&format!(
                "{first}*** Update File: twice.py\n*** Move to: dir/b.txt"
            )),
            "dir/b.txt, where it is to be moved, already exists",
        ),
        (
            codex(&format!("{first}*** Delete File: dir")),
            "dir is a folder",
        ),
        (
            codex(&format!("{first}*** Add File: new/\n+x")),
            "new/ names a folder",
        ),
        (
            codex(&format!("{first}*** Frobnicate File: foo")),
            "Line 6 of the patch reads \"*** Frobnicate File: foo\", where a file's heading belongs",
        ),
        (
            codex(&format!("{first}*** Add File: c.txt\n+a\nb\n+c")),
            "Line 8 of the patch reads \"b\", where a file's heading belongs: *** Add File: <path>, *** Delete File: <path> or *** Update File: <path>; each line of a file to add starts with +",
        ),
        (
            codex(&format!("{first}*** Add File: ../c.txt\n+a")),
            "Access denied",
        ),
        (
            codex(&format!("{first}*** Add File: .git/hooks/pre-commit\n+a")),
            ".git",
        ),
        // Two places it fits, with nothing to tell them apart.
        (
            codex("*** Update File: twice.py\n@@\n-    x = 1\n+    x = 2"),
            "twice.py: hunk 1 fits 2 places, at lines 2, 6; give more lines of context, or name the function or class it is in on an @@ line",
        ),
        // It fits in another function than the one that is named.
        (
            codex("*** Update File: a.txt\n@@ three\n-one\n+1"),
            "hunk 1 fits only at line 1, before the line its @@ names, \"three\" at line 3",
        ),
        // The closest there is, as the file has it.
        (
            codex("*** Update File: twice.py\n@@\n def b():\n-    x = 3\n+    x = 2"),
            "hunk 1 was not found; its line 1 is line 5 of the file, but what follows differs. That part of the file reads:\ndef b():\n    x = 1",
        ),
        (
            codex("*** Update File: twice.py\n@@ def c():\n+    y = 1"),
            "the @@ line \"def c():\" of hunk 1 was not found",
        ),
        (
            codex("*** Update File: twice.py\n@@ return x\n+    y = 1"),
            "the @@ line \"return x\" of hunk 1 is there 2 times, at lines 3, 7",
        ),
        // Unified diffs.
        (
            "--- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,4 @@\n+zero\n".to_owned(),
            "hunk 1 only adds lines and has no context",
        ),
        (
            "--- a.txt.orig\n+++ a.txt\n@@ -1 +1 @@\n-one\n+1\n".to_owned(),
            "name two files, a.txt.orig and a.txt",
        ),
        (
            "diff --git a/a.txt b/c.txt\nsimilarity index 100%\ncopy from a.txt\ncopy to c.txt\n"
                .to_owned(),
            "copy it with copy_file",
        ),
        (
            "@@ -1 +1 @@\n-one\n+1\n".to_owned(),
            "does not say which file",
        ),
    ] {
        let folder = Folder::with(before);
        let there = tree(&folder.root);
        let (output, changes) = folder.patch(&patch);
        let error = output["error"].as_str().unwrap_or_default();
        assert!(error.contains(told), "{patch}\n{output}");
        assert!(changes.is_empty(), "{patch}");
        assert_eq!(tree(&folder.root), there, "{patch}");
    }
}

#[test]
fn unified_diffs_create_delete_and_rename_files_too() {
    let rows: String = (1..=30).map(|n| format!("row {}\n", n % 10)).collect();
    let folder = Folder::with(&[
        ("gone.txt", "gone\n"),
        ("old.txt", "one\ntwo\nthree\n"),
        ("same.txt", "same\n"),
        ("rows.txt", &rows),
        ("sql.txt", "-- a\n-- b\n++ c\n"),
    ]);
    let (output, changes) = folder.patch(
        "diff --git a/new.txt b/new.txt\nnew file mode 100644\nindex 000..111\n--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1,2 @@\n+hello\n+world\n\\ No newline at end of file\n\
         diff --git a/empty.txt b/empty.txt\nnew file mode 100644\nindex 000..e69\n\
         diff --git a/gone.txt b/gone.txt\ndeleted file mode 100644\n--- a/gone.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-gone\n\
         diff --git a/old.txt b/new/name.txt\nsimilarity index 80%\nrename from old.txt\nrename to new/name.txt\n--- a/old.txt\n+++ b/new/name.txt\n@@ -1,3 +1,3 @@\n one\n-two\n+2\n three\n\
         diff --git a/same.txt b/moved.txt\nsimilarity index 100%\nrename from same.txt\nrename to moved.txt\n\
         diff --git a/rows.txt b/rows.txt\n--- a/rows.txt\n+++ b/rows.txt\n@@ -3 +3,2 @@ row 2\n-row 3\n+row three\n+and a half\n@@ -23,0 +25 @@\n+after 23\n@@ -26 +28 @@\n-row 6\n+row 26\n\
         diff --git a/sql.txt b/sql.txt\n--- a/sql.txt\n+++ b/sql.txt\n@@ -1,3 +1,3 @@\n--- a\n+++ a\n -- b\n ++ c\n",
    );
    assert!(output.get("error").is_none(), "{output}");
    let mut numbered: Vec<String> = rows.lines().map(str::to_owned).collect();
    numbered[25] = "row 26".into();
    numbered.insert(23, "after 23".into());
    numbered[2] = "row three\nand a half".into();
    let after = [
        ("empty.txt", ""),
        ("moved.txt", "same\n"),
        ("new.txt", "hello\nworld"),
        ("new/name.txt", "one\n2\nthree\n"),
        ("rows.txt", &format!("{}\n", numbered.join("\n"))),
        ("sql.txt", "++ a\n-- b\n++ c\n"),
    ];
    assert_eq!(texts(&folder.root), files(&after));
    let undone = folder.workspace.undo(&changes).unwrap();
    assert!(undone.skipped.is_empty(), "{:?}", undone.skipped);
    assert!(!folder.root.join("new.txt").exists());
    // A number that is a little off still tells two places apart, not one far from both.
    let near = |line: usize| {
        folder.patch(&format!(
            "--- a/rows.txt\n+++ b/rows.txt\n@@ -{line},2 +{line},2 @@\n row 4\n-row 5\n+row V\n"
        ))
    };
    let (output, _) = near(15);
    assert_eq!(output["files"][0]["at_lines"], "15", "{output}");
    let (output, _) = near(12);
    assert!(output["error"].is_string(), "{output}");
}

#[test]
fn the_result_of_a_patch_lists_each_file_with_what_was_done() {
    crate::i18n::english_on_this_thread(true);
    let folder = Folder::with(&[
        ("a.txt", "one\ntwo\nthree\nfour\n"),
        ("b.txt", "b\n"),
        ("c.txt", "c1\nc2\n"),
        ("d.txt", "d1\nd2\nd3\n"),
        ("e.txt", "e\n"),
        ("f.txt", "f\n"),
    ]);
    fs::write(folder.root.join("picture.png"), b"\x89PNG\0\0").unwrap();
    fs::write(folder.root.join("data.bin"), b"\0\0\0").unwrap();
    let args = json!({"path":"a.txt"}).to_string();
    folder.workspace.execute("read_file", &args);
    let (output, changes) = folder.patch(&codex(
        "*** Update File: a.txt\n@@\n-one\n+1\n+1.5\n three\n-four\n+4\n*** Update File: b.txt\n*** Move to: new/b.txt\n*** Update File: c.txt\n*** Move to: new/c.txt\n@@\n-c2\n+C2\n*** Delete File: d.txt\n*** Add File: e.txt\n+E\n*** Add File: f.txt\n+f\n*** Add File: g.txt\n+g1\n+g2\n*** Delete File: picture.png\n*** Update File: data.bin\n*** Move to: data/data.bin",
    ));
    // The first change named no context between its two places: it does not fit.
    assert!(output["error"].is_string(), "{output}");
    assert!(changes.is_empty() && folder.root.join("picture.png").exists());
    let (output, changes) = folder.patch(&codex(
        "*** Update File: a.txt\n@@\n-one\n+1\n+1.5\n two\n three\n-four\n+4\n*** Update File: b.txt\n*** Move to: new/b.txt\n*** Update File: c.txt\n*** Move to: new/c.txt\n@@\n-c2\n+C2\n*** Delete File: d.txt\n*** Add File: e.txt\n+E\n*** Add File: f.txt\n+f\n*** Add File: g.txt\n+g1\n+g2\n*** Delete File: picture.png\n*** Update File: data.bin\n*** Move to: data/data.bin",
    ));
    assert_eq!(
        output["files"],
        json!([
            {"path":"a.txt","done":"updated","at_lines":"1-2, 5","lines_added":3,"lines_removed":2},
            {"path":"new/b.txt","done":"moved","moved_from":"b.txt","lines_added":0,"lines_removed":0},
            {"path":"new/c.txt","done":"moved","moved_from":"c.txt","at_lines":"2","lines_added":1,"lines_removed":1},
            {"path":"d.txt","done":"deleted","lines_added":0,"lines_removed":3},
            {"path":"e.txt","done":"replaced","lines_added":1,"lines_removed":1},
            {"path":"f.txt","done":"unchanged","lines_added":0,"lines_removed":0},
            {"path":"g.txt","done":"created","lines_added":2,"lines_removed":0},
            {"path":"picture.png","done":"deleted"},
            {"path":"data/data.bin","done":"moved","moved_from":"data.bin"},
        ]),
        "{output}"
    );
    assert_eq!(output["patched_files"], 9);
    assert_eq!(output["lines_added"], 7);
    assert_eq!(output["lines_removed"], 7);
    // Neither the picture nor the file that was moved as it is goes back with undo.
    assert_eq!(output["not_undoable"], 2);
    assert_eq!(output["kept_copies"], 1);
    let note = output["note"].as_str().unwrap();
    assert!(
        note.starts_with("e.txt: This replaced a file that had not been read with read_file in this session: 1 line, 2 bytes. If that was not meant, tell the user, who can undo it. kept_in holds copies"),
        "{note}"
    );
    assert_eq!(
        fs::read(folder.root.join("data/data.bin")).unwrap(),
        b"\0\0\0"
    );
    let undone = folder.workspace.undo(&changes).unwrap();
    assert!(undone.skipped.is_empty(), "{:?}", undone.skipped);
    for name in ["a.txt", "b.txt", "c.txt", "d.txt", "e.txt", "f.txt"] {
        assert!(folder.root.join(name).exists(), "{name}");
    }
    assert!(!folder.root.join("g.txt").exists());
}

/// A file that was read before a patch changed it, or that the patch wrote whole, is known
/// to the model as it is now; one it only named a few lines of is not.
#[test]
fn what_a_patch_leaves_of_a_file_that_was_read_counts_as_read() {
    crate::i18n::english_on_this_thread(true);
    let folder = Folder::with(&[
        ("read.txt", "one\n"),
        ("unread.txt", "one\n"),
        ("moved.txt", "one\n"),
        ("over.txt", "one\n"),
    ]);
    let call = |name: &str, args: Value| {
        let result = folder.workspace.execute(name, &args.to_string());
        serde_json::from_str::<Value>(&result.output).unwrap()
    };
    for name in ["read.txt", "moved.txt"] {
        call("read_file", json!({ "path": name }));
    }
    let (output, _) = folder.patch(&codex(
        "*** Update File: read.txt\n@@\n-one\n+1\n*** Update File: unread.txt\n@@\n-one\n+1\n*** Update File: moved.txt\n*** Move to: there.txt\n@@\n-one\n+1\n*** Add File: over.txt\n+1\n*** Add File: new.txt\n+1",
    ));
    assert_eq!(output["patched_files"], 5, "{output}");
    for (name, known) in [
        ("read.txt", true),
        ("unread.txt", false),
        ("there.txt", true),
        ("over.txt", true),
        ("new.txt", true),
    ] {
        let output = call("write_file", json!({"path":name,"content":"new\n"}));
        assert_eq!(output["note"].is_null(), known, "{name}: {output}");
    }
}

/// Whatever step fails, the files are as they were, with nothing left beside them.
#[test]
fn a_patch_that_fails_at_any_step_leaves_every_file_as_it_was() {
    let folder = Folder::with(&[
        ("a.txt", "a\n"),
        ("b.txt", "b\n"),
        ("c.txt", "c\n"),
        ("d.txt", "d\n"),
        ("e.txt", "e\n"),
        ("f.txt", "f\n"),
    ]);
    fs::write(folder.root.join("g.bin"), b"\0g").unwrap();
    fs::write(folder.root.join("h.bin"), b"\0h").unwrap();
    let before = tree(&folder.root);
    let patch = codex(
        "*** Update File: a.txt\n@@\n-a\n+A\n*** Add File: new/deep/n.txt\n+n\n*** Delete File: b.txt\n*** Update File: c.txt\n*** Move to: new/c.txt\n@@\n-c\n+C\n*** Update File: d.txt\n*** Move to: b.txt\n*** Add File: e.txt\n+E\n*** Delete File: g.bin\n*** Update File: h.bin\n*** Move to: f/h.bin\n*** Add File: o.txt\n+o",
    );
    let mut steps = 0;
    let changes = loop {
        LEFT.set(Some(steps));
        let (output, changes) = folder.patch(&patch);
        LEFT.set(None);
        if output.get("error").is_none() {
            break changes;
        }
        assert!(changes.is_empty(), "step {steps}");
        assert_eq!(tree(&folder.root), before, "step {steps}: {output}");
        steps += 1;
    };
    assert!(steps > 15, "{steps}");
    let after = tree(&folder.root);
    let names: Vec<&str> = after.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "a.txt",
            "b.txt",
            "e.txt",
            "f.txt",
            "f/",
            "f/h.bin",
            "new/",
            "new/c.txt",
            "new/deep/",
            "new/deep/n.txt",
            "o.txt"
        ]
    );
    assert_eq!(after["b.txt"], b"d\n");
    let undone = folder.workspace.undo(&changes).unwrap();
    assert!(undone.skipped.is_empty(), "{:?}", undone.skipped);
}

/// The rights of a file go with it, and a folder that cannot be written fails as a whole.
#[cfg(unix)]
#[test]
fn a_patch_keeps_rights_and_links_and_a_locked_folder_stops_all_of_it() {
    use std::os::unix::fs::PermissionsExt;
    let folder = Folder::with(&[
        ("run.sh", "#!/bin/sh\necho a\n"),
        ("target.txt", "a\n"),
        ("locked/b.txt", "b\n"),
    ]);
    let root = &folder.root;
    let mode = |name: &str| fs::metadata(root.join(name)).unwrap().permissions().mode() & 0o777;
    let set = |name: &str, mode: u32| {
        fs::set_permissions(root.join(name), fs::Permissions::from_mode(mode)).unwrap();
    };
    set("run.sh", 0o755);
    std::os::unix::fs::symlink("target.txt", root.join("link.txt")).unwrap();
    let (output, _) = folder.patch(&codex(
        "*** Update File: run.sh\n*** Move to: bin/run.sh\n@@\n-echo a\n+echo b\n*** Update File: link.txt\n@@\n-a\n+A",
    ));
    assert!(output.get("error").is_none(), "{output}");
    assert_eq!(mode("bin/run.sh"), 0o755);
    assert_eq!(fs::read_to_string(root.join("target.txt")).unwrap(), "A\n");
    let is_link = |name: &str| fs::symlink_metadata(root.join(name)).is_ok_and(|m| m.is_symlink());
    assert!(is_link("link.txt"));
    // A link is moved and deleted itself, and what it leads to stays.
    let (output, _) = folder.patch(&codex("*** Update File: link.txt\n*** Move to: other.txt"));
    assert!(output.get("not_undoable").is_none(), "{output}");
    assert!(is_link("other.txt") && !is_link("link.txt"));
    let (output, _) = folder.patch(&codex("*** Delete File: other.txt"));
    assert!(output.get("error").is_none(), "{output}");
    assert!(!is_link("other.txt") && root.join("target.txt").exists());
    set("locked", 0o555);
    for change in [
        "*** Delete File: locked/b.txt",
        "*** Update File: locked/b.txt\n@@\n-b\n+B",
        "*** Update File: locked/b.txt\n*** Move to: b.txt",
        "*** Add File: locked/new/c.txt\n+c",
    ] {
        let there = tree(root);
        let (output, _) = folder.patch(&codex(&format!(
            "*** Update File: target.txt\n@@\n-A\n+B\n{change}"
        )));
        assert!(output["error"].is_string(), "{change}: {output}");
        assert_eq!(tree(root), there, "{change}");
    }
    set("locked", 0o755);
}

/// What a patch would change can be shown before it is made.
#[test]
fn a_patch_can_be_looked_at_before_it_is_made() {
    let folder = Folder::with(&[("a.txt", "a\n")]);
    let there = tree(&folder.root);
    let patch = codex("*** Update File: a.txt\n@@\n-a\n+A\n*** Add File: b/c.txt\n+c");
    let changes = folder
        .workspace
        .patched(&json!({ "patch": patch }))
        .unwrap();
    let shown: Vec<_> = changes
        .iter()
        .map(|change| {
            (
                change.path.as_str(),
                change.before.as_deref(),
                change.after.as_str(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [("a.txt", Some("a\n"), "A\n"), ("b/c.txt", None, "c\n")]
    );
    let full = folder.root.join("a.txt");
    let edits = json!({"edits":[{"path":full,"old_text":"a","new_text":"b"}]});
    assert_eq!(folder.workspace.patched(&edits).unwrap()[0].path, "a.txt");
    assert_eq!(tree(&folder.root), there);
}

/// macOS and Windows take names that differ only in case for one.
#[cfg(any(target_os = "macos", windows))]
#[test]
fn a_patch_may_change_only_the_case_of_a_name() {
    let folder = Folder::with(&[("button.tsx", "a\n")]);
    for (from, to) in [("button.tsx", "Button.tsx"), ("Button.tsx", "BUTTON.tsx")] {
        let (output, _) = folder.patch(&codex(&format!(
            "*** Update File: {from}\n*** Move to: {to}\n@@\n+b"
        )));
        assert!(output.get("error").is_none(), "{output}");
        assert!(tree(&folder.root).contains_key(to));
    }
}
