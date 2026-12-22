use super::*;
use crate::{
    domain::Chat,
    inference::{Api, TurnProgress},
};

#[test]
fn deepseek_reasoning_is_preserved_for_tool_continuations_and_later_user_turns() {
    let root = crate::workspace::fixture();
    let workspace = crate::workspace::Workspace::open(&root).unwrap();
    let first = concat!(
        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Inspect \"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"the workspace.\",\"tool_calls\":[{\"index\":0,\"id\":\"list-1\",\"type\":\"function\",\"function\":{\"name\":\"list_directory\",\"arguments\":\"{\\\"path\\\":\\\".\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (mut settings, server) = scripted_service(vec![
        ("200 OK", "text/event-stream", first),
        (
            "200 OK",
            "application/json",
            r#"{"choices":[{"message":{"reasoning_content":"The workspace is empty.","content":"No files yet."}}]}"#,
        ),
    ]);
    settings.model = "deepseek-reasoner".into();
    let mut chat = Chat::new(1);
    let messages = chat.begin("Inspect the workspace".into());
    chat.start_trace(1);
    let mut text = String::new();
    let mut steps = Vec::new();
    run_request(crate::inference::tests::support::archived_exchange(
        &settings,
        &messages,
        &workspace,
        |delta| text.push_str(&delta),
        |step| step.record(&mut steps),
    ))
    .unwrap();
    assert_eq!(text, "No files yet.");
    assert!(steps.iter().any(|s| s.detail.contains("模型正在思考")));
    for step in steps {
        chat.update_step(1, step);
    }
    chat.messages.last_mut().unwrap().content = text;
    assert_eq!(
        chat.messages.last().unwrap().reasoning_content.as_deref(),
        Some("The workspace is empty.")
    );
    let requests = server.join().unwrap();
    let followup: Value =
        serde_json::from_str(requests[1].split_once("\r\n\r\n").unwrap().1).unwrap();
    let assistant = followup["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m.get("tool_calls").is_some())
        .unwrap();
    assert_eq!(assistant["reasoning_content"], "Inspect the workspace.");
    let saved = serde_json::to_string(&chat).unwrap();
    let mut restored: Chat = serde_json::from_str(&saved).unwrap();
    let context = restored.begin("Continue".into());
    let payload = request_body(&settings, &context, Api::Chat);
    assert!(
        payload["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["reasoning_content"] == "The workspace is empty.")
    );
    settings.model = "gpt-compatible".into();
    let payload = request_body(&settings, &context, Api::Chat);
    assert!(
        payload["messages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m.get("reasoning_content").is_none())
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn fragmented_reasoning_counts_as_progress_without_becoming_the_displayed_reply() {
    let mut decoder = Decoder::default();
    let mut visible = String::new();
    let source = "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"正在推理\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"回答\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    for byte in source.as_bytes() {
        visible.extend(decoder.feed(&[*byte]).unwrap());
    }
    assert_eq!(visible, "回答");
    assert_eq!(decoder.reasoning_bytes, "正在推理".len());
    assert!(decoder.generated_bytes > decoder.reasoning_bytes);
    assert_eq!(
        decoder.into_turn(visible).reasoning_content.as_deref(),
        Some("正在推理")
    );
}

#[test]
fn heartbeat_only_stream_times_out_but_active_reasoning_can_keep_generating() {
    for reasoning in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            read_request(&mut stream);
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").unwrap();
            for _ in 0..25 {
                let event = if reasoning {
                    "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"step \"}}]}\n\n"
                } else {
                    ": ping\n\n"
                };
                if stream.write_all(event.as_bytes()).is_err() {
                    return;
                }
                thread::sleep(Duration::from_millis(70));
            }
            let _=stream.write_all(b"data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n");
        });
        let settings = Settings {
            connection: crate::domain::settings::ModelService {
                base_url: format!("http://{address}/v1"),
                model: "deepseek-watch-fixture".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut progress = Vec::new();
        let result = run_request(super::super::turn::request_turn_with_limits(
            &settings,
            || request_body(&settings, &[], Api::Native),
            |_| {},
            |p| progress.push(p),
            super::super::watch::Limits {
                generation_idle: Duration::from_secs(1),
                total: Duration::from_secs(8),
                restart: false,
            },
        ));
        if reasoning {
            assert_eq!(result.unwrap().text, "done");
            assert!(
                progress
                    .iter()
                    .any(|p| matches!(p, TurnProgress::Reasoning(_)))
            );
        } else {
            assert!(result.err().unwrap().contains("正文、思考或工具参数"));
            assert!(
                progress
                    .iter()
                    .any(|p| matches!(p, TurnProgress::Heartbeat))
            );
        }
        server.join().unwrap();
    }
}

/// What a request to a service with Anthropic's protocol ends with when it streams
/// `events`, each a pause apart, and gives up after a second without progress; and
/// whether the reader was told that the model is thinking though nothing shows it.
fn paced_claude(events: Vec<Value>) -> (Result<String, String>, bool) {
    let mut reply = vec![(0, SSE_HEAD.to_owned())];
    reply.extend(
        events
            .iter()
            .map(|event| (70, format!("data: {event}\n\n"))),
    );
    let (mut settings, server) = paced_service(vec![reply]);
    settings.model = "claude-opus-5-6".into();
    set_protocol(&mut settings, Api::Anthropic);
    let mut thinking = false;
    let result = run_request(super::super::turn::request_turn_with_limits(
        &settings,
        || crate::inference::request_body(&settings, &[Message::text(Role::User, "hi")]),
        |_| {},
        |p| thinking |= matches!(p, TurnProgress::Thinking),
        super::super::watch::Limits {
            generation_idle: Duration::from_secs(1),
            total: Duration::from_secs(8),
            restart: false,
        },
    ));
    server.join().unwrap();
    (result.map(|turn| turn.text), thinking)
}

#[test]
fn a_model_thinking_with_nothing_to_show_is_not_taken_for_a_stalled_one() {
    let start = json!({"type":"content_block_start","index":0,
        "content_block":{"type":"thinking","thinking":"","signature":""}});
    let quiet = |i: usize| match i % 3 {
        0 => {
            json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":""}})
        }
        1 => json!({"type":"ping"}),
        _ => {
            json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"s"}})
        }
    };
    let stop = json!({"type":"content_block_stop","index":0});
    let answer = [
        json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"done"}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"}}),
        json!({"type":"message_stop"}),
    ];
    let mut thinks = vec![start.clone()];
    thinks.extend((0..25).map(quiet));
    thinks.push(stop.clone());
    thinks.extend(answer.clone());
    let (result, thinking) = paced_claude(thinks);
    assert_eq!(result.unwrap(), "done");
    assert!(thinking);

    // With no thinking open, pings say only that the connection is up.
    let mut stalls = vec![start, stop];
    stalls.extend((0..25).map(|_| json!({"type":"ping"})));
    stalls.extend(answer);
    let error = paced_claude(stalls).0.unwrap_err();
    assert!(error.contains("正文、思考或工具参数"), "{error}");
}

