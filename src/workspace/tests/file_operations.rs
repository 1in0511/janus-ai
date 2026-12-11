use super::*;

fn ok(workspace: &Workspace, name: &str, args: serde_json::Value) -> super::super::ToolResult {
    let result = workspace.execute(name, &args.to_string());
    let value: serde_json::Value = serde_json::from_str(&result.output).unwrap();
    assert!(value.get("error").is_none(), "{name}: {}", result.output);
    result
}

#[test]
fn create_edit_patch_move_copy_and_delete_report_real_changes() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    ok(&workspace, "create_directory", json!({"path":"src/nested"}));
    ok(
        &workspace,
        "write_file",
        json!({"path":"src/a.cpp","content":"int value = 1;\nint other = 1;\n"}),
    );
    let ambiguous = workspace.execute(
        "edit_file",
        &json!({"path":"src/a.cpp","old_text":"1","new_text":"2"}).to_string(),
    );
    assert!(ambiguous.output.contains("匹配 2 处"));
    assert_eq!(
        fs::read_to_string(root.join("src/a.cpp")).unwrap(),
        "int value = 1;\nint other = 1;\n"
    );
    let edit = ok(
        &workspace,
        "edit_file",
        json!({"path":"src/a.cpp","old_text":"1","new_text":"2","replace_all":true}),
    );
    assert!(edit.change.unwrap().after.contains("value = 2"));
    ok(
        &workspace,
        "copy_file",
        json!({"source":"src/a.cpp","destination":"src/b.cpp"}),
    );
    let invalid=workspace.execute("apply_patch",&json!({"edits":[{"path":"src/a.cpp","old_text":"value = 2","new_text":"value = 3"},{"path":"src/b.cpp","old_text":"MISSING","new_text":"nothing"}]}).to_string());
    assert!(invalid.output.contains("error"));
    assert!(
        fs::read_to_string(root.join("src/a.cpp"))
            .unwrap()
            .contains("value = 2")
    );
    let patched = ok(
        &workspace,
        "apply_patch",
        json!({"edits":[{"path":"src/a.cpp","old_text":"value = 2","new_text":"value = 3"},{"path":"src/b.cpp","old_text":"other = 2","new_text":"other = 4"},{"path":"src/a.cpp","old_text":"value = 3","new_text":"value = 5"}]}),
    );
    assert_eq!(patched.additional_changes.len(), 1);
    assert!(patched.change.unwrap().after.contains("value = 5"));
    let moved = ok(
        &workspace,
        "move_path",
        json!({"source":"src/a.cpp","destination":"src/nested/renamed.cpp"}),
    );
    assert!(!root.join("src/a.cpp").exists());
    assert_eq!(moved.additional_changes[0].path, "src/nested/renamed.cpp");
    assert!(moved.change.unwrap().after.is_empty());
    for name in ["copy_file", "move_path"] {
        let collision = workspace.execute(
            name,
            &json!({"source":"src/b.cpp","destination":"src/nested/renamed.cpp"}).to_string(),
        );
        assert!(collision.output.contains("目标已存在"));
        assert!(
            fs::read_to_string(root.join("src/b.cpp"))
                .unwrap()
                .contains("other = 4")
        );
        assert!(
            fs::read_to_string(root.join("src/nested/renamed.cpp"))
                .unwrap()
                .contains("value = 5")
        );
    }
    let deleted = ok(
        &workspace,
        "delete_file",
        json!({"path":"src/nested/renamed.cpp"}),
    );
    let diff = deleted.change.unwrap();
    assert!(diff.before.unwrap().contains("value = 5"));
    assert!(diff.after.is_empty());
    assert!(!root.join("src/nested/renamed.cpp").exists());
    assert!(
        workspace
            .execute("delete_directory", r#"{"path":"src"}"#)
            .output
            .contains("error")
    );
    ok(
        &workspace,
        "delete_directory",
        json!({"path":"src","recursive":true}),
    );
    assert!(!root.join("src").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn destructive_tools_cannot_remove_root_or_follow_links_outside() {
    let root = fixture();
    let outside = fixture();
    let workspace = Workspace::open(&root).unwrap();
    fs::write(outside.join("keep.txt"), "preserve").unwrap();
    for path in [".", "./", "", ".."] {
        for name in ["delete_file", "delete_directory"] {
            assert!(
                workspace
                    .execute(name, &json!({"path":path,"recursive":true}).to_string())
                    .output
                    .contains("error")
            );
        }
        assert!(
            workspace
                .execute(
                    "move_path",
                    &json!({"source":path,"destination":"moved"}).to_string()
                )
                .output
                .contains("error")
        );
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, root.join("escape")).unwrap();
        for (name, args) in [
            ("create_directory", json!({"path":"escape/new/deep"})),
            ("delete_file", json!({"path":"escape/keep.txt"})),
            (
                "delete_directory",
                json!({"path":"escape","recursive":true}),
            ),
            (
                "copy_file",
                json!({"source":"escape/keep.txt","destination":"copied"}),
            ),
        ] {
            assert!(
                workspace
                    .execute(name, &args.to_string())
                    .output
                    .contains("error"),
                "{name}"
            );
        }
        std::os::unix::fs::symlink(outside.join("keep.txt"), root.join("link.txt")).unwrap();
        ok(&workspace, "delete_file", json!({"path":"link.txt"}));
        ok(&workspace, "delete_file", json!({"path":"escape"}));
        assert_eq!(
            fs::read_to_string(outside.join("keep.txt")).unwrap(),
            "preserve"
        );
    }
    assert!(root.is_dir());
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(outside).unwrap();
}

#[test]
fn file_edits_preserve_permissions_and_large_or_special_reads_fail() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    fs::write(root.join("run.sh"), "old\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    }
    ok(
        &workspace,
        "write_file",
        json!({"path":"run.sh","content":"new\n"}),
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(root.join("run.sh"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o755
        );
    }
    fs::write(root.join("large"), vec![b'a'; 1_048_577]).unwrap();
    assert!(
        workspace
            .execute("read_file", r#"{"path":"large"}"#)
            .output
            .contains("1 MiB")
    );
    assert!(
        workspace
            .execute("read_file", r#"{"path":"."}"#)
            .output
            .contains("error")
    );
    fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
#[test]
fn windows_tool_paths_reject_device_stream_and_volume_paths() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    {
        // The Dir handle keeps the directory open, so it has to go out of scope
        // before the fixture can be removed on Windows.
        let dir = workspace.dir().unwrap();
        for path in [
            r"C:relative.txt",
            r"\rooted.txt",
            r"\\server\share\file.txt",
            r"\\?\C:\file.txt",
            "file.txt:hidden",
            "NUL.txt",
            "COM¹",
            "dir./file.txt",
            "dir /file.txt",
        ] {
            assert!(workspace.resolve(path, true).is_err(), "{path}");
            assert!(workspace.locate_entry(&dir, path, true).is_err(), "{path}");
        }
    }
    assert!(workspace.resolve("项目/COM10.txt", true).is_ok());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn partial_pages_supply_arguments_for_the_same_read_capability() {
    let root = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(root.path()).unwrap();
    fs::write(root.path().join("rows"), "one\ntwo\nthree").unwrap();
    for index in 0..200 {
        fs::write(root.path().join(format!("entry-{index:03}")), "").unwrap();
    }
    for (tool, args, field) in [
        (
            "read_file",
            json!({"path":"rows","line_count":2}),
            "content",
        ),
        ("list_directory", json!({"path":"."}), "entries"),
    ] {
        let read = |args: &serde_json::Value| -> serde_json::Value {
            serde_json::from_str(&workspace.execute(tool, &args.to_string()).output).unwrap()
        };
        let first = read(&args);
        let second = read(&first["next_page_arguments"]);
        assert!(second.get("next_page_arguments").is_none());
        assert!(second[field].to_string().contains(if tool == "read_file" {
            "three"
        } else {
            "rows"
        }));
    }
}
