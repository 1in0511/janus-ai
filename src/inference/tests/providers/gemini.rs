use super::*;

#[test]
fn gemini_preserves_thought_signatures_and_structured_function_responses() {
    let root = crate::workspace::fixture();
    let first = sse(&[
        json!({"candidates":[{"content":{"role":"model","parts":[{"thought":true,"text":"先写文件。"}]}}]}),
        json!({"candidates":[{"content":{"role":"model","parts":[{"functionCall":{"id":"gemini-1","name":"write_file","args":{"path":"native.txt","content":"ok"}},"thoughtSignature":"opaque-gemini-signature"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":25,"candidatesTokenCount":8,"thoughtsTokenCount":10}}),
    ]);
    let final_reply = r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"完成"}]},"finishReason":"STOP"}]}"#;
    let (mut settings, server) = scripted_service(vec![
        ("200 OK", "text/event-stream", &first),
        ("200 OK", "application/json", final_reply),
    ]);
    settings.provider = Provider::Gemini;
    settings.base_url = settings.base_url.trim_end_matches("/v1").to_owned();
    settings.model = "models/gemini-3-fixture".into();
    let mut answer = String::new();
    run_request(crate::inference::tests::support::archived_exchange(
        &settings,
        &messages(),
        &crate::workspace::Workspace::open(&root).unwrap(),
        |delta| answer.push_str(&delta),
        |_| {},
    ))
    .unwrap();
    assert_eq!(answer, "完成");
    assert!(!root.join("native.txt").exists());
    let requests = server.join().unwrap();
    for request in &requests {
        assert!(request.starts_with(
            "POST /v1beta/models/gemini-3-fixture:streamGenerateContent?alt=sse HTTP/1.1"
        ));
        assert!(
            request
                .to_lowercase()
                .contains("x-goog-api-key: test-credential")
        );
        assert!(!request.to_lowercase().contains("authorization:"));
        assert!(!request.lines().next().unwrap().contains("credential"));
    }
    let followup = body(&requests[1]);
    assert!(followup["tools"][0]["functionDeclarations"][0]["parametersJsonSchema"].is_object());
    assert!(
        followup["systemInstruction"]["parts"][0]["text"]
            .as_str()
            .unwrap()
            .contains("interactive assistant")
    );
    let history = followup["contents"].as_array().unwrap();
    let assistant = &history[history.len() - 2];
    assert_eq!(
        assistant["parts"][1]["thoughtSignature"],
        "opaque-gemini-signature"
    );
    let response = &history.last().unwrap()["parts"][0]["functionResponse"];
    assert_eq!(response["id"], "gemini-1");
    assert_eq!(response["name"], "write_file");
    assert!(
        response["response"]["result"]
            .as_str()
            .unwrap()
            .contains("native.txt")
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn gemini_filters_thought_text_and_rejects_blocked_or_truncated_tool_turns() {
    for reason in ["MAX_TOKENS", "SAFETY", "MALFORMED_FUNCTION_CALL"] {
        for streaming in [false, true] {
            let value = json!({"candidates":[{"content":{"parts":[{"thought":true,"text":"仅用于推理"},{"text":"部分回答"},{"functionCall":{"name":"write_file","args":{"path":"native.txt","content":"bad"}}}]},"finishReason":reason}]});
            let reply = if streaming {
                sse(&[value])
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
                &reply,
            )]);
            settings.provider = Provider::Gemini;
            settings.model = "gemini-fixture".into();
            let root = crate::workspace::fixture();
            let mut answer = String::new();
            let error = run_request(crate::agent::run(
                &settings,
                &messages(),
                &crate::workspace::Workspace::open(&root).unwrap(),
                |delta| answer.push_str(&delta),
                |_| {},
            ))
            .unwrap_err();
            assert!(!error.is_empty());
            // Thought text never shows; what was streamed before the refusal stays.
            assert!(answer.is_empty() || answer == "部分回答", "{answer}");
            assert!(!root.join("native.txt").exists());
            assert_eq!(server.join().unwrap().len(), 1);
            fs::remove_dir_all(root).unwrap();
        }
    }
}

#[test]
fn gemini_stream_accepts_fragmented_utf8_and_reports_token_usage_and_reasoning_completion() {
    let source = sse(&[
        json!({"candidates":[{"content":{"parts":[{"thought":true,"text":"思考"}]}}]}),
        json!({"candidates":[{"content":{"parts":[{"text":"回答"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":12,"candidatesTokenCount":3,"thoughtsTokenCount":4}}),
    ]);
    let mut decoder = Decoder::new(Api::Gemini);
    let mut text = String::new();
    for byte in source.bytes() {
        text.extend(decoder.feed(&[byte]).unwrap());
    }
    assert!(decoder.reasoning_finished);
    let turn = decoder.into_turn(text).validate().unwrap();
    assert_eq!(turn.text, "回答");
    assert_eq!(turn.thinking, "思考");
    assert_eq!(
        turn.usage.summary().unwrap(),
        "输入 12 tokens · 输出 3 tokens · 推理 4 tokens"
    );
}

#[test]
fn gemini_non_streaming_rpc_omits_openai_stream_fields_from_the_wire_body() {
    let (mut settings, server) = service(
        "200 OK",
        r#"{"candidates":[{"content":{"parts":[{"text":"Hi"}]},"finishReason":"STOP"}]}"#,
        1,
    );
    settings.provider = Provider::Gemini;
    settings.model = "gemini-3-fixture".into();
    settings.base_url = settings.base_url.trim_end_matches("/v1").into();
    let mut payload = crate::inference::protocol::request_body(&settings, &messages());
    payload["stream"] = json!(false);
    run_request(async {
        let http = crate::inference::transport::client(&settings)?;
        let (response, _) =
            crate::inference::transport::send_chat_request(&http, &settings, &payload).await?;
        crate::inference::transport::read_json(response).await
    })
    .unwrap();
    let requests = server.join().unwrap();
    assert!(
        requests[0].starts_with("POST /v1beta/models/gemini-3-fixture:generateContent HTTP/1.1")
    );
    let payload = body(&requests[0]);
    assert!(payload["contents"].is_array());
    assert!(payload.get("stream").is_none());
    assert!(payload.get("stream_options").is_none());
}