#[test]
fn an_open_reasoning_item_keeps_a_responses_stream_alive() {
    let mut decoder = Decoder::new(Api::Responses);
    let mut alive = |event: Value| {
        let before = decoder.alive_events;
        decoder
            .feed(format!("data: {event}\n\n").as_bytes())
            .unwrap();
        decoder.alive_events > before
    };
    assert!(!alive(json!({"type":"response.in_progress"})));
    assert!(alive(
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"reasoning"}})
    ));
    assert!(alive(json!({"type":"response.in_progress"})));
    assert!(alive(
        json!({"type":"response.output_item.done","output_index":0,"item":{"type":"reasoning"}})
    ));
    assert!(!alive(json!({"type":"response.in_progress"})));
    assert!(!alive(
        json!({"type":"response.output_item.added","output_index":1,"item":{"type":"message"}})
    ));
}

#[test]
fn deepseek_and_kimi_are_told_when_an_answer_had_no_thinking_behind_it() {
    use crate::{
        domain::{
            settings::{Provider, ReasoningEffort},
            transcript::{RecordedCall, RecordedTurn, Replay},
        },
        inference::protocol::origin,
    };
    let thinking = |provider: Provider, model: &str, level: Option<ReasoningEffort>| {
        let mut settings = crate::domain::Settings::default();
        settings.connection.provider = provider;
        settings.connection.base_url = provider.base_url().into();
        settings.connection.model = model.into();
        if let Some(level) = level {
            settings.connection.reasoning.insert(model.into(), level);
        }
        // A round of this model's, and one that another service answered meanwhile.
        let round = |origin: String, reasoning: Option<&str>| {
            let mut message = Message::text(Role::Assistant, "");
            message.replay = Some(Replay {
                turn: RecordedTurn {
                    origin: Some(origin),
                    text: String::new(),
                    calls: vec![RecordedCall {
                        index: 0,
                        id: "call_1".into(),
                        name: "read_file".into(),
                        arguments: r#"{"path":"a"}"#.into(),
                    }],
                    output: Vec::new(),
                    reasoning: reasoning.map(Into::into),
                    note: None,
                },
                results: vec!["contents".into()],
            });
            message
        };
        let messages = [
            Message::text(Role::User, "goal"),
            round(origin(&settings), Some("Look first.")),
            round("another-service".into(), None),
            Message::text(Role::Assistant, "Half of it is done."),
            Message::text(Role::User, "Go on"),
        ];
        request_body(&settings, &messages, Api::Chat)["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|message| message["role"] == "assistant")
            .map(|message| message["reasoning_content"].clone())
            .collect::<Vec<_>>()
    };
    for (provider, model) in [
        (Provider::DeepSeek, "deepseek-v4-pro"),
        (Provider::Moonshot, "kimi-k2.5"),
        (Provider::Moonshot, "kimi-k3"),
    ] {
        assert_eq!(
            thinking(provider, model, None),
            [json!("Look first."), json!(""), json!("")],
            "{model}"
        );
    }
    // Nothing is made up for a model that does not think, or for a service that has not
    // asked.
    for (provider, model, level) in [
        (
            Provider::DeepSeek,
            "deepseek-v4-pro",
            Some(ReasoningEffort::Off),
        ),
        (Provider::SiliconFlow, "deepseek-ai/DeepSeek-V4-Pro", None),
    ] {
        assert_eq!(
            thinking(provider, model, level),
            [json!("Look first."), Value::Null, Value::Null],
            "{provider:?}"
        );
    }
}
