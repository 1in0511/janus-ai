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
                    note: None,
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

#[test]
fn claude_s_thinking_is_left_out_from_where_the_conversation_it_was_written_in_changed() {
    use crate::domain::transcript::{RecordedCall, RecordedTurn, Replay};
    let mut settings = crate::inference::tests::support::codec_settings(Api::Anthropic);
    settings.connection.provider = Provider::Anthropic;
    settings.connection.model = "claude-opus-5-5".into();
    // Each round answers the request sent, and records the conversation it was in.
    let answer = |messages: &[Message]| {
        let body = crate::inference::protocol::request_body(&settings, messages);
        let mut codec = crate::inference::codec::Codec::new(&settings).unwrap();
        codec.request(&settings, &body).unwrap();
        let mut decoder = crate::inference::decoder::Decoder::with_codec(codec);
        let text: String = decoder.feed(tool_stream(true).as_bytes()).unwrap().concat();
        let turn = decoder.into_turn(text);
        let calls = turn
            .calls
            .iter()
            .map(|call| RecordedCall {
                index: call.index,
                id: call.id.clone(),
                name: call.name.clone(),
                arguments: call.arguments.clone(),
            })
            .collect();
        Message {
            replay: Some(Replay {
                turn: RecordedTurn {
                    origin: Some(crate::inference::protocol::origin(&settings)),
                    text: turn.text,
                    calls,
                    output: turn.output,
                    reasoning: None,
                    note: None,
                },
                results: vec!["written".into()],
            }),
            ..Message::text(Role::Assistant, "")
        }
    };
    let mut messages = vec![
        Message::text(Role::System, "Be brief."),
        Message::text(Role::User, "Write two files."),
    ];
    let first = answer(&messages);
    messages.push(first);
    let second = answer(&messages);
    messages.push(second);
    let thought = |messages: &[Message]| {
        let body = request_body(&settings, messages, Api::Anthropic);
        assert!(!body.to_string().contains("_janus_prefix"));
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|message| message["role"] == "assistant")
            .map(|message| message["content"][0]["type"] == "thinking")
            .collect::<Vec<_>>()
    };
    // Sent back as it was, each round keeps its thinking.
    assert_eq!(thought(&messages), [true, true]);
    // A result of the first round changed later, as when an older picture is left out,
    // changes the conversation the second round was written in, not the first's.
    let mut changed = messages.clone();
    changed[2].replay.as_mut().unwrap().results[0] = "written [picture left out]".into();
    assert_eq!(thought(&changed), [true, false]);
    // A note added before both, as when older rounds fold, changes both.
    let mut folded = messages.clone();
    folded[1].content.push_str(" [earlier rounds folded]");
    assert_eq!(thought(&folded), [false, false]);
    // Refused for a change no digest showed, the request goes again without thinking.
    let body = crate::inference::protocol::request_body(&settings, &messages);
    let mut codec = crate::inference::codec::Codec::new(&settings).unwrap();
    codec.request(&settings, &body).unwrap();
    let refusal = "messages.1.content.0: Invalid `signature` in `thinking` block. The block is \
                   bound to a different conversation. Remove the block, or set \
                   `thinking.block_binding.prefix_mismatch_behavior` to \"drop_block\".";
    let resent = codec
        .retry(&settings, &body, 400, refusal)
        .unwrap()
        .unwrap();
    let kinds = |body: &Value| {
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
            .map(|block| block["type"].as_str().unwrap_or_default().to_owned())
            .collect::<Vec<_>>()
    };
    assert!(!kinds(&resent.body).contains(&"thinking".to_owned()));
    assert!(kinds(&resent.body).contains(&"tool_use".to_owned()));
    // Blank text Claude wrote before a call is not sent back, which it would refuse.
    let mut blank = messages.clone();
    let output = &mut blank[2].replay.as_mut().unwrap().turn.output[0]["janus_provider_output"];
    output["5"] = json!({"type":"text","text":"\n\n"});
    let body = request_body(&settings, &blank, Api::Anthropic);
    assert_eq!(
        kinds(&body)[..4],
        ["text", "thinking", "tool_use", "tool_result"].map(String::from)
    );
}

#[test]
fn an_address_given_for_claude_s_clients_gets_the_version_they_add() {
    use crate::inference::native::{
        model::{Api, ModelService},
        wire::path,
    };
    let service = |base_url: &str| ModelService {
        base_url: base_url.into(),
        model: "deepseek-chat".into(),
        ..Default::default()
    };
    for (base_url, expected) in [
        ("https://api.deepseek.com/anthropic", "v1/messages"),
        ("https://open.bigmodel.cn/api/anthropic/", "v1/messages"),
        ("https://api.anthropic.com", "v1/messages"),
        ("https://api.anthropic.com/v1", "messages"),
        ("https://api.minimax.io/anthropic/v1", "messages"),
    ] {
        let service = service(base_url);
        assert_eq!(
            path(&service, Api::Anthropic, "messages"),
            expected,
            "{base_url}"
        );
        // Found as Claude's format with the protocol left to Janus.
        assert_eq!(service.api(), Api::Anthropic, "{base_url}");
    }
    assert_eq!(
        path(
            &service("https://example.com/v1"),
            Api::Chat,
            "chat/completions"
        ),
        "chat/completions"
    );
}

