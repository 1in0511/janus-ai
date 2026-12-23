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
    fs::write(root.join("picture.bin"), [0xff, 0x00, 0xfe]).unwrap();
    fs::write(root.join("zeros.txt"), "plain").unwrap();
    fs::write(root.join("moved.bin"), [1, 2, 0]).unwrap();
    // The workspace's own attributes do not change what is kept.
    fs::write(root.join(".gitattributes"), "* text eol=lf\n").unwrap();
    fs::write(root.join(".gitignore"), "ignored.log\n").unwrap();
    let snapshots = Snapshots::open(&workspace).unwrap();
    let before = snapshots.take().unwrap();
    fs::write(root.join("src/kept.txt"), "one\r\ntwo\r\nthree\r\n").unwrap();
    fs::remove_file(root.join("gone.md")).unwrap();
    fs::write(root.join("src/新文件.rs"), "fn main() {}\n").unwrap();
    fs::write(root.join("ignored.log"), "noise").unwrap();
    fs::write(root.join("picture.bin"), [0xff, 0x00, 0xfd]).unwrap();
    fs::write(root.join("zeros.txt"), "pla\0in").unwrap();
    fs::rename(root.join("moved.bin"), root.join("renamed.bin")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let executable = fs::Permissions::from_mode(0o755);
        fs::set_permissions(root.join("same.txt"), executable).unwrap();
    }
    let after = snapshots.take().unwrap();
    let mut changed = snapshots.changes(&before, &after);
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
        ]
    );
    // New files are named, not undone; only the mode of same.txt changed.
    assert_eq!(changed.created, ["renamed.bin", "src/新文件.rs"]);
    // The binary files, and the one with a NUL byte.
    changed.untracked.sort();
    assert_eq!(changed.untracked, ["moved.bin", "picture.bin", "zeros.txt"]);
    // What those held is there for a copy, but for the moved file's, which is still here.
    let mut lost = changed.lost.clone();
    lost.sort();
    assert_eq!(
        lost,
        [
            ("picture.bin".to_owned(), vec![0xff, 0x00, 0xfe]),
            ("zeros.txt".to_owned(), b"plain".to_vec()),
        ]
    );
    // Nothing changed, nothing found.
    let again = snapshots.take().unwrap();
    assert_eq!(again, after);
    let unchanged = snapshots.changes(&after, &again);
    assert!(unchanged.changes.is_empty() && !unchanged.unknown);
    // Snapshots that cannot be compared tell so, rather than that nothing changed.
    let missing = "0000000000000000000000000000000000000001";
    assert!(snapshots.changes(&after, missing).unknown);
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
    assert_eq!(changed.untracked, ["data.csv"]);
    // What it held is kept as a copy, as no file holds it now.
    assert_eq!(changed.lost, [("data.csv".to_owned(), b"a,b\n".to_vec())]);
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(store).unwrap();
}

