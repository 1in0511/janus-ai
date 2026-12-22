//! What a model service sends is not trusted: a damaged or odd event ends the reply with
//! an error at worst, and a reply that is taken goes back in the next request without
//! a panic, from every kind of service.
use super::*;
use crate::{
    domain::transcript::{RecordedCall, RecordedTurn, Replay},
    inference::{Api, decoder::response_text, types::Turn},
};

/// A whole reply from each kind of service, with thinking, text and a tool call.
fn replies() -> Vec<(Api, Vec<Value>)> {
    vec![
        (
            Api::Chat,
            vec![
                json!({"choices":[{"index":0,"delta":{"role":"assistant","content":"","reasoning_content":"r"}}]}),
                json!({"choices":[{"index":0,"delta":{"reasoning_details":[{"type":"reasoning.text","text":"x","index":0},{"type":"reasoning.encrypted","data":"e","id":"z"}]}}]}),
                json!({"choices":[{"index":0,"delta":{"content":[{"type":"text","text":"block"}],"encrypted_content":"q"}}]}),
                json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"read_file","arguments":"{\"pa"}}]}}]}),
                json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"th\":\"a\"}"}}]}}]}),
                json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":3,"id":"c2","function":{"name":"list_directory","arguments":"{}"}}]}}]}),
                json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":5,"completion_tokens":7,"total_tokens":12,"prompt_tokens_details":{"cached_tokens":2}}}),
            ],
        ),
        (
            Api::Responses,
            vec![
                json!({"type":"response.output_item.added","output_index":0,"item":{"type":"reasoning","id":"rs1","summary":[]}}),
                json!({"type":"response.reasoning_summary_text.delta","output_index":0,"summary_index":0,"delta":"thinking"}),
                json!({"type":"response.output_item.done","output_index":0,"item":{"type":"reasoning","id":"rs1","summary":[{"type":"summary_text","text":"thinking"}],"encrypted_content":"enc"}}),
                json!({"type":"response.output_text.delta","output_index":1,"content_index":0,"delta":"Hi"}),
                json!({"type":"response.output_item.added","output_index":2,"item":{"type":"function_call","id":"fc1","call_id":"c1","name":"list_directory","arguments":""}}),
                json!({"type":"response.function_call_arguments.delta","output_index":2,"item_id":"fc1","delta":"{\"path\":\".\"}"}),
                json!({"type":"response.output_item.done","output_index":2,"item":{"type":"function_call","id":"fc1","call_id":"c1","name":"list_directory","arguments":"{\"path\":\".\"}"}}),
                json!({"type":"response.completed","response":{"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"Hi"}]},{"type":"function_call","call_id":"c1","name":"list_directory","arguments":"{}"}],"usage":{"input_tokens":5,"output_tokens":6,"total_tokens":11}}}),
            ],
        ),
        (
            Api::Anthropic,
            vec![
                json!({"type":"message_start","message":{"id":"m1","role":"assistant","content":[],"usage":{"input_tokens":10,"output_tokens":1}}}),
                json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
                json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Let me think"}}),
                json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"abc"}}),
                json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}),
                json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Hello <think>x</think> there"}}),
                json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"t1","name":"read_file","input":{}}}),
                json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"a.txt\"}"}}),
                json!({"type":"content_block_stop","index":2}),
                json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":20}}),
                json!({"type":"message_stop"}),
            ],
        ),
        (
            Api::Gemini,
            vec![
                json!({"candidates":[{"content":{"role":"model","parts":[{"text":"plan","thought":true}]}}]}),
                json!({"candidates":[{"content":{"role":"model","parts":[{"text":"Hello"},{"functionCall":{"name":"read_file","args":{"path":"a"}},"thoughtSignature":"sig"}]}}],"usageMetadata":{"promptTokenCount":3,"candidatesTokenCount":4}}),
                json!({"candidates":[{"content":{"parts":[{"text":"."}]},"finishReason":"STOP"}]}),
            ],
        ),
        (
            Api::Ollama,
            vec![
                json!({"message":{"role":"assistant","content":"","thinking":"hmm"},"done":false}),
                json!({"message":{"role":"assistant","content":"Hi"},"done":false}),
                json!({"message":{"role":"assistant","content":"","tool_calls":[{"function":{"name":"read_file","arguments":{"path":"a"}}}]},"done":false}),
                json!({"message":{"role":"assistant","content":""},"done":true,"done_reason":"stop","prompt_eval_count":10,"eval_count":5}),
            ],
        ),
    ]
}