#[test]
fn arguments_claude_wrote_wrong_reach_it_as_an_error_and_never_run() {
    use crate::domain::model::{ContextSource, ModelContext};
    // Sent as they are written, they are not checked before they arrive.
    let call = |arguments: &str| {
        sse(&[
            json!({"type":"message_start","message":{"usage":{"input_tokens":23,"output_tokens":0}}}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu-1","name":"write_file","input":{}}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":arguments}}),
            json!({"type":"content_block_stop","index":0}),
            json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":31}}),
            json!({"type":"message_stop"}),
        ])
    };
    let broken = call(r#"{"path":"a.py","content":"print("hi")"}"#);
    let done = sse(&[
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"written"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":3}}),
        json!({"type":"message_stop"}),
    ]);
    let (mut settings, server) = scripted_service(vec![
        ("200 OK", "text/event-stream", &broken),
        ("200 OK", "text/event-stream", &done),
    ]);
    settings.provider = Provider::Anthropic;
    settings.base_url = settings.base_url.trim_end_matches("/v1").to_owned();
    let model = "claude-opus-5-5".to_owned();
    settings.model = model.clone();
    let window = ModelContext::new(200_000, None, ContextSource::ModelsDev).unwrap();
    settings.model_contexts.insert(model, window);
    let root = crate::workspace::fixture();
    let mut answer = String::new();
    run_request(crate::agent::run(
        &settings,
        &messages(),
        &crate::workspace::Workspace::open(&root).unwrap(),
        |delta| answer.push_str(&delta),
        |_| {},
    ))
    .unwrap();
    assert_eq!(answer, "written");
    assert!(!root.join("a.py").exists());
    let requests = server.join().unwrap();
    // The second request is not the first one again: it carries what was wrong.
    assert_eq!(requests.len(), 2);
    let body = body(&requests[1]);
    let blocks = |kind: &str| {
        let messages = body["messages"].as_array().unwrap().iter();
        let blocks = messages.filter_map(|message| message["content"].as_array());
        let mut found = blocks.flatten().filter(|block| block["type"] == kind);
        let block = found.next().unwrap().clone();
        assert!(found.next().is_none(), "{body}");
        block
    };
    // The service takes nothing but an object as the arguments of an earlier call.
    assert!(blocks("tool_use")["input"].is_object(), "{body}");
    let result = blocks("tool_result");
    assert_eq!(result["tool_use_id"], "toolu-1");
    let said = result["content"].to_string();
    assert!(said.contains("error") && said.contains("JSON"), "{said}");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_declined_request_says_what_it_is_about_and_what_to_do() {
    let explained = "It could enable cyber harm.";
    for (details, said, unsaid) in [
        (
            json!({"type":"refusal","category":"cyber","explanation":explained}),
            vec!["网络安全", "换一个模型", explained],
            "null",
        ),
        (
            json!({"type":"refusal","category":null,"explanation":null}),
            vec!["换一个模型"],
            "null",
        ),
        (Value::Null, vec!["换一个模型"], "null"),
        (
            json!({"type":"refusal","category":"a_later_one"}),
            vec!["a_later_one", "换一个模型"],
            "null",
        ),
        // No other model is asked to write out its thinking either.
        (
            json!({"type":"refusal","category":"reasoning_extraction"}),
            vec!["思考过程"],
            "换一个模型",
        ),
    ] {
        for streaming in [true, false] {
            let call = json!({"type":"tool_use","id":"toolu-1","name":"write_file","input":{"path":"native.txt","content":"bad"}});
            let reply = if streaming {
                sse(&[
                    json!({"type":"message_start","message":{"usage":{"input_tokens":23,"output_tokens":0}}}),
                    json!({"type":"content_block_start","index":0,"content_block":call}),
                    json!({"type":"content_block_stop","index":0}),
                    json!({"type":"message_delta","delta":{"stop_reason":"refusal","stop_details":details},"usage":{"output_tokens":31}}),
                    json!({"type":"message_stop"}),
                ])
            } else {
                json!({"content":[call],"stop_reason":"refusal","stop_details":details}).to_string()
            };
            let (mut settings, server) = scripted_service(vec![(
                "200 OK",
                if streaming {
                    "text/event-stream\r\nrequest-id: req_fixture"
                } else {
                    "application/json\r\nrequest-id: req_fixture"
                },
                &reply,
            )]);
            settings.provider = Provider::Anthropic;
            settings.model = "claude-fixture".into();
            let error = run_request(crate::inference::request_round(
                &settings,
                || json!({"messages":[{"role":"user","content":"hi"}],"stream":streaming}),
                |_| {},
                |_| {},
            ))
            .err()
            .unwrap();
            for words in &said {
                assert!(error.contains(words), "{details}: {error}");
            }
            assert!(!error.contains(unsaid), "{details}: {error}");
            assert!(error.contains("req_fixture"), "{error}");
            // The same model would decline it again.
            assert_eq!(server.join().unwrap().len(), 1);
        }
    }
}
