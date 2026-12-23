use super::*;

#[test]
fn discovery_and_connectivity_test_use_authenticated_read_only_requests() {
    let list = r#"{"data":[{"id":"b"},{"id":"a"},{"id":"b"},{"id":" "}]}"#;
    // A service on this computer is asked what LM Studio tells of its models, which this
    // one does not; the test of the connection gets a server of its own, so the order in
    // which the two arrive does not matter.
    let (settings, server) = scripted_service(vec![
        ("200 OK", "application/json", list),
        ("404 Not Found", "application/json", "{}"),
        ("404 Not Found", "application/json", "{}"),
    ]);
    let (tested, tested_server) = service("200 OK", list, 1);
    let (sender, receiver) = mpsc::channel();
    let emit: Emit = Arc::new(move |event| {
        sender.send(event).unwrap();
    });
    // The public catalog is over 1 MiB.
    let catalog_body = json!({"openai":{"models":{"a":{"limit":{"context":128000}},"b":{"limit":{"context":200000}}}},"ignored":{"padding":" ".repeat(1_100_000)}}).to_string();
    let (catalog_settings, catalog_server) = service("200 OK", &catalog_body, 1);
    crate::agent::spawn_models_from(settings, 7, emit.clone(), &catalog_settings.base_url);
    spawn_connection_test(tested, 8, emit);
    let mut seen = 0;
    while seen != 7 {
        match receiver.recv_timeout(Duration::from_secs(5)).unwrap() {
            Event::Models {
                generation: 7,
                result,
                ..
            } => {
                assert_eq!(result.unwrap(), ["a", "b"]);
                seen |= 1;
            }
            Event::ConnectionTest {
                generation: 8,
                result,
            } => {
                assert!(result.is_ok());
                seen |= 2;
            }
            Event::ModelReasoning { generation: 7, .. } => {}
            Event::ModelContexts {
                generation: 7,
                contexts,
                ..
            } => {
                assert_ne!(
                    seen & 1,
                    0,
                    "metadata arrived before the selectable model list"
                );
                assert_eq!(contexts["a"].window, 128000);
                assert_eq!(contexts["b"].window, 200000);
                seen |= 4;
            }
            event => panic!("unexpected event: {event:?}"),
        }
    }
    assert_eq!(seen, 7);
    let catalog_request = &catalog_server.join().unwrap()[0];
    assert!(!catalog_request.to_lowercase().contains("authorization:"));
    assert!(!catalog_request.contains("test-credential"));
    let requests = server.join().unwrap();
    assert!(requests[0].starts_with("GET /v1/models HTTP/1.1\r\n"));
    assert!(requests[1].starts_with("GET /api/v1/models HTTP/1.1\r\n"));
    assert!(requests[2].starts_with("GET /api/v0/models HTTP/1.1\r\n"));
    let tested = tested_server.join().unwrap();
    assert!(tested[0].starts_with("GET /v1/models HTTP/1.1\r\n"));
    for request in requests.iter().chain(&tested) {
        assert!(
            request
                .to_lowercase()
                .contains("authorization: bearer test-credential\r\n"),
            "{request}"
        );
    }
}

#[test]
fn connectivity_test_reports_authentication_failure() {
    let (settings, server) = service("401 Unauthorized", "{}", 1);
    let (sender, receiver) = mpsc::channel();
    spawn_connection_test(
        settings,
        4,
        Arc::new(move |event| {
            sender.send(event).unwrap();
        }),
    );
    match receiver.recv_timeout(Duration::from_secs(5)).unwrap() {
        Event::ConnectionTest {
            generation: 4,
            result: Err(error),
        } => assert!(error.contains("401")),
        event => panic!("unexpected event: {event:?}"),
    }
    server.join().unwrap();
}

#[test]
fn rejects_unsafe_endpoint_shapes() {
    for base in [
        "file:///etc/passwd",
        "https://key@example.com/v1",
        "https://a.test/v1?key=x",
    ] {
        assert!(endpoint(base, "models").is_err());
    }
    assert_eq!(
        endpoint("http://127.0.0.1:11434/v1/", "chat/completions")
            .unwrap()
            .as_str(),
        "http://127.0.0.1:11434/v1/chat/completions"
    );
}

#[test]
fn a_service_that_streams_the_model_only_to_verified_accounts_is_asked_for_whole_replies() {
    let whole = |text: &str| {
        format!(
            r#"{{"choices":[{{"index":0,"message":{{"role":"assistant","content":"{text}"}},"finish_reason":"stop"}}]}}"#
        )
    };
    let (first, second) = (whole("whole reply"), whole("second reply"));
    let (mut settings, server) = scripted_service(vec![
        (
            "400 Bad Request",
            "application/json",
            r#"{"error":{"message":"Your organization must be verified to stream this model. Please go to: https://platform.openai.com/settings/organization/general and click on Verify Organization.","type":"invalid_request_error","param":"stream","code":"unsupported_value"}}"#,
        ),
        ("200 OK", "application/json", &first),
        ("200 OK", "application/json", &second),
    ]);
    settings.model = "unverified-stream-fixture".into();
    let ask = |content: &str| {
        let mut answer = String::new();
        run_request(stream_chat(
            &settings,
            &[Message {
                replay: None,
                attachments: Vec::new(),
                reasoning_content: None,
                role: Role::User,
                content: content.into(),
            }],
            |text| answer.push_str(&text),
            |_| {},
        ))
        .map(|_| answer)
    };
    assert_eq!(ask("first question").unwrap(), "whole reply");
    // The next request asks for a whole reply at once.
    assert_eq!(ask("second question").unwrap(), "second reply");
    let requests = server.join().unwrap();
    let payload = |request: &str| -> Value {
        serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap()
    };
    assert_eq!(payload(&requests[0])["stream"], true);
    for request in &requests[1..] {
        assert!(request.starts_with("POST /v1/chat/completions HTTP/1.1"));
        assert!(
            request
                .to_ascii_lowercase()
                .contains("accept: application/json"),
            "{request}"
        );
        let payload = payload(request);
        assert_eq!(payload["stream"], false);
        assert!(payload.get("stream_options").is_none(), "{payload}");
    }
}

