use super::*;
use serde_json::Value;

fn call(workspace: &Workspace, name: &str, args: Value) -> Value {
    let result = workspace.execute(name, &args.to_string());
    serde_json::from_str(&result.output).unwrap()
}

fn done(workspace: &Workspace, name: &str, args: Value) -> Value {
    let output = call(workspace, name, args);
    assert!(output.get("error").is_none(), "{name}: {output}");
    output
}

fn refused(workspace: &Workspace, name: &str, args: Value) -> String {
    let output = call(workspace, name, args);
    output["error"].as_str().unwrap_or_default().to_owned()
}

/// What a result tells of an edit: replacements, where they are, lines added, removed.
fn told(output: &Value) -> (u64, &str, u64, u64) {
    (
        output["replacements"].as_u64().unwrap(),
        output["at_lines"].as_str().unwrap(),
        output["lines_added"].as_u64().unwrap(),
        output["lines_removed"].as_u64().unwrap(),
    )
}

#[test]
fn an_edit_tells_where_its_text_is_now_and_how_many_lines_changed() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let rows: String = (1..=40).map(|n| format!("row {n}\n")).collect();
    let edit = |before: &str, old: &str, new: &str, all: bool| {
        fs::write(root.join("a.txt"), before).unwrap();
        done(
            &workspace,
            "edit_file",
            json!({"path":"a.txt","old_text":old,"new_text":new,"replace_all":all}),
        )
    };
    // Within a line, lines put in, lines taken out, and lines that stay around a change.
    let output = edit(&rows, "row 7\n", "row seven\n", false);
    assert_eq!(output["path"], "a.txt");
    assert_eq!(told(&output), (1, "7", 1, 1));
    let output = edit(&rows, "row 7", "row 7\nand\nmore", false);
    assert_eq!(told(&output), (1, "7-9", 2, 0));
    let output = edit(&rows, "row 7\nrow 8\nrow 9\n", "", false);
    assert_eq!(told(&output), (1, "7", 0, 3));
    let output = edit(&rows, "row 7\nrow 8\nrow 9\n", "row 7\nX\nrow 9\n", false);
    assert_eq!(told(&output), (1, "7-9", 1, 1));
    // Every match counts, lines next to each other as one stretch.
    let output = edit("a\na\nb\na\nb\n", "a", "c", true);
    assert_eq!(told(&output), (3, "1-2, 4", 3, 3));
    let output = edit(&"a\nb\n".repeat(30), "a", "c", true);
    assert_eq!(
        told(&output),
        (30, "1, 3, 5, 7, 9, 11, 13, 15, 17, 19 and 20 more", 30, 30)
    );
    // Found with the spaces at line ends left out, by read_file's numbers, and in a file
    // with a byte order mark and CRLF line endings.
    let output = edit("one\ntwo  \nthree\n", "one\ntwo\n", "one\n2\ntwo\n", false);
    assert_eq!(told(&output).1, "1-3");
    let output = edit("x\nx\nx\n", "2: x", "y\nz", false);
    assert_eq!(told(&output), (1, "2-3", 2, 1));
    let output = edit("\u{feff}one\r\ntwo\r\n", "two\n", "2\n3\n", false);
    assert_eq!(told(&output), (1, "2-3", 2, 1));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_batch_tells_where_the_text_of_each_edit_ended_up() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let rows: String = (1..=20).map(|n| format!("row {n}\n")).collect();
    fs::write(root.join("a.txt"), &rows).unwrap();
    fs::write(root.join("b.txt"), "one\ntwo\n").unwrap();
    let output = done(
        &workspace,
        "apply_patch",
        json!({"edits":[
            {"path":"a.txt","old_text":"row 10\n","new_text":"ten\nten and a half\n"},
            {"path":"b.txt","old_text":"two","new_text":"2"},
            // Moves the first edit's lines down, and the last falls within them.
            {"path":"a.txt","old_text":"row 2\n","new_text":"two\ntwo and a half\ntwo and more\n"},
            {"path":"a.txt","old_text":"half\nrow 11","new_text":"half\neleven\ntwelve"},
        ]}),
    );
    assert_eq!(output["patched_files"], 2);
    assert_eq!(output["edits"], 4);
    let text = fs::read_to_string(root.join("a.txt")).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[1..4], ["two", "two and a half", "two and more"]);
    assert_eq!(lines[11..15], ["ten", "ten and a half", "eleven", "twelve"]);
    let files = output["files"].as_array().unwrap();
    assert_eq!(files.len(), 2, "{output}");
    assert_eq!(files[0]["path"], "a.txt");
    assert_eq!(told(&files[0]), (3, "2-4, 12-15", 7, 3));
    assert_eq!(files[1]["path"], "b.txt");
    assert_eq!(told(&files[1]), (1, "2", 1, 1));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn an_edit_that_would_change_nothing_is_refused_and_says_so() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
    for (old, new) in [
        ("two", "two"),
        // Not in the file either: that they are the same is what to say first.
        ("ten", "ten"),
        ("2: two", "two"),
        ("two  \n", "two\n"),
    ] {
        let edit = json!({"path":"a.txt","old_text":old,"new_text":new});
        let error = refused(&workspace, "edit_file", edit.clone());
        assert!(error.contains("相同"), "{old:?}: {error}");
        let error = refused(
            &workspace,
            "apply_patch",
            json!({"edits":[{"path":"a.txt","old_text":"one","new_text":"1"},edit]}),
        );
        assert!(
            error.contains("edits[1]") && error.contains("相同"),
            "{error}"
        );
    }
    assert_eq!(
        fs::read_to_string(root.join("a.txt")).unwrap(),
        "one\ntwo\n"
    );
    // Writing what is there is told as well.
    let output = done(
        &workspace,
        "write_file",
        json!({"path":"a.txt","content":"one\ntwo\n"}),
    );
    assert_eq!(output["note"], "The file already held exactly this.");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_text_found_in_several_places_is_named_by_its_lines() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let error = |text: &str, old: &str| {
        fs::write(root.join("a.txt"), text).unwrap();
        refused(
            &workspace,
            "edit_file",
            json!({"path":"a.txt","old_text":old,"new_text":"z"}),
        )
    };
    let told = error("x\nab\nx x\nab\nx\n", "x");
    assert!(told.contains("匹配 4 处（第 1, 3, 5 行）"), "{told}");
    // With the spaces at line ends left out.
    let told = error("ab  \nx\nab \n", "ab\n");
    assert!(told.contains("匹配 2 处（第 1, 3 行）"), "{told}");
    let told = error(&"x\n".repeat(50), "x");
    assert!(
        told.contains("匹配 50 处（第 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, … 行）"),
        "{told}"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_text_that_is_not_there_is_answered_with_the_closest_place() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let mut code = String::new();
    for n in 1..=30 {
        code += &format!("fn step_{n}() {{\n    check();\n    run({n});\n}}\n\n");
    }
    code += "fn finish(report: &Report) {\n    let total = report.total();\n    print(total, report.name());\n}\n";
    fs::write(root.join("lib.rs"), &code).unwrap();
    fs::write(
        root.join("说明.txt"),
        "第一章：安装\n第二章：如何配置网络代理\n第三章：常见问题\n",
    )
    .unwrap();
    let error = |path: &str, old: &str| {
        refused(
            &workspace,
            "edit_file",
            json!({"path":path,"old_text":old,"new_text":"z"}),
        )
    };
    // The first line is not as in the file, the ones after it are, one of them only here.
    let told = error(
        "lib.rs",
        "fn finish(r: &Report) {\n    let total = report.total();\n    print(total);\n}",
    );
    assert!(
        told.contains("第 151–154 行")
            && told.contains("fn finish(report: &Report) {\n    let total = report.total();\n    print(total, report.name());\n}"),
        "{told}"
    );
    // One line, a little different.
    let told = error("lib.rs", "    print(total, report.title());");
    assert!(
        told.contains("第 153–153 行") && told.contains("print(total, report.name());"),
        "{told}"
    );
    let told = error("说明.txt", "第二章：如何配置代理");
    assert!(
        told.contains("第 2–2 行") && told.contains("第二章：如何配置网络代理"),
        "{told}"
    );
    // Nothing like it: no place is made up.
    let told = error("lib.rs", "import numpy as np");
    assert!(
        told.contains("未找到 old_text") && !told.contains("最接近"),
        "{told}"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn writing_over_what_was_not_read_or_has_changed_says_what_was_replaced() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let write = |path: &str, content: &str| {
        done(
            &workspace,
            "write_file",
            json!({"path":path,"content":content}),
        )
    };
    let read = |path: &str| done(&workspace, "read_file", json!({"path":path}));
    // New, and written again: nothing to say.
    for content in ["1\n", "2\n"] {
        assert!(write("new.txt", content).get("note").is_none());
    }
    // There already, and never read.
    fs::write(root.join("notes.txt"), "a\nb\nc\n").unwrap();
    let output = write("notes.txt", "d\n");
    assert_eq!(
        output["note"],
        "This replaced a file that had not been read with read_file in this session: 3 lines, 6 bytes. If that was not meant, tell the user, who can undo it."
    );
    assert_eq!(
        (&output["lines_added"], &output["lines_removed"]),
        (&json!(1), &json!(3))
    );
    // Read, then changed by somebody else.
    read("notes.txt");
    assert!(write("notes.txt", "e\n").get("note").is_none());
    fs::write(root.join("notes.txt"), "e\nby the user\n").unwrap();
    let output = write("notes.txt", "f\n");
    assert_eq!(
        output["note"],
        "The file had changed since it was last read or written here, and this replaced it: 2 lines, 14 bytes. If that was not meant, tell the user, who can undo it."
    );
    // An edit and what is added keep what is known of a file, and do not stand for
    // reading one.
    let edit = |path: &str, old: &str, new: &str| {
        done(
            &workspace,
            "edit_file",
            json!({"path":path,"old_text":old,"new_text":new}),
        )
    };
    edit("notes.txt", "f", "g");
    done(
        &workspace,
        "apply_patch",
        json!({"edits":[{"path":"notes.txt","old_text":"g","new_text":"h"}]}),
    );
    done(
        &workspace,
        "write_file",
        json!({"path":"notes.txt","content":"i\n","append":true}),
    );
    assert!(write("notes.txt", "j\n").get("note").is_none());
    fs::write(root.join("other.txt"), "k\nl\n").unwrap();
    edit("other.txt", "k", "m");
    let output = write("other.txt", "n\n");
    assert!(
        output["note"]
            .as_str()
            .unwrap()
            .contains("had not been read"),
        "{output}"
    );
    // One in another encoding, which undo cannot put back.
    fs::write(root.join("gbk.txt"), b"\xc4\xe3\xba\xc3\xca\xc0\xbd\xe7\n").unwrap();
    let output = write("gbk.txt", "o\n");
    assert_eq!(output["not_undoable"], 1);
    assert!(
        output["note"]
            .as_str()
            .unwrap()
            .ends_with("1 line, 9 bytes. If that was not meant, tell the user."),
        "{output}"
    );
    // An empty file held nothing.
    fs::write(root.join("empty.txt"), "").unwrap();
    assert!(write("empty.txt", "p\n").get("note").is_none());
    // Each chat has its own.
    let other = Workspace::open(&root).unwrap();
    let output = done(
        &other,
        "write_file",
        json!({"path":"new.txt","content":"3\n"}),
    );
    assert!(output["note"].is_string(), "{output}");
    fs::remove_dir_all(root).unwrap();
}
