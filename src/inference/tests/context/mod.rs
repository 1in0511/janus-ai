mod usage;

use super::*;

#[test]
fn oversized_input_fails_before_contacting_a_model() {
    let settings = Settings {
        connection: crate::domain::settings::ModelService {
            context_window_tokens: 4096,
            ..Default::default()
        },
        ..Default::default()
    };
    let messages = [Message::text(Role::User, "x".repeat(50000))];
    let error = run_request(stream_chat(&settings, &messages, |_| {}, |_| {})).unwrap_err();
    assert!(error.contains("上下文上限"), "{error}");
}
#[test]
fn provider_overflow_is_returned_without_a_summary_request() {
    let (mut settings, server) = service(
        "400 Bad Request",
        r#"{"error":{"message":"context length exceeded"}}"#,
        1,
    );
    settings.model = "overflow-fixture".into();
    let error = run_request(stream_chat(
        &settings,
        &[Message::text(Role::User, "hello")],
        |_| {},
        |_| {},
    ))
    .unwrap_err();
    assert!(error.contains("context length"), "{error}");
    assert_eq!(server.join().unwrap().len(), 1);
}

#[test]
fn a_workspace_chat_fits_a_window_nobody_names_in_claude_s_format() {
    let reply = json!({"role":"assistant","content":[{"type":"text","text":"done"}],"stop_reason":"end_turn"}).to_string();
    // One each that takes a level, a switch and a level, and a budget.
    for model in ["glm-5.4", "deepseek-v4-pro", "qwen3.7-plus"] {
        let (mut settings, server) = scripted_service(vec![("200 OK", "application/json", &reply)]);
        settings.base_url = settings.base_url.replace("/v1", "/anthropic");
        settings.model = model.into();
        let root = tempfile::tempdir().unwrap();
        let workspace = crate::workspace::Workspace::open(root.path()).unwrap();
        let (sender, receiver) = mpsc::channel();
        let _cancel = spawn_chat(
            settings,
            vec![Message::text(Role::User, "What is in this folder?")],
            Some(workspace),
            1,
            1,
            Arc::new(move |event| {
                let _ = sender.send(event);
            }),
        );
        let error = loop {
            match receiver.recv_timeout(Duration::from_secs(15)).unwrap() {
                Event::Finished { error, .. } => break error,
                _ => continue,
            }
        };
        assert!(error.is_none(), "{model}: {error:?}");
        assert_eq!(server.join().unwrap().len(), 1, "{model}");
    }
}

#[test]
fn near_limit_request_sends_original_messages_once() {
    let (mut settings, server) = service(
        "200 OK",
        r#"{"choices":[{"message":{"content":"OK"},"finish_reason":"stop"}]}"#,
        1,
    );
    settings.model = "near-limit-fixture".into();
    settings.context_window_tokens = 4096;
    settings.max_output_tokens = Some(256);
    let early = format!("original-evidence:{}", "a".repeat(14300));
    let messages = [
        Message::text(Role::User, early.clone()),
        Message::text(Role::Assistant, "received"),
        Message::text(Role::User, "continue"),
    ];
    run_request(stream_chat(&settings, &messages, |_| {}, |_| {})).unwrap();
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 1);
    let body: Value = serde_json::from_str(requests[0].split_once("\r\n\r\n").unwrap().1).unwrap();
    let contents: Vec<_> = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["content"].as_str().unwrap())
        .collect();
    assert_eq!(contents, [early.as_str(), "received", "continue"]);
}
