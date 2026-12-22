//! Byte-exactness of the tool record at every boundary the loop cuts it: clipping into
//! the frame, folded notes, recall pages and cross-request recall after a save and a
//! reload. The text mixes ASCII, CJK, emoji (including ZWJ sequences and flags) and
//! combining marks, so every cut position lands inside or between multibyte characters.
//!
//! Also: what happens when the context cannot fit the model's window.
use super::*;

/// `drive_model` with control over the settings; returns the result and the bodies
/// the scripted server received.
fn drive_with(
    configure: impl FnOnce(&mut Settings),
    script: Vec<String>,
    transcript: Vec<Message>,
) -> (Result<String, String>, Vec<Value>) {
    drive_files_with(configure, script, transcript, &[])
}

/// `drive_with` in a workspace holding `files`.
fn drive_files_with(
    configure: impl FnOnce(&mut Settings),
    script: Vec<String>,
    transcript: Vec<Message>,
    files: &[(&str, &str)],
) -> (Result<String, String>, Vec<Value>) {
    let root = tempfile::tempdir().unwrap();
    for (name, content) in files {
        std::fs::write(root.path().join(name), content).unwrap();
    }
    let workspace = crate::workspace::Workspace::open(root.path()).unwrap();
    let tools = SessionTools::new(workspace.clone());
    let (mut settings, server) = scripted_service(
        // A body starting `400:` or `500:` is a refusal of the request with that body.
        script
            .iter()
            .map(|b| {
                if let Some(body) = b.strip_prefix("400:") {
                    ("400 Bad Request", "application/json", body)
                } else if let Some(body) = b.strip_prefix("500:") {
                    ("500 Internal Server Error", "application/json", body)
                } else {
                    ("200 OK", "application/json", b.as_str())
                }
            })
            .collect(),
    );
    set_protocol(&mut settings, inference::Api::Chat);
    settings.model = "fixture".into();
    configure(&mut settings);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let result = runtime.block_on(async {
        tools.prepare().await?;
        let prepared = crate::agent::context::prepare_messages(
            &settings,
            &transcript,
            Some(&workspace),
            Some(&tools),
        )?;
        let mut reporter = Reporter::new(|_| {});
        let mut out = String::new();
        run(
            &settings,
            &prepared,
            &transcript,
            &tools,
            None,
            &mut reporter,
            // The last round's text: what earlier rounds said ends at the paragraph
            // break the loop writes after them.
            &mut |reply| match reply {
                super::Reply::Text(text) if text == "\n\n" => out.clear(),
                reply => crate::agent::session_fixture::apply(&mut out, reply),
            },
        )
        .await
        .map(|()| out)
    });
    // A request refused before any model call leaves the scripted server waiting:
    // release it with empty requests, which are not counted as sent.
    let address = settings
        .connection
        .base_url
        .trim_start_matches("http://")
        .trim_end_matches("/v1")
        .to_owned();
    while !server.is_finished() {
        use std::io::{Read, Write};
        if let Ok(mut stream) = std::net::TcpStream::connect(&address) {
            let _ = stream.write_all(b"POST / HTTP/1.1\r\nContent-Length: 0\r\n\r\n");
            let _ = stream.read_to_end(&mut Vec::new());
        }
    }
    let requests: Vec<String> = server
        .join()
        .unwrap()
        .into_iter()
        .filter(|r| !r.ends_with("\r\n\r\n"))
        .collect();
    (result, bodies(&requests))
}

fn window(tokens: u32) -> impl FnOnce(&mut Settings) {
    move |settings| settings.connection.context_window_tokens = tokens
}

