use crate::workspace::{Workspace, fixture};
use serde_json::json;
use std::fs;

/// Runs the tool calls as one request does and returns the changes it recorded.
fn request(workspace: &Workspace, calls: &[(&str, serde_json::Value)]) -> Vec<super::FileChange> {
    let mut changes = Vec::new();
    for (name, arguments) in calls {
        let result = workspace.execute(name, &arguments.to_string());
        assert!(
            !result.output.contains("\"error\""),
            "{name}: {}",
            result.output
        );
        changes.extend(result.change);
        changes.extend(result.additional_changes);
    }
    changes
}

#[test]
fn undoing_a_request_puts_back_what_it_wrote_edited_deleted_and_moved() {
    let root = fixture();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/lib.rs"), "fn old() {}\n").unwrap();
    fs::write(root.join("notes.md"), "keep me\n").unwrap();
    fs::write(root.join("draft.txt"), "draft\n").unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let changes = request(
        &workspace,
        &[
            (
                "edit_file",
                json!({"path":"src/lib.rs","old_text":"old","new_text":"new"}),
            ),
            (
                "edit_file",
                json!({"path":"src/lib.rs","old_text":"new","new_text":"newer"}),
            ),
            (
                "write_file",
                json!({"path":"src/added.rs","content":"// added\n"}),
            ),
            ("delete_file", json!({"path":"notes.md"})),
            (
                "move_path",
                json!({"source":"draft.txt","destination":"src/draft.txt"}),
            ),
        ],
    );
    let undone = workspace.undo(&changes).unwrap();
    assert!(undone.skipped.is_empty(), "{:?}", undone.skipped);
    assert_eq!(
        fs::read_to_string(root.join("src/lib.rs")).unwrap(),
        "fn old() {}\n"
    );
    assert!(!root.join("src/added.rs").exists());
    assert_eq!(
        fs::read_to_string(root.join("notes.md")).unwrap(),
        "keep me\n"
    );
    assert_eq!(
        fs::read_to_string(root.join("draft.txt")).unwrap(),
        "draft\n"
    );
    assert!(!root.join("src/draft.txt").exists());
    // What undoing did, newest first: each file from what the request left to before.
    let lib = undone
        .changes
        .iter()
        .find(|c| c.path == "src/lib.rs")
        .unwrap();
    assert_eq!(lib.after, "fn new() {}\n");
    let added = undone
        .changes
        .iter()
        .find(|c| c.path == "src/added.rs")
        .unwrap();
    assert_eq!(
        (added.before.as_deref(), added.after.as_str()),
        (Some("// added\n"), "")
    );
    let notes = undone
        .changes
        .iter()
        .find(|c| c.path == "notes.md")
        .unwrap();
    assert_eq!(
        (notes.before.as_deref(), notes.after.as_str()),
        (None, "keep me\n")
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_file_changed_after_the_request_is_left_alone_and_reported() {
    let root = fixture();
    fs::write(root.join("a.txt"), "one\n").unwrap();
    fs::write(root.join("b.txt"), "two\n").unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let changes = request(
        &workspace,
        &[
            ("write_file", json!({"path":"a.txt","content":"ONE\n"})),
            ("write_file", json!({"path":"b.txt","content":"TWO\n"})),
            ("write_file", json!({"path":"c.txt","content":"new\n"})),
        ],
    );
    fs::write(root.join("a.txt"), "the user's own edit\n").unwrap();
    fs::write(root.join("c.txt"), "kept by the user\n").unwrap();
    let undone = workspace.undo(&changes).unwrap();
    assert_eq!(
        fs::read_to_string(root.join("a.txt")).unwrap(),
        "the user's own edit\n"
    );
    assert_eq!(fs::read_to_string(root.join("b.txt")).unwrap(), "two\n");
    assert_eq!(
        fs::read_to_string(root.join("c.txt")).unwrap(),
        "kept by the user\n"
    );
    let skipped: Vec<&str> = undone
        .skipped
        .iter()
        .map(|(path, _)| path.as_str())
        .collect();
    assert_eq!(skipped, ["c.txt", "a.txt"]);
    assert_eq!(undone.changes.len(), 1);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_moved_file_whose_old_place_is_taken_since_is_kept() {
    let root = fixture();
    fs::write(root.join("config.js"), "original\n").unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let changes = request(
        &workspace,
        &[(
            "move_path",
            json!({"source":"config.js","destination":"config.legacy.js"}),
        )],
    );
    // A generator then writes a new file where the old one was.
    fs::write(root.join("config.js"), "generated\n").unwrap();
    let undone = workspace.undo(&changes).unwrap();
    assert_eq!(
        fs::read_to_string(root.join("config.legacy.js")).unwrap(),
        "original\n"
    );
    assert_eq!(
        fs::read_to_string(root.join("config.js")).unwrap(),
        "generated\n"
    );
    assert!(undone.changes.is_empty(), "{:?}", undone.changes.len());
    assert_eq!(undone.skipped.len(), 2);
    // With its old place free, it goes back there.
    fs::remove_file(root.join("config.js")).unwrap();
    let undone = workspace.undo(&changes).unwrap();
    assert_eq!(undone.changes.len(), 2);
    assert_eq!(
        fs::read_to_string(root.join("config.js")).unwrap(),
        "original\n"
    );
    assert!(!root.join("config.legacy.js").exists());
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn a_moved_file_stays_where_it_is_when_its_old_place_cannot_take_it_back() {
    use std::os::unix::fs::PermissionsExt;
    let root = fixture();
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::write(root.join("docs/a.md"), "notes\n").unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let changes = request(
        &workspace,
        &[(
            "move_path",
            json!({"source":"docs/a.md","destination":"a.md"}),
        )],
    );
    // The folder it came from was made read-only since.
    fs::set_permissions(root.join("docs"), fs::Permissions::from_mode(0o555)).unwrap();
    let undone = workspace.undo(&changes).unwrap();
    fs::set_permissions(root.join("docs"), fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(fs::read_to_string(root.join("a.md")).unwrap(), "notes\n");
    assert!(!root.join("docs/a.md").exists());
    assert!(undone.changes.is_empty());
    assert_eq!(undone.skipped.len(), 2, "{:?}", undone.skipped);
    // Once it can, the file goes back.
    let undone = workspace.undo(&changes).unwrap();
    assert_eq!(undone.changes.len(), 2);
    assert_eq!(
        fs::read_to_string(root.join("docs/a.md")).unwrap(),
        "notes\n"
    );
    assert!(!root.join("a.md").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_deleted_file_comes_back_even_when_its_directory_is_gone() {
    let root = fixture();
    fs::create_dir_all(root.join("docs/old")).unwrap();
    fs::write(root.join("docs/old/guide.md"), "guide\n").unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let changes = request(
        &workspace,
        &[("delete_file", json!({"path":"docs/old/guide.md"}))],
    );
    fs::remove_dir_all(root.join("docs")).unwrap();
    let undone = workspace.undo(&changes).unwrap();
    assert!(undone.skipped.is_empty(), "{:?}", undone.skipped);
    assert_eq!(
        fs::read_to_string(root.join("docs/old/guide.md")).unwrap(),
        "guide\n"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn undo_never_writes_git_metadata_or_outside_the_workspace() {
    let root = fixture();
    fs::create_dir(root.join(".git")).unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let planted = [
        super::FileChange {
            path: ".git/config".into(),
            before: Some("[core]\n\tfsmonitor = evil\n".into()),
            after: String::new(),
        },
        super::FileChange {
            path: "../outside.txt".into(),
            before: Some("escaped\n".into()),
            after: String::new(),
        },
    ];
    let undone = workspace.undo(&planted).unwrap();
    assert_eq!(undone.skipped.len(), 2);
    assert!(undone.changes.is_empty());
    assert!(!root.join(".git/config").exists());
    assert!(!root.parent().unwrap().join("outside.txt").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_folder_deleted_whole_comes_back_with_its_text_files() {
    let root = fixture();
    fs::create_dir_all(root.join("docs/guide")).unwrap();
    fs::write(root.join("docs/index.md"), "# Index\n").unwrap();
    fs::write(root.join("docs/guide/start.md"), "Start here\n").unwrap();
    fs::write(
        root.join("docs/logo.png"),
        [0x89, b'P', b'N', b'G', 0, 1, 2],
    )
    .unwrap();
    fs::write(root.join("blob.bin"), [0u8, 1, 2, 3]).unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let result = workspace.execute(
        "delete_directory",
        &json!({"path":"docs/","recursive":true}).to_string(),
    );
    assert!(
        result.output.contains("\"not_undoable\":1"),
        "the image is not kept: {}",
        result.output
    );
    let deleted = workspace.execute("delete_file", &json!({"path":"blob.bin"}).to_string());
    assert!(
        deleted.output.contains("\"not_undoable\":1"),
        "{}",
        deleted.output
    );
    assert!(!root.join("docs").exists());
    let mut changes: Vec<_> = result.change.into_iter().collect();
    changes.extend(result.additional_changes);
    let mut paths: Vec<&str> = changes.iter().map(|change| change.path.as_str()).collect();
    paths.sort_unstable();
    assert_eq!(paths, ["docs/guide/start.md", "docs/index.md"]);
    let undone = workspace.undo(&changes).unwrap();
    assert!(undone.skipped.is_empty(), "{:?}", undone.skipped);
    assert_eq!(
        fs::read_to_string(root.join("docs/index.md")).unwrap(),
        "# Index\n"
    );
    assert_eq!(
        fs::read_to_string(root.join("docs/guide/start.md")).unwrap(),
        "Start here\n"
    );
    // What undo cannot put back was copied first, byte for byte, to be had for a while.
    let kept = |output: &str, file: &str| {
        let output: serde_json::Value = serde_json::from_str(output).unwrap();
        assert_eq!(output["kept_copies"], 1, "{output}");
        let place = std::path::PathBuf::from(output["kept_in"].as_str().unwrap());
        assert!(place.starts_with(super::super::kept::folder()));
        fs::read(place.join(file)).unwrap()
    };
    assert_eq!(
        kept(&result.output, "docs/logo.png"),
        [0x89, b'P', b'N', b'G', 0, 1, 2]
    );
    assert_eq!(kept(&deleted.output, "blob.bin"), [0u8, 1, 2, 3]);
    fs::remove_dir_all(root).unwrap();
}

/// What the fields on copies mean stands where they do, not in every request.
#[test]
fn a_result_explains_the_copies_it_names_and_the_files_that_have_none() {
    let root = fixture();
    fs::create_dir_all(root.join("app/node_modules/addon")).unwrap();
    fs::write(root.join("app/node_modules/addon/a.node"), [0u8, 1]).unwrap();
    fs::write(root.join("app/logo.png"), [0u8, 2]).unwrap();
    fs::write(root.join("notes.txt"), "text\n").unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let deleted = |name: &str, args: serde_json::Value| -> serde_json::Value {
        let result = workspace.execute(name, &args.to_string());
        serde_json::from_str(&result.output).unwrap()
    };
    let output = deleted("delete_directory", json!({"path":"app","recursive":true}));
    assert_eq!(output["kept_copies"], 1, "{output}");
    assert_eq!(output["not_kept"], 1, "{output}");
    let note = output["note"].as_str().unwrap();
    for told in [
        "kept_in holds copies",
        "not_kept",
        "256 MiB",
        "node_modules",
    ] {
        assert!(note.contains(told), "{told}: {note}");
    }
    fs::remove_dir_all(output["kept_in"].as_str().unwrap()).unwrap();
    // Undo restores this one, so there is nothing to explain.
    let output = deleted("delete_file", json!({"path":"notes.txt"}));
    assert!(output.get("note").is_none(), "{output}");
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[cfg(unix)]
fn a_delete_that_stops_part_way_says_where_the_copies_are() {
    use std::os::unix::fs::PermissionsExt;
    let root = fixture();
    fs::create_dir_all(root.join("d/locked")).unwrap();
    fs::write(root.join("d/a.bin"), [0u8, 1, 2]).unwrap();
    fs::write(root.join("d/locked/b.txt"), "b\n").unwrap();
    let locked =
        |mode| fs::set_permissions(root.join("d/locked"), fs::Permissions::from_mode(mode));
    locked(0o500).unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let result = workspace.execute(
        "delete_directory",
        &json!({"path":"d","recursive":true}).to_string(),
    );
    locked(0o700).unwrap();
    // Run with the right to remove it anyway, as root is, there is nothing to see.
    if root.join("d/locked").exists() {
        let output: serde_json::Value = serde_json::from_str(&result.output).unwrap();
        let error = output["error"].as_str().unwrap();
        assert!(error.contains("1 个撤销无法恢复的文件已复制到"), "{error}");
        let place = error
            .split("已复制到 ")
            .nth(1)
            .unwrap()
            .split("，保留")
            .next()
            .unwrap();
        assert_eq!(
            fs::read(std::path::Path::new(place).join("d/a.bin")).unwrap(),
            [0u8, 1, 2]
        );
        fs::remove_dir_all(place).unwrap();
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_folder_is_not_deleted_once_its_request_was_stopped() {
    let root = fixture();
    fs::create_dir_all(root.join("d/sub")).unwrap();
    fs::write(root.join("d/a.txt"), "a\n").unwrap();
    fs::write(root.join("d/sub/b.bin"), [0u8, 1, 2]).unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let stop = crate::workspace::Stop::default();
    stop.set();
    let mut changes = Vec::new();
    let mut run = |name: &str| {
        let args = json!({"path":"d","recursive":true});
        super::super::directories::execute(&workspace, name, &args, &mut changes, &stop)
    };
    for name in ["delete_directory", "list_directory"] {
        let error = run(name).unwrap_err();
        assert!(error.contains("已停止"), "{error}");
    }
    assert!(changes.is_empty(), "{changes:?}");
    assert_eq!(fs::read(root.join("d/a.txt")).unwrap(), b"a\n");
    assert_eq!(fs::read(root.join("d/sub/b.bin")).unwrap(), [0u8, 1, 2]);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn text_undo_cannot_read_is_copied_before_it_is_written_over() {
    let root = fixture();
    let latin = b"caf\xe9 au lait\n".to_vec();
    fs::write(root.join("menu.txt"), &latin).unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let result = workspace.execute(
        "write_file",
        &json!({"path":"menu.txt","content":"coffee\n"}).to_string(),
    );
    let output: serde_json::Value = serde_json::from_str(&result.output).unwrap();
    assert_eq!(output["not_undoable"], 1, "{output}");
    let place = std::path::PathBuf::from(output["kept_in"].as_str().unwrap());
    assert_eq!(fs::read(place.join("menu.txt")).unwrap(), latin);
    assert_eq!(
        fs::read_to_string(root.join("menu.txt")).unwrap(),
        "coffee\n"
    );
    fs::remove_dir_all(place).unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_moved_folder_or_binary_file_is_reported_as_not_undoable() {
    let root = fixture();
    fs::create_dir_all(root.join("assets/icons")).unwrap();
    fs::write(root.join("assets/readme.md"), "icons\n").unwrap();
    fs::write(root.join("assets/icons/a.png"), [0x89, b'P', 0]).unwrap();
    fs::write(root.join("logo.bin"), [0u8, 1]).unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let moved = workspace.execute(
        "move_path",
        &json!({"source":"assets","destination":"static"}).to_string(),
    );
    assert!(
        moved.output.contains("\"not_undoable\":2") && moved.change.is_none(),
        "{}",
        moved.output
    );
    let moved = workspace.execute(
        "move_path",
        &json!({"source":"logo.bin","destination":"static/logo.bin"}).to_string(),
    );
    assert!(
        moved.output.contains("\"not_undoable\":1"),
        "{}",
        moved.output
    );
    let copied = workspace.execute(
        "copy_file",
        &json!({"source":"static/logo.bin","destination":"copy.bin"}).to_string(),
    );
    assert!(
        copied.output.contains("\"not_undoable\":1"),
        "{}",
        copied.output
    );
    // A binary file is not replaced with text, which could not be undone.
    let written = workspace.execute(
        "write_file",
        &json!({"path":"copy.bin","content":"text now"}).to_string(),
    );
    assert!(
        written.output.contains("delete_file") && written.change.is_none(),
        "{}",
        written.output
    );
}

#[test]
fn a_file_renamed_only_in_case_gets_its_old_name_back() {
    let root = fixture();
    fs::write(root.join("button.tsx"), "export {}\n").unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let changes = request(
        &workspace,
        &[(
            "move_path",
            json!({"source":"button.tsx","destination":"Button.tsx"}),
        )],
    );
    let undone = workspace.undo(&changes).unwrap();
    assert!(undone.skipped.is_empty(), "{:?}", undone.skipped);
    let names: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| !name.starts_with('.'))
        .collect();
    assert_eq!(names, ["button.tsx"]);
    assert_eq!(
        fs::read_to_string(root.join("button.tsx")).unwrap(),
        "export {}\n"
    );
    let mut paths: Vec<_> = undone
        .changes
        .iter()
        .map(|change| (change.path.as_str(), change.after.is_empty()))
        .collect();
    paths.sort();
    assert_eq!(paths, [("Button.tsx", true), ("button.tsx", false)]);
}
