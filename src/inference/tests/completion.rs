use super::*;
use crate::domain::execution::{StepKind, StepStatus};

#[test]
fn interrupted_chat_turns_keep_text_and_never_execute_even_complete_tool_arguments() {
    for streaming in [false, true] {
        for reason in [
            "content_filter",
            "sensitive",
            "insufficient_system_resource",
            "network_error",
            "abort",
            "error",
        ] {
            let root = crate::workspace::fixture();
            let call = json!({
                "index":0,"id":"write-1","type":"function",
                "function":{"name":"write_file","arguments":json!({"path":"must-not-exist.txt","content":"unexpected"}).to_string()}
            });
            let message = json!({"content":"准备执行：","tool_calls":[call]});
            let value = if streaming {
                json!({"choices":[{"delta":message,"finish_reason":reason}]})
            } else {
                json!({"choices":[{"message":message,"finish_reason":reason}]})
            };
            let body = if streaming {
                format!("data: {value}\n\ndata: [DONE]\n\n")
            } else {
                value.to_string()
            };
            let (mut settings, server) = scripted_service(vec![(
                "200 OK",
                if streaming {
                    "text/event-stream"
                } else {
                    "application/json"
                },
                &body,
            )]);
            settings.model = "chat-interrupted-fixture".into();
            let mut answer = String::new();
            let mut steps = Vec::new();
            let error = run_request(stream_chat(
                &settings,
                &[],
                |text| answer.push_str(&text),
                |step| step.record(&mut steps),
            ))
            .unwrap_err();
            assert!(error.contains(reason), "{error}");
            assert_eq!(answer, "准备执行：");
            assert!(!root.join("must-not-exist.txt").exists());
            assert!(steps.iter().any(|step| step.kind == StepKind::Model
                && step.status == StepStatus::Failed
                && step.detail == error));
            assert!(!steps.iter().any(|step| step.kind == StepKind::Tool && step.status == StepStatus::Completed));
            assert_eq!(server.join().unwrap().len(), 1);
            fs::remove_dir_all(root).unwrap();
        }
    }
}

#[test]
fn tool_finish_marker_without_tool_payload_is_not_a_successful_answer() {
    for streaming in [false, true] {
        let choice = if streaming {
            json!({"delta":{"content":"我来执行："},"finish_reason":"tool_calls"})
        } else {
            json!({"message":{"content":"我来执行："},"finish_reason":"tool_calls"})
        };
        let value = json!({"choices":[choice]});
        let body = if streaming {
            format!("data: {value}\n\ndata: [DONE]\n\n")
        } else {
            value.to_string()
        };
        let (mut settings, server) = scripted_service(vec![(
            "200 OK",
            if streaming {
                "text/event-stream"
            } else {
                "application/json"
            },
            &body,
        )]);
        settings.model = "chat-missing-tool-fixture".into();
        let mut answer = String::new();
        let error = run_request(stream_chat(
            &settings,
            &[],
            |text| answer.push_str(&text),
            |_| {},
        ))
        .unwrap_err();
        assert!(error.contains("未返回工具调用"), "{error}");
        assert_eq!(answer, "我来执行：");
        server.join().unwrap();
    }
}

#[test]
fn reasoning_that_uses_up_the_output_budget_reports_length_instead_of_empty_reply() {
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"正在分析\"},\"finish_reason\":\"length\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    // Asked twice more to think less before it gives up.
    let script = vec![("200 OK", "text/event-stream", body); 3];
    let (mut settings, server) = scripted_service(script);
    settings.model = "deepseek-reasoning-budget-fixture".into();
    let error = run_request(stream_chat(&settings, &[], |_| {}, |_| {})).unwrap_err();
    assert!(error.contains("finish_reason=length"), "{error}");
    let sent = server.join().unwrap();
    assert!(!sent[0].contains("still thinking") && sent[2].contains("still thinking"));
}

