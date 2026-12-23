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
    // As a request does before it starts.
    tools.set_room(crate::agent::context::input_limit(&settings) / 4);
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
        format!(
            "Run a non-interactive {} command in the workspace OS filesystem sandbox.",
            crate::workspace::shell_name()
        )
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

/// Thirty reads by a model on Anthropic's protocol, the frames folded in between. Each of
/// its replies begins with thinking, signed with its number, that says what comes next.
fn thirty_reads_on_anthropics_protocol() -> Vec<Value> {
    let line = "x".repeat(150);
    let big: String = (0..100).map(|i| format!("{line}{i}\n")).collect();
    let thinks = |n: usize, then: Value, reason: &str| {
        let next = format!("Going on after line {n}.");
        let thinking = json!({"type":"thinking","thinking":next,"signature":format!("signed-{n}")});
        json!({"type":"message","role":"assistant","content":[thinking, then],"stop_reason":reason})
            .to_string()
    };
    let mut script: Vec<String> = (0..30)
        .map(|n| {
            let input = json!({"path":"big.txt","start_line":n + 1});
            let id = format!("toolu-{n}");
            let read = json!({"type":"tool_use","id":id,"name":"read_file","input":input});
            thinks(n, read, "tool_use")
        })
        .collect();
    script.push(thinks(30, json!({"type":"text","text":"done"}), "end_turn"));
    let (result, sent) = drive_files_with(
        |settings| {
            set_protocol(settings, inference::Api::Anthropic);
            settings.model = "claude-opus-5-6".into();
            settings.connection.context_window_tokens = 64_000;
        },
        script,
        vec![Message::text(Role::User, "read big.txt thirty times")],
        &[("big.txt", &big)],
    );
    assert_eq!(result.unwrap(), "done");
    sent
}

/// Anthropic's newer models refuse a request that sends thinking back anywhere but where it
/// was written. Folding moves everything behind it; what is written from then on stands.
#[test]
fn thinking_goes_back_from_the_first_round_after_each_fold() {
    let mut service = crate::inference::tests::support::ThinkingCheck::default();
    let (mut start, mut folds, mut expected) = (Value::Null, 0, 0);
    for (n, body) in thirty_reads_on_anthropics_protocol().iter().enumerate() {
        let written = service
            .check(body)
            .unwrap_or_else(|refusal| panic!("request {n}: {refusal}"));
        // The request, with the lines of what is folded behind it.
        let first = written.0[2][0].clone();
        if first == start {
            expected += 1;
        } else {
            folds += usize::from(n > 0);
            (start, expected) = (first, 0);
        }
        let thinking = body.to_string().matches("signed-").count();
        assert_eq!(thinking, expected, "request {n} after {folds} folds");
        service.written.insert(format!("signed-{n}"), written);
    }
    assert!(folds > 1, "{folds}");
}

/// Some models write what they are doing as thinking, which goes when its round folds:
/// their words stay with the lines of the calls.
#[test]
fn what_a_model_wrote_as_thinking_stays_with_the_lines_of_its_folded_calls() {
    let sent = thirty_reads_on_anthropics_protocol();
    let last = sent.last().unwrap();
    assert!(!last.to_string().contains("signed-0"), "nothing folded");
    let folded = messages_of(last)[0]["content"][1]["text"].clone();
    let lines: Vec<&str> = folded.as_str().unwrap().lines().collect();
    let note = lines
        .iter()
        .position(|l| *l == "[note:3] Going on after line 3.");
    let call = lines
        .iter()
        .position(|l| l.starts_with("[tool:3] read_file big.txt:4-"));
    assert!(
        note.is_some() && note.map(|at| at + 1) == call,
        "{lines:#?}"
    );
}

