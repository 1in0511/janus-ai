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
    // Places that overlap count too: the edit would otherwise land on the first.
    fs::write(root.join("src/braces.rs"), "}\n}\n}\n").unwrap();
    let overlapping = workspace.execute(
        "edit_file",
        &json!({"path":"src/braces.rs","old_text":"}\n}\n","new_text":"x\n"}).to_string(),
    );
    assert!(
        overlapping.output.contains("匹配 2 处"),
        "{}",
        overlapping.output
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
    // A long log is read page by page, though too long to edit.
    let log: String = (1..=200_000).map(|line| format!("line {line}\n")).collect();
    fs::write(root.join("app.log"), &log).unwrap();
    let read = ok(
        &workspace,
        "read_file",
        json!({"path":"app.log","start_line":150_000,"line_count":2}),
    );
    let value: serde_json::Value = serde_json::from_str(&read.output).unwrap();
    assert_eq!(value["content"], "150000: line 150000\n150001: line 150001");
    assert_eq!(value["total_lines"], 200_000);
    let edit = workspace.execute(
        "edit_file",
        &json!({"path":"app.log","old_text":"line 150000\n","new_text":""}).to_string(),
    );
    assert!(edit.output.contains("1 MiB"), "{}", edit.output);
    let huge = fs::File::create(root.join("huge.log")).unwrap();
    huge.set_len(50 * 1024 * 1024 + 1).unwrap();
    assert!(
        workspace
            .execute("read_file", r#"{"path":"huge.log"}"#)
            .output
            .contains("50 MiB")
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

#[test]
fn every_spelling_a_file_system_takes_for_git_s_folder_is_refused() {
    for name in [
        ".git",
        ".GIT",
        ".g\u{200c}it",
        "\u{feff}.git",
        ".git.",
        ".git ",
        ".git::$INDEX_ALLOCATION",
        "GIT~1",
        "git~2",
    ] {
        let path = std::path::Path::new(name).join("config");
        assert!(super::super::paths::writable(&path).is_err(), "{name:?}");
    }
    for name in [".github", "git", ".gitignore", "git~", "git~x", "a.git"] {
        let path = std::path::Path::new(name).join("config");
        assert!(super::super::paths::writable(&path).is_ok(), "{name:?}");
    }
}

#[test]
fn file_tools_read_git_metadata_but_never_change_it() {
    let root = fixture();
    fs::create_dir_all(root.join(".git/hooks")).unwrap();
    fs::write(root.join(".git/config"), "[core]\n").unwrap();
    fs::write(root.join(".git/hooks/pre-commit"), "#!/bin/sh\n").unwrap();
    fs::write(root.join("notes.txt"), "[core]\n").unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let mut attempts = Vec::new();
    // `link` reaches `.git` through a symlink, `config-link` its config.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(".git", root.join("link")).unwrap();
        std::os::unix::fs::symlink(".git/config", root.join("config-link")).unwrap();
        attempts.extend([
            ("write_file", json!({"path":"config-link","content":"x"})),
            (
                "edit_file",
                json!({"path":"config-link","old_text":"core","new_text":"x"}),
            ),
        ]);
    }
    let gits: &[&str] = if cfg!(unix) {
        &[".git", "link"]
    } else {
        &[".git"]
    };
    for git in gits {
        attempts.extend([
            (
                "write_file",
                json!({"path":format!("{git}/config"),"content":"x"}),
            ),
            (
                "write_file",
                json!({"path":format!("{git}/hooks/x"),"content":"x"}),
            ),
            (
                "edit_file",
                json!({"path":format!("{git}/config"),"old_text":"core","new_text":"x"}),
            ),
            ("delete_file", json!({"path":format!("{git}/config")})),
            (
                "delete_file",
                json!({"path":format!("{git}/hooks/pre-commit")}),
            ),
            (
                "delete_directory",
                json!({"path":format!("{git}/hooks"),"recursive":true}),
            ),
            (
                "create_directory",
                json!({"path":format!("{git}/hooks/x/deep")}),
            ),
            (
                "move_path",
                json!({"source":format!("{git}/config"),"destination":"moved"}),
            ),
            (
                "move_path",
                json!({"source":"notes.txt","destination":format!("{git}/hooks/x")}),
            ),
            (
                "copy_file",
                json!({"source":"notes.txt","destination":format!("{git}/hooks/x")}),
            ),
            (
                "apply_patch",
                json!({"edits":[{"path":format!("{git}/config"),"old_text":"core","new_text":"x"}]}),
            ),
        ]);
    }
    for (name, args) in attempts {
        let result = workspace.execute(name, &args.to_string());
        assert!(
            result.output.contains("不能用文件工具修改 .git 目录") && result.change.is_none(),
            "{name} {args}: {}",
            result.output
        );
    }
    assert_eq!(
        fs::read_to_string(root.join(".git/config")).unwrap(),
        "[core]\n"
    );
    let hooks: Vec<_> = fs::read_dir(root.join(".git/hooks"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(hooks, ["pre-commit"]);
    assert!(root.join("notes.txt").is_file() && !root.join("moved").exists());
    // Any `.git` component is refused, in any case.
    for path in ["sub/.git", "a/.GIT/b", ".Git"] {
        assert!(crate::workspace::paths::writable(std::path::Path::new(path)).is_err());
    }
    assert!(crate::workspace::paths::writable(std::path::Path::new("a/.github/x.git")).is_ok());
    // Reading stays allowed, as does copying out of `.git`.
    let read = ok(&workspace, "read_file", json!({"path":".git/config"}));
    assert!(read.output.contains("[core]"));
    ok(&workspace, "list_directory", json!({"path":".git/hooks"}));
    ok(
        &workspace,
        "copy_file",
        json!({"source":".git/config","destination":"config.copy"}),
    );
    ok(&workspace, "create_directory", json!({"path":"docs/deep"}));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn crlf_files_are_edited_as_read_and_keep_their_line_endings() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    fs::write(
        root.join("win.txt"),
        "first line\r\nsecond line\r\nthird line\r\n",
    )
    .unwrap();
    // `read_file` shows the lines without `\r`; the model edits what it saw.
    let read = ok(&workspace, "read_file", json!({"path":"win.txt"}));
    assert!(read.output.contains("2: second line"));
    assert!(!read.output.contains("\\r"));
    ok(
        &workspace,
        "edit_file",
        json!({"path":"win.txt","old_text":"first line\nsecond line","new_text":"one\ntwo\nthree"}),
    );
    assert_eq!(
        fs::read_to_string(root.join("win.txt")).unwrap(),
        "one\r\ntwo\r\nthree\r\nthird line\r\n"
    );
    ok(
        &workspace,
        "apply_patch",
        json!({"edits":[{"path":"win.txt","old_text":"two\nthree","new_text":"2\n3"}]}),
    );
    // Whole-file writes keep CRLF too, and a new file is written as given.
    ok(
        &workspace,
        "write_file",
        json!({"path":"win.txt","content":"a\nb\n"}),
    );
    assert_eq!(
        fs::read_to_string(root.join("win.txt")).unwrap(),
        "a\r\nb\r\n"
    );
    ok(
        &workspace,
        "write_file",
        json!({"path":"unix.txt","content":"a\nb\n"}),
    );
    assert_eq!(fs::read_to_string(root.join("unix.txt")).unwrap(), "a\nb\n");
    // A file in another encoding says how to read it instead of only refusing.
    fs::write(root.join("utf16.txt"), [0xFF, 0xFE, b'a', 0]).unwrap();
    let refused = workspace.execute("read_file", &json!({"path":"utf16.txt"}).to_string());
    assert!(refused.output.contains("UTF-16"), "{}", refused.output);
    fs::write(root.join("gbk.txt"), [0xC4, 0xE3, 0xBA, 0xC3]).unwrap();
    let refused = workspace.execute("read_file", &json!({"path":"gbk.txt"}).to_string());
    assert!(refused.output.contains("UTF-8"), "{}", refused.output);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_long_file_is_written_in_parts_by_appending() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    // The first part starts the file, folders and all.
    ok(
        &workspace,
        "write_file",
        json!({"path":"gen/report.py","content":"def one():\n    return 1\n","append":true}),
    );
    let second = ok(
        &workspace,
        "write_file",
        json!({"path":"gen/report.py","content":"\ndef two():\n    return 2\n","append":true}),
    );
    let whole = "def one():\n    return 1\n\ndef two():\n    return 2\n";
    assert_eq!(
        fs::read_to_string(root.join("gen/report.py")).unwrap(),
        whole
    );
    let output: serde_json::Value = serde_json::from_str(&second.output).unwrap();
    assert_eq!(output["appended_bytes"], 25);
    assert_eq!(output["written_bytes"], whole.len());
    // Each part can be undone.
    let change = second.change.unwrap();
    assert_eq!(change.before.as_deref(), Some("def one():\n    return 1\n"));
    assert_eq!(change.after, whole);
    // A file with CRLF line endings gets them in each part, and its mark stays once.
    fs::write(root.join("win.txt"), "\u{feff}a\r\n").unwrap();
    ok(
        &workspace,
        "write_file",
        json!({"path":"win.txt","content":"b\nc\n","append":true}),
    );
    assert_eq!(
        fs::read_to_string(root.join("win.txt")).unwrap(),
        "\u{feff}a\r\nb\r\nc\r\n"
    );
    // Text added to a last line with no line break starts a line of its own, in the
    // file's line endings; added to a file with nothing in it yet, it does not.
    for (before, content, whole) in [
        (
            "def a():\n    return 1",
            "def b():\n",
            "def a():\n    return 1\ndef b():\n",
        ),
        ("node_modules", "\ndist/", "node_modules\ndist/"),
        ("a\r\nb", "c", "a\r\nb\r\nc"),
        ("\u{feff}", "x", "\u{feff}x"),
        ("", "x", "x"),
    ] {
        fs::write(root.join("parts.txt"), before).unwrap();
        ok(
            &workspace,
            "write_file",
            json!({"path":"parts.txt","content":content,"append":true}),
        );
        assert_eq!(
            fs::read_to_string(root.join("parts.txt")).unwrap(),
            whole,
            "{before:?}"
        );
    }
    // A file in another encoding is not appended to, nor one past 1 MiB.
    fs::write(root.join("gbk.txt"), [0xC4, 0xE3, 0xBA, 0xC3]).unwrap();
    let refused = workspace.execute(
        "write_file",
        &json!({"path":"gbk.txt","content":"more","append":true}).to_string(),
    );
    assert!(refused.output.contains("UTF-8"), "{}", refused.output);
    assert_eq!(
        fs::read(root.join("gbk.txt")).unwrap(),
        [0xC4, 0xE3, 0xBA, 0xC3]
    );
    fs::write(root.join("big.txt"), "x".repeat(1_048_570)).unwrap();
    let refused = workspace.execute(
        "write_file",
        &json!({"path":"big.txt","content":"0123456789","append":true}).to_string(),
    );
    assert!(refused.output.contains("1 MiB"), "{}", refused.output);
    assert_eq!(fs::metadata(root.join("big.txt")).unwrap().len(), 1_048_570);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn pdfs_are_read_as_their_text() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let content = "BT /F1 12 Tf 72 700 Td (Line one) Tj 0 -14 Td (Line two) Tj ET";
    let pdf = format!(
        "%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
         2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
         3 0 obj << /Type /Page /Parent 2 0 R /Contents 4 0 R \
         /Resources << /Font << /F1 << /Subtype /Type1 /BaseFont /Helvetica >> >> >> >> endobj\n\
         4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
         trailer << /Root 1 0 R >>\n%%EOF",
        content.len()
    );
    fs::write(root.join("Report.PDF"), pdf).unwrap();
    let read = ok(
        &workspace,
        "read_file",
        json!({"path":"Report.PDF","start_line":2}),
    );
    let value: serde_json::Value = serde_json::from_str(&read.output).unwrap();
    assert_eq!(value["content"], "2: Line two");
    assert_eq!(value["total_lines"], 2);
    fs::write(root.join("scan.pdf"), "%PDF-1.4\n%%EOF").unwrap();
    let scan = workspace.execute("read_file", &json!({"path":"scan.pdf"}).to_string());
    assert!(scan.output.contains("扫描件"), "{}", scan.output);
}

#[test]
fn office_files_are_read_as_their_text() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let book = crate::office::tests::zip(
        &[(
            "xl/worksheets/sheet1.xml",
            r#"<worksheet><sheetData><row r="2"><c r="B2" t="inlineStr"><is><t>total</t></is></c><c r="C2"><v>42</v></c></row></sheetData></worksheet>"#,
        )],
        &[],
    );
    fs::write(root.join("book.xlsx"), book).unwrap();
    let read = ok(&workspace, "read_file", json!({"path":"book.xlsx"}));
    let value: serde_json::Value = serde_json::from_str(&read.output).unwrap();
    assert_eq!(
        value["content"],
        "1: ## Sheet: Sheet1\n2: Row,A,B,C\n3: 2,,total,42"
    );
}

#[test]
fn text_in_gbk_is_read_and_said_to_be_gbk() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    fs::write(root.join("old.txt"), b"\xd6\xd0\xce\xc4\n\xb2\xe2\xca\xd4").unwrap();
    let read = ok(&workspace, "read_file", json!({"path":"old.txt"}));
    let value: serde_json::Value = serde_json::from_str(&read.output).unwrap();
    assert_eq!(value["content"], "1: 中文\n2: 测试");
    assert_eq!(value["encoding"], "GB18030");
    let edit = workspace.execute(
        "edit_file",
        &json!({"path":"old.txt","old_text":"中文","new_text":"英文"}).to_string(),
    );
    assert!(edit.output.contains("error"), "{}", edit.output);
}

#[test]
fn edits_forgive_spaces_at_line_ends_and_show_lines_indented_differently() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let source = "fn main() {\n\tlet a = 1;   \n\tlet b = 2;\n}\n";
    fs::write(root.join("main.rs"), source).unwrap();
    let error = |args: serde_json::Value| {
        let result = workspace.execute("edit_file", &args.to_string());
        let value: serde_json::Value = serde_json::from_str(&result.output).unwrap();
        value["error"].as_str().unwrap_or_default().to_owned()
    };
    // Spaces at the ends of lines, missing or extra, do not stop an edit of whole lines.
    ok(
        &workspace,
        "edit_file",
        json!({"path":"main.rs","old_text":"\tlet a = 1;\n\tlet b = 2;  \n","new_text":"\tlet c = 3;\n"}),
    );
    assert_eq!(
        fs::read_to_string(root.join("main.rs")).unwrap(),
        "fn main() {\n\tlet c = 3;\n}\n"
    );
    // Other indentation is not guessed at; the file's own lines come back.
    let shown = error(
        json!({"path":"main.rs","old_text":"    let c = 3;\n}","new_text":"    let d = 4;\n}"}),
    );
    assert!(
        shown.contains("第 2–3 行") && shown.ends_with("\tlet c = 3;\n}"),
        "{shown}"
    );
    // A first line found once shows what follows it in the file.
    let shown =
        error(json!({"path":"main.rs","old_text":"fn main() {\n\tlet x = 9;","new_text":""}));
    assert!(
        shown.contains("文件第 1 行") && shown.ends_with("fn main() {\n\tlet c = 3;"),
        "{shown}"
    );
    assert!(
        error(json!({"path":"main.rs","old_text":"nothing like it","new_text":""}))
            .contains("未找到 old_text")
    );
    assert_eq!(
        fs::read_to_string(root.join("main.rs")).unwrap(),
        "fn main() {\n\tlet c = 3;\n}\n"
    );
    // Line numbers copied from read_file are taken off, from the new text too.
    ok(
        &workspace,
        "edit_file",
        json!({"path":"main.rs","old_text":"2: \tlet c = 3;\n3: }","new_text":"2: \tlet e = 5;\n3: }"}),
    );
    assert_eq!(
        fs::read_to_string(root.join("main.rs")).unwrap(),
        "fn main() {\n\tlet e = 5;\n}\n"
    );
    // Numbers that do not count up are left in, and so not found.
    assert!(
        error(json!({"path":"main.rs","old_text":"2: \tlet e = 5;\n9: }","new_text":""}))
            .contains("未找到 old_text")
    );
    // CRLF files keep their line endings, and the whole-line rule respects replace_all.
    fs::write(root.join("win.txt"), "a  \r\nb\r\na\r\nb\r\n").unwrap();
    assert!(
        error(json!({"path":"win.txt","old_text":"a \nb","new_text":"c"})).contains("匹配 2 处")
    );
    ok(
        &workspace,
        "edit_file",
        json!({"path":"win.txt","old_text":"a \nb","new_text":"c\nd","replace_all":true}),
    );
    assert_eq!(
        fs::read_to_string(root.join("win.txt")).unwrap(),
        "c\r\nd\r\nc\r\nd\r\n"
    );
    // Lines found only at the end of a longer line, while the line meant has spaces at
    // its end, are not taken for it: which is meant is asked.
    fs::write(root.join("v.py"), "x = 1   \nmax = 1\n").unwrap();
    let shown = error(json!({"path":"v.py","old_text":"x = 1\n","new_text":"x = 2\n"}));
    assert!(
        shown.contains("第 2 行的中间") && shown.contains("第 1 行"),
        "{shown}"
    );
    assert_eq!(
        fs::read_to_string(root.join("v.py")).unwrap(),
        "x = 1   \nmax = 1\n"
    );
    // The end of a line is still changed where nothing else could be meant.
    ok(
        &workspace,
        "edit_file",
        json!({"path":"v.py","old_text":"= 1\n","new_text":"= 2\n","replace_all":true}),
    );
    fs::write(root.join("w.py"), "max = 1\n").unwrap();
    ok(
        &workspace,
        "edit_file",
        json!({"path":"w.py","old_text":"= 1\n","new_text":"= 2\n"}),
    );
    assert_eq!(fs::read_to_string(root.join("w.py")).unwrap(), "max = 2\n");
}

#[test]
fn writing_a_file_makes_the_folders_on_the_way() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    ok(
        &workspace,
        "write_file",
        json!({"path":"src/deep/er/new.rs","content":"fn main() {}\n"}),
    );
    assert_eq!(
        fs::read_to_string(root.join("src/deep/er/new.rs")).unwrap(),
        "fn main() {}\n"
    );
    // Not into .git, and not past the workspace.
    for path in [".git/hooks/pre-commit", "../outside/file.txt"] {
        let result = workspace.execute(
            "write_file",
            &json!({"path":path,"content":"x"}).to_string(),
        );
        assert!(result.output.contains("error"), "{path}: {}", result.output);
    }
    assert!(!root.join(".git").exists());
    assert!(!root.parent().unwrap().join("outside").exists());
    // A write that cannot go through makes no folders for it.
    let big = "x".repeat(2 * 1024 * 1024);
    for args in [
        json!({"path":"left/over/f.txt"}),
        json!({"path":"left/over/f.txt","content":big}),
        json!({"path":"left/over/","content":"x"}),
    ] {
        let result = workspace.execute("write_file", &args.to_string());
        assert!(result.output.contains("error"), "{}", result.output);
    }
    assert!(!root.join("left").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn characters_that_look_alike_but_differ_are_named_when_old_text_is_not_found() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let before = "intro\nlet a\u{a0}= 1;\nprint(“hi”)\n";
    fs::write(root.join("look.txt"), before).unwrap();
    let result = workspace.execute(
        "edit_file",
        &json!({"path":"look.txt","old_text":"let a = 1;\nprint(\"hi\")","new_text":"x"})
            .to_string(),
    );
    let error = serde_json::from_str::<serde_json::Value>(&result.output).unwrap()["error"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(error.contains("第 2–3 行"), "{error}");
    assert!(error.contains("U+00A0, U+201C, U+201D"), "{error}");
    assert_eq!(fs::read_to_string(root.join("look.txt")).unwrap(), before);
    // And the other way round: full-width punctuation written where the file has none,
    // and a dash that is no hyphen.
    for (text, old_text, named) in [
        ("a, b\n", "a， b", "U+FF0C"),
        ("a \u{2013} b\n", "a - b", "U+2013"),
    ] {
        fs::write(root.join("look.txt"), text).unwrap();
        let args = json!({"path":"look.txt","old_text":old_text,"new_text":"x"});
        let result = workspace.execute("edit_file", &args.to_string());
        assert!(result.output.contains(named), "{}", result.output);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn line_numbers_in_old_text_never_reach_the_file_or_the_wrong_lines() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let edit = |file: &str, before: &str, args: serde_json::Value| -> (String, String) {
        fs::write(root.join(file), before).unwrap();
        let mut args = args;
        args["path"] = json!(file);
        let result = workspace.execute("edit_file", &args.to_string());
        let value: serde_json::Value = serde_json::from_str(&result.output).unwrap();
        (
            fs::read_to_string(root.join(file)).unwrap(),
            value["error"].as_str().unwrap_or_default().to_owned(),
        )
    };
    // A blank numbered line is no text to look for.
    for old in ["5: ", "1:\n2:"] {
        let (after, error) = edit(
            "a.txt",
            "abc\ndef\n",
            json!({"old_text":old,"new_text":"X","replace_all":true}),
        );
        assert_eq!(after, "abc\ndef\n");
        assert!(!error.is_empty());
    }
    // New text numbered only in part is refused, not written with its numbers.
    let (after, error) = edit(
        "b.rs",
        "fn a() {\n    x();\n}\n",
        json!({"old_text":"2:     x();\n3: }","new_text":"2:     x();\n    y();\n3: }"}),
    );
    assert_eq!(after, "fn a() {\n    x();\n}\n");
    assert!(error.contains("new_text"), "{error}");
    // Lines that really start with numbers are matched as written first.
    let (after, error) = edit(
        "codes.yaml",
        "codes:\n200: OK   \n201: Created\nmessages:\nOK\nCreated\n",
        json!({"old_text":"200: OK\n201: Created","new_text":"200: Fine\n201: Made"}),
    );
    assert_eq!(error, "");
    assert_eq!(
        after,
        "codes:\n200: Fine\n201: Made\nmessages:\nOK\nCreated\n"
    );
    // The numbers say which of two equal places is meant.
    let (after, _) = edit(
        "c.txt",
        "one\ntwo\none\ntwo\n",
        json!({"old_text":"3: one\n4: two","new_text":"3: uno\n4: dos"}),
    );
    assert_eq!(after, "one\ntwo\nuno\ndos\n");
    // An LF part of a file with some CRLF lines stays LF.
    let (after, _) = edit(
        "d.txt",
        "x\r\nfoo  \nbar\nbaz\n",
        json!({"old_text":"foo\nbar\n","new_text":"one\ntwo\n"}),
    );
    assert_eq!(after, "x\r\none\ntwo\nbaz\n");
    // Stale numbers on a CRLF file: the lines found keep CRLF, as does a last line with
    // no line break at all.
    let (after, _) = edit(
        "f.txt",
        "a\r\nb\r\nc\r\n",
        json!({"old_text":"9: b","new_text":"9: x\n10: y"}),
    );
    assert_eq!(after, "a\r\nx\r\ny\r\nc\r\n");
    let (after, _) = edit(
        "g.txt",
        "a\r\nb  ",
        json!({"old_text":"b\n","new_text":"x\ny\n"}),
    );
    assert_eq!(after, "a\r\nx\r\ny\r\n");
    // With replace_all the numbers do not narrow it to one place.
    let (after, _) = edit(
        "h.txt",
        "a\nb\na\nb\n",
        json!({"old_text":"1: a","new_text":"1: x","replace_all":true}),
    );
    assert_eq!(after, "x\nb\nx\nb\n");
    // Numbered text is whole lines: it never lands inside another line.
    let (after, error) = edit(
        "i.toml",
        "max = 1\nx = 2\n",
        json!({"old_text":"2: x = 1","new_text":"2: x = 3"}),
    );
    assert_eq!(after, "max = 1\nx = 2\n");
    assert!(!error.is_empty());
    // A number too large to count on from is not a line number.
    let (after, error) = edit(
        "e.txt",
        "x\n",
        json!({"old_text":"18446744073709551615: x","new_text":"y"}),
    );
    assert_eq!(after, "x\n");
    assert!(!error.is_empty());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_rename_may_change_only_the_case() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    fs::create_dir_all(root.join("components")).unwrap();
    fs::write(root.join("components/button.tsx"), "export {}\n").unwrap();
    ok(
        &workspace,
        "move_path",
        json!({"source":"components/button.tsx","destination":"components/Button.tsx"}),
    );
    let names: Vec<String> = fs::read_dir(root.join("components"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["Button.tsx"]);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_destination_ending_in_a_slash_is_a_folder_to_put_the_source_in() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    fs::write(root.join("utils.py"), "x = 1\n").unwrap();
    // A folder that is not there is not made the file's new name.
    for name in ["move_path", "copy_file"] {
        let result = workspace.execute(
            name,
            &json!({"source":"utils.py","destination":"helpers/"}).to_string(),
        );
        assert!(
            result.output.contains("没有文件夹 helpers/"),
            "{}",
            result.output
        );
    }
    assert!(!root.join("helpers").exists());
    fs::create_dir(root.join("helpers")).unwrap();
    let copied = ok(
        &workspace,
        "copy_file",
        json!({"source":"utils.py","destination":"helpers/"}),
    );
    assert!(
        copied
            .output
            .contains("\"destination\":\"helpers/utils.py\""),
        "{}",
        copied.output
    );
    fs::create_dir(root.join("lib")).unwrap();
    let moved = ok(
        &workspace,
        "move_path",
        json!({"source":"utils.py","destination":"lib/"}),
    );
    assert!(
        moved
            .change
            .iter()
            .chain(&moved.additional_changes)
            .any(|change| change.path == "lib/utils.py"),
        "{}",
        moved.output
    );
    assert_eq!(
        fs::read_to_string(root.join("lib/utils.py")).unwrap(),
        "x = 1\n"
    );
    assert!(root.join("helpers/utils.py").is_file() && !root.join("utils.py").exists());
    fs::remove_dir_all(root).unwrap();
}

/// macOS takes the two Unicode spellings of a name for one file.
#[cfg(target_os = "macos")]
#[test]
fn a_patch_naming_one_file_in_two_unicode_spellings_makes_both_edits() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let (composed, decomposed) = ("caf\u{e9}.md", "cafe\u{301}.md");
    fs::write(root.join(composed), "a\nb\n").unwrap();
    ok(
        &workspace,
        "apply_patch",
        json!({"edits":[
            {"path":composed,"old_text":"a\n","new_text":"A\n"},
            {"path":decomposed,"old_text":"b\n","new_text":"B\n"},
        ]}),
    );
    assert_eq!(fs::read_to_string(root.join(composed)).unwrap(), "A\nB\n");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_patch_batch_never_reaches_lines_its_own_edits_moved() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let original = "fn a() {\n    one();\n}\n\nfn b() {\n}\n";
    fs::write(root.join("lib.rs"), original).unwrap();
    // Line 6 of the file as read is b()'s brace; after the first edit, a()'s is there.
    let result = workspace.execute(
        "apply_patch",
        &json!({"edits":[
            {"path":"lib.rs","old_text":"    one();","new_text":"    one();\n    two();\n    three();\n    four();"},
            {"path":"lib.rs","old_text":"6: }","new_text":"    five();\n}"},
        ]})
        .to_string(),
    );
    assert!(result.output.contains("error"), "{}", result.output);
    assert_eq!(fs::read_to_string(root.join("lib.rs")).unwrap(), original);
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn a_patch_batch_that_cannot_write_every_file_writes_none() {
    use std::os::unix::fs::PermissionsExt;
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    fs::create_dir_all(root.join("locked")).unwrap();
    fs::write(root.join("a.txt"), "alpha\n").unwrap();
    fs::write(root.join("locked/b.txt"), "beta\n").unwrap();
    fs::set_permissions(root.join("locked"), fs::Permissions::from_mode(0o555)).unwrap();
    let result = workspace.execute(
        "apply_patch",
        &json!({"edits":[
            {"path":"a.txt","old_text":"alpha","new_text":"ALPHA"},
            {"path":"locked/b.txt","old_text":"beta","new_text":"BETA"},
        ]})
        .to_string(),
    );
    fs::set_permissions(root.join("locked"), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(result.output.contains("error"), "{}", result.output);
    assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "alpha\n");
    assert!(result.change.is_none() && result.additional_changes.is_empty());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn long_lines_page_by_size_and_line_endings_are_shown_and_can_be_changed() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let wide: String = (0..200)
        .map(|n| format!("{n},{}\n", "x".repeat(400)))
        .collect();
    fs::write(root.join("wide.csv"), &wide).unwrap();
    let page: serde_json::Value =
        serde_json::from_str(&ok(&workspace, "read_file", json!({"path":"wide.csv"})).output)
            .unwrap();
    let shown = page["content"].as_str().unwrap().lines().count();
    assert!(shown > 100 && shown < 200, "{shown}");
    assert_eq!(page["next_page_arguments"]["start_line"], shown + 1);
    assert!(page["page_cut"].is_string());

    fs::write(root.join("deploy.sh"), "#!/bin/sh\r\necho hi\r\n").unwrap();
    let read: serde_json::Value =
        serde_json::from_str(&ok(&workspace, "read_file", json!({"path":"deploy.sh"})).output)
            .unwrap();
    assert_eq!(read["line_endings"], "crlf");
    ok(
        &workspace,
        "write_file",
        json!({"path":"deploy.sh","content":"#!/bin/sh\necho hi\n","line_endings":"lf"}),
    );
    assert_eq!(
        fs::read_to_string(root.join("deploy.sh")).unwrap(),
        "#!/bin/sh\necho hi\n"
    );
    fs::remove_dir_all(root).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn a_folder_whose_name_is_not_utf8_is_not_opened_as_a_workspace() {
    use std::os::unix::ffi::OsStrExt;
    let root = fixture();
    let odd = root.join(std::ffi::OsStr::from_bytes(b"\xd6\xd0\xce\xc4"));
    fs::create_dir(&odd).unwrap();
    let error = Workspace::open(&odd).err().unwrap();
    assert!(error.contains("UTF-8"), "{error}");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn documents_and_binaries_are_not_overwritten_with_text_and_marks_and_line_endings_stay() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let document = crate::office::tests::zip(
        &[(
            "word/document.xml",
            "<w:document><w:body><w:p><w:r><w:t>Proposal</w:t></w:r></w:p></w:body></w:document>",
        )],
        &[],
    );
    fs::write(root.join("proposal.docx"), &document).unwrap();
    let read = ok(&workspace, "read_file", json!({"path":"proposal.docx"}));
    assert!(
        read.output.contains("cannot change the document itself"),
        "{}",
        read.output
    );
    let edit = workspace.execute(
        "edit_file",
        &json!({"path":"proposal.docx","old_text":"Proposal","new_text":"Offer"}).to_string(),
    );
    assert!(edit.output.contains("Word 文档"), "{}", edit.output);
    let write = workspace.execute(
        "write_file",
        &json!({"path":"proposal.docx","content":"Offer"}).to_string(),
    );
    assert!(write.output.contains("delete_file"), "{}", write.output);
    fs::write(root.join("logo.bin"), b"\x89PNG\r\n\x1a\n\0\0").unwrap();
    let write = workspace.execute(
        "write_file",
        &json!({"path":"logo.bin","content":"text"}).to_string(),
    );
    assert!(write.output.contains("二进制文件"), "{}", write.output);
    assert_eq!(fs::read(root.join("proposal.docx")).unwrap(), document);

    // A UTF-8 byte order mark is not shown, and stays through edits and rewrites.
    fs::write(
        root.join("setup.ps1"),
        "\u{feff}Write-Host 你好\r\nexit 0\r\n",
    )
    .unwrap();
    let read = ok(&workspace, "read_file", json!({"path":"setup.ps1"}));
    let value: serde_json::Value = serde_json::from_str(&read.output).unwrap();
    assert_eq!(value["content"], "1: Write-Host 你好\n2: exit 0");
    ok(
        &workspace,
        "edit_file",
        json!({"path":"setup.ps1","old_text":"1: Write-Host 你好","new_text":"Write-Host 再见"}),
    );
    assert_eq!(
        fs::read_to_string(root.join("setup.ps1")).unwrap(),
        "\u{feff}Write-Host 再见\r\nexit 0\r\n"
    );
    ok(
        &workspace,
        "write_file",
        json!({"path":"setup.ps1","content":"exit 1\n"}),
    );
    assert_eq!(
        fs::read_to_string(root.join("setup.ps1")).unwrap(),
        "\u{feff}exit 1\r\n"
    );
    // A GBK file with CRLF line endings, rewritten in UTF-8, keeps them.
    fs::write(root.join("run.bat"), b"echo \xd6\xd0\xce\xc4\r\npause\r\n").unwrap();
    ok(
        &workspace,
        "write_file",
        json!({"path":"run.bat","content":"echo 中文\npause\n"}),
    );
    assert_eq!(
        fs::read_to_string(root.join("run.bat")).unwrap(),
        "echo 中文\r\npause\r\n"
    );
    // The result says the file is now in UTF-8; one in UTF-16 is text, not binary.
    fs::write(root.join("again.bat"), b"echo \xd6\xd0\xce\xc4\r\n").unwrap();
    let written = ok(
        &workspace,
        "write_file",
        json!({"path":"again.bat","content":"echo 中文\n"}),
    );
    assert!(
        written
            .output
            .contains("\"encoding\":\"UTF-8, was GB18030\""),
        "{}",
        written.output
    );
    let mut utf16 = vec![0xff, 0xfe];
    utf16.extend("名称\r\n".encode_utf16().flat_map(u16::to_le_bytes));
    fs::write(root.join("names.csv"), &utf16).unwrap();
    let written = ok(
        &workspace,
        "write_file",
        json!({"path":"names.csv","content":"名字\n"}),
    );
    assert!(
        written.output.contains("UTF-8, was UTF-16"),
        "{}",
        written.output
    );
    assert_eq!(
        fs::read_to_string(root.join("names.csv")).unwrap(),
        "名字\r\n"
    );
    // Documents that are text themselves, which read_file shows as their words, are
    // not written over with those words either.
    for (name, content) in [
        ("letter.rtf", "{\\rtf1\\ansi {\\b Dear} Sam\\par}"),
        ("note.eml", "From: a@example.com\nSubject: Hi\n\nHello\n"),
    ] {
        fs::write(root.join(name), content).unwrap();
        for append in [false, true] {
            let write = workspace.execute(
                "write_file",
                &json!({"path":name,"content":"Dear Sam","append":append}).to_string(),
            );
            assert!(write.output.contains("delete_file"), "{}", write.output);
        }
        assert_eq!(fs::read_to_string(root.join(name)).unwrap(), content);
    }
    // A text file that only shares a document's name, as a ROS message does, is not one.
    fs::write(root.join("Point.msg"), "float64 x\n").unwrap();
    ok(
        &workspace,
        "write_file",
        json!({"path":"Point.msg","content":"float64 x\nfloat64 y\n"}),
    );
}

#[test]
fn absolute_paths_inside_the_workspace_and_backslashes_name_workspace_files() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    fs::create_dir_all(root.join("src/util")).unwrap();
    let absolute = workspace.root.join("src/util/a.txt");
    ok(
        &workspace,
        "write_file",
        json!({"path":absolute.to_string_lossy(),"content":"a"}),
    );
    assert_eq!(
        fs::read_to_string(root.join("src/util/a.txt")).unwrap(),
        "a"
    );
    let listed = ok(
        &workspace,
        "list_directory",
        json!({"path":workspace.root.to_string_lossy()}),
    );
    assert!(listed.output.contains("src"), "{}", listed.output);
    #[cfg(unix)]
    {
        ok(
            &workspace,
            "write_file",
            json!({"path":"src\\util\\b.txt","content":"b"}),
        );
        assert_eq!(
            fs::read_to_string(root.join("src/util/b.txt")).unwrap(),
            "b"
        );
        // A link to another folder of the workspace, by its absolute path.
        std::os::unix::fs::symlink(workspace.root.join("src/util"), root.join("alias")).unwrap();
        ok(
            &workspace,
            "write_file",
            json!({"path":"alias/new.txt","content":"new"}),
        );
        assert_eq!(
            fs::read_to_string(root.join("src/util/new.txt")).unwrap(),
            "new"
        );
    }
}

#[test]
fn review_fixes_for_crlf_marks_patch_errors_and_large_files() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    // An edit whose old text starts with a line break leaves no stray \r.
    fs::write(
        root.join("app.py"),
        "import os\r\n\r\ndef main():\r\n    pass\r\n",
    )
    .unwrap();
    ok(
        &workspace,
        "edit_file",
        json!({"path":"app.py","old_text":"\ndef main():","new_text":"\ndef helper():\n    pass\n\ndef main():"}),
    );
    assert_eq!(
        fs::read_to_string(root.join("app.py")).unwrap(),
        "import os\r\n\r\ndef helper():\r\n    pass\r\n\r\ndef main():\r\n    pass\r\n"
    );
    // apply_patch reads past a byte order mark, as edit_file does, and keeps it; a
    // workspace path written in full names the same file.
    fs::write(root.join("marked.txt"), "\u{feff}first\nsecond\n").unwrap();
    let absolute = root.join("marked.txt").display().to_string();
    ok(
        &workspace,
        "apply_patch",
        json!({"edits":[{"path":absolute,"old_text":"1: first","new_text":"one"}]}),
    );
    assert_eq!(
        fs::read_to_string(root.join("marked.txt")).unwrap(),
        "\u{feff}one\nsecond\n"
    );
    // A failing edit says which one it is.
    let failed = workspace.execute(
        "apply_patch",
        &json!({"edits":[
            {"path":"marked.txt","old_text":"one","new_text":"1"},
            {"path":"app.py","old_text":"MISSING","new_text":"x"}
        ]})
        .to_string(),
    );
    assert!(
        failed.output.contains("edits[1]") && failed.output.contains("app.py"),
        "{}",
        failed.output
    );
    // A text file over 1 MiB is not rewritten from memory.
    let big = "line\n".repeat(300_000);
    fs::write(root.join("big.txt"), &big).unwrap();
    let refused = workspace.execute(
        "write_file",
        &json!({"path":"big.txt","content":"short"}).to_string(),
    );
    assert!(refused.output.contains("error"), "{}", refused.output);
    assert_eq!(fs::read_to_string(root.join("big.txt")).unwrap(), big);
    // A path ending in a separator names a folder, also when the folder above it exists.
    fs::create_dir(root.join("src")).unwrap();
    let folder = workspace.execute(
        "write_file",
        &json!({"path":"src/new/","content":"x"}).to_string(),
    );
    assert!(folder.output.contains("error"), "{}", folder.output);
    assert!(!root.join("src/new").exists());
}

#[test]
fn notebooks_are_read_without_their_pictures_and_edited_whole() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let plot = "iVBORw0KGgo".repeat(400);
    let notebook = crate::office::tests::notebook_with_plot(&plot);
    fs::write(root.join("analysis.ipynb"), &notebook).unwrap();
    let read = ok(&workspace, "read_file", json!({"path":"analysis.ipynb"}));
    let value: serde_json::Value = serde_json::from_str(&read.output).unwrap();
    let content = value["content"].as_str().unwrap();
    assert!(
        content.contains(r#"10:       "image/png": "[5 KB of base64 left out]","#),
        "{content}"
    );
    assert!(!content.contains("iVBOR"));
    assert!(value["notebook"].as_str().unwrap().contains("edit_file"));
    ok(
        &workspace,
        "edit_file",
        json!({"path":"analysis.ipynb","old_text":"plt.plot([1, 2, 3])","new_text":"plt.plot([3, 2, 1])"}),
    );
    let edited = fs::read_to_string(root.join("analysis.ipynb")).unwrap();
    assert_eq!(edited, notebook.replace("[1, 2, 3]", "[3, 2, 1]"));
    // A notebook larger than edit_file takes is changed some other way.
    let large = crate::office::tests::notebook_with_plot(&"iVBORw0KGgo".repeat(200_000));
    fs::write(root.join("large.ipynb"), &large).unwrap();
    let read = ok(&workspace, "read_file", json!({"path":"large.ipynb"}));
    let value: serde_json::Value = serde_json::from_str(&read.output).unwrap();
    let note = value["notebook"].as_str().unwrap();
    assert!(
        note.contains("run_command") && !note.contains("Change the notebook with edit_file"),
        "{note}"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn numbers_and_yes_or_no_written_as_text_are_read_as_meant() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let lines: String = (1..=10).map(|line| format!("line {line}\n")).collect();
    fs::write(root.join("notes.txt"), &lines).unwrap();
    // As smaller models write them: a number in a string, or with a zero fraction.
    for (start, count) in [(json!("4"), json!("2")), (json!(4.0), json!(2))] {
        let read = ok(
            &workspace,
            "read_file",
            json!({"path":"notes.txt","start_line":start,"line_count":count}),
        );
        let value: serde_json::Value = serde_json::from_str(&read.output).unwrap();
        assert_eq!(value["content"], "4: line 4\n5: line 5", "{}", read.output);
    }
    // "append": "true" adds to the file rather than replacing it.
    ok(
        &workspace,
        "write_file",
        json!({"path":"notes.txt","content":"line 11\n","append":"true"}),
    );
    let written = fs::read_to_string(root.join("notes.txt")).unwrap();
    assert!(
        written.starts_with("line 1\n") && written.ends_with("line 10\nline 11\n"),
        "{written}"
    );

    // Arguments encoded twice, or none at all.
    let twice =
        serde_json::to_string(&json!({"path":"notes.txt","line_count":1}).to_string()).unwrap();
    let read = workspace.execute("read_file", &twice);
    assert!(read.output.contains("1: line 1"), "{}", read.output);
    assert_eq!(crate::workspace::tools::arguments(" ").unwrap(), json!({}));
    assert!(crate::workspace::tools::arguments("\"just text\"").is_err());

    use crate::workspace::tools::{boolean, whole_number};
    assert_eq!(whole_number(&json!(" 12 ")), Some(12));
    assert_eq!(whole_number(&json!(-1)), None);
    assert_eq!(whole_number(&json!(2.5)), None);
    assert_eq!(whole_number(&json!("ten")), None);
    assert_eq!(boolean(&json!("False")), Some(false));
    assert_eq!(boolean(&json!("yes please")), None);
    assert_eq!(boolean(&json!(1)), None);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn json_arguments_as_smaller_models_get_them_wrong_are_mended_where_the_meaning_is_plain() {
    use crate::workspace::tools::arguments;
    let mended = [
        // Fenced as a Markdown code block.
        (
            "```json\n{\"path\":\"a.txt\"}\n```",
            json!({"path":"a.txt"}),
        ),
        // A line break and a tab typed as is in a string.
        (
            "{\"path\":\"a.txt\",\"content\":\"one\ntwo\tthree\"}",
            json!({"path":"a.txt","content":"one\ntwo\tthree"}),
        ),
        // A backslash that escapes nothing, as in a regular expression.
        (
            r#"{"pattern":"\.rs$","glob":"*.rs"}"#,
            json!({"pattern":"\\.rs$","glob":"*.rs"}),
        ),
        // `\b`, and `\u` with no code after it, are meant as written in such text.
        (
            r#"{"pattern":"\bfn\s+main\b","regex":true}"#,
            json!({"pattern":"\\bfn\\s+main\\b","regex":true}),
        ),
        (r#"{"path":"C:\users\x"}"#, json!({"path":"C:\\users\\x"})),
        // Commas before closing brackets.
        (
            "{\"edits\":[{\"path\":\"a\",},],}",
            json!({"edits":[{"path":"a"}]}),
        ),
        // Text after the object.
        ("{\"path\":\"a.txt\"}</tool_call>", json!({"path":"a.txt"})),
        ("{\"path\":\"a.txt\"}}", json!({"path":"a.txt"})),
    ];
    for (source, meant) in mended {
        assert_eq!(arguments(source).as_ref(), Ok(&meant), "{source}");
    }
    // Commas and line breaks inside strings are kept as written.
    assert_eq!(
        arguments("{\"content\":\"a, }\",\"x\":1,}").unwrap(),
        json!({"content":"a, }","x":1})
    );
    // Two calls' arguments run together are not half run; what cannot be mended says why.
    let two = arguments("{\"path\":\"a.txt\"}{\"path\":\"b.txt\"}").unwrap_err();
    assert!(two.contains("不止一个"), "{two}");
    for source in ["{'path': 'a.txt'}", "{\"path\":", "[1]"] {
        let error = arguments(source).unwrap_err();
        assert!(error.contains("JSON"), "{source}: {error}");
    }
}

#[test]
fn text_written_with_its_line_breaks_escaped_twice_is_pointed_out() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let note = |name: &str, args: serde_json::Value| {
        let result = ok(&workspace, name, args);
        let value: serde_json::Value = serde_json::from_str(&result.output).unwrap();
        value["note"].as_str().map(str::to_owned)
    };
    // One long line holding `\n`s, as a model that escaped its line breaks twice writes.
    let told = note(
        "write_file",
        json!({"path":"a.py","content":"import os\\nprint(os.getcwd())\\n"}),
    )
    .unwrap();
    assert!(told.contains("2 处"), "{told}");
    // Real line breaks, and escapes inside the code's own strings, are not.
    assert_eq!(
        note(
            "write_file",
            json!({"path":"b.py","content":"print(\"a\\nb\\nc\")\n"}),
        ),
        None
    );
    assert_eq!(
        note(
            "edit_file",
            json!({"path":"b.py","old_text":"\"a\\nb\\nc\"","new_text":"\"x\\ny\\nz\""}),
        ),
        None
    );
    // Lines replaced by one that holds them escaped are.
    fs::write(root.join("c.txt"), "one\ntwo\nthree\n").unwrap();
    assert!(
        note(
            "edit_file",
            json!({"path":"c.txt","old_text":"one\ntwo\n","new_text":"uno\\ndos\\n"}),
        )
        .is_some()
    );
}

#[test]
fn an_edit_of_every_match_that_would_pass_the_limit_is_refused() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    fs::write(root.join("many.txt"), "a".repeat(300_000)).unwrap();
    for name in ["edit_file", "apply_patch"] {
        let edit =
            json!({"path":"many.txt","old_text":"a","new_text":"bbbbbbbb","replace_all":true});
        let args = if name == "edit_file" {
            edit
        } else {
            json!({"edits":[edit]})
        };
        let result = workspace.execute(name, &args.to_string());
        assert!(
            result.output.contains("超过 1 MiB"),
            "{name}: {}",
            result.output
        );
    }
    assert_eq!(fs::read(root.join("many.txt")).unwrap().len(), 300_000);
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn a_tool_nobody_waits_for_any_more_is_told_to_stop() {
    let root = fixture();
    fs::write(root.join("a.txt"), "a\n").unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let stop = Stop::default();
    let read = r#"{"path":"a.txt"}"#;
    let call = workspace.execute_until("read_file", read, stop.clone(), |_| {});
    let _ = tokio::time::timeout(std::time::Duration::ZERO, call).await;
    assert!(stop.is_set());
    // One told so before it starts does nothing.
    let write = r#"{"path":"b.txt","content":"b"}"#;
    let result = workspace
        .execute_until("write_file", write, stop, |_| {})
        .await;
    assert!(result.output.contains("已停止"), "{}", result.output);
    assert!(result.change.is_none() && !root.join("b.txt").exists());
    fs::remove_dir_all(root).unwrap();
}