#[test]
fn a_small_window_gets_the_tools_in_short_and_one_too_small_for_them_is_named() {
    let request = || vec![Message::text(Role::User, "看看这个项目")];
    let described = |body: &Value, name: &str| -> String {
        body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["function"]["name"] == name)
            .and_then(|tool| tool["function"]["description"].as_str())
            .unwrap()
            .to_owned()
    };
    // 8K, as llama.cpp and LM Studio are often started with: each tool says what it does.
    let (result, sent) = drive_with(window(8_192), vec![answer("ok")], request());
    assert_eq!(result.unwrap(), "ok");
    assert_eq!(
        described(&sent[0], "run_command"),
        "Run a non-interactive /bin/sh command in the workspace OS filesystem sandbox."
    );
    let glob = described(&sent[0], "glob_files");
    assert!(
        glob.starts_with("Find workspace files with a glob, e.g.") && glob.len() > 40,
        "{glob}"
    );
    // A larger window gets them whole.
    let (_, sent) = drive_with(window(131_072), vec![answer("ok")], request());
    assert!(described(&sent[0], "run_command").contains("start_process"));
    // 4K cannot hold them: the window is named, and nothing is sent.
    let (result, sent) = drive_with(window(4_096), vec![answer("never sent")], request());
    let error = result.unwrap_err();
    assert!(
        error.contains("4096 token") && error.contains("工具说明") && error.contains("16K"),
        "{error}"
    );
    assert!(sent.is_empty(), "{} requests were sent", sent.len());
}

#[test]
fn a_current_request_larger_than_the_window_fails_explicitly_before_any_model_call() {
    let request = "请逐字处理这段材料：".to_owned() + &"材料".repeat(20_000);
    let (result, sent) = drive_with(
        window(32_768),
        vec![answer("never sent")],
        vec![Message::text(Role::User, request)],
    );
    let error = result.unwrap_err();
    assert!(error.contains("上下文上限"), "{error}");
    // Nothing was sent: the request is refused whole, never shortened to fit.
    assert!(sent.is_empty(), "{} requests were sent", sent.len());
}

#[test]
fn a_request_that_fits_is_sent_whole_however_close_to_the_limit() {
    // About 60% of a 32K window's input limit, in CJK, which the estimate counts
    // heavily: it must arrive byte for byte.
    let request = "长请求".repeat(2_500) + "【结尾标记】";
    let (result, sent) = drive_with(
        window(32_768),
        vec![answer("ok")],
        vec![Message::text(Role::User, request.clone())],
    );
    assert_eq!(result.unwrap(), "ok");
    assert!(
        messages_of(&sent[0])
            .iter()
            .any(|m| m["content"].as_str() == Some(request.as_str())),
        "the current request was altered"
    );
}

#[test]
fn a_round_result_too_large_for_the_window_is_clipped_with_a_recall_reference_not_dropped() {
    // The current request fits, but a tool result of the latest round would not: it is
    // clipped into the frame (with a reference to the rest), and the request goes on.
    let big = "日志行 😀 ".repeat(30_000);
    let root_files = [("big.log", big.as_str())];
    let parts = [0, 8_000, 16_000, 24_000]
        .map(|part| ("read_file", json!({"path":"big.log","line_offset":part})));
    let (result, sent) = drive_model(
        "fixture",
        vec![calls("", &parts), answer("done")],
        vec![Message::text(Role::User, "看看日志")],
        &root_files,
    );
    assert_eq!(result.unwrap(), "done");
    let shown = tool_results(&sent[1]).pop().unwrap();
    assert!(
        shown.contains("bytes omitted") || shown.contains("error"),
        "{shown}"
    );
}

#[test]
fn long_earlier_replies_do_not_make_a_small_new_request_fail() {
    let reply = "这是上一轮很长的中文回答。".repeat(500);
    let transcript = vec![
        Message::text(Role::User, "写一份详细报告"),
        Message::text(Role::Assistant, reply.clone()),
        Message::text(Role::User, "再写一份"),
        Message::text(Role::Assistant, reply),
        Message::text(Role::User, "好的，谢谢"),
    ];
    let (result, sent) = drive_with(window(32_768), vec![answer("不客气")], transcript);
    assert_eq!(
        result.as_deref(),
        Ok("不客气"),
        "{} requests sent",
        sent.len()
    );
}

