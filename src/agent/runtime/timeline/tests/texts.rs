//! What a result looks like when it does not fit, and the line it folds into.
use super::*;

#[test]
fn head_tail_and_clip_never_split_a_character_or_lose_a_byte() {
    let text = mixed(3);
    let total = weight(&text);
    for bytes in 0..=total + 1 {
        let h = head(&text, bytes);
        assert!(weight(h) <= bytes && text.starts_with(h), "head {bytes}");
        // At most one character short of the budget; the heaviest weighs 4 + 4.
        assert!(bytes.min(total) - weight(h) < 8, "head {bytes}");
        let t = tail(&text, bytes);
        assert!(weight(t) <= bytes && text.ends_with(t), "tail {bytes}");
        assert!(bytes.min(total) - weight(t) < 8, "tail {bytes}");
        let clipped = clip(&text, bytes, "tool:0");
        if total <= bytes {
            assert_eq!(clipped, text);
            continue;
        }
        let (kept_head, rest) = clipped.split_once("\n[... ").unwrap();
        let kept_tail = rest.split_once("...]\n").unwrap().1;
        assert!(text.starts_with(kept_head), "clip {bytes}");
        assert!(text.ends_with(kept_tail), "clip {bytes}");
        assert!(
            weight(kept_head) + weight(kept_tail) <= bytes,
            "clip {bytes}"
        );
        // Head, omitted middle and tail account for every byte of the record.
        assert_eq!(
            kept_head.len() + omitted(&clipped) + kept_tail.len(),
            text.len(),
            "clip {bytes}"
        );
    }
}

#[test]
fn ascii_text_is_cut_exactly_where_a_byte_cap_cuts_it() {
    let text = "fn main() { println!(\"{}\", 42); }\n".repeat(40);
    for bytes in 0..=text.len() + 1 {
        let end = bytes.min(text.len());
        assert_eq!(head(&text, bytes), &text[..end], "head {bytes}");
        assert_eq!(
            tail(&text, bytes),
            &text[text.len() - end..],
            "tail {bytes}"
        );
    }
    assert_eq!(weight(&text), text.len());
}

#[test]
fn dense_text_is_cut_to_the_same_estimated_tokens_as_ascii() {
    let chinese = "中文长行没有换行符，".repeat(4000);
    let english = "x".repeat(chinese.len());
    for cap in [4096, 32 * 1024] {
        let tokens = |text: &str| estimate_tokens(&clip(text, cap, "tool:0"));
        // Within a marker line of cap / 4 tokens, whatever the script.
        for text in [&chinese, &english] {
            assert!(tokens(text) <= cap / 4 + 40, "{} at {cap}", tokens(text));
            assert!(tokens(text) > cap / 4 - 40, "{} at {cap}", tokens(text));
        }
    }
}

#[test]
fn json_or_coloured_text_inside_a_result_keeps_its_share_of_the_cap() {
    // An MCP tool's pretty-printed JSON, wrapped as a string, and build output in
    // colour: mostly quotes, line breaks and escape codes once written as JSON.
    let records: Vec<Value> = (0..3000)
        .map(
            |i| json!({"id": i, "title": format!("Issue {i}"), "state": "open", "labels": ["bug"]}),
        )
        .collect();
    let pretty = serde_json::to_string_pretty(&records).unwrap();
    let coloured: String = (0..2000)
        .map(|i| format!("\u{1b}[32m   Compiling\u{1b}[0m crate{i} v0.1.0\n"))
        .collect();
    for (output, field) in [
        (json!({"result": pretty}).to_string(), "result"),
        (
            json!({"exit_code": 0, "stdout": coloured}).to_string(),
            "stdout",
        ),
    ] {
        for cap in [4096, 16 * 1024, 32 * 1024] {
            let shown = inline(&output, "tool:7", cap);
            assert!(
                weight(&shown) <= cap + cap / 4,
                "{} at {cap}",
                weight(&shown)
            );
            let value: Value = serde_json::from_str(&shown).unwrap();
            let kept = value[field].as_str().unwrap();
            let (head, rest) = kept.split_once("\n[... ").unwrap();
            let tail = rest.split_once("...]\n").unwrap().1;
            assert!(
                head.len() + tail.len() > cap / 3,
                "{field} kept {} of {cap}",
                head.len() + tail.len()
            );
        }
    }
}

