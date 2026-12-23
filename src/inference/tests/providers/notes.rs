//! What a round leaves behind when the model wrote nothing beside its tool calls.
use super::*;
use crate::inference::{
    codec::Codec,
    decoder::Decoder,
    tests::support::codec_settings,
    types::{Turn, TurnProgress},
};

const UPDATE: &str = "Tokens in auth.py last an hour. Checking whether session.py refreshes them.";

fn thinking(index: u64, text: &str) -> Vec<Value> {
    let mut events = vec![
        json!({"type":"content_block_start","index":index,"content_block":{"type":"thinking","thinking":"","signature":""}}),
    ];
    // In two parts, as a stream brings it.
    let middle = text.len() / 2;
    for part in [&text[..middle], &text[middle..]] {
        if !part.is_empty() {
            events.push(json!({"type":"content_block_delta","index":index,"delta":{"type":"thinking_delta","thinking":part}}));
        }
    }
    events.push(json!({"type":"content_block_delta","index":index,"delta":{"type":"signature_delta","signature":format!("signature-{index}")}}));
    events.push(json!({"type":"content_block_stop","index":index}));
    events
}

fn call(index: u64) -> Vec<Value> {
    vec![
        json!({"type":"content_block_start","index":index,"content_block":{"type":"tool_use","id":format!("toolu-{index}"),"name":"read_file","input":{}}}),
        json!({"type":"content_block_delta","index":index,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"session.py\"}"}}),
        json!({"type":"content_block_stop","index":index}),
    ]
}

