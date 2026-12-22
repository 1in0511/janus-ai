use super::{
    label::label,
    recall::readable,
    shown::{clip, inline},
    *,
};
use crate::agent::context::Cache;
use janus_context::{CachePrice, INLINE_BYTES, MIN_SHARE_BYTES, head, tail};
use serde_json::json;
use std::time::Duration;

const CLAUDE: Cache = Cache {
    price: CachePrice {
        read: 50,
        write: 1250,
    },
    lifetime: Duration::from_secs(300),
};

/// Text that no naive cut survives: every width, joined emoji, combining marks, CRLF.
fn mixed(repeat: usize) -> String {
    let unit = "a你😀e\u{301}👩\u{200d}👩\u{200d}👧Ω\r\n日本語🇯🇵x̧\u{327}ñ\u{303}한글 ";
    (0..repeat).map(|i| format!("{i}:{unit}\n")).collect()
}

/// The omitted byte count a clip marker reports.
fn omitted(clipped: &str) -> usize {
    let marker = clipped.split("[... ").nth(1).unwrap();
    marker.split(' ').next().unwrap().parse().unwrap()
}

fn call(index: usize, name: &str, arguments: Value) -> ToolCall {
    ToolCall {
        index: 0,
        id: format!("c{index}"),
        name: name.into(),
        arguments: arguments.to_string(),
    }
}

fn said(text: &str) -> RecordedTurn {
    RecordedTurn {
        origin: None,
        text: text.into(),
        calls: Vec::new(),
        output: Vec::new(),
        reasoning: None,
        note: None,
    }
}

fn user(text: &str) -> Message {
    Message::text(Role::User, text)
}

fn assistant(text: &str) -> Message {
    Message::text(Role::Assistant, text)
}

/// A round of `calls` (name, arguments, result) as the chat keeps it.
fn recorded(text: &str, calls: &[(&str, Value, String)]) -> Message {
    Message {
        replay: Some(Replay {
            turn: RecordedTurn {
                calls: calls
                    .iter()
                    .enumerate()
                    .map(|(i, (name, arguments, _))| RecordedCall {
                        index: i as u64,
                        id: format!("{name}-{i}"),
                        name: (*name).into(),
                        arguments: arguments.to_string(),
                    })
                    .collect(),
                ..said(text)
            },
            results: calls.iter().map(|(.., result)| result.clone()).collect(),
        }),
        ..assistant("")
    }
}

fn read(path: &str, bytes: usize) -> (&'static str, Value, String) {
    let content = format!("1: {path} {}", "x".repeat(bytes));
    (
        "read_file",
        json!({"path": path}),
        json!({"content": content, "start_line": 1, "total_lines": 1}).to_string(),
    )
}

/// The timeline of the last request of `chat`, as a run with a window of `input` tokens
/// starts it.
fn opened(chat: &[Message], input: usize, memory: Option<Memory>) -> Timeline {
    let prepared = [
        Message::text(Role::System, "SYSTEM"),
        chat.last().unwrap().clone(),
    ];
    let limits = FrameBudget::new(input, 4_000);
    let tools = json!([{"name": "a tool"}]);
    Timeline::new(
        &Settings::default(),
        &prepared,
        chat,
        &tools,
        limits,
        memory,
    )
    .unwrap()
}

/// Runs `rounds` as the loop does and gives every frame that was sent, encoded.
fn worked(timeline: &mut Timeline, rounds: &[Message], cache: Cache) -> Vec<Vec<String>> {
    let mut sent = Vec::new();
    let mut send = |timeline: &mut Timeline| {
        timeline.plan(1., cache);
        let (messages, marks) = timeline.messages();
        assert!(marks.iter().all(|&at| at + 1 < messages.len()), "{marks:?}");
        timeline.sending();
        sent.push(encoded(&messages));
    };
    for round in rounds {
        send(timeline);
        let Replay { turn, results } = round.replay.clone().unwrap();
        let share = timeline.share(results.len());
        let (index, first) = timeline.next();
        let exchanges = turn
            .calls
            .iter()
            .zip(results)
            .enumerate()
            .map(|(i, (call, result))| {
                let call = ToolCall {
                    index: call.index,
                    id: call.id.clone(),
                    name: call.name.clone(),
                    arguments: call.arguments.clone(),
                };
                Exchange::new(first + i, call, result, share)
            })
            .collect();
        let turn = RecordedTurn {
            calls: Vec::new(),
            ..turn
        };
        timeline.push(Round::new(index, turn, exchanges));
    }
    send(timeline);
    sent
}

/// The messages as a service receives them, one string each.
fn encoded(messages: &[Message]) -> Vec<String> {
    let body = inference::request_body(&Settings::default(), messages);
    body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(Value::to_string)
        .collect()
}

/// How many messages two frames have in common from the start.
fn shared(a: &[String], b: &[String]) -> usize {
    a.iter().zip(b).take_while(|(a, b)| a == b).count()
}

fn recall(timeline: &Timeline, arguments: Value, room: usize) -> Value {
    serde_json::from_str(&timeline.recall(&arguments.to_string(), &[], room)).unwrap()
}

/// Read a reference page by page, as the model would, and join the pages.
fn read_all(timeline: &Timeline, reference: &str, room: usize) -> String {
    let mut joined = String::new();
    let mut offset = 0;
    for _ in 0..100_000 {
        let result = recall(timeline, json!({"ref": reference, "offset": offset}), room);
        assert!(result.get("error").is_none(), "{result}");
        joined.push_str(result["content"].as_str().unwrap());
        match result["next_offset"].as_u64() {
            Some(next) => {
                assert!(next as usize > offset, "paging must advance: {result}");
                offset = next as usize;
            }
            None => return joined,
        }
    }
    panic!("paging did not finish");
}

mod frames;
mod recalled;
mod texts;