#[test]
fn a_reply_longer_than_the_output_limit_arrives_as_one_text() {
    let part = |pieces: &[&str], reason: &str| {
        let mut body = String::new();
        for piece in pieces {
            let event = json!({"choices":[{"delta":{"content":piece}}]});
            body.push_str(&format!("data: {event}\n\n"));
        }
        let end = json!({"choices":[{"delta":{},"finish_reason":reason}]});
        format!("{body}data: {end}\n\ndata: [DONE]\n\n")
    };
    let parts = [
        part(&["```rust\nfn one() {\n", "    let x ="], "length"),
        part(
            &["```rust\nfn ", "one() {\n    let x", " = 1;\n", "    le"],
            "length",
        ),
        part(&["    le", "t y = 2;\n}\n```\n"], "stop"),
    ];
    let script = parts
        .iter()
        .map(|body| ("200 OK", "text/event-stream", body.as_str()))
        .collect();
    let (mut settings, server) = scripted_service(script);
    settings.model = "chat-parts-fixture".into();
    let question = [Message::text(Role::User, "write it")];
    let mut answer = String::new();
    let mut steps = Vec::new();
    run_request(stream_chat(
        &settings,
        &question,
        |text| answer.push_str(&text),
        |step| step.record(&mut steps),
    ))
    .unwrap();
    assert_eq!(
        answer,
        "```rust\nfn one() {\n    let x = 1;\n    let y = 2;\n}\n```\n"
    );
    let mut ids: Vec<&str> = steps.iter().map(|step| step.id.as_str()).collect();
    ids.dedup();
    assert_eq!(ids, ["model:1", "model:2", "model:3"]);
    let sent = server.join().unwrap();
    let body: Value = serde_json::from_str(sent[2].split_once("\r\n\r\n").unwrap().1).unwrap();
    let roles: Vec<&str> = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["user", "assistant", "user", "assistant", "user"]);
}

#[test]
fn a_reply_cut_off_by_the_output_limit_comes_back_as_far_as_it_goes() {
    let calls = json!([
        {"index":0,"id":"c1","type":"function","function":{"name":"read_file","arguments":"{\"path\":\"b.txt\"}"}},
        {"index":1,"id":"c2","type":"function","function":{"name":"write_file","arguments":"{\"path\":\"big.py\",\"content\":\"def one("}}
    ]);
    let reply = |message: Value| {
        let event = json!({"choices":[{"delta":message,"finish_reason":"length"}]});
        format!("data: {event}\n\ndata: [DONE]\n\n")
    };
    let round = |body: String| {
        let (mut settings, server) = scripted_service(vec![("200 OK", "text/event-stream", &body)]);
        settings.model = "chat-cut-off-fixture".into();
        let turn = run_request(crate::inference::request_round(
            &settings,
            || crate::inference::protocol::request_body(&settings, &[]),
            |_| {},
            |_| {},
        ))
        .unwrap();
        // Asked for again, it would be cut off at the same place.
        assert_eq!(server.join().unwrap().len(), 1);
        assert!(turn.cut_off());
        turn
    };
    let turn = round(reply(
        json!({"content":"Reading, then writing.","tool_calls":calls}),
    ));
    assert_eq!(turn.text, "Reading, then writing.");
    // The call written to its end can run; the one cut off is kept apart from it.
    assert_eq!(turn.calls.len(), 1);
    assert_eq!(turn.calls[0].name, "read_file");
    let unfinished = turn.unfinished.as_ref().unwrap();
    assert_eq!(unfinished.call.name, "write_file");
    assert!(unfinished.call.arguments.ends_with("def one("));
    // A caller that does not go on by itself gets it as a call that says it was cut off.
    let turn = turn.whole().unwrap();
    assert!(!turn.cut_off());
    assert_eq!(turn.calls.len(), 2);
    let arguments: Value = serde_json::from_str(&turn.calls[1].arguments).unwrap();
    assert_eq!(arguments["cut_at_output_limit"], true, "{arguments}");
    // The limit may leave nothing but thinking, or a call whose arguments never began.
    let turn = round(reply(json!({"reasoning_content":"Let me see"})));
    assert!(turn.text.is_empty() && turn.calls.is_empty() && turn.unfinished.is_none());
    assert_eq!(turn.reasoning_content.as_deref(), Some("Let me see"));
    let mut begun = calls[1].clone();
    begun["function"]["arguments"] = json!("");
    let turn = round(reply(json!({"content":"Writing.","tool_calls":[begun]})));
    assert!(turn.calls.is_empty() && turn.unfinished.is_some());
    assert!(
        turn.whole()
            .is_err_and(|error| error.contains("finish_reason=length"))
    );
}