/// A service that caches a request up to marks finds the next one there only as far as a
/// mark was set in both: at the end of what is folded, which the next fold adds to, and at
/// the end of what the last request already sent.
#[test]
fn the_marks_for_the_cache_stand_where_the_next_frames_go_on() {
    let sent = thirty_reads_on_anthropics_protocol();
    let marked = |body: &Value| -> Vec<(usize, String)> {
        let messages = messages_of(body);
        let blocks = messages.iter().enumerate().flat_map(|(at, message)| {
            let blocks = message["content"].as_array().unwrap();
            blocks.iter().map(move |block| (at, block))
        });
        blocks
            .filter(|(_, block)| block.get("cache_control").is_some())
            .map(|(at, block)| (at, block["text"].as_str().unwrap_or("").to_owned()))
            .collect()
    };
    let mut folded = 0;
    for (n, pair) in sent.windows(2).enumerate() {
        let marks = marked(&pair[1]);
        let end = |body: &Value| messages_of(body).len() - 1;
        assert_eq!(marks.last().unwrap().0, end(&pair[1]), "{marks:?}");
        // The system prompt has the fourth.
        assert!(marks.len() <= 3, "{marks:?}");
        let texts = pair[1]["messages"][0]["content"].as_array().unwrap();
        if texts.len() > 1 {
            folded += 1;
            assert_eq!(marks[0].0, 0, "{marks:?}");
            assert_eq!(marks[0].1, texts.last().unwrap()["text"].as_str().unwrap());
        }
        if pair[0]["messages"][0]["content"].as_array().unwrap().len() == texts.len() {
            let last_sent = end(&pair[0]);
            assert!(
                marks.iter().any(|(at, _)| *at == last_sent),
                "{n}: {marks:?}"
            );
        }
    }
    assert!(folded > 10, "{folded}");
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

/// What llama.cpp's server says of a request longer than the context it was started with:
/// the type says it, and the numbers are beside the message.
fn too_long_for(window: u32) -> String {
    let sent = window * 2;
    format!(
        r#"400:{{"error":{{"code":400,"message":"the request exceeds the available context size, try increasing it","type":"exceed_context_size_error","n_prompt_tokens":{sent},"n_ctx":{window}}}}}"#
    )
}

#[test]
fn a_window_too_short_for_the_tools_is_named_once_the_server_has_said_it() {
    let request = || vec![Message::text(Role::User, "看看这个项目")];
    let script = vec![too_long_for(4_096)];
    let (result, sent) = drive_with(window(131_072), script, request());
    let error = result.unwrap_err();
    assert!(
        error.contains("4096 token") && error.contains("上下文长度加载模型"),
        "{error}"
    );
    assert_eq!(sent.len(), 1);
}

#[test]
fn a_shorter_window_the_server_names_is_kept_to_from_then_on() {
    // 128K is assumed; the server on this computer loaded the model with 16K.
    let line = "a line that was read before, and is long enough to count for something\n";
    let file: String = (0..1_200).map(|i| format!("{i:05} {line}")).collect();
    let files = [("long.txt", file.as_str())];
    let read = |from: usize| call("read_file", json!({"path":"long.txt","start_line":from}));
    let mut service = None;
    let (result, sent) = drive_files_with(
        |settings| {
            window(131_072)(settings);
            service = Some(settings.connection.clone());
        },
        vec![
            read(1),
            read(200),
            read(400),
            read(600),
            too_long_for(16_384),
            read(800),
            read(1_000),
            answer("done"),
        ],
        vec![Message::text(Role::User, "read long.txt")],
        &files,
    );
    assert_eq!(result.unwrap(), "done");
    let sizes: Vec<usize> = sent
        .iter()
        .map(crate::agent::context::body_tokens)
        .collect();
    assert!(sizes[4] > 16_384, "{sizes:?}");
    // The refused round went again within the window, and so did all after it.
    for size in &sizes[5..] {
        assert!(*size < 16_384, "{sizes:?}");
    }
    // Every request to the model goes by it, and so does the meter.
    assert_eq!(service.unwrap().context_window(), 16_384);
}

#[test]
fn files_attached_to_a_request_are_quoted_as_far_as_the_window_the_server_names_allows() {
    let text = "a line of an attached file\n".repeat(6_000);
    let mut message = Message::text(Role::User, "What is in it?");
    message.attachments.push(Attachment {
        name: "notes.md".into(),
        media_type: "text/plain".into(),
        byte_len: text.len() as u64,
        data: Some(text.into_bytes().into()),
        ..Default::default()
    });
    let script = vec![too_long_for(16_384), answer("Many lines.")];
    let (result, sent) = drive_with(window(131_072), script, vec![message]);
    assert_eq!(result.unwrap(), "Many lines.");
    let sizes: Vec<usize> = sent
        .iter()
        .map(crate::agent::context::body_tokens)
        .collect();
    assert!(sizes[0] > 30_000 && sizes[1] < 16_384, "{sizes:?}");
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
    let refused = r#"400:{"error":{"code":400,"message":"the request exceeds the available context size, try increasing it","type":"exceed_context_size_error"}}"#;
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
