//! How far a request is cached, at the services that cache only up to marks in it.
use super::*;
use crate::inference::{CACHE_POINT, codec::Codec, tests::support::codec_settings};

const PICTURE: &str = "data:image/png;base64,iVBORw0KGgo=";

/// A workspace request as the agent sends it: an earlier exchange, the request with a
/// picture, the labels of its folded rounds, and the round left open.
fn conversation() -> Vec<Value> {
    vec![
        json!({"role":"system","content":"Be brief."}),
        json!({"role":"user","content":"Set up the project."}),
        json!({"role":"assistant","content":"It is set up."}),
        json!({"role":"user","content":[{"type":"text","text":"Match this."},{"type":"image_url","image_url":{"url":PICTURE}}]}),
        json!({"role":"user","content":"1. read main.rs"}),
        json!({"role":"assistant","content":"","tool_calls":[{"id":"call-1","type":"function","function":{"name":"read_file","arguments":"{}"}}]}),
        json!({"role":"tool","tool_call_id":"call-1","content":"fn main() {}"}),
    ]
}

/// The request sent for `messages` with those at `points` marked.
fn sent(settings: &Settings, mut messages: Vec<Value>, points: &[usize]) -> Value {
    for &point in points {
        messages[point][CACHE_POINT] = json!(true);
    }
    let canonical = json!({"model":settings.model,"stream":true,"messages":messages});
    let mut codec = Codec::new(settings).unwrap();
    let body = codec.request(settings, &canonical).unwrap().body;
    assert!(!body.to_string().contains("_janus"), "{body}");
    body
}

/// What carries a mark, in order: the text of a block, or its kind.
fn marks(body: &Value) -> Vec<String> {
    fn collect(value: &Value, marks: &mut Vec<String>) {
        match value {
            Value::Array(items) => items.iter().for_each(|item| collect(item, marks)),
            Value::Object(fields) => {
                if let Some(mark) = fields.get("cache_control") {
                    assert_eq!(*mark, json!({"type":"ephemeral"}));
                    let shown = fields.get("text").unwrap_or(&fields["type"]);
                    marks.push(shown.as_str().unwrap().to_owned());
                }
                // In the order a service reads them: the system prompt comes first.
                for key in ["system", "messages", "content"] {
                    if let Some(value) = fields.get(key) {
                        collect(value, marks);
                    }
                }
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    collect(body, &mut found);
    assert_eq!(
        found.len(),
        body.to_string().matches("cache_control").count()
    );
    found
}

fn anthropic() -> Settings {
    let mut settings = codec_settings(Api::Anthropic);
    settings.connection.model = "claude-opus-5-6".into();
    settings
}

#[test]
fn a_marked_message_ends_a_cached_part_of_the_request() {
    let settings = anthropic();
    let body = sent(&settings, conversation(), &[3]);
    assert_eq!(marks(&body), ["Be brief.", "image", "tool_result"]);
    // The labels joined the request's message, and are not in the part that is cached.
    let request = &body["messages"][2]["content"];
    assert_eq!(request.as_array().unwrap().len(), 3, "{request}");
    assert!(request[1]["cache_control"].is_object());
    // Without points the ends of the system prompt and of the conversation are marked.
    let plain = sent(&settings, conversation(), &[]);
    assert_eq!(marks(&plain), ["Be brief.", "tool_result"]);
}

#[test]
fn of_more_marks_than_a_request_may_carry_the_latest_are_kept() {
    let settings = anthropic();
    for (points, kept) in [
        (vec![1, 2, 3, 4, 5], vec!["1. read main.rs", "tool_use"]),
        (vec![1, 2, 3], vec!["It is set up.", "image"]),
        // The end of the conversation is a point itself.
        (vec![1, 3, 6], vec!["Set up the project.", "image"]),
        (vec![1, 2, 3, 6], vec!["It is set up.", "image"]),
    ] {
        let mut expected = vec!["Be brief."];
        expected.extend(kept);
        expected.push("tool_result");
        let body = sent(&settings, conversation(), &points);
        assert_eq!(marks(&body), expected, "{points:?}");
    }
    // Without a system prompt its mark is free for another point.
    let body = sent(&settings, conversation()[1..].to_vec(), &[0, 1, 2, 3]);
    assert_eq!(
        marks(&body),
        ["It is set up.", "image", "1. read main.rs", "tool_result"]
    );
}

#[test]
fn a_mark_goes_on_the_last_block_that_can_carry_one() {
    let settings = anthropic();
    // Thinking cannot, and stands after the last text here.
    let mut messages = conversation();
    messages[5] = json!({"role":"assistant","content":"Reading.","tool_calls":[]});
    messages.truncate(6);
    messages.push(json!({"role":"user","content":"Go on."}));
    let mut canonical = json!({"model":settings.model,"stream":true,"messages":messages});
    canonical["messages"][5][CACHE_POINT] = json!(true);
    canonical["_janus_history"] = json!([{"output":[{"janus_provider_output":[
        {"type":"text","text":"Reading."},
        {"type":"redacted_thinking","data":"opaque"}
    ]}]}]);
    let mut codec = Codec::new(&settings).unwrap();
    let body = codec.request(&settings, &canonical).unwrap().body;
    assert_eq!(marks(&body), ["Be brief.", "Reading.", "Go on."]);
    // A message with nothing to send has nothing to mark.
    let mut messages = conversation();
    messages[4]["content"] = json!(" \n");
    let body = sent(&settings, messages, &[4]);
    assert_eq!(marks(&body), ["Be brief.", "tool_result"]);
}

#[test]
fn a_service_that_takes_no_marks_is_sent_the_same_request_with_and_without_points() {
    for api in [Api::Chat, Api::Responses, Api::Gemini, Api::Ollama] {
        let mut settings = codec_settings(api);
        settings.connection.model = "claude-opus-5-6".into();
        assert_eq!(
            sent(&settings, conversation(), &[1, 3, 4, 5, 6]),
            sent(&settings, conversation(), &[]),
            "{api:?}"
        );
    }
}

#[test]
fn what_the_service_s_own_parameters_set_for_the_cache_holds_for_every_mark() {
    let mut settings = anthropic();
    let own = |settings: &mut Settings, parameters: &str| {
        settings.connection.parameters = parameters.into();
        sent(settings, conversation(), &[1, 2, 3, 4])
    };
    // The service marks the end itself, and refuses that where four marks are set, or one
    // of another lifetime is there.
    let body = own(
        &mut settings,
        r#"{"cache_control":{"type":"ephemeral","ttl":"1h"}}"#,
    );
    let hour = r#""cache_control":{"ttl":"1h","type":"ephemeral"}"#;
    assert_eq!(body.to_string().matches(hour).count(), 3, "{body}");
    assert_eq!(body.to_string().matches("cache_control").count(), 3);
    assert_eq!(body["system"][0]["cache_control"]["ttl"], "1h");
    let end = body["messages"].as_array().unwrap().last().unwrap();
    assert!(end["content"][0].get("cache_control").is_none(), "{end}");
    // Null takes a field out, and here every mark.
    let body = own(&mut settings, r#"{"cache_control":null}"#);
    assert!(!body.to_string().contains("cache_control"), "{body}");
}
