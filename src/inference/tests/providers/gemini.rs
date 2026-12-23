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
fn a_call_gemini_wrote_whole_before_the_output_limit_runs() {
    let cut = json!({"candidates":[{"content":{"parts":[{"functionCall":{"name":"write_file","args":{"path":"native.txt","content":"whole"}}}]},"finishReason":"MAX_TOKENS"}]});
    let done =
        json!({"candidates":[{"content":{"parts":[{"text":"written"}]},"finishReason":"STOP"}]});
    let replies = [sse(&[cut]), sse(&[done])];
    let script = replies
        .iter()
        .map(|reply| ("200 OK", "text/event-stream", reply.as_str()))
        .collect();
    let (mut settings, server) = scripted_service(script);
    settings.provider = Provider::Gemini;
    settings.model = "gemini-cut-off-fixture".into();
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
    assert_eq!(
        fs::read_to_string(root.join("native.txt")).unwrap(),
        "whole"
    );
    assert_eq!(server.join().unwrap().len(), 2);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn gemini_filters_thought_text_and_rejects_blocked_tool_turns() {
    for reason in ["SAFETY", "MALFORMED_FUNCTION_CALL"] {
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
        "输入 12 tokens · 输出 3 tokens · 思考 4 tokens"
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

#[test]
fn parallel_gemini_calls_to_one_function_are_each_answered() {
    use crate::domain::transcript::{RecordedCall, RecordedTurn, Replay};
    let mut settings = support::codec_settings(Api::Gemini);
    settings.model = "gemini-3-fixture".into();
    let call = |id: &str, path: &str| RecordedCall {
        index: 0,
        id: id.into(),
        name: "read_file".into(),
        arguments: json!({"path":path}).to_string(),
    };
    // With the ids Gemini gave its calls, and without them; and under a name Janus took
    // as that of the tool meant.
    for (ids, made) in [
        (true, "read_file"),
        (false, "read_file"),
        (false, "default_api.read_file"),
    ] {
        let block = |id: &str, path: &str| {
            let mut call = json!({"name":made,"args":{"path":path}});
            if ids {
                call["id"] = json!(id);
            }
            json!({"functionCall":call,"thoughtSignature":format!("sig-{path}")})
        };
        let mut round = Message::text(Role::Assistant, "");
        round.replay = Some(Replay {
            turn: RecordedTurn {
                origin: Some(crate::inference::protocol::origin(&settings)),
                text: String::new(),
                calls: vec![call("g-1", "a.txt"), call("g-2", "b.txt")],
                output: vec![
                    json!({"janus_provider_output":[block("g-1","a.txt"), block("g-2","b.txt")]}),
                ],
                reasoning: None,
                note: None,
            },
            results: vec!["A".into(), "B".into()],
        });
        let messages = [Message::text(Role::User, "read both"), round];
        let body = support::request_body(&settings, &messages, Api::Gemini);
        let contents = body["contents"].as_array().unwrap();
        let calls = &contents[1]["parts"];
        assert_eq!(calls.as_array().unwrap().len(), 2, "{body}");
        let responses = contents[2]["parts"].as_array().unwrap();
        assert_eq!(responses.len(), 2, "{body}");
        for (response, (id, result)) in responses.iter().zip([("g-1", "A"), ("g-2", "B")]) {
            assert_eq!(response["functionResponse"]["response"]["result"], result);
            if ids {
                assert_eq!(response["functionResponse"]["id"], id, "{body}");
            }
        }
    }
}

#[test]
fn calls_gemini_gives_no_id_get_one_no_other_round_has() {
    let value = json!({"candidates":[{"content":{"parts":[{"functionCall":{"name":"list_directory","args":{"path":"."}}}]},"finishReason":"STOP"}]});
    let stream = sse(&[value]);
    let mut ids = Vec::new();
    for _ in 0..2 {
        let (mut settings, server) =
            scripted_service(vec![("200 OK", "text/event-stream", &stream)]);
        settings.provider = Provider::Gemini;
        settings.model = "gemini-fixture".into();
        settings.base_url = settings.base_url.trim_end_matches("/v1").into();
        let body =
            crate::inference::protocol::request_body(&settings, &[Message::text(Role::User, "hi")]);
        let turn = run_request(crate::inference::request_turn(
            &settings,
            || body.clone(),
            |_| {},
            |_| {},
        ))
        .unwrap();
        ids.push(turn.calls[0].id.clone());
        server.join().unwrap();
    }
    assert!(ids[0].starts_with("gemini_"), "{ids:?}");
    assert_ne!(ids[0], ids[1]);
}

#[test]
fn gemini_3_signatures_over_openai_s_protocol_go_back_with_their_calls() {
    let signature = json!({"google":{"thought_signature":"sig-1"}});
    for streaming in [false, true] {
        let root = crate::workspace::fixture();
        let arguments = json!({"path":"."}).to_string();
        let (head, tail) = arguments.split_at(4);
        let first = if streaming {
            sse(&[
                json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-a","type":"function","extra_content":signature,"function":{"name":"list_directory","arguments":head}}]}}]}),
                json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":tail}}]},"finish_reason":"tool_calls"}]}),
            ]) + "data: [DONE]\n\n"
        } else {
            json!({"choices":[{"message":{"tool_calls":[{"id":"call-a","type":"function","extra_content":signature,"function":{"name":"list_directory","arguments":arguments}}]},"finish_reason":"tool_calls"}]}).to_string()
        };
        let done =
            json!({"choices":[{"message":{"content":"done"},"finish_reason":"stop"}]}).to_string();
        let (mut settings, server) = scripted_service(vec![
            (
                "200 OK",
                if streaming {
                    "text/event-stream"
                } else {
                    "application/json"
                },
                &first,
            ),
            ("200 OK", "application/json", &done),
        ]);
        settings.model = "gemini-3-flash-preview".into();
        run_request(crate::agent::run(
            &settings,
            &messages(),
            &crate::workspace::Workspace::open(&root).unwrap(),
            |_| {},
            |_| {},
        ))
        .unwrap();
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 2);
        let sent = body(&requests[1]);
        let call = sent["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find_map(|message| message["tool_calls"].get(0))
            .unwrap_or_else(|| panic!("{sent}"))
            .clone();
        assert_eq!(call["id"], "call-a");
        assert_eq!(call["extra_content"], signature, "streaming: {streaming}");
        assert!(
            sent["messages"]
                .as_array()
                .unwrap()
                .iter()
                .all(|message| message.get("call_extras").is_none()),
            "{sent}"
        );
        fs::remove_dir_all(root).unwrap();
    }
}

fn gemini_round(
    streaming: bool,
    replies: Vec<(&str, &str)>,
) -> (Result<crate::inference::Turn, String>, Vec<Value>) {
    let kind = if streaming {
        "text/event-stream"
    } else {
        "application/json"
    };
    let (mut settings, server) = scripted_service(
        replies
            .into_iter()
            .map(|(status, reply)| (status, kind, reply))
            .collect(),
    );
    settings.provider = Provider::Gemini;
    settings.model = "gemini-fixture".into();
    let turn = run_request(async {
        Ok(crate::inference::request_round(
            &settings,
            || json!({"messages":[{"role":"user","content":"hi"}],"stream":streaming}),
            |_| {},
            |_| {},
        )
        .await)
    })
    .unwrap();
    let requests = server.join().unwrap();
    (turn, requests.iter().map(|request| body(request)).collect())
}

#[test]
fn a_gemini_reply_written_in_parts_comes_back_as_one() {
    let first = sse(&[
        json!({"candidates":[{"content":{"parts":[{"text":"第一部分，"}]}}],"usageMetadata":{"promptTokenCount":100,"candidatesTokenCount":20}}),
        json!({"candidates":[{"content":{"parts":[{"text":"还没完，"}]},"continuationToken":"dG9rZW4="}]}),
        json!({"candidates":[{"finishReason":"CONTINUATION"}],"usageMetadata":{"promptTokenCount":100,"candidatesTokenCount":50}}),
    ]);
    let rest = sse(&[
        json!({"candidates":[{"content":{"parts":[{"text":"第二部分。"},{"functionCall":{"id":"call-1","name":"read_file","args":{"path":"a.txt"}},"thoughtSignature":"signed"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":150,"cachedContentTokenCount":90,"candidatesTokenCount":7}}),
    ]);
    let (turn, requests) = gemini_round(true, vec![("200 OK", &first), ("200 OK", &rest)]);
    let turn = turn.unwrap();
    assert!(!turn.cut_off());
    assert_eq!(turn.text, "第一部分，还没完，第二部分。");
    assert_eq!(turn.calls.len(), 1);
    assert_eq!(turn.calls[0].name, "read_file");
    let blocks = turn.output[0]["janus_provider_output"].as_object().unwrap();
    assert_eq!(blocks.len(), 4);
    assert_eq!(blocks["3"]["thoughtSignature"], "signed");
    // Every request is paid for, while the conversation was read once.
    assert_eq!(turn.usage.input_tokens(), Some(100));
    assert_eq!(turn.usage.context_tokens(), Some(157));
    let recorded = turn.usage.recorded().unwrap();
    assert_eq!(
        (recorded.input, recorded.cached, recorded.output),
        (250, 90, 57)
    );
    let mut again = requests[1].clone();
    let token = again.as_object_mut().unwrap().remove("continuationToken");
    assert_eq!(token, Some(json!("dG9rZW4=")));
    assert_eq!(again, requests[0]);
}

#[test]
fn a_gemini_reply_whose_rest_does_not_come_is_one_cut_off() {
    let part = |token: Value| json!({"candidates":[{"content":{"parts":[{"text":"第一部分"}]},"finishReason":"CONTINUATION","continuationToken":token}]});
    let refused = r#"{"error":{"message":"Unknown name \"continuationToken\""}}"#;
    for (streaming, replies, asked) in [
        (
            true,
            vec![
                ("200 OK", sse(&[part(json!("dG9rZW4="))])),
                ("400 Bad Request", refused.to_owned()),
            ],
            2,
        ),
        (true, vec![("200 OK", sse(&[part(Value::Null)]))], 1),
        (
            false,
            vec![("200 OK", part(json!("dG9rZW4=")).to_string())],
            1,
        ),
    ] {
        let replies = replies
            .iter()
            .map(|(status, reply)| (*status, reply.as_str()))
            .collect();
        let (turn, requests) = gemini_round(streaming, replies);
        let turn = turn.unwrap();
        assert!(turn.cut_off());
        assert_eq!(turn.text, "第一部分");
        assert_eq!(requests.len(), asked);
    }
}

#[test]
fn what_gemini_ended_a_reply_for_says_what_to_do() {
    for (reason, said) in [
        ("SAFETY", "换一种说法"),
        ("PROHIBITED_CONTENT", "换一种说法"),
        ("RECITATION", "自己的话"),
        ("LANGUAGE", "换一种语言"),
        ("OTHER", "请重试"),
    ] {
        for streaming in [true, false] {
            let reply = json!({"candidates":[{"content":{"parts":[{"text":"部分"}]},"finishReason":reason}]});
            let reply = if streaming {
                sse(&[reply])
            } else {
                reply.to_string()
            };
            let (turn, requests) = gemini_round(streaming, vec![("200 OK", &reply)]);
            let error = turn.err().unwrap();
            assert!(error.contains(reason) && error.contains(said), "{error}");
            assert_eq!(requests.len(), 1);
        }
    }
}
