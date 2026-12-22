//! The order of a chat's messages, which the chat templates of many local models check.
use super::*;
use crate::inference::{codec::Codec, tests::support::codec_settings};

const PICTURE: &str = "data:image/png;base64,iVBORw0KGgo=";

/// Whether a strict template takes these messages, as those published with Mistral's
/// models check them: behind the system prompt the user and the assistant take turns.
/// Rounds of tool calls and their results do not count.
fn alternates(messages: &Value) -> bool {
    let messages = messages.as_array().unwrap().iter();
    let counted =
        messages
            .skip_while(|m| m["role"] == "system")
            .filter(|m| match m["role"].as_str() {
                Some("assistant") => m["tool_calls"].as_array().is_none_or(Vec::is_empty),
                role => role != Some("tool"),
            });
    counted
        .enumerate()
        .all(|(index, m)| (m["role"] == "user") == (index % 2 == 0))
}

fn user(content: impl Into<Value>) -> Value {
    json!({"role":"user","content":content.into()})
}

fn picture(text: &str) -> Value {
    user(json!([{"type":"text","text":text},{"type":"image_url","image_url":{"url":PICTURE}}]))
}

/// The start of a long chat as the agent sends it: what stands for its earliest requests,
/// a request whose reply was stopped, a whole exchange, and the request at hand with the
/// labels of its folded rounds.
fn chat() -> Vec<Value> {
    vec![
        json!({"role":"system","content":"Be brief."}),
        user("Earlier requests: 1. Set up the project."),
        user("Add a parser."),
        user("Go on."),
        json!({"role":"assistant","content":"The parser is there."}),
        user("Add tests."),
        user("Earlier tool calls in this request: 1. read parser.rs"),
    ]
}

/// A round left open behind it.
fn round() -> [Value; 2] {
    [
        json!({"role":"assistant","content":"","tool_calls":[{"id":"call-1","type":"function","function":{"name":"view_image","arguments":"{}"}}]}),
        json!({"role":"tool","tool_call_id":"call-1","content":"The picture follows."}),
    ]
}

fn sent(api: Api, model: &str, messages: Vec<Value>) -> Value {
    let mut settings = codec_settings(api);
    settings.connection.model = model.into();
    let canonical = json!({"model":model,"stream":true,"messages":messages});
    let mut codec = Codec::new(&settings).unwrap();
    codec.request(&settings, &canonical).unwrap().body["messages"].take()
}

#[test]
fn a_strict_chat_template_takes_a_long_chat() {
    assert!(!alternates(&json!(chat())));
    for api in [Api::Chat, Api::Ollama] {
        let messages = sent(api, "gemma-4-31b-it", chat());
        assert!(alternates(&messages), "{api:?}: {messages}");
        assert_eq!(
            messages[1]["content"],
            "Earlier requests: 1. Set up the project.\n\nAdd a parser.\n\nGo on."
        );
        assert_eq!(messages.as_array().unwrap().len(), 4);
    }
    // With an open round, the picture it returned, and a note of the agent's own.
    let mut messages = chat();
    messages.extend(round());
    messages.push(picture("The picture from view_image:"));
    messages.push(user("Save what is unfinished."));
    let messages = sent(Api::Chat, "mistral-small-3.2-24b", messages);
    assert!(alternates(&messages), "{messages}");
    let last = messages.as_array().unwrap().last().unwrap();
    assert_eq!(last["content"].as_array().unwrap().len(), 3);
    assert_eq!(last["content"][2]["text"], "Save what is unfinished.");
}

#[test]
fn joined_messages_keep_their_text_and_pictures_in_order() {
    let messages = || {
        vec![
            user("One."),
            picture("Two."),
            user(" \n"),
            picture("Three."),
        ]
    };
    let chat = sent(Api::Chat, "fixture", messages());
    assert_eq!(chat.as_array().unwrap().len(), 1);
    let kinds = chat[0]["content"]
        .as_array()
        .unwrap()
        .iter()
        .map(|part| part["text"].as_str().unwrap_or("picture"))
        .collect::<Vec<_>>();
    assert_eq!(kinds, ["One.", "Two.", "picture", "Three.", "picture"]);
    let ollama = sent(Api::Ollama, "fixture", messages());
    assert_eq!(ollama.as_array().unwrap().len(), 1);
    assert_eq!(ollama[0]["content"], "One.\n\nTwo.\n\nThree.");
    assert_eq!(ollama[0]["images"].as_array().unwrap().len(), 2);
}