#[test]
fn an_index_grown_past_the_files_left_starts_over_instead_of_stopping_snapshots() {
    let Some((workspace, store)) = workspace() else {
        return;
    };
    let root = &workspace.root;
    let write = |range: std::ops::Range<usize>| {
        for index in range {
            fs::write(root.join(format!("file-{index:04}.txt")), "text").unwrap();
        }
    };
    let snapshots = Snapshots::open(&workspace).unwrap();
    write(0..200);
    snapshots.take().unwrap();
    write(200..400);
    snapshots.take().unwrap();
    // More files are gone than one snapshot takes in, yet few are left.
    for index in 50..400 {
        fs::remove_file(root.join(format!("file-{index:04}.txt"))).unwrap();
    }
    assert!(snapshots.take().is_some());
    assert!(!too_large().contains_key(root));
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
    fs::write(root.join("logo.png"), [0x89, b'P', b'N', b'G', 0]).unwrap();
    let args =
        json_args("printf 'second\\n' >> notes.txt; rm old.txt logo.png; printf 'made' > made.txt");

    let result = crate::agent::run_request(async {
        Ok(workspace.execute_async("run_command", &args, |_| {}).await)
    })
    .unwrap();
    let output: serde_json::Value = serde_json::from_str(&result.output).unwrap();
    assert_eq!(output["exit_code"], 0, "{output}");
    assert_eq!(output["files_changed"], 4);
    assert_eq!(
        output["changed_paths"],
        serde_json::json!(["notes.txt", "old.txt", "logo.png"])
    );
    assert_eq!(output["files_created"], serde_json::json!(["made.txt"]));
    assert_eq!(
        output["not_undoable"], 2,
        "undo keeps the new file, and not the picture"
    );
    // The picture undo cannot put back was copied from the snapshot before the command.
    assert_eq!(output["kept_copies"], 1, "{output}");
    let place = PathBuf::from(output["kept_in"].as_str().unwrap());
    assert_eq!(
        fs::read(place.join("logo.png")).unwrap(),
        [0x89, b'P', b'N', b'G', 0]
    );
    fs::remove_dir_all(place).unwrap();
    let changes: Vec<_> = result
        .change
        .into_iter()
        .chain(result.additional_changes)
        .collect();
    assert_eq!(changes.len(), 2);
    let undone = workspace.undo(&changes).unwrap();
    assert!(undone.skipped.is_empty(), "{:?}", undone.skipped);
    assert_eq!(
        fs::read_to_string(root.join("notes.txt")).unwrap(),
        "first\n"
    );
    assert_eq!(fs::read_to_string(root.join("old.txt")).unwrap(), "old\n");
    assert_eq!(fs::read_to_string(root.join("made.txt")).unwrap(), "made");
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
#[test]
fn a_command_s_own_note_stays_beside_the_one_on_its_copies() {
    let Some((workspace, store)) = workspace() else {
        return;
    };
    let root = workspace.root.clone();
    fs::write(root.join("logo.png"), [0x89, b'P', b'N', b'G', 0]).unwrap();
    let args = json_args("rm logo.png; echo 'sandbox_apply: not permitted' >&2; exit 71");
    let result = crate::agent::run_request(async {
        Ok(workspace.execute_async("run_command", &args, |_| {}).await)
    })
    .unwrap();
    let output: serde_json::Value = serde_json::from_str(&result.output).unwrap();
    let note = output["note"].as_str().unwrap();
    assert!(note.contains("--disable-sandbox"), "{note}");
    assert!(note.contains("kept_in holds copies"), "{note}");
    fs::remove_dir_all(output["kept_in"].as_str().unwrap()).unwrap();
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(store).unwrap();
}

#[cfg(unix)]
#[test]
fn a_command_that_changes_many_files_names_the_first_of_them() {
    let Some((workspace, store)) = workspace() else {
        return;
    };
    let root = workspace.root.clone();
    for index in 0..30 {
        fs::write(root.join(format!("file-{index:02}.txt")), "a\n").unwrap();
    }
    let args = json_args("for file in *.txt; do echo b >> $file; done; exit 3");
    let result = crate::agent::run_request(async {
        Ok(workspace.execute_async("run_command", &args, |_| {}).await)
    })
    .unwrap();
    let output: serde_json::Value = serde_json::from_str(&result.output).unwrap();
    assert_eq!(output["files_changed"], 30, "{output}");
    let named: Vec<String> = (0..20).map(|n| format!("file-{n:02}.txt")).collect();
    assert_eq!(output["changed_paths"], serde_json::json!(named));
    assert_eq!(1 + result.additional_changes.len(), 30);
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(store).unwrap();
}

/// Files the first snapshot could not see may look new afterwards; undo must not take
/// them for the command's own and delete them.
#[test]
fn files_the_first_snapshot_left_out_are_never_taken_for_new_ones() {
    let Some((workspace, store)) = workspace() else {
        return;
    };
    let root = &workspace.root;
    fs::write(root.join(".gitignore"), "secret.env\n").unwrap();
    fs::write(root.join("secret.env"), "TOKEN=1\n").unwrap();
    fs::write(root.join("big.log"), "x".repeat(MAX_FILE as usize + 1)).unwrap();
    let snapshots = Snapshots::open(&workspace).unwrap();
    let before = snapshots.take().unwrap();
    // The ignore list is rewritten and the large file cut short.
    fs::write(root.join(".gitignore"), "target/\n").unwrap();
    fs::write(root.join("big.log"), "").unwrap();
    let after = snapshots.take().unwrap();
    let changed = snapshots.changes(&before, &after);
    let paths: Vec<_> = changed.changes.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(paths, [".gitignore"]);
    assert_eq!(changed.created, ["big.log", "secret.env"]);
    let undone = workspace.undo(&changed.changes).unwrap();
    assert!(undone.skipped.is_empty(), "{:?}", undone.skipped);
    assert_eq!(
        fs::read_to_string(root.join(".gitignore")).unwrap(),
        "secret.env\n"
    );
    assert_eq!(
        fs::read_to_string(root.join("secret.env")).unwrap(),
        "TOKEN=1\n"
    );
    assert!(root.join("big.log").exists());
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(store).unwrap();
}

#[test]
fn snapshots_go_on_after_a_file_becomes_a_folder_or_git_was_stopped() {
    let Some((workspace, store)) = workspace() else {
        return;
    };
    let root = &workspace.root;
    fs::write(root.join("docs"), "a file\n").unwrap();
    let snapshots = Snapshots::open(&workspace).unwrap();
    let before = snapshots.take().unwrap();
    fs::remove_file(root.join("docs")).unwrap();
    fs::create_dir(root.join("docs")).unwrap();
    fs::write(root.join("docs/index.md"), "# Docs\n").unwrap();
    let after = snapshots.take().expect("a file that became a folder");
    let changed = snapshots.changes(&before, &after);
    // The file cannot come back while a folder stands in its place.
    assert!(changed.changes.is_empty());
    assert_eq!(changed.untracked, ["docs"]);
    assert_eq!(changed.created, ["docs/index.md"]);
    // A lock left by a Git that was stopped.
    fs::write(workspace.snapshots.as_ref().unwrap().join("index.lock"), "").unwrap();
    fs::write(root.join("docs/index.md"), "# Docs\n\nMore.\n").unwrap();
    let later = snapshots.take().expect("a stale index lock");
    assert_eq!(snapshots.changes(&after, &later).changes.len(), 1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::write(root.join("locked.txt"), "private").unwrap();
        fs::set_permissions(root.join("locked.txt"), fs::Permissions::from_mode(0o000)).unwrap();
        assert!(snapshots.take().is_some(), "a file that cannot be read");
        fs::set_permissions(root.join("locked.txt"), fs::Permissions::from_mode(0o600)).unwrap();
        let store_mode = fs::metadata(workspace.snapshots.as_ref().unwrap())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(store_mode & 0o777, 0o700);
    }
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(store).unwrap();
}

#[cfg(unix)]
fn json_args(command: &str) -> String {
    serde_json::json!({ "command": command }).to_string()
}

/// Makes a store's marker look `age` old.
fn age_store(store: &Path, age: Duration) {
    let marker = fs::File::options()
        .write(true)
        .open(store.join("janus-created"))
        .unwrap();
    marker
        .set_modified(std::time::SystemTime::now() - age)
        .unwrap();
}

#[test]
fn a_store_in_use_is_not_started_over_and_old_unused_ones_are_pruned() {
    let Some((workspace, store)) = workspace() else {
        return;
    };
    let folder = store.join("snapshots");
    fs::write(workspace.root.join("a.txt"), "one\n").unwrap();
    let first = Snapshots::open(&workspace).unwrap();
    let before = first.take().unwrap();
    // A day later another command opens the same store while the first still runs.
    age_store(&folder, LIFETIME + Duration::from_secs(60));
    let second = Snapshots::open(&workspace).unwrap();
    drop(second);
    fs::write(workspace.root.join("a.txt"), "two\n").unwrap();
    let after = first.take().unwrap();
    let changed = first.changes(&before, &after);
    assert_eq!(
        changed.changes.len(),
        1,
        "the first command's snapshot is kept"
    );

    // Pruning leaves a store in use and a recent one, and removes an old one.
    let old = store.join("old");
    fs::create_dir(&old).unwrap();
    fs::write(old.join("janus-created"), "").unwrap();
    age_store(&old, 3 * LIFETIME);
    age_store(&folder, 3 * LIFETIME);
    let recent = store.join("recent");
    fs::create_dir(&recent).unwrap();
    fs::write(recent.join("janus-created"), "").unwrap();
    prune(&store);
    assert!(folder.join("HEAD").is_file(), "a store in use stays");
    assert!(recent.is_dir() && !old.exists());
    drop(first);
    prune(&store);
    assert!(!folder.exists(), "once unused, an old store goes");
    fs::remove_dir_all(store).unwrap();
}

#[test]
fn large_and_ignored_files_a_command_changes_are_counted_though_not_kept() {
    // They are left out of the snapshots, so deleting or emptying one, as `rm -rf data
    // .env` or `> .env` does, went unseen: not even counted as what undo cannot put back.
    if git().is_none() {
        return;
    }
    let root = fixture();
    let store = fixture();
    let mut workspace = Workspace::open(&root).unwrap();
    workspace.snapshots = Some(store.join("snapshots"));
    fs::write(root.join(".gitignore"), ".env\ndata/\nbuild/\n").unwrap();
    fs::write(root.join(".env"), "API_KEY=only-copy\n").unwrap();
    fs::create_dir(root.join("data")).unwrap();
    fs::write(root.join("data/results.csv"), "a,b\n1,2\n").unwrap();
    fs::create_dir(root.join("build")).unwrap();
    fs::write(root.join("build/out.o"), "object").unwrap();
    fs::write(root.join("kept.env.example"), "API_KEY=\n").unwrap();
    fs::write(root.join("photo.jpg"), vec![0xffu8; 2 << 20]).unwrap();
    fs::write(root.join("video.mp4"), vec![0xeeu8; 2 << 20]).unwrap();
    let snapshots = Snapshots::open(&workspace).unwrap();
    snapshots.take().unwrap();
    let outside = snapshots.outside();
    assert!(outside.changed(&root).is_empty());
    fs::write(root.join(".env"), "").unwrap();
    fs::remove_dir_all(root.join("data")).unwrap();
    fs::remove_file(root.join("photo.jpg")).unwrap();
    // What a build does inside a folder it owns is not counted.
    fs::write(root.join("build/out.o"), "rebuilt object").unwrap();
    let mut changed = outside.changed(&root);
    changed.sort();
    assert_eq!(changed, [".env", "data", "photo.jpg"]);
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(store).unwrap();
}

#[cfg(unix)]
#[test]
fn a_command_s_changes_leave_out_what_another_request_wrote_meanwhile() {
    let Some((workspace, store)) = workspace() else {
        return;
    };
    let root = workspace.root.clone();
    fs::write(root.join("mine.txt"), "old\n").unwrap();
    fs::write(root.join("theirs.txt"), "old\n").unwrap();
    let command = serde_json::json!({"command":"printf 'mine\\n' > mine.txt; sleep 1"}).to_string();
    let (ran, wrote) = crate::agent::run_request(async {
        // Another chat's request in the same workspace edits a file while it runs.
        let other = async {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            workspace
                .execute_async(
                    "write_file",
                    r#"{"path":"theirs.txt","content":"theirs\n"}"#,
                    |_| {},
                )
                .await
        };
        Ok(tokio::join!(
            workspace.execute_async("run_command", &command, |_| {}),
            other
        ))
    })
    .unwrap();
    assert!(wrote.change.is_some(), "{}", wrote.output);
    let paths: Vec<&str> = ran
        .change
        .iter()
        .chain(&ran.additional_changes)
        .map(|change| change.path.as_str())
        .collect();
    assert_eq!(paths, ["mine.txt"], "{}", ran.output);
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(store).unwrap();
}