/// Where in `value` something can be put or taken away, as JSON pointers.
fn places(value: &Value, at: String, into: &mut Vec<String>) {
    into.push(at.clone());
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                places(
                    value,
                    format!("{at}/{}", key.replace('~', "~0").replace('/', "~1")),
                    into,
                );
            }
        }
        Value::Array(items) => {
            for (index, value) in items.iter().enumerate() {
                places(value, format!("{at}/{index}"), into);
            }
        }
        _ => {}
    }
}

/// Streams `events` to a decoder for `api` as the service would, in pieces, then takes
/// the reply if it is whole and sends it back in a request.
fn stream(api: Api, events: &[Value]) {
    let mut source = String::new();
    for event in events {
        source += &if api == Api::Ollama {
            format!("{event}\n")
        } else {
            format!("data: {event}\n\n")
        };
    }
    let mut decoder = Decoder::new(api);
    let mut text = String::new();
    for piece in source.as_bytes().chunks(7) {
        match decoder.feed(piece) {
            Ok(pieces) => text.extend(pieces),
            Err(_) => return,
        }
        decoder.take_thinking_update();
        if decoder.done || decoder.error.is_some() {
            break;
        }
    }
    if !decoder.done
        && decoder.error.is_none()
        && let Ok(pieces) = decoder.finish_stream()
    {
        text.extend(pieces);
    }
    if let Ok(turn) = decoder.into_turn(text).validate() {
        send_again(api, turn);
    }
}

/// The same events, each as a whole reply.
fn complete(api: Api, events: &[Value]) {
    for event in events {
        let mut decoder = Decoder::new(api);
        if let Ok(value) = decoder.convert_complete(event.clone()) {
            decoder.capture_complete(&value);
            let text = decoder.split_complete(response_text(&value));
            if let Ok(turn) = decoder.into_turn(text).validate() {
                send_again(api, turn);
            }
        }
    }
}

fn send_again(api: Api, turn: Turn) {
    let settings = support::codec_settings(api);
    let results = turn.calls.iter().map(|_| "ok".to_owned()).collect();
    let replayed = Message {
        replay: Some(Replay {
            turn: RecordedTurn {
                origin: Some(crate::inference::protocol::origin(&settings)),
                text: turn.text,
                calls: turn
                    .calls
                    .into_iter()
                    .map(|call| RecordedCall {
                        index: call.index,
                        id: call.id,
                        name: call.name,
                        arguments: call.arguments,
                    })
                    .collect(),
                output: turn.output,
                reasoning: turn.reasoning_content,
                note: None,
            },
            results,
        }),
        ..Message::text(Role::Assistant, "")
    };
    let messages = [
        Message::text(Role::User, "hi"),
        replayed,
        Message::text(Role::User, "go on"),
    ];
    let body = crate::inference::protocol::request_body(&settings, &messages);
    let mut codec = crate::inference::codec::Codec::new(&settings).unwrap();
    codec.use_test_api(api);
    let _ = codec.request(&settings, &body);
}

#[test]
fn every_field_of_every_service_s_events_made_odd_ends_the_reply_without_a_panic() {
    let odd = [
        Value::Null,
        json!(u64::MAX),
        json!(-1),
        json!(1e300),
        json!(""),
        json!("é"),
        json!([]),
        json!({}),
    ];
    for (api, events) in replies() {
        stream(api, &events);
        for (at, event) in events.iter().enumerate() {
            let mut fields = Vec::new();
            places(event, String::new(), &mut fields);
            for field in fields {
                let mut changed = events.clone();
                // The field left out.
                if let Some((parent, key)) = field.rsplit_once('/')
                    && let Some(fields) = changed[at]
                        .pointer_mut(parent)
                        .and_then(Value::as_object_mut)
                {
                    fields.remove(&key.replace("~1", "/").replace("~0", "~"));
                    stream(api, &changed);
                    complete(api, &changed[at..=at]);
                }
                // The field, or the whole event, as something it never is.
                for value in &odd {
                    let mut changed = events.clone();
                    *changed[at].pointer_mut(&field).unwrap() = value.clone();
                    stream(api, &changed);
                    complete(api, &changed[at..=at]);
                }
            }
        }
    }
}

#[test]
fn an_event_that_is_not_an_object_ends_the_reply_with_an_error() {
    for api in [
        Api::Chat,
        Api::Responses,
        Api::Anthropic,
        Api::Gemini,
        Api::Ollama,
    ] {
        for event in ["0", "\"x\"", "[1]", "null", "true"] {
            let source = if api == Api::Ollama {
                format!("{event}\n")
            } else {
                format!("data: {event}\n\n")
            };
            let error = Decoder::new(api).feed(source.as_bytes()).err();
            assert!(
                error
                    .as_ref()
                    .is_some_and(|error| error.to_string().contains("无法解析模型流事件")),
                "{api:?} {event}: {error:?}"
            );
        }
    }
}