#[test]
fn a_service_that_refuses_one_thing_after_another_is_asked_without_each() {
    let reply = r#"{"choices":[{"index":0,"message":{"role":"assistant","content":"answered"},"finish_reason":"stop"}]}"#;
    let (mut settings, server) = scripted_service(vec![
        (
            "400 Bad Request",
            "application/json",
            r#"{"error":{"message":"Your organization must be verified to stream this model.","param":"stream"}}"#,
        ),
        (
            "400 Bad Request",
            "application/json",
            r#"{"error":{"message":"Your organization must be verified to generate reasoning summaries.","param":"reasoning.summary"}}"#,
        ),
        ("200 OK", "application/json", reply),
    ]);
    settings.model = "refuses-twice-fixture".into();
    let mut answer = String::new();
    run_request(stream_chat(
        &settings,
        &[Message {
            replay: None,
            attachments: Vec::new(),
            reasoning_content: None,
            role: Role::User,
            content: "question".into(),
        }],
        |text| answer.push_str(&text),
        |_| {},
    ))
    .unwrap();
    assert_eq!(answer, "answered");
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 3);
    // Leaving out the summary adds no empty field to a body that has none.
    let last: Value = serde_json::from_str(requests[2].split_once("\r\n\r\n").unwrap().1).unwrap();
    assert!(last.get("reasoning").is_none(), "{last}");
}

#[test]
fn a_strict_gateway_is_asked_again_without_the_fields_it_does_not_know() {
    let reply = "data: {\"choices\":[{\"delta\":{\"content\":\"answered\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    let (mut settings, server) = scripted_service(vec![
        (
            "400 Bad Request",
            "application/json",
            r#"{"object":"error","message":"[{'type': 'extra_forbidden', 'loc': ('body', 'stream_options'), 'msg': 'Extra inputs are not permitted'}]","code":400}"#,
        ),
        (
            "422 Unprocessable Entity",
            "application/json",
            r#"{"detail":[{"type":"extra_forbidden","loc":["body","messages",1,"reasoning_content"],"msg":"Extra inputs are not permitted"}]}"#,
        ),
        ("200 OK", "text/event-stream", reply),
        ("200 OK", "text/event-stream", reply),
    ]);
    settings.provider = crate::domain::settings::Provider::Nvidia;
    settings.model = "strict-gateway-fixture".into();
    let history = thinking_history();
    for _ in 0..2 {
        let mut answer = String::new();
        run_request(stream_chat(
            &settings,
            &history,
            |text| answer.push_str(&text),
            |_| {},
        ))
        .unwrap();
        assert_eq!(answer, "answered");
    }
    let requests = server.join().unwrap();
    let payload = |request: &str| -> Value {
        serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap()
    };
    let thinking = |payload: &Value| {
        payload["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m.get("reasoning_content").is_some())
    };
    let first = payload(&requests[0]);
    assert!(first.get("stream_options").is_some() && thinking(&first));
    let second = payload(&requests[1]);
    assert!(second.get("stream_options").is_none() && thinking(&second));
    // The next question goes without both at once.
    for request in &requests[2..] {
        let payload = payload(request);
        assert_eq!(payload["stream"], true);
        assert!(payload.get("stream_options").is_none() && !thinking(&payload));
    }
}

/// A question after an answer whose thinking is handed back, to a service that keeps
/// thinking in its messages.
fn thinking_history() -> [Message; 3] {
    let message = |role, content: &str, thinking: Option<&str>| Message {
        replay: None,
        attachments: Vec::new(),
        reasoning_content: thinking.map(Into::into),
        role,
        content: content.into(),
    };
    [
        message(Role::User, "first question", None),
        message(Role::Assistant, "first answer", Some("thought it over")),
        message(Role::User, "second question", None),
    ]
}

#[test]
fn only_a_complaint_about_the_thinking_itself_takes_it_out() {
    let complaints = [
        // DeepSeek asks for thinking it was not handed back.
        r#"{"error":{"message":"Missing `reasoning_content` field in the assistant message at message index 1.","type":"invalid_request_error"}}"#,
        // An unrelated complaint that echoes the message, thinking and all.
        r#"{"object":"error","message":"[{'type': 'string_type', 'loc': ('body', 'messages', 1, 'content'), 'msg': 'Input should be a valid string', 'input': {'role': 'assistant', 'content': 1, 'reasoning_content': 'thought it over'}}]","code":400}"#,
    ];
    for (index, complaint) in complaints.into_iter().enumerate() {
        let (mut settings, server) =
            scripted_service(vec![("400 Bad Request", "application/json", complaint)]);
        settings.provider = crate::domain::settings::Provider::Nvidia;
        settings.model = format!("complaint-fixture-{index}");
        let error =
            run_request(stream_chat(&settings, &thinking_history(), |_| {}, |_| {})).unwrap_err();
        assert!(error.contains("HTTP 400"), "{error}");
        assert_eq!(server.join().unwrap().len(), 1, "{complaint}");
    }
}