fn said(index: u64, text: &str) -> Vec<Value> {
    vec![
        json!({"type":"content_block_start","index":index,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":index,"delta":{"type":"text_delta","text":text}}),
        json!({"type":"content_block_stop","index":index}),
    ]
}

fn reply(blocks: Vec<Vec<Value>>) -> String {
    let mut events = vec![
        json!({"type":"message_start","message":{"usage":{"input_tokens":23,"output_tokens":0}}}),
    ];
    events.extend(blocks.into_iter().flatten());
    events.push(json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":31}}));
    events.push(json!({"type":"message_stop"}));
    sse(&events)
}

fn claude(model: &str) -> Settings {
    let mut settings = codec_settings(Api::Anthropic);
    settings.connection.provider = Provider::Anthropic;
    settings.connection.model = model.into();
    settings
}

fn canonical(settings: &Settings, tools: bool) -> Value {
    let mut body = crate::inference::protocol::request_body(settings, &messages());
    if tools {
        body["tools"] = json!([{"type":"function","function":{"name":"read_file","parameters":{"type":"object"}}}]);
    }
    body
}

/// The turn that `stream` makes of a request with tools.
fn turn(settings: &Settings, stream: &str) -> Turn {
    let mut codec = Codec::new(settings).unwrap();
    codec.request(settings, &canonical(settings, true)).unwrap();
    let mut decoder = Decoder::with_codec(codec);
    let mut text = String::new();
    for part in stream.as_bytes().chunks(17) {
        text.extend(decoder.feed(part).unwrap());
    }
    assert!(decoder.done);
    decoder.into_turn(text)
}

/// The display asked for, and whether the beta that some displays need was.
fn asked(settings: &Settings, tools: bool) -> (Value, bool) {
    let mut codec = Codec::new(settings).unwrap();
    let body = codec
        .request(settings, &canonical(settings, tools))
        .unwrap()
        .body;
    let beta = codec.auth().headers.get("anthropic-beta").cloned();
    assert!(
        beta.iter()
            .all(|beta| beta == "thinking-display-updates-2026-08-18")
    );
    (body["thinking"]["display"].clone(), beta.is_some())
}

#[test]
fn a_model_that_writes_its_notes_as_thinking_is_asked_for_them_when_it_has_tools() {
    for model in [
        "claude-fable-5",
        "claude-fable-5-2",
        "claude-mythos-5-1",
        "claude-opus-5-5",
        "claude-opus-5-6-20261020",
        "claude-sonnet-5-5",
        "claude-sonnet-5-6",
    ] {
        assert_eq!(
            asked(&claude(model), true),
            (json!("updates"), true),
            "{model}"
        );
        // With nothing to call there is nothing to say between calls.
        assert_eq!(
            asked(&claude(model), false),
            (json!("summarized"), false),
            "{model}"
        );
    }
    for model in ["claude-opus-5", "claude-haiku-5-5", "claude-mythos-5"] {
        assert_eq!(
            asked(&claude(model), true),
            (json!("summarized"), false),
            "{model}"
        );
    }
    // What the service's own parameters say of the thinking stands.
    let mut settings = claude("claude-opus-5-5");
    settings.connection.parameters = r#"{"thinking":{"display":"summarized"}}"#.into();
    assert_eq!(asked(&settings, true), (json!("summarized"), false));
}

#[test]
fn a_note_written_as_thinking_is_shown_as_thinking_and_kept_as_the_round_s_note() {
    let stream = reply(vec![thinking(0, ""), thinking(1, UPDATE), call(2)]);
    let (mut settings, server) = scripted_service(vec![("200 OK", "text/event-stream", &stream)]);
    settings.provider = Provider::Anthropic;
    settings.base_url = settings.base_url.trim_end_matches("/v1").to_owned();
    settings.model = "claude-opus-5-5".into();
    settings.headers = r#"{"anthropic-beta":"files-api-2025-04-14"}"#.into();
    let mut shown = String::new();
    let body = canonical(&settings, true);
    let turn = run_request(crate::inference::request_turn(
        &settings,
        || body.clone(),
        |_| {},
        |progress| {
            if let TurnProgress::Reasoning(update) = progress {
                assert!(update.apply(&mut shown));
            }
        },
    ))
    .unwrap();
    assert_eq!(shown, UPDATE);
    assert_eq!(turn.note(), Some(UPDATE));
    assert_eq!(turn.text, "");
    // The blocks go back as they came, the empty one too.
    let blocks = &turn.output[0]["janus_provider_output"];
    assert_eq!(blocks["0"]["signature"], "signature-0");
    assert_eq!(blocks["1"]["thinking"], UPDATE);
    // Beside the features the service's own headers ask for.
    let request = &server.join().unwrap()[0];
    assert!(
        request.to_ascii_lowercase().contains(
            "\r\nanthropic-beta: files-api-2025-04-14,thinking-display-updates-2026-08-18\r\n"
        ),
        "{request}"
    );
}

#[test]
fn each_call_s_note_is_kept_and_a_reply_with_text_of_its_own_has_none() {
    let settings = claude("claude-sonnet-5-6");
    let two = turn(
        &settings,
        &reply(vec![
            thinking(0, ""),
            thinking(1, "Reading the first file."),
            call(2),
            thinking(3, "Then the second."),
            call(4),
            call(5),
        ]),
    );
    assert_eq!(
        two.note(),
        Some("Reading the first file.\n\nThen the second.")
    );
    // What is shown keeps the two apart as well.
    assert_eq!(two.thinking, "Reading the first file.\n\nThen the second.");
    // Only what stands right before a call speaks of it.
    let one = turn(
        &settings,
        &reply(vec![thinking(0, "Hm."), thinking(1, UPDATE), call(2)]),
    );
    assert_eq!(one.note(), Some(UPDATE));
    let spoken = turn(
        &settings,
        &reply(vec![thinking(0, UPDATE), said(1, "Checking."), call(2)]),
    );
    assert_eq!(spoken.text, "Checking.");
    assert_eq!(spoken.note(), None);
    // The text is the note where it says something, wherever it stands.
    let both = turn(
        &settings,
        &reply(vec![said(0, "Checking."), thinking(1, UPDATE), call(2)]),
    );
    assert_eq!(both.thinking, UPDATE);
    assert_eq!(both.note(), None);
    let silent = turn(&settings, &reply(vec![thinking(0, ""), call(1)]));
    assert_eq!(silent.note(), None);
    // Blank text, as it may write before a call, is no text of its own.
    let blank = turn(
        &settings,
        &reply(vec![said(0, "\n\n"), thinking(1, UPDATE), call(2)]),
    );
    assert_eq!(blank.note(), Some(UPDATE));
}

#[test]
fn a_reply_that_comes_whole_leaves_the_same_notes() {
    let thinking = |n: usize, text: &str| json!({"type":"thinking","thinking":text,"signature":format!("signature-{n}")});
    let call = |n: usize| json!({"type":"tool_use","id":format!("toolu-{n}"),"name":"read_file","input":{}});
    let whole = json!({"type":"message","stop_reason":"tool_use","content":[
        thinking(0, ""), thinking(1, "Reading the first file."), call(2),
        thinking(3, "Then the second."), call(4)
    ]})
    .to_string();
    let (mut settings, server) = scripted_service(vec![("200 OK", "application/json", &whole)]);
    settings.provider = Provider::Anthropic;
    settings.base_url = settings.base_url.trim_end_matches("/v1").to_owned();
    settings.model = "claude-opus-5-6".into();
    let body = canonical(&settings, true);
    let turn = run_request(crate::inference::request_turn(
        &settings,
        || body.clone(),
        |_| {},
        |_| {},
    ))
    .unwrap();
    server.join().unwrap();
    let notes = "Reading the first file.\n\nThen the second.";
    assert_eq!(turn.note(), Some(notes));
    assert_eq!(turn.thinking, notes);
}

#[test]
fn summarised_thinking_leaves_its_last_paragraph_as_the_note() {
    let summary = "The token lasts an hour.\n\nSo the retry path matters.\nI will read session.py.";
    for model in ["claude-opus-5", "claude-sonnet-4-6"] {
        let turn = turn(
            &claude(model),
            &reply(vec![
                thinking(0, "An earlier thought."),
                thinking(1, summary),
                call(2),
                thinking(3, "A later thought."),
                call(4),
            ]),
        );
        assert_eq!(
            turn.note(),
            Some("So the retry path matters.\nI will read session.py."),
            "{model}"
        );
    }
    // A long one is cut where a line ends.
    let long = format!(
        "Found:\n{}",
        "one more line of what was found\n".repeat(100)
    );
    let turn = turn(
        &claude("claude-opus-5"),
        &reply(vec![thinking(0, &long), call(1)]),
    );
    let note = turn.note().unwrap();
    assert!(note.len() <= 2048 && note.len() > 2000, "{}", note.len());
    assert!(note.ends_with("of what was found"));
    // One without lines ends with a whole character.
    let turn = self::turn(
        &claude("claude-opus-5"),
        &reply(vec![thinking(0, &"查".repeat(1000)), call(1)]),
    );
    assert_eq!(turn.note(), Some("查".repeat(682).as_str()));
    // Another service's thinking is its own, not a summary for the reader.
    let mut other = codec_settings(Api::Anthropic);
    other.connection.model = "MiniMax-M3".into();
    let turn = self::turn(&other, &reply(vec![thinking(0, summary), call(1)]));
    assert_eq!(turn.note(), None);
}

#[test]
fn other_services_summaries_leave_a_note_too() {
    // OpenAI: a summary in parts, each under a title.
    let mut openai = codec_settings(Api::Responses);
    openai.connection.model = "gpt-5.5".into();
    let item = json!({"type":"reasoning","id":"rs-1","encrypted_content":"opaque","summary":[
        {"type":"summary_text","text":"**Reading auth.py**\n\nTokens last an hour."},
        {"type":"summary_text","text":"**Reading session.py**\n\nI need to see who refreshes them."}
    ]});
    let function =
        json!({"type":"function_call","call_id":"call-1","name":"read_file","arguments":"{}"});
    // What it thinks after the first call is not what led to it.
    let later = json!({"type":"reasoning","id":"rs-2","encrypted_content":"opaque","summary":[
        {"type":"summary_text","text":"A later thought."}
    ]});
    let turn = self::turn(
        &openai,
        &sse(&[
            json!({"type":"response.output_item.done","output_index":0,"item":item}),
            json!({"type":"response.output_item.done","output_index":1,"item":function}),
            json!({"type":"response.output_item.done","output_index":2,"item":later}),
            json!({"type":"response.completed","response":{"status":"completed","output":[item, function, later]}}),
        ]),
    );
    assert_eq!(turn.note(), Some("I need to see who refreshes them."));
    // Google: a thought streamed in pieces.
    let mut gemini = codec_settings(Api::Gemini);
    gemini.connection.model = "gemini-3.6-flash".into();
    let parts = |parts: Value| json!({"candidates":[{"content":{"parts":parts}}]});
    let turn = self::turn(
        &gemini,
        &sse(&[
            parts(json!([{"text":"**Checking**\n\nI need to ","thought":true}])),
            parts(json!([{"text":"read session.py.\n\n\n","thought":true}])),
            parts(json!([{"functionCall":{"name":"read_file","args":{}}}])),
            json!({"candidates":[{"content":{"parts":[{"text":"A later thought.","thought":true}]},"finishReason":"STOP"}]}),
        ]),
    );
    assert_eq!(turn.note(), Some("I need to read session.py."));
    // OpenRouter: details that say they are a summary, and not thinking that is not one.
    let mut router = codec_settings(Api::Chat);
    router.connection.provider = Provider::OpenRouter;
    let detail = |kind: &str, field: &str| {
        sse(&[
            json!({"choices":[{"delta":{"reasoning_details":[{"type":kind,"index":0,field:"First.\n\nI need "}]}}]}),
            json!({"choices":[{"delta":{"reasoning_details":[{"type":kind,"index":0,field:"session.py."}]}}]}),
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"read_file","arguments":"{}"}}]},"finish_reason":"tool_calls"}]}),
        ]) + "data: [DONE]\n\n"
    };
    for (model, kind, field, note) in [
        ("openai/gpt-5.5", "reasoning.summary", "summary", true),
        ("anthropic/claude-opus-5.5", "reasoning.text", "text", true),
        ("deepseek/deepseek-v4", "reasoning.text", "text", false),
    ] {
        router.connection.model = model.into();
        let turn = self::turn(&router, &detail(kind, field));
        assert_eq!(turn.note(), note.then_some("I need session.py."), "{model}");
    }
}

