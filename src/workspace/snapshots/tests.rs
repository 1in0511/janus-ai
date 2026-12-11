use super::*;
use crate::workspace::fixture;
use std::fs;

fn workspace() -> Option<(Workspace, PathBuf)> {
    git()?;
    let root = fixture();
    let store = fixture();
    let mut workspace = Workspace::open(&root).unwrap();
    workspace.snapshots = Some(store.join("snapshots"));
    Some((workspace, store))
}

#[test]
fn changes_between_snapshots_are_text_file_changes_byte_for_byte() {
    let Some((workspace, store)) = workspace() else {
        return;
    };
    let root = &workspace.root;
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/kept.txt"), "one\r\ntwo\r\n").unwrap();
    fs::write(root.join("gone.md"), "# Gone\n").unwrap();
    fs::write(root.join("same.txt"), "same").unwrap();
    // The workspace's own attributes do not change what is kept.
    fs::write(root.join(".gitattributes"), "* text eol=lf\n").unwrap();
    fs::write(root.join(".gitignore"), "ignored.log\n").unwrap();
    let snapshots = Snapshots::open(&workspace).unwrap();
    let before = snapshots.take().unwrap();
    fs::write(root.join("src/kept.txt"), "one\r\ntwo\r\nthree\r\n").unwrap();
    fs::remove_file(root.join("gone.md")).unwrap();
    fs::write(root.join("src/新文件.rs"), "fn main() {}\n").unwrap();
    fs::write(root.join("ignored.log"), "noise").unwrap();
    fs::write(root.join("picture.bin"), [0xff, 0x00, 0xfe]).unwrap();
    let after = snapshots.take().unwrap();
    let changed = snapshots.changes(&before, &after);
    let mut changes: Vec<_> = changed
        .changes
        .iter()
        .map(|change| {
            (
                change.path.as_str(),
                change.before.as_deref(),
                change.after.as_str(),
            )
        })
        .collect();
    changes.sort();
    assert_eq!(
        changes,
        [
            ("gone.md", Some("# Gone\n"), ""),
            (
                "src/kept.txt",
                Some("one\r\ntwo\r\n"),
                "one\r\ntwo\r\nthree\r\n"
            ),
            ("src/新文件.rs", None, "fn main() {}\n"),
        ]
    );
    assert_eq!(changed.untracked, 1, "the binary file");
    // Nothing changed, nothing found.
    let again = snapshots.take().unwrap();
    assert_eq!(again, after);
    assert!(snapshots.changes(&after, &again).changes.is_empty());
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(store).unwrap();
}

#[test]
fn a_file_grown_too_large_is_not_reported_as_deleted() {
    let Some((workspace, store)) = workspace() else {
        return;
    };
    let root = &workspace.root;
    fs::write(root.join("data.csv"), "a,b\n").unwrap();
    let snapshots = Snapshots::open(&workspace).unwrap();
    let before = snapshots.take().unwrap();
    fs::write(root.join("data.csv"), "x".repeat(MAX_FILE as usize + 1)).unwrap();
    let after = snapshots.take().unwrap();
    let changed = snapshots.changes(&before, &after);
    assert!(changed.changes.is_empty());
    assert_eq!(changed.untracked, 1);
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(store).unwrap();
}

#[test]
fn snapshots_are_not_kept_inside_the_workspace() {
    let Some((mut workspace, store)) = workspace() else {
        return;
    };
    workspace.snapshots = Some(workspace.root.join(".snapshots"));
    assert!(Snapshots::open(&workspace).is_none());
    workspace.snapshots = None;
    assert!(Snapshots::open(&workspace).is_none());
    fs::remove_dir_all(&workspace.root).unwrap();
    fs::remove_dir_all(store).unwrap();
}

#[cfg(unix)]
#[test]
fn a_command_reports_the_files_it_changed_and_they_can_be_undone() {
    let Some((workspace, store)) = workspace() else {
        return;
    };
    let root = workspace.root.clone();
    fs::write(root.join("notes.txt"), "first\n").unwrap();
    fs::write(root.join("old.txt"), "old\n").unwrap();
    let args = json_args("printf 'second\\n' >> notes.txt; rm old.txt; printf 'made' > made.txt");
    let result = crate::agent::run_request(async {
        Ok(workspace.execute_async("run_command", &args, |_| {}).await)
    })
    .unwrap();
    let output: serde_json::Value = serde_json::from_str(&result.output).unwrap();
    assert_eq!(output["exit_code"], 0, "{output}");
    assert_eq!(output["files_changed"], 3);
    let changes: Vec<_> = result
        .change
        .into_iter()
        .chain(result.additional_changes)
        .collect();
    assert_eq!(changes.len(), 3);
    let undone = workspace.undo(&changes).unwrap();
    assert!(undone.skipped.is_empty(), "{:?}", undone.skipped);
    assert_eq!(
        fs::read_to_string(root.join("notes.txt")).unwrap(),
        "first\n"
    );
    assert_eq!(fs::read_to_string(root.join("old.txt")).unwrap(), "old\n");
    assert!(!root.join("made.txt").exists());
    // A command that changes nothing reports nothing.
    let result = crate::agent::run_request(async {
        Ok(workspace
            .execute_async("run_command", &json_args("cat notes.txt"), |_| {})
            .await)
    })
    .unwrap();
    assert!(result.change.is_none());
    assert!(!result.output.contains("files_changed"));
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(store).unwrap();
}

#[cfg(unix)]
fn json_args(command: &str) -> String {
    serde_json::json!({ "command": command }).to_string()
}