#[test]
fn a_service_that_asks_for_the_thinking_behind_every_answer_is_given_it() {
    let reply = r#"{"choices":[{"index":0,"message":{"role":"assistant","content":"answered"},"finish_reason":"stop"}]}"#;
    // How two vendors say it.
    let complaints = [
        r#"{"error":{"message":"The `reasoning_content` in the thinking mode must be passed back to the API.","type":"invalid_request_error"}}"#,
        r#"{"error":{"message":"thinking is enabled but reasoning_content is missing in assistant tool call message at index 1","type":"invalid_request_error"}}"#,
    ];
    for (index, complaint) in complaints.into_iter().enumerate() {
        let (mut settings, server) = scripted_service(vec![
            ("400 Bad Request", "application/json", complaint),
            ("200 OK", "application/json", reply),
            ("200 OK", "application/json", reply),
        ]);
        // A gateway's own name for the model says nothing of what is behind it.
        settings.model = format!("house-model-{index}");
        let mut history = thinking_history().to_vec();
        history.extend([
            Message::text(Role::Assistant, "an answer of another model"),
            Message::text(Role::User, "third question"),
        ]);
        for _ in 0..2 {
            run_request(stream_chat(&settings, &history, |_| {}, |_| {})).unwrap();
        }
        let thinking: Vec<Vec<Value>> = server
            .join()
            .unwrap()
            .iter()
            .map(|request| {
                let body: Value =
                    serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
                body["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|message| message["role"] == "assistant")
                    .map(|message| message["reasoning_content"].clone())
                    .collect()
            })
            .collect();
        assert_eq!(thinking[0], [Value::Null, Value::Null]);
        // What was thought goes back, and that nothing was is said; the next request does
        // so from the start.
        for request in &thinking[1..] {
            assert_eq!(request[..], [json!("thought it over"), json!("")]);
        }
    }
}

#[test]
fn a_service_that_refuses_thinking_under_its_own_name_for_it_is_asked_without_it() {
    use crate::domain::transcript::{RecordedCall, RecordedTurn, Replay};
    let mut settings = Settings::default();
    settings.connection.base_url = "https://gateway.example/v1".into();
    settings.connection.model = "named-reasoning-fixture".into();
    let mut round = Message::text(Role::Assistant, "");
    round.replay = Some(Replay {
        turn: RecordedTurn {
            origin: Some(crate::inference::protocol::origin(&settings)),
            text: String::new(),
            calls: vec![RecordedCall {
                index: 0,
                id: "call_1".into(),
                name: "read_file".into(),
                arguments: "{}".into(),
            }],
            output: vec![
                json!({"janus_provider_output":[{"role":"assistant","reasoning":"Look first."}]}),
            ],
            reasoning: None,
            note: None,
        },
        results: vec!["contents".into()],
    });
    let body = crate::inference::request_body(&settings, &[round]);
    let retried = |error: &str| {
        let mut codec = crate::inference::codec::Codec::new(&settings).unwrap();
        let sent = codec.request(&settings, &body).unwrap();
        assert_eq!(sent.body["messages"][0]["reasoning"], "Look first.");
        codec.retry(&settings, &body, 400, error).unwrap()
    };
    let again = retried(
        "messages.0.assistant.reasoning: property 'messages.0.assistant.reasoning' is unsupported",
    )
    .unwrap();
    assert!(
        again.body["messages"][0].get("reasoning").is_none(),
        "{}",
        again.body
    );
    // The thinking level is another field.
    assert!(retried("Unsupported parameter: 'reasoning_effort'").is_none());
}

#[test]
fn a_refusal_is_kept_only_once_going_without_it_worked() {
    let reply = "data: {\"choices\":[{\"delta\":{\"content\":\"answered\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    let refusal = r#"{"error":{"message":"property 'stream_options' is unsupported","type":"invalid_request_error"}}"#;
    let (mut settings, server) = scripted_service(vec![
        ("400 Bad Request", "application/json", refusal),
        (
            "400 Bad Request",
            "application/json",
            r#"{"error":{"message":"The model is not available on this account.","type":"invalid_request_error"}}"#,
        ),
        ("200 OK", "text/event-stream", reply),
    ]);
    settings.provider = crate::domain::settings::Provider::Nvidia;
    settings.model = "unproven-refusal-fixture".into();
    let question = [Message {
        replay: None,
        attachments: Vec::new(),
        reasoning_content: None,
        role: Role::User,
        content: "question".into(),
    }];
    assert!(run_request(stream_chat(&settings, &question, |_| {}, |_| {})).is_err());
    let mut answer = String::new();
    run_request(stream_chat(
        &settings,
        &question,
        |text| answer.push_str(&text),
        |_| {},
    ))
    .unwrap();
    assert_eq!(answer, "answered");
    let requests = server.join().unwrap();
    let options = |request: &String| {
        let payload: Value =
            serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
        payload.get("stream_options").is_some()
    };
    assert_eq!(
        requests.iter().map(options).collect::<Vec<_>>(),
        [true, false, true]
    );
}

#[test]
fn an_output_limit_the_service_refuses_is_left_to_its_own_default() {
    use crate::domain::model::{ContextSource, ModelContext};
    let reply = r#"{"choices":[{"index":0,"message":{"role":"assistant","content":"answered"},"finish_reason":"stop"}]}"#;
    let refusals = [
        (
            "400 Bad Request",
            r#"{"error":{"message":"Invalid max_tokens value, the valid range of max_tokens is [1, 8192]","type":"invalid_request_error"}}"#,
        ),
        (
            "400 Bad Request",
            r#"{"object":"error","message":"Requested token count exceeds the model's maximum context length of 32768 tokens. You requested a total of 35000 tokens: 3000 tokens from the input messages and 32000 tokens for the completion.","code":400}"#,
        ),
        (
            "413 Payload Too Large",
            r#"{"error":{"message":"Request too large for model on tokens per minute (TPM): Limit 12000, Requested 32150, please reduce your message size and try again.","type":"tokens"}}"#,
        ),
    ];
    for (index, (status, refusal)) in refusals.into_iter().enumerate() {
        let (mut settings, server) = scripted_service(vec![
            (status, "application/json", refusal),
            ("200 OK", "application/json", reply),
            ("200 OK", "application/json", reply),
        ]);
        settings.model = format!("long-output-fixture-{index}");
        let mut context = ModelContext::new(131_072, None, ContextSource::ModelsDev).unwrap();
        context.output = Some(65_536);
        let model = settings.model.clone();
        settings.model_contexts.insert(model, context);
        let ask = || {
            let mut answer = String::new();
            run_request(stream_chat(
                &settings,
                &[Message {
                    replay: None,
                    attachments: Vec::new(),
                    reasoning_content: None,
                    role: Role::User,
                    content: "question".into(),
                }],
                |text| answer.push_str(&text),
                |_| {},
            ))
            .unwrap();
            answer
        };
        assert_eq!(ask(), "answered");
        // The next request goes without it from the start.
        assert_eq!(ask(), "answered");
        let received = server.join().unwrap();
        assert_eq!(received.len(), 3);
        assert!(
            received[0].contains(r#""max_tokens":32768"#),
            "{}",
            received[0]
        );
        for request in &received[1..] {
            assert!(!request.contains("max_tokens"), "{request}");
        }
    }
}

#[test]
fn an_output_limit_refusal_is_not_answered_by_asking_again_where_none_was_sent() {
    use crate::domain::model::{ContextSource, ModelContext};
    use crate::inference::{Api, codec::Codec};
    let mut settings = Settings {
        connection: crate::domain::settings::ModelService {
            base_url: "https://gateway.example/v1".into(),
            model: "limit-refusal-fixture".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut context = ModelContext::new(131_072, None, ContextSource::ModelsDev).unwrap();
    context.output = Some(65_536);
    let model = settings.model.clone();
    settings.model_contexts.insert(model, context);
    let body = crate::inference::protocol::request_body(&settings, &[]);
    // The Responses API's own default is the model's limit, so none is sent, and a
    // refusal that names the field is not about one Janus chose.
    set_protocol(&mut settings, Api::Responses);
    let mut codec = Codec::new(&settings).unwrap();
    let sent = codec.request(&settings, &body).unwrap();
    assert!(
        sent.body.get("max_output_tokens").is_none(),
        "{}",
        sent.body
    );
    let again = codec
        .retry(
            &settings,
            &body,
            400,
            "max_output_tokens must be at least 16",
        )
        .unwrap();
    assert!(again.is_none());
    // Where it was sent, the request goes again without it.
    set_protocol(&mut settings, Api::Chat);
    let mut codec = Codec::new(&settings).unwrap();
    let sent = codec.request(&settings, &body).unwrap();
    assert_eq!(sent.body["max_tokens"], 32_768);
    let again = codec
        .retry(&settings, &body, 400, "Invalid max_tokens value")
        .unwrap()
        .unwrap();
    assert!(again.body.get("max_tokens").is_none(), "{}", again.body);
}

#[test]
fn unsupported_chat_endpoint_falls_back_once_and_remembers_responses_for_followups() {
    let stream = "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"OK\",\"output_index\":0}\n\nevent: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n";
    let (mut settings, server) = scripted_service(vec![
        (
            "500 Internal Server Error",
            "application/json",
            r#"{"error":{"message":"codex channel: /v1/chat/completions endpoint not supported"}}"#,
        ),
        ("200 OK", "text/event-stream", stream),
        (
            "200 OK",
            "application/json",
            r#"{"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"second reply"}]}]}"#,
        ),
    ]);
    settings.model = "chat-fallback-fixture".into();
    let mut messages = vec![
        Message {
            replay: None,
            attachments: Vec::new(),
            reasoning_content: None,
            role: Role::System,
            content: "system instruction".into(),
        },
        Message {
            replay: None,
            attachments: Vec::new(),
            reasoning_content: None,
            role: Role::User,
            content: "first question".into(),
        },
    ];
    let mut answer = String::new();
    run_request(stream_chat(
        &settings,
        &messages,
        |text| answer.push_str(&text),
        |_| {},
    ))
    .unwrap();
    assert_eq!(answer, "OK");
    messages.extend([
        Message {
            replay: None,
            attachments: Vec::new(),
            reasoning_content: None,
            role: Role::Assistant,
            content: answer,
        },
        Message {
            replay: None,
            attachments: Vec::new(),
            reasoning_content: None,
            role: Role::User,
            content: "follow-up question".into(),
        },
    ]);
    let mut answer = String::new();
    run_request(stream_chat(
        &settings,
        &messages,
        |text| answer.push_str(&text),
        |_| {},
    ))
    .unwrap();
    assert_eq!(answer, "second reply");
    let requests = server.join().unwrap();
    assert!(requests[0].starts_with("POST /v1/chat/completions HTTP/1.1"));
    for request in &requests[1..] {
        assert!(request.starts_with("POST /v1/responses HTTP/1.1"));
    }
    let payload: Value =
        serde_json::from_str(requests[2].split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(
        payload["instructions"],
        format!(
            "system instruction\n\nCurrent date: {}.",
            crate::domain::date::today()
        )
    );
    assert_eq!(payload["store"], false);
    assert_eq!(payload["input"].as_array().unwrap().len(), 3);
    assert_eq!(payload["input"][0]["role"], "user");
    assert_eq!(payload["input"][0]["content"][0]["type"], "input_text");
    assert_eq!(payload["input"][0]["content"][0]["text"], "first question");
    assert_eq!(payload["input"][1]["role"], "assistant");
    assert_eq!(payload["input"][1]["content"][0]["type"], "output_text");
    assert_eq!(payload["input"][1]["content"][0]["text"], "OK");
    assert_eq!(payload["input"][2]["role"], "user");
    assert_eq!(payload["input"][2]["content"][0]["type"], "input_text");
    assert_eq!(
        payload["input"][2]["content"][0]["text"],
        "follow-up question"
    );
}

/// How a service refuses a model that takes tools while it thinks only in OpenAI's other
/// format.
const ONLY_RESPONSES: &str = r#"{"error":{"message":"Function tools with reasoning_effort are not supported for gpt-5.4 in /v1/chat/completions. Please use /v1/responses instead.","type":"invalid_request_error","param":"reasoning_effort"}}"#;

#[test]
fn a_model_that_needs_the_responses_api_is_asked_there_once_the_service_says_so() {
    let reply = |text: &str| {
        json!({"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":text}]}]})
            .to_string()
    };
    let (first, second) = (reply("first reply"), reply("second reply"));
    let (mut settings, server) = scripted_service(vec![
        ("400 Bad Request", "application/json", ONLY_RESPONSES),
        ("200 OK", "application/json", &first),
        ("200 OK", "application/json", &second),
    ]);
    settings.model = "gpt-5.4".into();
    for expected in ["first reply", "second reply"] {
        let mut answer = String::new();
        run_request(stream_chat(
            &settings,
            &[Message::text(Role::User, "question")],
            |text| answer.push_str(&text),
            |_| {},
        ))
        .unwrap();
        assert_eq!(answer, expected);
    }
    let requests = server.join().unwrap();
    assert!(requests[0].starts_with("POST /v1/chat/completions HTTP/1.1"));
    for request in &requests[1..] {
        assert!(
            request.starts_with("POST /v1/responses HTTP/1.1"),
            "{request}"
        );
        let body: Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
        // The thinking level was not what the service minded.
        assert!(body["reasoning"]["effort"].is_string(), "{body}");
    }
}

#[test]
fn a_model_that_needs_the_responses_api_and_cannot_get_it_says_what_to_change() {
    let ask = |settings: &Settings| {
        run_request(stream_chat(
            settings,
            &[Message::text(Role::User, "question")],
            |_| {},
            |_| {},
        ))
        .unwrap_err()
    };
    // Chosen in Settings, the protocol is kept.
    let (mut settings, server) = service("400 Bad Request", ONLY_RESPONSES, 1);
    settings.model = "gpt-5.4".into();
    set_protocol(&mut settings, crate::inference::Api::Chat);
    let error = ask(&settings);
    assert!(
        error.contains("Please use /v1/responses") && error.contains("API 协议"),
        "{error}"
    );
    server.join().unwrap();
    // A gateway may not have it.
    let (mut settings, server) = scripted_service(vec![
        ("400 Bad Request", "application/json", ONLY_RESPONSES),
        ("404 Not Found", "application/json", "{}"),
    ]);
    settings.model = "gpt-5.4".into();
    let error = ask(&settings);
    assert!(
        error.contains("Please use /v1/responses") && error.contains("关闭思考"),
        "{error}"
    );
    server.join().unwrap();
}

#[test]
fn a_round_written_in_one_of_openai_s_formats_goes_back_in_the_other_without_its_own_blocks() {
    use crate::domain::transcript::{RecordedCall, RecordedTurn, Replay};
    use crate::inference::Api;
    let mut settings = Settings::default();
    settings.connection.base_url = "https://gateway.example/v1".into();
    settings.connection.model = "both-formats-fixture".into();
    let round = |output: Value| {
        let mut message = Message::text(Role::Assistant, "");
        message.replay = Some(Replay {
            turn: RecordedTurn {
                origin: Some(crate::inference::protocol::origin(&settings)),
                text: "Reading it.".into(),
                calls: vec![RecordedCall {
                    index: 0,
                    id: "call_1".into(),
                    name: "read_file".into(),
                    arguments: r#"{"path":"a"}"#.into(),
                }],
                output: vec![json!({"janus_provider_output":output})],
                reasoning: None,
                note: None,
            },
            results: vec!["contents".into()],
        });
        [Message::text(Role::User, "goal"), message]
    };
    let chat = round(
        json!([{"role":"assistant","content":"Reading it.","reasoning_details":[{"type":"reasoning.text","text":"x"}],"tool_calls":[{"id":"call_1","type":"function","function":{"name":"read_file","arguments":"{\"path\":\"a\"}"}}]}]),
    );
    let responses = round(json!([
        {"type":"reasoning","id":"rs_1","encrypted_content":"sealed","summary":[]},
        {"type":"function_call","id":"fc_1","call_id":"call_1","name":"read_file","arguments":"{\"path\":\"a\"}"}
    ]));
    let types = |body: &Value| -> Vec<String> {
        body["input"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["type"].as_str().unwrap_or("none").to_owned())
            .collect()
    };
    let body = request_body(&settings, &chat, Api::Responses);
    assert_eq!(
        types(&body),
        [
            "message",
            "message",
            "function_call",
            "function_call_output"
        ],
        "{body}"
    );
    let body = request_body(&settings, &responses, Api::Responses);
    assert_eq!(
        types(&body),
        [
            "message",
            "reasoning",
            "function_call",
            "function_call_output"
        ],
        "{body}"
    );
    let body = request_body(&settings, &responses, Api::Chat);
    let answer = &body["messages"][1];
    assert!(answer.get("type").is_none(), "{answer}");
    assert!(answer.get("encrypted_content").is_none(), "{answer}");
    assert_eq!(answer["tool_calls"][0]["id"], "call_1");
    let body = request_body(&settings, &chat, Api::Chat);
    assert!(
        body["messages"][1]["reasoning_details"].is_array(),
        "{body}"
    );
}

#[test]
fn server_errors_keep_the_remote_reason_redact_credentials_and_do_not_retry_blindly() {
    let (mut settings, server) = service(
        "500 Internal Server Error",
        r#"{"error":{"message":"upstream unavailable for credential test-credential"}}"#,
        1,
    );
    settings.model = "chat-error-fixture".into();
    let error = run_request(stream_chat(
        &settings,
        &[],
        |_| panic!("unexpected reply"),
        |_| {},
    ))
    .unwrap_err();
    assert!(error.contains("HTTP 500") && error.contains("upstream unavailable"));
    assert!(!error.contains("test-credential"));
    assert!(error.contains("[密钥已隐藏]"));
    assert_eq!(server.join().unwrap().len(), 1);
}

#[test]
fn keys_sent_in_a_service_s_own_headers_are_hidden_from_its_errors() {
    let (mut settings, server) = service(
        "401 Unauthorized",
        r#"{"error":{"message":"bad token Bearer gw-secret-123456 for org-region us"}}"#,
        1,
    );
    settings.model = "chat-error-fixture".into();
    settings.connection.headers =
        r#"{"Authorization":"Bearer gw-secret-123456","X-Region":"us"}"#.into();
    let error = run_request(stream_chat(
        &settings,
        &[],
        |_| panic!("unexpected reply"),
        |_| {},
    ))
    .unwrap_err();
    assert!(!error.contains("gw-secret-123456"), "{error}");
    assert!(error.contains("[密钥已隐藏]"), "{error}");
    // Short values are not keys, and the rest of the reason stays readable.
    assert!(error.contains("region us"), "{error}");
    assert_eq!(server.join().unwrap().len(), 1);
}

#[test]
fn a_services_own_parameters_are_merged_into_its_requests() {
    let (mut settings, server) = service(
        "200 OK",
        r#"{"choices":[{"message":{"content":"OK"},"finish_reason":"stop"}]}"#,
        1,
    );
    settings.model = "parameters-fixture".into();
    settings.parameters =
        r#"{"temperature": 0.3, "stream_options": null, "extra": {"top_k": 20}}"#.into();
    let messages = [Message::text(Role::User, "hello")];
    run_request(stream_chat(&settings, &messages, |_| {}, |_| {})).unwrap();
    let request = server.join().unwrap().remove(0);
    let body: Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(body["temperature"], 0.3);
    assert_eq!(body["extra"], json!({"top_k": 20}));
    assert!(body.get("stream_options").is_none(), "{body}");
    assert_eq!(body["model"], "parameters-fixture");

    settings.parameters = "[1, 2]".into();
    let error = run_request(stream_chat(&settings, &messages, |_| {}, |_| {})).unwrap_err();
    assert!(
        error.contains("JSON 对象") && error.contains("请求参数"),
        "{error}"
    );
}

#[test]
fn request_parameters_merge_objects_level_by_level() {
    let mut body = json!({
        "contents": [1],
        "generationConfig": {"maxOutputTokens": 100, "thinkingConfig": {"thinkingBudget": 0}},
        "stream": true,
    });
    let parameters = json!({
        "generationConfig": {"temperature": 0.9, "thinkingConfig": null},
        "stream": false,
        "safetySettings": [],
    });
    crate::inference::transport::merge_parameters(
        &mut body,
        parameters.as_object().unwrap().clone(),
    );
    assert_eq!(
        body,
        json!({
            "contents": [1],
            "generationConfig": {"maxOutputTokens": 100, "temperature": 0.9},
            "stream": false,
            "safetySettings": [],
        })
    );
}

#[test]
fn tool_arguments_are_asked_for_as_they_are_written_where_a_service_takes_that() {
    use crate::domain::settings::Provider;
    use crate::inference::{Api, codec::Codec};
    let tools = json!([
        {"type":"function","function":{"name":"write_file","description":"Writes.","parameters":{"type":"object","properties":{"content":{"type":"string"}}}}},
        {"type":"function","function":{"name":"read_file","description":"Reads.","parameters":{"type":"object","properties":{"path":{"type":"string"}}}}}
    ]);
    let at = |provider: Provider, address: &str, model: &str, api: Api| {
        let mut settings = Settings {
            connection: crate::domain::settings::ModelService {
                provider,
                base_url: address.into(),
                model: model.into(),
                ..Default::default()
            },
            ..Default::default()
        };
        set_protocol(&mut settings, api);
        settings
    };
    let body = |settings: &Settings, tools: &Value| {
        let mut body = crate::inference::protocol::request_body(settings, &[]);
        body["tools"] = tools.clone();
        body
    };
    let sent = |settings: &Settings, body: &Value| {
        let mut codec = Codec::new(settings).unwrap();
        codec.request(settings, body).unwrap().body
    };
    let anthropic = Provider::Anthropic.base_url();
    let claude = at(
        Provider::Anthropic,
        anthropic,
        "claude-opus-5-5",
        Api::Anthropic,
    );
    let written = sent(&claude, &body(&claude, &tools));
    for tool in written["tools"].as_array().unwrap() {
        assert_eq!(tool["eager_input_streaming"], true, "{tool}");
        assert!(tool["input_schema"].is_object(), "{tool}");
    }
    // A reply that comes in one piece has nothing to send early.
    let mut whole = body(&claude, &tools);
    whole["stream"] = json!(false);
    let whole = sent(&claude, &whole).to_string();
    assert!(!whole.contains("eager_input_streaming"), "{whole}");

    let dashscope = "https://dashscope.aliyuncs.com/compatible-mode/v1";
    for (provider, address, model, api, asked) in [
        (
            Provider::Zhipu,
            Provider::Zhipu.base_url(),
            "glm-5.3",
            Api::Chat,
            true,
        ),
        (
            Provider::Zai,
            Provider::Zai.base_url(),
            "glm-4.7",
            Api::Chat,
            true,
        ),
        // Not documented for these.
        (
            Provider::Zhipu,
            Provider::Zhipu.base_url(),
            "glm-4.5",
            Api::Chat,
            false,
        ),
        (Provider::Qwen, dashscope, "glm-5.3", Api::Chat, true),
        (Provider::Qwen, dashscope, "glm-4.7", Api::Chat, false),
        (Provider::Qwen, dashscope, "qwen3.8-max", Api::Chat, false),
        (
            Provider::OpenAi,
            "https://gateway.example/v1",
            "glm-5.3",
            Api::Chat,
            false,
        ),
        // Another vendor's models in Anthropic's format.
        (
            Provider::Zhipu,
            "https://open.bigmodel.cn/api/anthropic",
            "glm-5.3",
            Api::Anthropic,
            false,
        ),
        (
            Provider::MiniMax,
            Provider::MiniMax.base_url(),
            "minimax-m3.1",
            Api::Anthropic,
            false,
        ),
    ] {
        let settings = at(provider, address, model, api);
        let written = sent(&settings, &body(&settings, &tools));
        assert_eq!(
            written["tool_stream"] == true,
            asked,
            "{address} {model}: {written}"
        );
        assert!(
            !written.to_string().contains("eager_input_streaming"),
            "{address} {model}: {written}"
        );
        // Without tools there is nothing to ask for.
        let plain = sent(&settings, &body(&settings, &json!([])));
        assert!(plain.get("tool_stream").is_none(), "{plain}");
    }

    // A gateway that does not know the field is asked without it from then on.
    for (settings, refusal) in [
        (
            at(
                Provider::Anthropic,
                "https://relay.example",
                "claude-opus-5-5",
                Api::Anthropic,
            ),
            "tools.0.custom.eager_input_streaming: Extra inputs are not permitted",
        ),
        (
            at(
                Provider::Zhipu,
                "https://relay.example/v4",
                "glm-5.3",
                Api::Chat,
            ),
            "Unrecognized request argument supplied: tool_stream",
        ),
    ] {
        let body = body(&settings, &tools);
        let asks = |body: &Value| {
            let body = body.to_string();
            body.contains("eager_input_streaming") || body.contains("tool_stream")
        };
        let mut codec = Codec::new(&settings).unwrap();
        assert!(asks(&codec.request(&settings, &body).unwrap().body));
        let again = codec
            .retry(&settings, &body, 400, refusal)
            .unwrap()
            .unwrap();
        assert!(!asks(&again.body), "{}", again.body);
        assert_eq!(again.body["tools"].as_array().unwrap().len(), 2);
        codec.remember();
        assert!(!asks(&sent(&settings, &body)));
    }
}

#[test]
fn a_tool_with_a_loose_schema_does_not_keep_kimi_from_answering() {
    use crate::domain::settings::Provider;
    use crate::inference::{Api, codec::Codec};
    let tools = json!([{"type":"function","function":{"name":"search","description":"Searches.","parameters":{
        "type":"object",
        "properties":{"mode":{"enum":["smart","full"]},"tags":{"type":"array","items":{}}}
    }}}]);
    let at = |provider: Provider, address: &str, api: Api| {
        let mut settings = Settings {
            connection: crate::domain::settings::ModelService {
                provider,
                base_url: address.into(),
                model: "kimi-k3".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        set_protocol(&mut settings, api);
        settings
    };
    let body = |settings: &Settings| {
        let mut body = crate::inference::protocol::request_body(settings, &[]);
        body["tools"] = tools.clone();
        body
    };
    let as_given = &tools[0]["function"]["parameters"];
    let complete = json!({
        "type":"object",
        "properties":{
            "mode":{"type":"string","enum":["smart","full"]},
            "tags":{"type":"array","items":{"type":"string"}}
        }
    });
    let own = Provider::Moonshot.base_url();
    for (provider, address, api, path) in [
        (
            Provider::Moonshot,
            own,
            Api::Chat,
            "/tools/0/function/parameters",
        ),
        (
            Provider::OpenAi,
            "https://api.kimi.com/coding/v1",
            Api::Chat,
            "/tools/0/function/parameters",
        ),
        (
            Provider::Moonshot,
            "https://api.moonshot.cn/anthropic",
            Api::Anthropic,
            "/tools/0/input_schema",
        ),
    ] {
        let settings = at(provider, address, api);
        let mut codec = Codec::new(&settings).unwrap();
        let sent = codec.request(&settings, &body(&settings)).unwrap().body;
        assert_eq!(sent.pointer(path), Some(&complete), "{address}: {sent}");
    }

    // The same service behind a gateway says so, and is remembered. Every other service
    // gets the schema as the tool gives it.
    let settings = at(Provider::OpenAi, "https://kimi-relay.example/v1", Api::Chat);
    let body = body(&settings);
    let parameters = |sent: &Value| sent["tools"][0]["function"]["parameters"].clone();
    let mut codec = Codec::new(&settings).unwrap();
    let sent = codec.request(&settings, &body).unwrap().body;
    assert_eq!(parameters(&sent), *as_given);
    let refusal = "Invalid request: tools.function.parameters is not a valid moonshot flavored json schema, details: <At path 'properties.mode': type is not defined>";
    let again = codec
        .retry(&settings, &body, 400, refusal)
        .unwrap()
        .unwrap();
    assert_eq!(parameters(&again.body), complete);
    // Refused again, it is not sent the same way once more.
    assert!(
        codec
            .retry(&settings, &body, 400, refusal)
            .unwrap()
            .is_none()
    );
    codec.remember();
    let next = Codec::new(&settings)
        .unwrap()
        .request(&settings, &body)
        .unwrap()
        .body;
    assert_eq!(parameters(&next), complete);
}

#[test]
fn earlier_answers_are_labelled_for_the_models_that_read_the_label() {
    let said = |text: &str| json!([{"type":"output_text","text":text}]);
    let call =
        json!({"id":"call-1","type":"function","function":{"name":"read_file","arguments":"{}"}});
    let conversation = json!({
        "messages":[
            {"role":"user","content":"读 a.txt"},
            {"role":"assistant","content":"先看看。","tool_calls":[call]},
            {"role":"tool","tool_call_id":"call-1","content":"ok"},
            {"role":"assistant","content":"读完了。"},
            {"role":"user","content":"继续"},
        ],
        "stream":true,
    });
    let settings = |base: &str, model: &str| {
        let mut settings = support::codec_settings(crate::inference::Api::Responses);
        settings.provider = crate::domain::settings::Provider::OpenAi;
        settings.base_url = base.into();
        settings.model = model.into();
        settings
    };
    let labels = |body: &Value| {
        body["input"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["type"] == "message")
            .map(|item| item["phase"].clone())
            .collect::<Vec<_>>()
    };
    let official = "https://api.openai.com/v1";
    let labelled = json!([null, "commentary", "final_answer", null]);
    let plain = json!([null, null, null, null]);
    for (base, model, expected) in [
        (official, "gpt-5.4", &labelled),
        ("https://eu.api.openai.com/v1", "gpt-5.3-codex", &labelled),
        (
            "https://fixture.openai.azure.com/openai/v1",
            "gpt-5.6",
            &labelled,
        ),
        // Models that give their messages no label, and a gateway that may not know it.
        (official, "gpt-5.3", &plain),
        (official, "gpt-5.2", &plain),
        ("https://gateway.example/v1", "gpt-5.4", &plain),
    ] {
        let settings = settings(base, model);
        let mut codec = crate::inference::codec::Codec::new(&settings).unwrap();
        let body = codec.request(&settings, &conversation).unwrap().body;
        assert_eq!(json!(labels(&body)), *expected, "{base} {model}");
    }

    // The items of a round the model wrote itself go back with the labels it gave them.
    let mut own = conversation;
    own["_janus_history"] = json!([{"output":[{"janus_provider_output":[
        {"type":"message","role":"assistant","content":said("先看看。"),"phase":"final_answer"},
        {"type":"function_call","call_id":"call-1","name":"read_file","arguments":"{}"},
    ]}]}]);
    let settings = settings(official, "gpt-5.4");
    let mut codec = crate::inference::codec::Codec::new(&settings).unwrap();
    let body = codec.request(&settings, &own).unwrap().body;
    assert_eq!(
        json!(labels(&body)),
        json!([null, "final_answer", "final_answer", null])
    );

    // A service that does not know the label is asked again without any.
    let refused = "Unknown parameter: 'input[1].phase'.";
    let again = codec.retry(&settings, &own, 400, refused).unwrap().unwrap();
    assert_eq!(json!(labels(&again.body)), plain);
}