#[test]
fn text_only_stop_is_logged_and_still_finishes_without_extra_requests() {
    for streaming in [false, true] {
        let body = if streaming {
            "data: {\"choices\":[{\"delta\":{\"content\":\"完成\"},\"finish_reason\":\"stop\"}]}\n\n"
        } else {
            r#"{"choices":[{"message":{"content":"完成"},"finish_reason":"stop"}]}"#
        };
        let (mut settings, server) = scripted_service(vec![(
            "200 OK",
            if streaming {
                "text/event-stream"
            } else {
                "application/json"
            },
            body,
        )]);
        settings.model = "chat-stop-fixture".into();
        let root = crate::workspace::fixture();
        let mut steps = Vec::new();
        run_request(stream_chat(
            &settings,
            &[],
            |_| {},
            |step| step.record(&mut steps),
        ))
        .unwrap();
        let last = steps.last().unwrap();
        assert_eq!(last.status, StepStatus::Completed);
        assert!(last.detail.contains("结束原因：stop"));
        assert_eq!(server.join().unwrap().len(), 1);
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn stream_closed_before_a_terminal_marker_does_not_execute_prepared_tools() {
    let root = crate::workspace::fixture();
    let value = json!({"choices":[{"delta":{"content":"我来写入：","tool_calls":[{
        "index":0,"id":"write-1","type":"function","function":{
            "name":"write_file","arguments":json!({"path":"unexpected.txt","content":"no"}).to_string()
        }
    }]}}]});
    let body = format!("data: {value}\n\n");
    let (mut settings, server) = scripted_service(vec![("200 OK", "text/event-stream", &body)]);
    settings.model = "chat-eof-fixture".into();
    let mut answer = String::new();
    let error = run_request(stream_chat(
        &settings,
        &[],
        |text| answer.push_str(&text),
        |_| {},
    ))
    .unwrap_err();
    assert!(error.contains("连接提前结束"), "{error}");
    assert_eq!(answer, "我来写入：");
    assert!(!root.join("unexpected.txt").exists());
    server.join().unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_last_event_that_is_whole_but_unreadable_is_said_as_it_is() {
    // An error a gateway writes as plain text as the stream ends is not a connection cut
    // off, which another try would be made for.
    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\ndata: upstream overloaded, try later";
    let (mut settings, server) = scripted_service(vec![("200 OK", "text/event-stream", body)]);
    settings.model = "chat-eof-fixture".into();
    let error = run_request(stream_chat(&settings, &[], |_| {}, |_| {})).unwrap_err();
    assert!(error.contains("upstream overloaded"), "{error}");
    assert!(!error.contains("连接提前结束"), "{error}");
    assert_eq!(server.join().unwrap().len(), 1);
}

#[test]
fn an_address_that_answers_with_a_web_page_is_named_and_not_retried() {
    let page = "<!doctype html><html><head>\n<TITLE>  Example   Gateway </TITLE></head><body><h1>Welcome</h1></body></html>";
    for streaming in [true, false] {
        let (mut settings, server) =
            scripted_service(vec![("200 OK", "text/html; charset=utf-8", page)]);
        settings.model = "web-page-fixture".into();
        if !streaming {
            settings.provider = crate::domain::settings::Provider::Ollama;
        }
        let error = run_request(stream_chat(&settings, &[], |_| {}, |_| {})).unwrap_err();
        assert!(
            error.contains("返回的是一个网页") && error.contains("“Example Gateway”"),
            "{error}"
        );
        assert_eq!(server.join().unwrap().len(), 1, "a web page is not retried");
    }
    // Listing the models, as the connection test does, says the same.
    let (settings, server) = scripted_service(vec![("200 OK", "text/html", page)]);
    let error = run_request(crate::inference::fetch_models(&settings)).unwrap_err();
    assert!(error.contains("返回的是一个网页"), "{error}");
    server.join().unwrap();
}

#[test]
fn when_the_other_protocol_is_missing_too_the_first_refusal_is_shown() {
    let (mut settings, server) = scripted_service(vec![
        (
            "404 Not Found",
            "application/json",
            r#"{"error":{"message":"The model `gpt-typo` does not exist or you do not have access to it."}}"#,
        ),
        (
            "404 Not Found",
            "application/json",
            r#"{"error":{"message":"Not Found"}}"#,
        ),
    ]);
    settings.model = "gpt-typo".into();
    let error = run_request(stream_chat(&settings, &[], |_| {}, |_| {})).unwrap_err();
    assert!(error.contains("does not exist"), "{error}");
    assert_eq!(
        server.join().unwrap().len(),
        2,
        "the other protocol was tried"
    );
}

#[test]
fn a_not_found_from_an_address_without_a_version_suggests_adding_v1() {
    for versioned in [false, true] {
        // A 404 also tries the service's other protocols.
        let (mut settings, server) = scripted_service(vec![
            (
                "404 Not Found",
                "application/json",
                r#"{"error":{"message":"Not Found"}}"#,
            );
            2
        ]);
        settings.model = "missing-v1-fixture".into();
        if !versioned {
            settings.connection.base_url = settings.base_url.trim_end_matches("/v1").into();
        }
        let error = run_request(stream_chat(&settings, &[], |_| {}, |_| {})).unwrap_err();
        assert!(error.contains("HTTP 404"), "{error}");
        assert_eq!(error.contains("通常以 /v1 结尾"), !versioned, "{error}");
        server.join().unwrap();
    }
}

#[test]
fn a_refused_request_with_pictures_says_the_model_may_not_take_them() {
    use crate::domain::model::{ContextSource, ModelContext};
    use base64::Engine;
    let png = base64::engine::general_purpose::STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=")
        .unwrap();
    let picture = crate::domain::attachment::Attachment {
        name: "photo.png".into(),
        media_type: "image/png".into(),
        byte_len: png.len() as u64,
        data: Some(png.into()),
        ..Default::default()
    };
    for (pictures, takes_images, noted) in [
        (true, false, true),
        (true, true, false),
        (false, false, false),
    ] {
        let message = Message {
            replay: None,
            role: Role::User,
            content: "what is this".into(),
            reasoning_content: None,
            attachments: if pictures {
                vec![picture.clone()]
            } else {
                Vec::new()
            },
        };
        let (mut settings, server) = scripted_service(vec![(
            "400 Bad Request",
            "application/json",
            r#"{"error":{"message":"Invalid content"}}"#,
        )]);
        settings.model = "text-only-fixture".into();
        if takes_images {
            let mut context = ModelContext::new(128000, None, ContextSource::ModelsDev).unwrap();
            context.images = Some(true);
            settings
                .model_contexts
                .insert("text-only-fixture".into(), context);
        }
        let messages = std::slice::from_ref(&message);
        let error = run_request(stream_chat(&settings, messages, |_| {}, |_| {})).unwrap_err();
        assert!(error.contains("HTTP 400"), "{error}");
        assert_eq!(error.contains("可能不支持图片输入"), noted, "{error}");
        server.join().unwrap();
    }
    // A picture sent earlier says little about a model no catalog knows, unless the
    // service speaks of images.
    let mut earlier = Message::text(Role::User, "what is this");
    earlier.attachments = vec![picture];
    let messages = [
        earlier,
        Message::text(Role::Assistant, "A cat."),
        Message::text(Role::User, "and now a long story"),
    ];
    for (detail, noted) in [
        ("This model's maximum context length is 8192 tokens", false),
        ("Image input is not supported for this model", true),
    ] {
        let body = json!({ "error": { "message": detail } }).to_string();
        let (mut settings, server) =
            scripted_service(vec![("400 Bad Request", "application/json", &body)]);
        settings.model = "unknown-fixture".into();
        let error = run_request(stream_chat(&settings, &messages, |_| {}, |_| {})).unwrap_err();
        assert_eq!(error.contains("可能不支持图片输入"), noted, "{error}");
        server.join().unwrap();
    }
}

#[test]
fn a_service_s_own_headers_go_with_every_request_and_replace_janus_s() {
    let (mut settings, server) = scripted_service(vec![
        (
            "200 OK",
            "application/json",
            r#"{"data":[{"id":"gateway-model"}]}"#,
        ),
        (
            "400 Bad Request",
            "application/json",
            r#"{"error":{"message":"stop here"}}"#,
        ),
    ]);
    settings.model = "gateway-model".into();
    settings.connection.headers =
        r#"{"X-Title": "Janus", "Authorization": "Bearer gateway-token"}"#.into();
    let models = run_request(crate::inference::fetch_models(&settings))
        .unwrap()
        .0;
    assert_eq!(models.models, ["gateway-model"]);
    run_request(stream_chat(&settings, &[], |_| {}, |_| {})).unwrap_err();
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 2);
    for request in requests {
        let request = request.to_ascii_lowercase();
        assert!(request.contains("x-title: janus"), "{request}");
        // One authorization header, the gateway's.
        assert_eq!(request.matches("authorization:").count(), 1, "{request}");
        assert!(
            request.contains("authorization: bearer gateway-token"),
            "{request}"
        );
        assert!(!request.contains("test-credential"), "{request}");
    }
    // A header Janus cannot send is named before anything is sent.
    settings.connection.headers = r#"{"Content-Length": "1"}"#.into();
    let error = run_request(stream_chat(&settings, &[], |_| {}, |_| {})).unwrap_err();
    assert!(
        error.contains("Content-Length") && error.contains("请求头"),
        "{error}"
    );
}

#[test]
fn a_service_without_a_model_list_is_tested_with_a_model_named_by_hand() {
    let (mut settings, server) = scripted_service(vec![
        (
            "404 Not Found",
            "application/json",
            r#"{"error":{"message":"Not Found"}}"#,
        ),
        (
            "200 OK",
            "application/json",
            r#"{"choices":[{"message":{"role":"assistant","content":"Hi"},"finish_reason":"stop"}]}"#,
        ),
    ]);
    settings.model.clear();
    settings.connection.custom_models = "my-deployment".into();
    run_request(crate::inference::test_connection(&settings)).unwrap();
    let requests = server.join().unwrap();
    assert!(
        requests[1].contains(r#""model":"my-deployment""#),
        "{}",
        requests[1]
    );
    // Without one, the missing list is the answer.
    let (mut settings, server) = scripted_service(vec![(
        "404 Not Found",
        "application/json",
        r#"{"error":{"message":"Not Found"}}"#,
    )]);
    settings.model.clear();
    let error = run_request(crate::inference::test_connection(&settings)).unwrap_err();
    assert!(error.contains("HTTP 404"), "{error}");
    server.join().unwrap();
}

#[test]
fn a_service_without_a_model_list_lists_the_models_named_by_hand() {
    let (mut settings, server) = scripted_service(vec![(
        "404 Not Found",
        "application/json",
        r#"{"error":{"message":"Not Found"}}"#,
    )]);
    settings.connection.custom_models = "my-deployment, other-deployment".into();
    let models = run_request(crate::inference::fetch_models(&settings))
        .unwrap()
        .0;
    assert_eq!(models.models, ["my-deployment", "other-deployment"]);
    assert!(!models.verified);
    server.join().unwrap();
}

#[test]
fn calls_of_a_reply_that_ended_for_an_unknown_reason_never_run() {
    let reply = |reason: &str, message: Value| {
        let value = json!({"choices":[{"delta":message,"finish_reason":reason}]});
        format!("data: {value}\n\ndata: [DONE]\n\n")
    };
    let call = json!({
        "index":0,"id":"write-1","type":"function",
        "function":{"name":"write_file","arguments":json!({"path":"must-not-exist.txt","content":"unexpected"}).to_string()}
    });
    let odd = reply("schema_enforcement_failed", json!({"tool_calls":[call]}));
    let root = crate::workspace::fixture();
    let workspace = crate::workspace::Workspace::open(&root).unwrap();
    let (mut settings, server) =
        scripted_service(vec![("200 OK", "text/event-stream", odd.as_str()); 2]);
    settings.model = "chat-interrupted-fixture".into();
    let error = run_request(crate::agent::run(
        &settings,
        &[Message::text(Role::User, "写一个文件")],
        &workspace,
        |_| {},
        |_| {},
    ))
    .unwrap_err();
    assert!(error.contains("schema_enforcement_failed"), "{error}");
    assert!(!root.join("must-not-exist.txt").exists());
    // Asked for once more, as an answer that cannot be used.
    assert_eq!(server.join().unwrap().len(), 2);
    fs::remove_dir_all(root).unwrap();

    // A reply that is only text stands, and one cut off is known by either name.
    for (reason, cut_off) in [("something_new", false), ("max_tokens", true)] {
        let text = reply(reason, json!({"content":"好的。"}));
        let (mut settings, server) = scripted_service(vec![("200 OK", "text/event-stream", &text)]);
        settings.model = "chat-interrupted-fixture".into();
        let turn = run_request(crate::inference::request_round(
            &settings,
            || json!({"messages":[],"stream":true}),
            |_| {},
            |_| {},
        ))
        .unwrap();
        assert_eq!((turn.text.as_str(), turn.cut_off()), ("好的。", cut_off));
        assert_eq!(server.join().unwrap().len(), 1);
    }
}