#[test]
fn long_chinese_lines_read_and_recalled_fit_a_small_window() {
    // Long lines of Chinese, read in parallel and then recalled in parallel: each
    // character estimates at about 1.75 tokens against three bytes, so caps counted in
    // plain bytes let one round take more than the whole 32K window.
    let line = "数据记录：用户编号、订单金额、发货城市和备注，全部写在同一行里。".repeat(80);
    let feed: String = (1..=12).map(|i| format!("{i}:{line}\n")).collect();
    let (result, sent) = drive_files_with(
        window(32_768),
        vec![
            calls(
                "",
                &[
                    ("read_file", json!({"path":"feed.txt","line_count":5})),
                    (
                        "read_file",
                        json!({"path":"feed.txt","start_line":6,"line_count":5}),
                    ),
                ],
            ),
            calls(
                "",
                &[
                    ("recall", json!({"ref":"tool:0","offset":4000})),
                    ("recall", json!({"ref":"tool:1","offset":4000})),
                ],
            ),
            answer("done"),
        ],
        vec![Message::text(Role::User, "读一下 feed.txt")],
        &[("feed.txt", &feed)],
    );
    assert_eq!(
        result.as_deref(),
        Ok("done"),
        "{} requests sent",
        sent.len()
    );
    assert_eq!(sent.len(), 3);
    for body in &sent {
        let tokens = estimate_tokens(&body.to_string());
        assert!(tokens < 32_768 - 4096, "{tokens}");
    }
    // Each recall page carries real text and points at the rest.
    for page in tool_results(&sent[2]).iter().skip(2) {
        let page: Value = serde_json::from_str(page).unwrap();
        assert!(
            page["content"].as_str().unwrap().chars().count() > 1000,
            "{page}"
        );
        assert!(page["next_offset"].as_u64().is_some(), "{page}");
    }
}

/// Mixed text whose characters are 1 to 4 bytes long, with combining marks and
/// multi-codepoint emoji, and line breaks for search.
fn mixed(repeat: usize) -> String {
    let unit = "a你😀e\u{301}👩\u{200d}👩\u{200d}👧Ω\r\n日本語🇯🇵x̧\u{327}ñ\u{303}한글 ";
    (0..repeat).map(|i| format!("{i}:{unit}\n")).collect()
}

/// The omitted byte count a clip marker reports.
fn omitted(clipped: &str) -> usize {
    let marker = clipped.split("[... ").nth(1).unwrap();
    marker.split(' ').next().unwrap().parse().unwrap()
}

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
        assert!(
            tokens(&chinese) <= cap / 4 + 40,
            "{} at {cap}",
            tokens(&chinese)
        );
        assert!(
            tokens(&english) <= cap / 4 + 40,
            "{} at {cap}",
            tokens(&english)
        );
        assert!(
            tokens(&chinese) > cap / 4 - 40,
            "{} at {cap}",
            tokens(&chinese)
        );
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
fn a_long_note_is_cut_on_a_character_and_counts_the_rest_exactly() {
    let text = "注".repeat(1000) + "😀";
    let kept = note(3, &text).unwrap();
    let body = kept
        .strip_prefix("[note:3] ")
        .unwrap()
        .split_once("… [")
        .unwrap();
    assert!(text.starts_with(body.0));
    let rest: usize = body.1.split(' ').next().unwrap().parse().unwrap();
    assert_eq!(body.0.len() + rest, text.len());
}

fn frame_with(prior: Vec<Prior>) -> Frame {
    Frame {
        base: Vec::new(),
        current: Message::text(Role::User, "current"),
        prior,
        index_bytes: INDEX_BYTES,
        recent_bytes: INLINE_BYTES,
    }
}

/// Read a reference page by page, as the model would, and join the pages.
fn read_all(reference: &str, frame: &Frame, rounds: &[Round], page: usize, start: usize) -> String {
    let mut joined = String::new();
    let mut offset = start;
    for _ in 0..100_000 {
        let result: Value = serde_json::from_str(&recall(
            &json!({"ref": reference, "offset": offset}).to_string(),
            frame,
            rounds,
            &[],
            page,
        ))
        .unwrap();
        assert!(result.get("error").is_none(), "{result}");
        let content = result["content"].as_str().unwrap();
        assert!(weight(content) <= page);
        joined.push_str(content);
        match result["next_offset"].as_u64() {
            Some(next) => {
                assert!(next as usize > offset, "paging must advance: {result}");
                offset = next as usize;
            }
            None => return joined,
        }
    }
    panic!("paging did not finish");
}