#[test]
fn an_address_that_refuses_the_notes_is_asked_for_a_summary_from_then_on() {
    let stream = reply(vec![thinking(0, UPDATE), call(1)]);
    for (model, refusal) in [
        // The header unknown, and the value without it.
        (
            "claude-opus-5-5",
            "Unexpected value(s) `thinking-display-updates-2026-08-18` for the `anthropic-beta` header. Please consult our documentation or try again without the header.",
        ),
        (
            "claude-opus-5-6",
            "thinking.adaptive.display: Input should be 'omitted' or 'summarized'",
        ),
        ("claude-sonnet-5-5", "invalid beta flag"),
    ] {
        let refusal =
            json!({"type":"error","error":{"type":"invalid_request_error","message":refusal}})
                .to_string();
        let (mut settings, server) = scripted_service(vec![
            ("400 Bad Request", "application/json", &refusal),
            ("200 OK", "text/event-stream", &stream),
            ("200 OK", "text/event-stream", &stream),
        ]);
        settings.provider = Provider::Anthropic;
        settings.base_url = settings.base_url.trim_end_matches("/v1").to_owned();
        settings.model = model.into();
        let sent = canonical(&settings, true);
        for _ in 0..2 {
            let turn = run_request(crate::inference::request_turn(
                &settings,
                || sent.clone(),
                |_| {},
                |_| {},
            ))
            .unwrap();
            assert_eq!(turn.note(), Some(UPDATE), "{model}");
        }
        let displays: Vec<_> = server
            .join()
            .unwrap()
            .iter()
            .map(|request| {
                let beta = request.to_ascii_lowercase().contains("\r\nanthropic-beta:");
                (body(request)["thinking"]["display"].clone(), beta)
            })
            .collect();
        assert_eq!(
            displays,
            [
                (json!("updates"), true),
                (json!("summarized"), false),
                (json!("summarized"), false)
            ],
            "{model}"
        );
    }
}
