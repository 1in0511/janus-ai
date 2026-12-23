use super::*;
use crate::domain::execution::Step;

fn tool_roundtrip(provider: Provider, content_type: &str, first: &str) -> (Value, Vec<Step>) {
    let (mut settings, server) = scripted_service(vec![
        ("200 OK", content_type, first),
        (
            "200 OK",
            "application/json",
            r#"{"choices":[{"message":{"content":"done"},"finish_reason":"stop"}]}"#,
        ),
    ]);
    settings.provider = provider;
    settings.model = "fixture".into();
    let root = crate::workspace::fixture();
    let mut answer = String::new();
    let mut steps = Vec::new();
    run_request(crate::inference::tests::support::archived_exchange(
        &settings,
        &messages(),
        &crate::workspace::Workspace::open(&root).unwrap(),
        |delta| answer.push_str(&delta),
        |step| step.record(&mut steps),
    ))
    .unwrap();
    assert_eq!(answer, "Checking.\n\ndone");
    let requests = server.join().unwrap();
    fs::remove_dir_all(root).unwrap();
    let followup = body(&requests[1]);
    let history = followup["messages"].as_array().unwrap();
    assert_eq!(history.last().unwrap()["tool_call_id"], "listFix01");
    (history[history.len() - 2].clone(), steps)
}

fn call() -> Value {
    json!({"index":0,"id":"listFix01","type":"function","function":{"name":"list_directory","arguments":"{\"path\":\".\"}"}})
}

#[test]
fn mistral_array_content_separates_thinking_and_roundtrips_original_blocks() {
    let parts = vec![
        json!({"type":"thinking","thinking":[{"type":"text","text":"Inspect files."}]}),
        json!({"type":"text","text":"Checking."}),
    ];
    for streaming in [false, true] {
        let source = if streaming {
            let mut events: Vec<_> = parts
                .iter()
                .map(|part| json!({"choices":[{"delta":{"content":[part]}}]}))
                .collect();
            events.push(
                json!({"choices":[{"delta":{"tool_calls":[call()]},"finish_reason":"tool_calls"}]}),
            );
            sse(&events) + "data: [DONE]\n\n"
        } else {
            json!({"choices":[{"message":{"content":parts,"tool_calls":[call()]},"finish_reason":"tool_calls"}]}).to_string()
        };
        let (assistant, steps) = tool_roundtrip(
            Provider::Mistral,
            if streaming {
                "text/event-stream"
            } else {
                "application/json"
            },
            &source,
        );
        assert_eq!(assistant["content"], json!(parts));
        assert!(assistant.get("reasoning_content").is_none());
        assert!(steps.iter().any(|step| step.thinking == "Inspect files."));
    }
}

#[test]
fn doubao_encrypted_thinking_is_kept_opaque_and_replayed_after_tools() {
    for streaming in [false, true] {
        let source = if streaming {
            sse(&[
                json!({"choices":[{"delta":{"encrypted_content":"opaque-","reasoning_content":"Inspect files."}}]}),
                json!({"choices":[{"delta":{"encrypted_content":"signature","content":"Checking.","tool_calls":[call()]},"finish_reason":"tool_calls"}]}),
            ]) + "data: [DONE]\n\n"
        } else {
            json!({"choices":[{"message":{"content":"Checking.","encrypted_content":"opaque-signature","reasoning_content":"Inspect files.","tool_calls":[call()]},"finish_reason":"tool_calls"}]}).to_string()
        };
        let (assistant, steps) = tool_roundtrip(
            Provider::Doubao,
            if streaming {
                "text/event-stream"
            } else {
                "application/json"
            },
            &source,
        );
        assert_eq!(assistant["encrypted_content"], "opaque-signature");
        assert_eq!(assistant["reasoning_content"], "Inspect files.");
        assert!(steps.iter().any(|step| step.thinking == "Inspect files."));
        assert!(
            steps
                .iter()
                .all(|step| !step.thinking.contains("opaque-signature"))
        );
    }
}