#[test]
fn recall_pages_join_back_into_the_exact_record_at_any_page_size() {
    let record = mixed(60);
    let frame = frame_with(vec![Prior {
        request: "读取".into(),
        reply: "好的".into(),
        tools: vec![("run_command".into(), record.clone())],
    }]);
    // Pages lighter than the heaviest character (4 bytes, weighing 8) cannot advance;
    // the loop never pages below MIN_SHARE_BYTES, so only sizes from 8 up are meaningful.
    for page in [8, 9, 11, 13, 64, 1000, MIN_SHARE_BYTES, INLINE_BYTES] {
        assert_eq!(read_all("request:0/tool:0", &frame, &[], page, 0), record);
    }
    // An offset inside a character is moved back to its start, never forward past it.
    let inside = record
        .char_indices()
        .find(|(_, c)| c.len_utf8() == 4)
        .unwrap()
        .0
        + 2;
    let result: Value = serde_json::from_str(&recall(
        &json!({"ref":"request:0/tool:0","offset":inside}).to_string(),
        &frame,
        &[],
        &[],
        64,
    ))
    .unwrap();
    let start = result["offset"].as_u64().unwrap() as usize;
    assert!(start < inside && record.is_char_boundary(start));
    assert!(record[start..].starts_with(result["content"].as_str().unwrap()));
}

