//! Reading back and searching what a frame no longer shows.
use super::*;

/// A conversation of one earlier request whose only round is `calls`, and a new one.
fn earlier(text: &str, calls: &[(&str, Value, String)]) -> Timeline {
    let chat = [
        user("读取"),
        recorded(text, calls),
        assistant("好的"),
        user("now"),
    ];
    opened(&chat, 100_000, None)
}

/// All lines a search found, without their offsets.
fn found_lines(found: &Value) -> Vec<String> {
    found["matches"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|group| group["lines"].as_array().unwrap())
        .map(|line| {
            line.as_str()
                .unwrap()
                .split_once(' ')
                .unwrap()
                .1
                .trim_start()
                .to_owned()
        })
        .collect()
}

#[test]
fn recall_pages_join_back_into_the_exact_record_at_any_page_size() {
    let record = mixed(60);
    let note = "备注 🧭 ".repeat(800);
    let timeline = earlier(
        &note,
        &[(
            "run_command",
            json!({"command": "cat 日本語.txt"}),
            record.clone(),
        )],
    );
    for room in [400, 409, 1000, MIN_SHARE_BYTES, 5000, INLINE_BYTES] {
        for reference in ["tool:0", "request:0/tool:0"] {
            assert_eq!(read_all(&timeline, reference, room), record, "{room}");
        }
        assert_eq!(read_all(&timeline, "note:0", room), note.trim(), "{room}");
    }
    // An offset inside a character is moved back to its start, never forward past it.
    let inside = record
        .char_indices()
        .find(|(_, c)| c.len_utf8() == 4)
        .unwrap()
        .0
        + 2;
    let page = recall(&timeline, json!({"ref": "tool:0", "offset": inside}), 1000);
    let start = page["offset"].as_u64().unwrap() as usize;
    assert!(start < inside && record.is_char_boundary(start));
    assert!(record[start..].starts_with(page["content"].as_str().unwrap()));
    // A page takes no more room than it was given, its escapes counted.
    let quotes = earlier(
        "",
        &[(
            "run_command",
            json!({"command": "x"}),
            "\"\\\n\u{1b}".repeat(9000),
        )],
    );
    for room in [1024, 8192, INLINE_BYTES] {
        let page = quotes.recall(r#"{"ref":"tool:0"}"#, &[], room);
        assert!(weight(&page) <= room, "{} of {room}", weight(&page));
        assert!(weight(&page) > room / 2, "{} of {room}", weight(&page));
    }
}

#[test]
fn a_result_reads_back_as_plain_text() {
    let output = json!({"stdout": "a \"b\"\n\tc\n", "stderr": "", "exit_code": 1}).to_string();
    let matches = json!({"matches": [
        {"path": "a.rs", "line": 12, "text": "fn load() {", "before": ["", "/// Loads."], "after": ["    x"]},
        {"path": "b.rs", "line": 3, "text": "load()"},
        // A match over several lines, of which only the start is shown.
        {"path": "c.rs", "line": 2, "end_line": 5, "text": "struct A {…", "before": ["one"], "after": ["last", "end"]},
    ], "truncated": false})
    .to_string();
    let timeline = earlier(
        "",
        &[
            ("run_command", json!({"command": "x"}), output),
            ("search_files", json!({"pattern": "load"}), matches),
            (
                "edit_file",
                json!({"path": "a.rs", "old_text": "x\ny", "new_text": "z\n"}),
                "{}".into(),
            ),
        ],
    );
    assert_eq!(
        read_all(&timeline, "tool:0", 4096),
        "exit_code: 1\nstderr: \nstdout:\na \"b\"\n\tc\n"
    );
    assert_eq!(
        read_all(&timeline, "tool:1", 4096),
        "matches:\na.rs-10- \na.rs-11- /// Loads.\na.rs:12: fn load() {\na.rs-13-     x\nb.rs:3: load()\nc.rs-1- one\nc.rs:2: struct A {…\nc.rs-6- last\nc.rs-7- end\ntruncated: false"
    );
    // The arguments of a call can be read back too: folded, they are not in view.
    assert_eq!(
        read_all(&timeline, "tool:2/call", 4096),
        "new_text:\nz\n\nold_text:\nx\ny\npath: a.rs"
    );
}

#[test]
fn a_reference_reads_what_it_names_and_an_unknown_one_says_what_there_is() {
    let mut file = Attachment {
        id: "f".into(),
        name: "notes.txt".into(),
        media_type: "text/plain".into(),
        byte_len: 11,
        path: None,
        data: Some(b"MEMO_LINE\n".to_vec().into()),
    };
    let mut request = user("read the notes");
    request.attachments.push(file.clone());
    file.id = "g".into();
    let chat = [
        request,
        recorded("looking", &[read("a.rs", 5), read("b.rs", 5)]),
        recorded("", &[read("c.rs", 5)]),
        assistant("They say MEMO."),
        user("now"),
    ];
    let timeline = opened(&chat, 100_000, None);
    let whole = read_all(&timeline, "request:0", 8192);
    for part in [
        "The user asked:\nread the notes",
        "[Sent files: notes.txt (request:0/file:0)]",
        "The reply:\nThey say MEMO.",
        "[note:0] looking",
        "[tool:2] read_file c.rs (1 lines)",
    ] {
        assert!(whole.contains(part), "{part}: {whole}");
    }
    assert!(read_all(&timeline, "request:0/file:0", 4096).contains("MEMO_LINE"));
    let listed = read_all(&timeline, "tool:1-2", 4096);
    assert!(
        listed.starts_with("[tool:1] read_file b.rs") && listed.contains("[tool:2]"),
        "{listed}"
    );
    assert_eq!(read_all(&timeline, "tool:1-tool:2", 4096), listed);
    for unknown in [
        "tool:3",
        "tool:x",
        "note:2",
        "request:2",
        "request:0/file:1",
        "tool:5-9",
        "",
        "tool",
    ] {
        let error = recall(&timeline, json!({"ref": unknown}), 4096)["error"].to_string();
        assert!(
            error.contains("tool:0 to tool:2, note:0 to note:1, request:0 to request:1"),
            "{unknown}: {error}"
        );
    }
}

#[test]
fn a_search_finds_a_phrase_then_a_pattern_then_the_words() {
    let log = "Compiling crate\nwarning: unused `x`\nerror[E0308]: mismatched types in parser\n";
    let timeline = earlier(
        "the parser is what fails",
        &[
            (
                "run_command",
                json!({"command": "cargo build --all"}),
                json!({"stdout": log, "exit_code": 101}).to_string(),
            ),
            (
                "write_file",
                json!({"path": "plan.md", "content": "Load balancer\nfn load(path)\nfn save(path)"}),
                "{}".into(),
            ),
        ],
    );
    let ask = |query: &str| recall(&timeline, json!({"query": query}), 8192);
    // As it is, whatever its case, brackets and all.
    let found = ask("ERROR[e0308]");
    assert_eq!(found["total_matches"], 1, "{found}");
    assert!(found.get("note").is_none(), "{found}");
    assert_eq!(found["matches"][0]["ref"], "tool:0");
    assert_eq!(
        found["matches"][0]["call"],
        "run_command `cargo build --all` -> exit 101: Compiling crate | warning: unused `x` | \
         error[E0308]: mismatched types in parser"
    );
    // With the lines around it when there are only a few.
    assert_eq!(
        found_lines(&found),
        [
            "Compiling crate",
            "warning: unused `x`",
            "> error[E0308]: mismatched types in parser",
            ""
        ]
    );
    // What a call was given is searched as well as what it returned.
    let found = ask("fn (load|save)");
    assert_eq!(
        (&found["total_matches"], &found["matches"][0]["ref"]),
        (&json!(2), &json!("tool:1/call"))
    );
    assert!(
        found["note"]
            .as_str()
            .unwrap()
            .contains("regular expression"),
        "{found}"
    );
    // Words in another order, then as many of them as some line has.
    let found = ask("parser types mismatched");
    assert_eq!(found["total_matches"], 1, "{found}");
    assert!(
        found["note"].as_str().unwrap().contains("all of its words"),
        "{found}"
    );
    let found = ask("parser lifetime");
    assert_eq!(found["total_matches"], 2, "{found}");
    assert!(
        found["note"].as_str().unwrap().contains("1 of 2"),
        "{found}"
    );
    assert_eq!(found["matches"][1]["ref"], "note:0", "{found}");
    // An invalid pattern is only text.
    let found = ask("load(");
    assert_eq!(found["total_matches"], 1, "{found}");
    let nothing = ask("zebra");
    assert_eq!(nothing["total_matches"], 0);
    assert!(
        nothing["note"].as_str().unwrap().contains("workspace"),
        "{nothing}"
    );
    // Within one reference only.
    let within = recall(&timeline, json!({"query": "load", "ref": "tool:0"}), 8192);
    assert_eq!(within["total_matches"], 0, "{within}");
}

#[test]
fn a_search_gives_the_newest_first_and_pages_through_the_rest() {
    let round = |i: usize| {
        recorded(
            "",
            &[(
                "run_command",
                json!({"command": "date"}),
                format!("NEEDLE {i} {}", "z".repeat(400)),
            )],
        )
    };
    let mut chat = vec![user("go")];
    chat.extend((0..40).map(round));
    chat.push(assistant("done"));
    chat.push(user("now"));
    let timeline = opened(&chat, 100_000, None);
    let (mut seen, mut offset) = (Vec::new(), 0);
    loop {
        let found = recall(
            &timeline,
            json!({"query": "needle", "offset": offset}),
            4096,
        );
        assert_eq!(found["total_matches"], 40, "{found}");
        assert!(
            weight(&found.to_string()) <= 4096 + 200,
            "{}",
            weight(&found.to_string())
        );
        for group in found["matches"].as_array().unwrap() {
            seen.push(group["ref"].as_str().unwrap().to_owned());
        }
        match found["next_offset"].as_u64() {
            Some(next) => offset = next as usize,
            None => break,
        }
    }
    let expected: Vec<String> = (0..40).rev().map(|i| format!("tool:{i}")).collect();
    assert_eq!(seen, expected);
}

#[test]
fn a_search_shows_the_match_in_a_long_line_and_where_to_read_on() {
    let paragraph = format!(
        "{}关键配置项是端口八零八零{}",
        "这是一个很长的中文段落，用来描述系统的行为和各种细节。".repeat(8),
        "各种细节和注意事项都写在这里，读者需要仔细阅读。".repeat(8)
    );
    let ascii = format!("{}NEEDLE_X{}", "a".repeat(900), "b".repeat(900));
    let text = format!("{paragraph}\n{ascii}\n");
    let timeline = earlier(
        "",
        &[("run_command", json!({"command": "cat"}), text.clone())],
    );
    for (query, expected) in [
        ("端口八零八零", "关键配置项是端口八零八零"),
        ("needle_x", "NEEDLE_X"),
    ] {
        let found = recall(&timeline, json!({ "query": query }), 8192);
        let lines = found_lines(&found);
        let line = lines.iter().find(|line| line.starts_with("> ")).unwrap();
        assert!(line.contains(expected), "{query}: {line}");
        assert!(weight(line) < 900, "{}", weight(line));
        assert!(line.contains("bytes before"), "{line}");
        // The rest of the line starts where it says.
        let next = line.split("\"offset\":").nth(1).unwrap();
        let next: usize = next.split('}').next().unwrap().parse().unwrap();
        let shown = line
            .split(" [... ")
            .nth(1)
            .unwrap()
            .split("...] ")
            .nth(1)
            .unwrap();
        assert!(text[..next].ends_with(shown), "{next}: {shown}");
        let read = recall(&timeline, json!({"ref": "tool:0", "offset": next}), 2048);
        assert!(text[next..].starts_with(read["content"].as_str().unwrap()));
    }
    // The offset before a match is where its line starts, in a result read as text too.
    let log = format!("{}found \"it\" here\nnext line\n", "x\n".repeat(300));
    let timeline = earlier(
        "",
        &[(
            "run_command",
            json!({"command": "x"}),
            json!({"stdout": log}).to_string(),
        )],
    );
    let found = recall(&timeline, json!({"query": "found \"it\""}), 8192);
    let line = found["matches"][0]["lines"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|line| line.as_str().unwrap().split_once(" > "))
        .unwrap();
    let offset: usize = line.0.strip_prefix('@').unwrap().parse().unwrap();
    let read = recall(&timeline, json!({"ref": "tool:0", "offset": offset}), 2048);
    assert!(
        read["content"]
            .as_str()
            .unwrap()
            .starts_with("found \"it\" here\nnext line"),
        "{read}"
    );
}

#[test]
fn a_file_read_back_says_when_it_was_changed_since() {
    let chat = [
        user("edit"),
        recorded("", &[read("a.rs", 5), read("b.rs", 5)]),
        recorded(
            "",
            &[(
                "edit_file",
                json!({"path": "a.rs", "old_text": "x", "new_text": "y"}),
                "{}".into(),
            )],
        ),
        recorded(
            "",
            &[(
                "edit_file",
                json!({"path": "b.rs", "old_text": "x", "new_text": "y"}),
                json!({"error": "no match"}).to_string(),
            )],
        ),
        assistant("done"),
        user("now"),
    ];
    let timeline = opened(&chat, 100_000, None);
    let page = recall(&timeline, json!({"ref": "tool:0"}), 4096);
    assert!(
        page["note"]
            .as_str()
            .unwrap()
            .contains("changed after this was read, by tool:2."),
        "{page}"
    );
    assert!(
        recall(&timeline, json!({"ref": "tool:1"}), 4096)
            .get("note")
            .is_none()
    );
}

/// A chat whose first request ran one tool and recorded `output` as its result.
fn chat_with_tool_result(output: &str, confirmed: bool) -> crate::domain::Chat {
    use crate::domain::execution::{Step, StepKind, StepStatus};
    let mut chat = crate::domain::Chat::new(1);
    chat.set_workspace(Some(std::env::temp_dir()));
    chat.begin("运行命令".into());
    chat.start_trace(1);
    let recorded = |index: u64, command: &str| RecordedCall {
        index,
        id: format!("call-{index}"),
        name: "run_command".into(),
        arguments: json!({ "command": command }).to_string(),
    };
    let mut model = Step::new("model:1".into(), StepKind::Model, "Model".into());
    model.turn = Some(RecordedTurn {
        calls: vec![recorded(0, "./build.sh"), recorded(1, "./deploy.sh")],
        ..said("")
    });
    model.finish(StepStatus::Completed, "模型已完成");
    chat.update_step(1, model);
    let mut tool = Step::new("tool:1:0".into(), StepKind::Tool, "运行命令".into());
    tool.arguments = r#"{"command":"./build.sh"}"#.into();
    tool.output = output.into();
    if confirmed {
        tool.result_confirmed = true;
        tool.finish(StepStatus::Completed, "完成");
    }
    chat.update_step(1, tool);
    chat
}

#[test]
fn an_earlier_tool_record_survives_save_and_reload_and_is_recalled_byte_for_byte() {
    let record = json!({"stdout": mixed(500), "stderr": "", "exit_code": 0}).to_string();
    let mut chat = chat_with_tool_result(&record, true);
    chat.append_answer("构建完成");
    chat.finish(None);
    chat.begin("上一次构建输出了什么？".into());
    let directory = tempfile::tempdir().unwrap();
    let store = crate::storage::Store::new(directory.path().join("state.sqlite3"));
    store
        .save(&crate::domain::SavedState {
            chats: vec![chat],
            ..Default::default()
        })
        .unwrap();
    let loaded = crate::storage::Store::new(store.path.clone())
        .load()
        .unwrap();
    let timeline = opened(&loaded.chats[0].context(), 100_000, None);
    assert_eq!(read_all(&timeline, "tool:0", 1024), readable(&record));
}

#[test]
fn the_results_of_an_interrupted_request_stay_reachable_in_the_next_one() {
    use crate::domain::execution::{Step, StepKind};
    // A request that ran `write_file` (confirmed) and then a command that was still
    // running, its last progress recorded, when it ended without a reply: stopped by the
    // user, or failed (say, retries exhausted).
    for error in [None, Some("模型连接提前结束")] {
        let written = json!({"path":"notes/计划.md","bytes":12}).to_string();
        let mut chat = chat_with_tool_result(&written, true);
        let mut running = Step::new("tool:1:1".into(), StepKind::Tool, "运行命令".into());
        running.arguments = r#"{"command":"./deploy.sh"}"#.into();
        running.output =
            json!({"stdout":"uploading 3/40","stderr":"","running":true,"truncated":false})
                .to_string();
        chat.update_step(1, running);
        // The reply text arrives only with the final answer, so an interrupted request
        // leaves its assistant message empty.
        assert!(chat.messages.last().unwrap().content.is_empty());
        chat.finish(error.map(str::to_owned));
        chat.begin("继续".into());
        let timeline = opened(&chat.context(), 100_000, None);
        // The write already happened: a later request must be able to learn that instead
        // of repeating it.
        assert_eq!(read_all(&timeline, "tool:0", 4096), readable(&written));
        // The command never returned: its progress is not its result.
        let running = read_all(&timeline, "tool:1", 4096);
        assert!(running.contains("execution_status: unknown"), "{running}");
        assert!(running.contains("uploading 3/40"), "{running}");
        // The frame says how it ended.
        let mark = if error.is_some() {
            "ended with an error"
        } else {
            "stopped this reply"
        };
        assert!(encoded(&timeline.messages().0).concat().contains(mark));
    }
}

#[test]
fn the_files_a_command_changed_or_created_count_as_changed_by_it() {
    let result = json!({"exit_code": 1, "error": "x", "files_changed": 3,
        "changed_paths": ["a.rs", "b.rs"], "files_created": ["c.rs"]});
    let changed = super::super::label::changed("run_command", &json!({"command": "make"}), &result);
    assert_eq!(changed, ["a.rs", "b.rs", "c.rs"]);
}

#[test]
fn a_file_a_patch_moved_counts_as_changed_under_both_its_names() {
    let result = json!({"patched_files": 2, "files": [
        {"path": "a.rs", "done": "updated"},
        {"path": "new/b.rs", "done": "moved", "moved_from": "b.rs"}]});
    let changed = super::super::label::changed("apply_patch", &json!({"patch": "…"}), &result);
    assert_eq!(changed, ["a.rs", "b.rs", "new/b.rs"]);
}