/// Thinking under the name vLLM, Groq, Together and Cerebras give it, with or without the
/// blocks OpenRouter sends beside it, as a stream and as a whole reply.
fn named_reasoning(details: Option<&Value>) -> [(&'static str, String); 2] {
    let streamed = |text: &str| {
        let mut delta = json!({"reasoning":text});
        if let Some(details) = details {
            delta["reasoning_details"] = json!([{"type":"reasoning.text","text":text,"index":0,"format":details[0]["format"]}]);
        }
        json!({"choices":[{"delta":delta}]})
    };
    let mut whole =
        json!({"content":"Checking.","reasoning":"Inspect files.","tool_calls":[call()]});
    if let Some(details) = details {
        whole["reasoning_details"] = details.clone();
    }
    [
        (
            "text/event-stream",
            sse(&[
                streamed("Inspect "),
                streamed("files."),
                json!({"choices":[{"delta":{"content":"Checking.","tool_calls":[call()]},"finish_reason":"tool_calls"}]}),
            ]) + "data: [DONE]\n\n",
        ),
        (
            "application/json",
            json!({"choices":[{"message":whole,"finish_reason":"tool_calls"}]}).to_string(),
        ),
    ]
}

#[test]
fn thinking_named_reasoning_goes_back_under_that_name_streamed_or_not() {
    for provider in [Provider::OpenAi, Provider::Groq, Provider::Together] {
        for (content_type, source) in named_reasoning(None) {
            let (assistant, steps) = tool_roundtrip(provider, content_type, &source);
            assert_eq!(
                assistant["reasoning"], "Inspect files.",
                "{provider:?} {content_type}: {assistant}"
            );
            for key in ["reasoning_content", "reasoning_text"] {
                assert!(assistant.get(key).is_none(), "{assistant}");
            }
            assert!(steps.iter().any(|step| step.thinking == "Inspect files."));
        }
    }
    // Where the thinking came in blocks as well, the blocks alone say it.
    let details =
        json!([{"type":"reasoning.text","text":"Inspect files.","index":0,"format":"unknown"}]);
    for (content_type, source) in named_reasoning(Some(&details)) {
        let (assistant, _) = tool_roundtrip(Provider::OpenRouter, content_type, &source);
        assert_eq!(assistant["reasoning_details"], details, "{content_type}");
        assert!(assistant.get("reasoning").is_none(), "{assistant}");
    }
}

#[test]
fn openrouter_reasoning_details_merge_by_index_without_exposing_signatures() {
    let details = json!([
        {"type":"reasoning.text","text":"Inspect files.","signature":"sig-opaque","id":"rs-1","format":"anthropic-claude-v1","index":0},
        {"type":"reasoning.encrypted","data":"encrypted-data","id":"rs-2","format":"anthropic-claude-v1","index":1},
    ]);
    for streaming in [false, true] {
        let source = if streaming {
            sse(&[
                json!({"choices":[{"delta":{"reasoning_details":[{"type":"reasoning.text","text":"Inspect ","signature":null,"id":"rs-1","format":"anthropic-claude-v1","index":0}]}}]}),
                json!({"choices":[{"delta":{"reasoning_details":[{"type":"reasoning.text","text":"files.","signature":"sig-","index":0}]}}]}),
                json!({"choices":[{"delta":{"reasoning_details":[{"type":"reasoning.text","signature":"opaque","index":0},details[1]]}}]}),
                json!({"choices":[{"delta":{"content":"Checking.","tool_calls":[call()]},"finish_reason":"tool_calls"}]}),
            ]) + "data: [DONE]\n\n"
        } else {
            json!({"choices":[{"message":{"content":"Checking.","reasoning_details":details,"tool_calls":[call()]},"finish_reason":"tool_calls"}]}).to_string()
        };
        let (assistant, steps) = tool_roundtrip(
            Provider::OpenRouter,
            if streaming {
                "text/event-stream"
            } else {
                "application/json"
            },
            &source,
        );
        assert_eq!(assistant["reasoning_details"], details);
        assert!(steps.iter().any(|step| step.thinking == "Inspect files."));
        assert!(steps.iter().all(
            |step| !step.thinking.contains("sig-") && !step.thinking.contains("encrypted-data")
        ));
    }
}

#[test]
fn a_replayed_round_that_only_called_tools_sends_no_blank_text() {
    use crate::domain::transcript::{RecordedCall, RecordedTurn, Replay};
    let settings = crate::domain::Settings {
        connection: crate::domain::settings::ModelService {
            model: "fixture".into(),
            base_url: "https://api.example.com/v1".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    // Written by another model, so its own blocks are not sent back.
    let mut round = Message::text(Role::Assistant, "");
    round.replay = Some(Replay {
        turn: RecordedTurn {
            origin: Some("another-model".into()),
            text: String::new(),
            calls: vec![RecordedCall {
                index: 0,
                id: "call_1".into(),
                name: "web_search".into(),
                arguments: r#"{"query":"janus"}"#.into(),
            }],
            output: vec![json!({"janus_provider_output":[{"type":"text","text":"x"}]})],
            reasoning: None,
            note: None,
        },
        results: vec!["found".into()],
    });
    let messages = [
        Message::text(Role::User, "search"),
        round,
        Message::text(Role::Assistant, "  "),
        Message::text(Role::User, "next"),
    ];
    for api in [Api::Anthropic, Api::Gemini] {
        let body = support::request_body(&settings, &messages, api);
        let text = body.to_string();
        assert!(!text.contains(r#""text":"""#), "{api:?}: {text}");
        assert!(!text.contains(r#""text":"  ""#), "{api:?}: {text}");
        assert!(text.contains("web_search"), "{api:?}: {text}");
        assert!(text.contains("found"), "{api:?}: {text}");
    }
}

#[test]
fn what_a_cut_off_reply_leaves_can_be_sent_back() {
    // A call without a result is refused, and thinking nothing followed.
    let replies = [
        (
            Api::Anthropic,
            sse(&[
                json!({"type":"message_start","message":{"usage":{"input_tokens":23,"output_tokens":0}}}),
                json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}),
                json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Read first."}}),
                json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"signed"}}),
                json!({"type":"content_block_stop","index":0}),
                json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"c1","name":"read_file","input":{}}}),
                json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"b.txt\"}"}}),
                json!({"type":"content_block_stop","index":1}),
                json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"c2","name":"write_file","input":{}}}),
                json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"big.py\",\"conte"}}),
                json!({"type":"message_delta","delta":{"stop_reason":"max_tokens"},"usage":{"output_tokens":31}}),
                json!({"type":"message_stop"}),
            ]),
            json!(["thinking", "tool_use"]),
        ),
        (
            Api::Responses,
            sse(&[json!({"type":"response.incomplete","response":{
                "status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},
                "output":[
                    {"type":"reasoning","id":"rs1","encrypted_content":"sealed","summary":[]},
                    {"type":"function_call","id":"fc1","call_id":"c1","name":"read_file","arguments":"{\"path\":\"b.txt\"}"},
                    {"type":"reasoning","id":"rs2","encrypted_content":"sealed","summary":[]},
                    {"type":"function_call","id":"fc2","call_id":"c2","name":"write_file","arguments":"{\"path\":\"big.py\",\"conte"}
                ]
            }})]),
            json!(["reasoning", "function_call"]),
        ),
    ];
    for (api, body, kept) in replies {
        let (mut settings, server) = scripted_service(vec![("200 OK", "text/event-stream", &body)]);
        set_protocol(&mut settings, api);
        settings.model = "cut-off-fixture".into();
        let turn = run_request(crate::inference::request_round(
            &settings,
            || crate::inference::protocol::request_body(&settings, &[]),
            |_| {},
            |_| {},
        ))
        .unwrap();
        server.join().unwrap();
        assert!(turn.cut_off(), "{api:?}");
        assert_eq!(turn.unfinished.as_ref().unwrap().call.id, "c2", "{api:?}");
        let types = |turn: &crate::inference::Turn| -> Value {
            let blocks = &turn.output[0]["janus_provider_output"];
            match blocks {
                Value::Array(blocks) => blocks.iter().map(|block| block["type"].clone()).collect(),
                Value::Object(blocks) => {
                    blocks.values().map(|block| block["type"].clone()).collect()
                }
                _ => panic!("{blocks}"),
            }
        };
        assert_eq!(types(&turn), kept, "{api:?}");
        // For a caller that gets the call back, its block is there again.
        let all = types(&turn.whole().unwrap());
        assert!(all.as_array().unwrap().len() > 2, "{api:?}: {all}");
    }
}