#[test]
fn a_clipped_json_result_stays_valid_json_and_keeps_each_field_whole_at_its_ends() {
    let stdout = mixed(400);
    let stderr = "错误：".repeat(3000);
    let output = json!({"stdout": stdout, "stderr": stderr, "exit_code": 1}).to_string();
    for cap in [4096, 4099, 5000, 8191, 32 * 1024] {
        let shown = inline(&output, "tool:7", cap);
        let value: Value = serde_json::from_str(&shown).unwrap();
        assert_eq!(value["exit_code"], 1, "cap {cap}");
        for (key, original) in [("stdout", &stdout), ("stderr", &stderr)] {
            let field = value[key].as_str().unwrap();
            if field.len() == original.len() {
                assert_eq!(field, original);
                continue;
            }
            let (kept_head, rest) = field.split_once("\n[... ").unwrap();
            let kept_tail = rest.split_once("...]\n").unwrap().1;
            assert!(original.starts_with(kept_head), "{key} cap {cap}");
            assert!(original.ends_with(kept_tail), "{key} cap {cap}");
            assert_eq!(
                kept_head.len() + omitted(field) + kept_tail.len(),
                original.len()
            );
            assert!(field.contains(r#"recall {"ref":"tool:7"}"#));
        }
    }
}

#[test]
fn a_long_command_result_keeps_its_exit_code_and_the_end_of_each_stream() {
    let stderr: String = (0..3000)
        .map(|i| format!("   Compiling crate{i}\n"))
        .collect();
    let stderr = format!("{stderr}error[E0425]: cannot find value `x`\n");
    let stdout: String = (0..2000)
        .map(|i| format!("test case_{i} ... ok\n"))
        .collect();
    let stdout = format!("{stdout}test result: FAILED. 1999 passed; 1 failed\n");
    let output =
        json!({"exit_code":101,"stderr":stderr,"stdout":stdout,"timed_out":false}).to_string();
    let shown = inline(&output, "tool:7", INLINE_BYTES);
    assert!(
        shown.len() < INLINE_BYTES + INLINE_BYTES / 4,
        "{}",
        shown.len()
    );
    let value: Value = serde_json::from_str(&shown).unwrap();
    assert_eq!(value["exit_code"], 101);
    assert_eq!(value["timed_out"], false);
    let stderr = value["stderr"].as_str().unwrap();
    let stdout = value["stdout"].as_str().unwrap();
    assert!(stderr.ends_with("cannot find value `x`\n"), "{stderr}");
    assert!(stdout.ends_with("1 failed\n"), "{stdout}");
    assert!(stdout.contains("recall {\"ref\":\"tool:7\"}"), "{stdout}");
    // Folded, the exit code, the error and the summary are what is left of it.
    let line = label(
        7,
        &call(7, "run_command", json!({"command": "cargo test"})),
        &output,
    );
    assert_eq!(
        line.unwrap(),
        "[tool:7] run_command `cargo test` -> exit 101: error[E0425]: cannot find value `x` … \
         test result: FAILED. 1999 passed; 1 failed"
    );
}

#[test]
fn a_web_page_cut_to_its_share_goes_on_where_it_was_cut() {
    let text: String = (0..3000)
        .map(|i| format!("Zeile {i}: große \"Änderung\"\n"))
        .collect();
    let total = text.chars().count();
    let page = json!({
        "url": "https://example.org", "content_type": "text/html",
        "total_chars": total + 500, "text": text, "next_start": total + 100,
    });
    let fetch = call(
        0,
        "fetch_url",
        json!({"url": "https://example.org", "start": 100}),
    );
    let shown = shown::shown(&fetch, &page.to_string(), 0, 8 * 1024);
    assert!(weight(&shown) <= 8 * 1024, "{}", weight(&shown));
    let value: Value = serde_json::from_str(&shown).unwrap();
    let kept = value["text"].as_str().unwrap();
    assert!(text.starts_with(kept) && kept.ends_with('\n'));
    assert!(weight(kept) > 6 * 1024, "{}", weight(kept));
    // The page started at character 100.
    assert_eq!(value["next_start"], 100 + kept.chars().count());
}

#[test]
fn a_long_note_is_cut_on_a_character_and_counts_the_rest_exactly() {
    let text = "注".repeat(1000) + "😀";
    let kept = super::super::label::note(3, &text).unwrap();
    let body = kept
        .strip_prefix("[note:3] ")
        .unwrap()
        .split_once("… [")
        .unwrap();
    assert!(text.starts_with(body.0));
    let rest: usize = body.1.split(' ').next().unwrap().parse().unwrap();
    assert_eq!(body.0.len() + rest, text.len());
}

#[test]
fn a_folded_call_says_what_it_did_and_what_came_of_it() {
    let matches = json!({"matches": [
        {"path": "src/a.rs", "line": 3, "text": "fn load()"},
        {"path": "src/a.rs", "line": 90, "text": "load()"},
        {"path": "src/b.rs", "line": 7, "text": "load()"},
    ]});
    let numbered = "10: a\n11: b\n12: c";
    let cases = [
        (
            "read_file",
            json!({"path": "src/a.rs"}),
            json!({"content": numbered, "start_line": 10, "total_lines": 80}),
            "src/a.rs:10-12 of 80",
        ),
        (
            "read_file",
            json!({"path": "b.txt"}),
            json!({"content": "1: a\n2: b", "start_line": 1, "total_lines": 2}),
            "b.txt (2 lines)",
        ),
        (
            "read_file",
            json!({"path": "c.txt"}),
            json!({"error": "c.txt does not exist"}),
            "c.txt -> failed: c.txt does not exist",
        ),
        (
            "search_files",
            json!({"pattern": "load", "path": "src"}),
            matches,
            "\"load\" in src -> 3 in src/a.rs:3,90 src/b.rs:7",
        ),
        (
            "search_files",
            json!({"pattern": "store", "glob": "*.rs"}),
            json!({"matches": []}),
            "\"store\" (*.rs) -> no matches",
        ),
        (
            "search_files",
            json!({"pattern": "store"}),
            json!({"matches": [], "total_matches": 0, "truncated": true}),
            "\"store\" -> none found before its time was up",
        ),
        (
            "glob_files",
            json!({"pattern": "**/*.toml"}),
            json!({"matches": [], "total": 0, "truncated": true}),
            "**/*.toml -> none found before its time was up",
        ),
        (
            "glob_files",
            json!({"pattern": "**/*.toml"}),
            json!({"matches": ["Cargo.toml", "x/Cargo.toml"]}),
            "**/*.toml -> 2 entries: Cargo.toml, x/Cargo.toml",
        ),
        (
            "edit_file",
            json!({"path": "a.rs", "old_text": "a\nb\nc", "new_text": "a\nx\ny\nc"}),
            json!({"path": "a.rs"}),
            "a.rs -> +2 -1 lines",
        ),
        (
            "apply_patch",
            json!({"edits": [
                {"path": "src/lib.rs", "old_text": "a", "new_text": "b"},
                {"path": "src/x.rs", "old_text": "", "new_text": "b\nc"},
            ]}),
            json!({"patched_files": 2, "edits": 2}),
            "src/lib.rs, src/x.rs -> +3 -1 lines",
        ),
        (
            "write_file",
            json!({"path": "n.md", "content": "a\nb\n"}),
            json!({"path": "n.md", "bytes": 4}),
            "n.md -> 2 lines written",
        ),
        (
            "write_file",
            json!({"path": "n.md", "content": "a\nb\n"}),
            json!({"status": "instructions_loaded", "action_performed": false, "instructions": "Use tabs."}),
            "n.md -> NOT DONE: the folder's rules had to be read first; make the call again\nRules of the folder, still in force:\nUse tabs.",
        ),
        (
            "move_path",
            json!({"source": "a.rs", "destination": "b.rs"}),
            json!({"moved": true}),
            "a.rs -> b.rs",
        ),
        (
            "run_command",
            json!({"command": "ls", "working_directory": "src"}),
            json!({"stdout": "a.rs\nb.rs\n", "stderr": "", "exit_code": 0}),
            "`ls` in src -> exit 0: a.rs | b.rs",
        ),
        (
            "run_command",
            json!({"command": "cargo test"}),
            json!({"stdout": format!("{}test result: ok. 40 passed; 0 failed", "test x ... ok\n".repeat(40)), "stderr": "", "exit_code": 0}),
            "`cargo test` -> exit 0: 41 lines, ending \"test result: ok. 40 passed; 0 failed\"",
        ),
        (
            "run_command",
            json!({"command": "grep -rn timeout src/net/a.rs src"}),
            json!({"stdout": "src/net/a.rs:3:let timeout = self.limits.timeout;\nsrc/net/a.rs:9:timeout\nsrc/main.rs:12: // see https://example.com/a/b.html\nsrc/main.rs:40:5: x\ntests\\net.rs:1:and/or 1/2 e.g. a.b\nBuild.toml\n", "stderr": "", "exit_code": 0}),
            "`grep -rn timeout src/net/a.rs src` -> exit 0: 6 lines; files: src/main.rs, tests\\net.rs, Build.toml",
        ),
        (
            "run_command",
            json!({"command": "find . -name '*.rs'"}),
            json!({"stdout": (0..40).map(|i| format!("./src/module_{i}/lib.rs\n")).collect::<String>(), "stderr": "", "exit_code": 0}),
            "`find . -name '*.rs'` -> exit 0: 40 lines; files: ./src/module_0/lib.rs, \
             ./src/module_1/lib.rs, ./src/module_2/lib.rs, ./src/module_3/lib.rs, \
             ./src/module_4/lib.rs, ./src/module_5/lib.rs, ./src/module_6/lib.rs, \
             ./src/module_7/lib.rs, ./src/module_8/lib.rs, ./src/module_9/lib.rs, …",
        ),
        (
            "run_command",
            json!({"command": "sleep 900"}),
            json!({"stdout": "", "stderr": "", "timed_out": true, "exit_code": null}),
            "`sleep 900` -> timed out",
        ),
        (
            "fetch_url",
            json!({"url": "https://docs.rs/serde"}),
            json!({"title": "serde", "text": "abc", "total_chars": 3}),
            "https://docs.rs/serde -> \"serde\", 3 characters",
        ),
        (
            "web_search",
            json!({"query": "tokio select"}),
            json!({"results": [{"title": "select! in tokio", "url": "https://x"}]}),
            "\"tokio select\" -> 1 result: select! in tokio",
        ),
        (
            "ask_user",
            json!({"questions": [{"id": "db", "question": "Which database?"}]}),
            json!({"questions": [{"id": "db", "question": "Which database?"}],
                   "answers": [{"id": "db", "selected": ["SQLite"], "text": "no server"}]}),
            "-> Which database? \"SQLite; no server\"",
        ),
        (
            "github_create_issue",
            json!({"title": "Crash", "labels": ["bug"]}),
            json!({"number": 7}),
            "{\"labels\":[\"bug\"],\"title\":\"Crash\"} -> {\"number\":7}",
        ),
    ];
    for (name, arguments, result, expected) in cases {
        let line = label(5, &call(0, name, arguments), &result.to_string()).unwrap();
        assert_eq!(line.trim_end(), format!("[tool:5] {name} {expected}"));
    }
    // Reading back what already has its own line leaves none.
    assert_eq!(
        label(5, &call(0, "recall", json!({"ref": "tool:1"})), "{}"),
        None
    );
}

#[test]
fn labels_stay_short_and_whole_whatever_the_call_held() {
    let long = "很长的参数😀 ".repeat(500);
    let files: String = (0..900).map(|i| format!("a/b{i}.rs:{i}: 错误\n")).collect();
    let result = json!({"error": long, "stdout": long, "stderr": files, "exit_code": 3,
        "matches": (0..5).map(|i| json!({"path": format!("{i}/{long}"), "line": i})).collect::<Vec<_>>()});
    for name in [
        "read_file",
        "search_files",
        "glob_files",
        "edit_file",
        "write_file",
        "run_command",
        "fetch_url",
        "web_search",
        "start_process",
        "mcp_tool",
        "move_path",
        "apply_patch",
    ] {
        for arguments in [
            json!({"path": long, "pattern": long, "command": long, "url": long, "query": long,
                   "source": long, "destination": long, "working_directory": long}),
            Value::Null,
            json!([1, 2]),
            json!("text"),
        ] {
            for output in [result.to_string(), long.clone(), String::new(), "[]".into()] {
                let line = label(0, &call(0, name, arguments.clone()), &output).unwrap();
                assert!(line.chars().count() < 800, "{name}: {line}");
                assert!(!line.contains('\n'), "{name}: {line}");
            }
        }
    }
}
