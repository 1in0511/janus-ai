use super::*;

fn tool_stream(finished: bool) -> String {
    let mut events = vec![
        json!({"type":"message_start","message":{"usage":{"input_tokens":23,"output_tokens":0}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"先创建文件。"}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"opaque-"}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"signature"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu-fixture","name":"write_file","input":{}}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"native.txt\","}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"\"content\":\"ok\"}"}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":31}}),
    ];
    if finished {
        events.push(json!({"type":"message_stop"}));
    }
    sse(&events)
}

#[test]
fn claude_and_minimax_preserve_signed_blocks_on_archive_replay() {
    for provider in [Provider::Anthropic, Provider::MiniMax] {
        let root = crate::workspace::fixture();
        let workspace = crate::workspace::Workspace::open(&root).unwrap();
        let first = tool_stream(true);
        let final_reply = r#"{"content":[{"type":"text","text":"完成"}],"stop_reason":"end_turn","usage":{"input_tokens":60,"output_tokens":2}}"#;
        let (mut settings, server) = scripted_service(vec![
            ("200 OK", "text/event-stream", &first),
            ("200 OK", "application/json", final_reply),
        ]);
        settings.provider = provider;
        settings.base_url = settings.base_url.trim_end_matches("/v1").to_owned();
        settings.model = "claude-fixture".into();
        let mut answer = String::new();
        let mut steps = Vec::new();
        run_request(crate::inference::tests::support::archived_exchange(
            &settings,
            &messages(),
            &workspace,
            |delta| answer.push_str(&delta),
            |step| step.record(&mut steps),
        ))
        .unwrap();
        assert_eq!(answer, "完成");
        assert!(!root.join("native.txt").exists());
        assert!(
            steps
                .iter()
                .any(|step| step.thinking.contains("先创建文件。"))
        );
        let requests = server.join().unwrap();
        for request in &requests {
            assert!(request.starts_with("POST /v1/messages HTTP/1.1"));
            let headers = request.to_ascii_lowercase();
            assert!(headers.contains("anthropic-version: 2023-06-01"));
            assert_eq!(
                headers.contains("x-api-key: test-credential"),
                provider == Provider::Anthropic
            );
            assert_eq!(
                headers.contains("authorization: bearer test-credential"),
                provider == Provider::MiniMax
            );
        }
        let followup = body(&requests[1]);
        let system = &followup["system"][0];
        assert!(
            system["text"]
                .as_str()
                .unwrap()
                .contains("interactive assistant")
        );
        // Breakpoints close the stable prefix and the round's new tail.
        assert_eq!(system["cache_control"]["type"], "ephemeral");
        assert_eq!(
            followup["messages"].as_array().unwrap().last().unwrap()["content"][0]["cache_control"]
                ["type"],
            "ephemeral"
        );
        let marked = followup.to_string().matches("cache_control").count();
        assert_eq!(marked, 2);
        assert!(followup["tools"][0]["input_schema"].is_object());
        assert_eq!(followup["max_tokens"], 8192);
        let history = followup["messages"].as_array().unwrap();
        let assistant = &history[history.len() - 2];
        assert_eq!(assistant["content"][0]["signature"], "opaque-signature");
        assert_eq!(
            assistant["content"][1]["input"],
            json!({"path":"native.txt","content":"ok"})
        );
        assert_eq!(
            history.last().unwrap()["content"][0]["tool_use_id"],
            "toolu-fixture"
        );
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn claude_requires_message_stop_before_executing_tools_and_never_falls_back_to_openai() {
    for (failure, false_done) in [(false, false), (false, true), (true, false)] {
        let root = crate::workspace::fixture();
        let first = tool_stream(false) + if false_done { "data: [DONE]\n\n" } else { "" };
        let response = if failure {
            (
                "404 Not Found",
                "application/json",
                r#"{"error":{"message":"unsupported endpoint"}}"#,
            )
        } else {
            ("200 OK", "text/event-stream", first.as_str())
        };
        let (mut settings, server) = scripted_service(vec![response]);
        set_protocol(&mut settings, Api::Anthropic);
        settings.model = "claude-fixture".into();
        let error = run_request(crate::agent::run(
            &settings,
            &messages(),
            &crate::workspace::Workspace::open(&root).unwrap(),
            |_| {},
            |_| {},
        ))
        .unwrap_err();
        assert!(
            error.contains(if failure {
                "HTTP 404"
            } else {
                "连接提前结束"
            }),
            "{error}"
        );
        assert!(!root.join("native.txt").exists());
        assert_eq!(server.join().unwrap().len(), 1);
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn fragmented_claude_thinking_stays_out_of_prose_and_tokens_remain_real() {
    let source = tool_stream(true);
    let mut decoder = Decoder::new(Api::Anthropic);
    let mut answer = String::new();
    for byte in source.bytes() {
        answer.extend(decoder.feed(&[byte]).unwrap());
    }
    let turn = decoder.into_turn(answer).validate().unwrap();
    assert!(turn.text.is_empty());
    assert_eq!(turn.thinking, "先创建文件。");
    assert_eq!(
        turn.usage.summary().as_deref(),
        Some("输入 23 tokens · 输出 31 tokens")
    );
}

#[test]
fn a_claude_tool_call_without_arguments_is_called_with_an_empty_object() {
    // Claude streams an empty first delta even for a tool that takes no parameters.
    let events = vec![
        json!({"type":"message_start","message":{"usage":{"input_tokens":5,"output_tokens":0}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu-1","name":"list_processes","input":{}}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":""}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":3}}),
        json!({"type":"message_stop"}),
    ];
    let stream = sse(&events);
    let (mut settings, server) = scripted_service(vec![("200 OK", "text/event-stream", &stream)]);
    set_protocol(&mut settings, Api::Anthropic);
    settings.model = "claude-fixture".into();
    let body =
        crate::inference::protocol::request_body(&settings, &[Message::text(Role::User, "hi")]);
    let turn = run_request(crate::inference::request_turn(
        &settings,
        || body.clone(),
        |_| {},
        |_| {},
    ))
    .unwrap();
    assert_eq!(turn.calls.len(), 1);
    assert_eq!(turn.calls[0].arguments, "{}");
    server.join().unwrap();
}

#[test]
fn a_recorded_call_whose_arguments_never_parsed_does_not_stop_the_chat_on_another_service() {
    use crate::domain::transcript::{RecordedCall, RecordedTurn, Replay};
    // Calls a local model made through an OpenAI-compatible server, replayed to Claude
    // and to Ollama, which take the arguments as an object.
    let call = |id: &str, arguments: &str| RecordedCall {
        index: 0,
        id: id.into(),
        name: "read_file".into(),
        arguments: arguments.into(),
    };
    let transcript = vec![
        Message::text(Role::User, "读两个文件"),
        Message {
            replay: Some(Replay {
                turn: RecordedTurn {
                    origin: None,
                    text: String::new(),
                    calls: vec![
                        call("call-1", "{\"path\":\"a.txt\",}"),
                        call("call-2", "{'path': 'b.txt'}"),
                    ],
                    output: Vec::new(),
                    reasoning: None,
                },
                results: vec!["一".into(), "二".into()],
            }),
            ..Message::text(Role::Assistant, "读完了")
        },
        Message::text(Role::User, "继续"),
    ];
    let claude = r#"{"content":[{"type":"text","text":"好"}],"stop_reason":"end_turn","usage":{"input_tokens":9,"output_tokens":1}}"#;
    let ollama =
        r#"{"message":{"role":"assistant","content":"好"},"done":true,"done_reason":"stop"}"#;
    for (api, reply) in [(Api::Anthropic, claude), (Api::Ollama, ollama)] {
        let (mut settings, server) = scripted_service(vec![("200 OK", "application/json", reply)]);
        set_protocol(&mut settings, api);
        settings.model = "fixture".into();
        let request = crate::inference::protocol::request_body(&settings, &transcript);
        let turn = run_request(crate::inference::request_turn(
            &settings,
            || request.clone(),
            |_| {},
            |_| {},
        ));
        assert_eq!(turn.map(|turn| turn.text).as_deref(), Ok("好"), "{api:?}");
        let sent = body(&server.join().unwrap()[0]).to_string();
        assert!(sent.contains(r#"{"path":"a.txt"}"#), "{api:?}: {sent}");
        assert!(!sent.contains("b.txt"), "{api:?}: {sent}");
    }
}
