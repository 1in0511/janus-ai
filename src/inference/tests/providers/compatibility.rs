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