#[test]
fn recall_of_this_requests_results_and_notes_is_byte_exact() {
    let record = mixed(80);
    let note_text = "备注 🧭 ".repeat(800);
    let call = ToolCall {
        index: 0,
        id: "c0".into(),
        name: "run_command".into(),
        arguments: r#"{"command":"cat 日本語.txt"}"#.into(),
    };
    let rounds = vec![Round::new(
        0,
        None,
        note_text.clone(),
        None,
        Vec::new(),
        vec![Exchange::new(0, call, record.clone(), 4096)],
    )];
    let frame = frame_with(Vec::new());
    assert_eq!(read_all("tool:0", &frame, &rounds, 1024, 0), record);
    assert_eq!(read_all("note:0", &frame, &rounds, 1024, 0), note_text);
    // What the frame shows is a clip of the record, and says so.
    let shown = &rounds[0].exchanges[0].shown;
    assert!(shown.len() < record.len() && shown.contains(r#"recall {"ref":"tool:0"}"#));
    // Search finds a line by its CJK and emoji text and returns it whole.
    let found: Value = serde_json::from_str(&recall(
        &json!({"query":"79:a你😀"}).to_string(),
        &frame,
        &rounds,
        &[],
        4096,
    ))
    .unwrap();
    assert_eq!(found["total_matches"], 1, "{found}");
    let line = found["matches"][0]["line"].as_str().unwrap();
    assert!(record.lines().any(|l| l == line), "{line}");
}

/// A chat whose first request ran one tool and recorded `output` as its result.
fn chat_with_tool_result(output: &str, confirmed: bool) -> crate::domain::Chat {
    use crate::domain::{
        execution::{Step, StepKind, StepStatus},
        transcript::{RecordedCall, RecordedTurn},
    };
    let mut chat = crate::domain::Chat::new(1);
    chat.set_workspace(Some(std::env::temp_dir()));
    chat.begin("运行命令".into());
    chat.start_trace(1);
    let mut model = Step::new("model:1".into(), StepKind::Model, "Model".into());
    model.turn = Some(RecordedTurn {
        origin: None,
        text: String::new(),
        calls: vec![RecordedCall {
            index: 0,
            id: "call-0".into(),
            name: "run_command".into(),
            arguments: r#"{"command":"./build.sh"}"#.into(),
        }],
        output: Vec::new(),
        reasoning: None,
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
    let transcript = loaded.chats[0].context();
    let frame = split(&transcript, &transcript).unwrap();
    assert_eq!(frame.prior.len(), 1);
    assert_eq!(frame.prior[0].tools.len(), 1);
    assert_eq!(
        read_all("request:0/tool:0", &frame, &[], 1024, 0),
        readable(&record)
    );
}

/// A chat whose first request ran `write_file` (confirmed) and then a command that
/// was still running, its last progress snapshot recorded, when the request ended
/// without a reply: stopped by the user, or failed (say, retries exhausted).
fn interrupted_request(error: Option<&str>) -> (crate::domain::Chat, String) {
    use crate::domain::execution::{Step, StepKind};
    let written = json!({"path":"notes/计划.md","bytes":12}).to_string();
    let mut chat = chat_with_tool_result(&written, true);
    let mut running = Step::new("tool:1:1".into(), StepKind::Tool, "运行命令".into());
    running.arguments = r#"{"command":"./deploy.sh"}"#.into();
    running.output =
        json!({"stdout":"uploading 3/40","stderr":"","running":true,"truncated":false}).to_string();
    chat.update_step(1, running);
    // In workspace mode the reply text arrives only with the final answer, so an
    // interrupted request leaves its assistant message empty.
    assert!(chat.messages.last().unwrap().content.is_empty());
    chat.finish(error.map(str::to_owned));
    chat.begin("继续".into());
    (chat, written)
}

fn assert_interrupted_request_is_reachable(chat: &crate::domain::Chat, written: &str) {
    let transcript = chat.context();
    let frame = split(&transcript, &transcript).unwrap();
    assert_eq!(frame.prior.len(), 1);
    let tools = &frame.prior[0].tools;
    // The write already happened: a later request must be able to learn that instead
    // of repeating it.
    assert!(
        tools.iter().any(|(_, output)| output == written),
        "the confirmed result of the interrupted request is unreachable: {tools:?}"
    );
    // The command never returned: its progress snapshot is not its result.
    for (_, output) in tools {
        assert!(
            !output.contains("\"running\":true") || output.contains("execution_status"),
            "a progress snapshot is offered as a result: {output}"
        );
    }
}

#[test]
fn the_tool_results_of_a_stopped_request_stay_reachable_in_the_next_request() {
    let (chat, written) = interrupted_request(None);
    assert_interrupted_request_is_reachable(&chat, &written);
}

#[test]
fn the_tool_results_of_a_failed_request_stay_reachable_in_the_next_request() {
    let (chat, written) = interrupted_request(Some("模型连接提前结束"));
    assert_interrupted_request_is_reachable(&chat, &written);
}

#[test]
fn a_large_read_after_a_long_request_is_clipped_to_the_room_left_not_the_window() {
    // The request takes over half of a 32K window; a 400-line read of long lines
    // then has to fit in what is left, or the task dies after its tool already ran.
    let request = "长请求".repeat(2_500);
    let file: String = (0..1_500)
        .map(|i| format!("{i:05} {}\n", "x".repeat(130)))
        .collect();
    let (result, sent) = drive_files_with(
        window(32_768),
        vec![
            call("read_file", json!({"path":"big.txt","line_count":400})),
            answer("read"),
        ],
        vec![Message::text(Role::User, request)],
        &[("big.txt", file.as_str())],
    );
    assert_eq!(result.unwrap(), "read");
    assert_eq!(sent.len(), 2);
    let shown = tool_results(&sent[1]).pop().unwrap();
    let page: Value = serde_json::from_str(&shown).unwrap();
    let kept = page["content"].as_str().unwrap().lines().count();
    assert!(kept < 400, "{kept}");
    assert_eq!(page["next_page_arguments"]["start_line"], kept + 1);
}

#[test]
fn the_latest_round_clipped_harder_keeps_its_results_reachable() {
    let record = mixed(200);
    let call = ToolCall {
        index: 0,
        id: "c0".into(),
        name: "read_file".into(),
        arguments: r#"{"path":"日本語.txt"}"#.into(),
    };
    let mut rounds = vec![Round::new(
        0,
        None,
        String::new(),
        None,
        Vec::new(),
        vec![Exchange::new(0, call, record.clone(), 16_384)],
    )];
    let before = rounds[0].inline_tokens;
    assert!(rounds[0].shrink());
    let shown = rounds[0].exchanges[0].shown.clone();
    assert!(rounds[0].inline_tokens < before);
    assert!(weight(&shown) <= 16_384 / 2 + 200, "{}", weight(&shown));
    assert!(shown.contains(r#"recall {"ref":"tool:0"}"#), "{shown}");
    // Down to the floor, and then no further.
    while rounds[0].shrink() {}
    assert!(weight(&rounds[0].exchanges[0].shown) < 2 * MIN_CLIP_BYTES + 200);
    let frame = frame_with(Vec::new());
    assert_eq!(read_all("tool:0", &frame, &rounds, 1024, 0), record);
}

#[test]
fn a_search_shows_the_match_in_a_long_line_not_only_its_ends() {
    let paragraph = format!(
        "{}关键配置项是端口八零八零{}",
        "这是一个很长的中文段落，用来描述系统的行为和各种细节。".repeat(8),
        "各种细节和注意事项都写在这里，读者需要仔细阅读。".repeat(8)
    );
    let long_ascii = format!("{}NEEDLE_İX{}", "a".repeat(900), "b".repeat(900));
    let call = ToolCall {
        index: 0,
        id: "c0".into(),
        name: "run_command".into(),
        arguments: r#"{"command":"cat notes.txt"}"#.into(),
    };
    let rounds = vec![Round::new(
        0,
        None,
        String::new(),
        None,
        Vec::new(),
        vec![Exchange::new(
            0,
            call,
            format!("{paragraph}\n{long_ascii}\n"),
            4096,
        )],
    )];
    let frame = frame_with(Vec::new());
    for (query, expected) in [
        ("端口八零八零", "关键配置项是端口八零八零"),
        ("needle_i̇x", "NEEDLE_İX"),
    ] {
        let found: Value = serde_json::from_str(&recall(
            &json!({ "query": query }).to_string(),
            &frame,
            &rounds,
            &[],
            4096,
        ))
        .unwrap();
        let line = found["matches"][0]["line"].as_str().unwrap();
        assert!(line.contains(expected), "{query}: {line}");
        assert!(weight(line) < 900, "{}", weight(line));
        let offset = found["matches"][0]["offset"].as_u64().unwrap();
        assert!(line.contains("bytes before"), "{line}");
        assert!(
            line.contains(&format!(r#"recall {{"ref":"tool:0","offset":{offset}}}"#)),
            "{line}"
        );
    }
}

#[test]
fn a_round_the_service_finds_too_long_goes_once_more_folded_and_clipped() {
    let too_long = r#"400:{"type":"error","error":{"type":"invalid_request_error","message":"input length and `max_tokens` exceed context limit: 30000 + 8192 > 32768"}}"#;
    let file: String = (0..400)
        .map(|i| format!("{i:05} {}\n", "x".repeat(60)))
        .collect();
    let files = [("big.txt", file.as_str())];
    let (result, sent) = drive_files_with(
        window(32_768),
        vec![
            call("read_file", json!({"path":"big.txt"})),
            too_long.into(),
            answer("done"),
        ],
        vec![Message::text(Role::User, "read big.txt")],
        &files,
    );
    assert_eq!(result.unwrap(), "done");
    assert_eq!(sent.len(), 3);
    assert!(sent[2].to_string().len() <= sent[1].to_string().len());
    // Refused again, the round is not sent a third time.
    let (result, sent) = drive_files_with(
        window(32_768),
        vec![
            call("read_file", json!({"path":"big.txt"})),
            too_long.into(),
            too_long.into(),
        ],
        vec![Message::text(Role::User, "read big.txt")],
        &files,
    );
    assert!(result.unwrap_err().contains("context_length_exceeded"));
    assert_eq!(sent.len(), 3);
    // Said inside an answer that otherwise went through, it is refitted the same way.
    let failed = r#"{"error":{"code":"context_length_exceeded","message":"Your input exceeds the context window of this model."}}"#;
    let (result, sent) = drive_files_with(
        window(32_768),
        vec![
            call("read_file", json!({"path":"big.txt"})),
            failed.into(),
            answer("done"),
        ],
        vec![Message::text(Role::User, "read big.txt")],
        &files,
    );
    assert_eq!(result.unwrap(), "done");
    assert_eq!(sent.len(), 3);
}

#[test]
fn a_search_match_says_where_to_read_on_from_it() {
    let call = |n: u64| ToolCall {
        index: n,
        id: format!("c{n}"),
        name: "run_command".into(),
        arguments: r#"{"command":"cargo build"}"#.into(),
    };
    let log = format!(
        "{}error[E0308]: mismatched types\n  --> src/main.rs:3\n{}error[E0308]: mismatched types\n  --> src/lib.rs:9\n",
        "Compiling crate\n".repeat(200),
        "warning: unused\n".repeat(200)
    );
    // A JSON result is searched in its string fields, where quotes are escaped.
    let json_result =
        json!({"stdout": format!("{}found \"needle\" here\nnext line\n", "x\n".repeat(300))})
            .to_string();
    let rounds = vec![Round::new(
        0,
        None,
        String::new(),
        None,
        Vec::new(),
        vec![
            Exchange::new(0, call(0), log, 4096),
            Exchange::new(1, call(1), json_result, 4096),
        ],
    )];
    let frame = frame_with(Vec::new());
    let ask = |arguments: Value| -> Value {
        serde_json::from_str(&recall(&arguments.to_string(), &frame, &rounds, &[], 4096)).unwrap()
    };
    let found = ask(json!({"query": "error[e0308]"}));
    let offsets: Vec<u64> = found["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["offset"].as_u64().unwrap())
        .collect();
    assert_eq!(offsets.len(), 2);
    assert_ne!(
        offsets[0], offsets[1],
        "the second match is not the first again"
    );
    let read = ask(json!({"ref": "tool:0", "offset": offsets[1]}));
    assert!(
        read["content"]
            .as_str()
            .unwrap()
            .starts_with("error[E0308]: mismatched types\n  --> src/lib.rs:9"),
        "{read}"
    );
    let found = ask(json!({"query": "needle"}));
    let offset = found["matches"][0]["offset"].as_u64().unwrap();
    let read = ask(json!({"ref": "tool:1", "offset": offset}));
    assert!(
        read["content"]
            .as_str()
            .unwrap()
            .starts_with("found \"needle\" here\nnext line"),
        "{read}"
    );
}

#[test]
fn a_model_that_takes_no_tools_says_what_a_workspace_chat_needs() {
    let refused = r#"400:{"error":{"message":"registry.ollama.ai/library/gemma3:4b does not support tools"}}"#;
    let (result, bodies) = drive_with(
        |_| {},
        vec![refused.to_string()],
        vec![Message::text(Role::User, "看看这个项目")],
    );
    let error = result.unwrap_err();
    assert!(error.contains("does not support tools"), "{error}");
    assert!(error.contains("支持工具调用的模型"), "{error}");
    assert_eq!(bodies.len(), 1);

    // llama.cpp started without its chat templates: said at once, with what to change.
    let refused = r#"500:{"error":{"code":500,"message":"tools param requires --jinja flag","type":"server_error"}}"#;
    let (result, bodies) = drive_with(
        |_| {},
        vec![refused.to_string()],
        vec![Message::text(Role::User, "看看这个项目")],
    );
    let error = result.unwrap_err();
    assert!(error.contains("--no-jinja"), "{error}");
    assert_eq!(bodies.len(), 1);
    // vLLM started without a tool-call parser.
    let refused = r#"400:{"object":"error","message":"\"auto\" tool choice requires --enable-auto-tool-choice and --tool-call-parser to be set","type":"BadRequestError","param":null,"code":400}"#;
    let (result, _) = drive_with(
        |_| {},
        vec![refused.to_string()],
        vec![Message::text(Role::User, "看看这个项目")],
    );
    let error = result.unwrap_err();
    assert!(
        error.contains("hermes") && error.contains("与模型匹配"),
        "{error}"
    );

    // Other refusals keep their own words.
    let other = r#"400:{"error":{"message":"Invalid value for temperature"}}"#;
    let (result, _) = drive_with(
        |_| {},
        vec![other.to_string()],
        vec![Message::text(Role::User, "看看这个项目")],
    );
    let error = result.unwrap_err();
    assert!(!error.contains("支持工具调用的模型"), "{error}");
}

#[test]
fn a_local_server_with_a_short_context_is_named_and_the_window_setting_shown() {
    // llama.cpp's server: the type says it, the code is a number.
    let refused = r#"400:{"error":{"code":400,"message":"the request exceeds the available context size, try increasing it","type":"exceed_context_size_error","n_prompt_tokens":9120,"n_ctx":4096}}"#;
    let (result, _) = drive_with(
        |_| {},
        vec![refused.to_string()],
        vec![Message::text(Role::User, "看看这个项目")],
    );
    let error = result.unwrap_err();
    assert!(error.contains(inference::CONTEXT_LIMIT_TAG), "{error}");
    assert!(
        error.contains("手动设置") && error.contains("上下文长度加载模型"),
        "{error}"
    );
}

#[test]
fn a_first_round_refused_as_too_long_goes_once_more_with_less_of_the_earlier_replies() {
    // The service counts more than estimated before any tool has run: the first round
    // has no rounds of its own to fold, so the earlier exchanges it shows are cut down.
    let long = "earlier reply line\n".repeat(1500);
    let transcript = vec![
        Message::text(Role::User, "first"),
        Message::text(Role::Assistant, long.clone()),
        Message::text(Role::User, "second"),
        Message::text(Role::Assistant, long),
        Message::text(Role::User, "看看这个项目"),
    ];
    let refused = r#"400:{"error":{"code":400,"message":"the request exceeds the available context size, try increasing it","type":"exceed_context_size_error","n_prompt_tokens":9120,"n_ctx":4096}}"#;
    let (result, bodies) = drive_with(|_| {}, vec![refused.to_string(), answer("ok")], transcript);
    assert_eq!(result.unwrap(), "ok");
    assert_eq!(bodies.len(), 2);
    let size = |body: &Value| body.to_string().len();
    assert!(
        size(&bodies[1]) < size(&bodies[0]),
        "{} vs {}",
        size(&bodies[1]),
        size(&bodies[0])
    );
}

#[test]
fn a_tool_name_written_with_a_namespace_runs_the_tool_meant_and_an_unknown_one_is_pointed_at_it() {
    // Some servers pass a namespace or a format's markers on with the name; some models
    // call the tools of the agent they were trained on.
    let (result, sent) = drive_model(
        "fixture",
        vec![
            call("functions.read_file", json!({"path":"notes.txt"})),
            call(
                "read_file<|channel|>commentary",
                json!({"path":"notes.txt"}),
            ),
            call("terminal", json!({"command":"cat notes.txt"})),
            call("functions.Recall", json!({"ref":"tool:0"})),
            answer("done"),
        ],
        vec![Message::text(Role::User, "读一下笔记")],
        &[("notes.txt", "第一行笔记")],
    );
    assert_eq!(result.unwrap(), "done");
    for round in [1, 2] {
        let shown = tool_results(&sent[round]).pop().unwrap();
        assert!(shown.contains("第一行笔记"), "{shown}");
    }
    // It is replayed under the name of the tool that ran.
    let replayed: Vec<String> = messages_of(&sent[1])
        .iter()
        .filter_map(|m| m["tool_calls"][0]["function"]["name"].as_str())
        .map(str::to_owned)
        .collect();
    assert_eq!(replayed, ["read_file"]);
    let told = tool_results(&sent[3]).pop().unwrap();
    assert!(
        told.contains("terminal")
            && told.contains("请改用 run_command")
            && told.contains("read_file"),
        "{told}"
    );
    // The loop's own recall too.
    let recalled = tool_results(&sent[4]).pop().unwrap();
    assert!(recalled.contains("第一行笔记"), "{recalled}");
}

#[test]
fn tool_arguments_a_server_passes_on_as_written_are_mended_run_and_replayed_mended() {
    // As a server with no tool-call grammar passes on what a smaller model wrote: a line
    // break typed in a string and a comma before the brace, then a patch with no JSON.
    let raw = |id: &str, name: &str, arguments: &str| {
        json!({"choices":[{"message":{"tool_calls":[{"id":id,"type":"function",
            "function":{"name":name,"arguments":arguments}}]},"finish_reason":"tool_calls"}]})
        .to_string()
    };
    let (result, sent) = drive_model(
        "fixture",
        vec![
            raw(
                "c-1",
                "write_file",
                "{\"path\":\"a.txt\",\"content\":\"one\ntwo\n\",}",
            ),
            raw(
                "c-3",
                "read_file",
                &json!(json!({"path":"a.txt"}).to_string()).to_string(),
            ),
            raw(
                "c-2",
                "apply_patch",
                "*** Begin Patch\n*** Update File: a.txt\n one\n-two\n+zwei\n*** End Patch",
            ),
            answer("done"),
        ],
        vec![Message::text(Role::User, "写个文件")],
        &[],
    );
    assert_eq!(result.unwrap(), "done");
    for round in [1, 2, 3] {
        let shown = tool_results(&sent[round]).pop().unwrap();
        assert!(!shown.contains("error"), "{shown}");
    }
    // Replayed as the JSON that ran, which servers that read past arguments accept.
    let replayed: Vec<Value> = messages_of(&sent[3])
        .iter()
        .filter_map(|m| m["tool_calls"][0]["function"]["arguments"].as_str())
        .map(|arguments| serde_json::from_str(arguments).unwrap())
        .collect();
    assert_eq!(replayed[0], json!({"path":"a.txt","content":"one\ntwo\n"}));
    assert_eq!(replayed[1], json!({"path":"a.txt"}));
    assert!(replayed[2]["patch"].as_str().unwrap().contains("+zwei"));
}
