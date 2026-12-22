//! Anthropic's newer models check that the thinking sent back to them still stands in the
//! conversation it was written in. Here a service that runs the check, as documented,
//! reads the requests a tool loop sends.
use super::*;
use crate::inference::{codec::Codec, decoder::Decoder};
use std::collections::BTreeMap;

/// A service that runs the check, with what each of its thinking blocks was written after:
/// the conversation, and the thinking block before it.
#[derive(Default)]
struct Service {
    written: BTreeMap<String, (Value, Option<String>)>,
}

impl Service {
    /// The conversation in `body`, and the last thinking block in it; or the refusal of the
    /// first block that no longer stands where it was written.
    fn check(&self, body: &Value) -> Result<(Value, Option<String>), String> {
        let bare = |block: &Value| {
            let mut block = block.clone();
            block.as_object_mut().unwrap().remove("cache_control");
            block
        };
        let mut messages: Vec<Value> = Vec::new();
        let mut last = None;
        for (m, message) in body["messages"].as_array().unwrap().iter().enumerate() {
            let mut blocks: Vec<Value> = Vec::new();
            for (c, block) in message["content"].as_array().unwrap().iter().enumerate() {
                if block["type"] != "thinking" {
                    blocks.push(bare(block));
                    continue;
                }
                let signature = block["signature"].as_str().unwrap().to_owned();
                let (conversation, after) = &self.written[&signature];
                let unchanged = *conversation
                    == json!([body["system"][0]["text"], body["tools"], messages, blocks]);
                if !unchanged || last.is_some() && last != *after {
                    return Err(format!(
                        "messages.{m}.content.{c}: Invalid `signature` in `thinking` block. The \
                         block is bound to a different conversation. Remove the block, or set \
                         `thinking.block_binding.prefix_mismatch_behavior` to \"drop_block\"."
                    ));
                }
                last = Some(signature);
            }
            messages.push(json!({"role":message["role"],"content":blocks}));
        }
        let conversation = json!([body["system"][0]["text"], body["tools"], messages, []]);
        Ok((conversation, last))
    }

    /// Answers `body` with two thinking blocks and a tool call, numbered `n`.
    fn answer(&mut self, body: &Value, n: usize) -> Result<String, String> {
        let (conversation, last) = self.check(body)?;
        let [first, second] = ["a", "b"].map(|part| format!("signature-{n}{part}"));
        self.written
            .insert(first.clone(), (conversation.clone(), last));
        self.written
            .insert(second.clone(), (conversation, Some(first.clone())));
        Ok(sse(&[
            json!({"type":"message_start","message":{"usage":{"input_tokens":23,"output_tokens":0}}}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":first}}),
            json!({"type":"content_block_stop","index":0}),
            json!({"type":"content_block_start","index":1,"content_block":{"type":"thinking","thinking":"","signature":""}}),
            json!({"type":"content_block_delta","index":1,"delta":{"type":"signature_delta","signature":second}}),
            json!({"type":"content_block_stop","index":1}),
            json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":format!("toolu-{n}"),"name":"read","input":{}}}),
            json!({"type":"content_block_stop","index":2}),
            json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":31}}),
            json!({"type":"message_stop"}),
        ]))
    }
}

struct Round {
    n: usize,
    output: Vec<Value>,
    result: String,
}

/// A request's tool loop: every round goes out with the ones before it.
struct Loop {
    settings: Settings,
    service: Service,
    request: String,
    rounds: Vec<Round>,
    /// The messages that end a cached part, by their place.
    points: Vec<usize>,
    sent: usize,
    refusals: usize,
}

impl Loop {
    /// `name` keeps what the codec remembers of a service apart from the other tests'.
    fn new(name: &str, model: &str) -> Self {
        let mut settings = crate::inference::tests::support::codec_settings(Api::Anthropic);
        settings.connection.provider = Provider::Anthropic;
        settings.connection.model = model.into();
        settings.connection.api_key = name.into();
        Self {
            settings,
            service: Service::default(),
            request: "Read the files.".into(),
            rounds: Vec::new(),
            points: Vec::new(),
            sent: 0,
            refusals: 0,
        }
    }

    fn body(&self) -> Value {
        let mut messages = vec![
            json!({"role":"system","content":"Be brief."}),
            json!({"role":"user","content":self.request}),
        ];
        for Round { n, result, .. } in &self.rounds {
            let id = format!("toolu-{n}");
            messages.push(json!({"role":"assistant","content":"","tool_calls":[{"id":id,"type":"function","function":{"name":"read","arguments":"{}"}}]}));
            messages.push(json!({"role":"tool","tool_call_id":id,"content":result}));
        }
        for &point in &self.points {
            messages[point][crate::inference::CACHE_POINT] = json!(true);
        }
        let history: Vec<Value> = self
            .rounds
            .iter()
            .map(|round| json!({"output":round.output}))
            .collect();
        json!({
            "model":self.settings.model, "stream":true, "messages":messages,
            "tools":[{"type":"function","function":{"name":"read","description":"Reads.","parameters":{"type":"object"}}}],
            "_janus_history":history,
        })
    }

    /// Sends the next round, again as the codec asks where it is refused, and says which
    /// of the rounds before it went out with their thinking in the request answered.
    fn round(&mut self) -> Vec<bool> {
        let canonical = self.body();
        let mut codec = Codec::new(&self.settings).unwrap();
        let mut request = codec.request(&self.settings, &canonical).unwrap().body;
        assert!(!request.to_string().contains("_janus"), "{request}");
        let reply = loop {
            match self.service.answer(&request, self.sent) {
                Ok(reply) => break reply,
                Err(refusal) => {
                    self.refusals += 1;
                    request = codec
                        .retry(&self.settings, &canonical, 400, &refusal)
                        .unwrap()
                        .expect("a refusal is answered with another request")
                        .body;
                }
            }
        };
        codec.remember();
        let mut decoder = Decoder::with_codec(codec);
        let text = decoder.feed(reply.as_bytes()).unwrap().concat();
        self.rounds.push(Round {
            n: self.sent,
            output: decoder.into_turn(text).output,
            result: format!("file {}", self.sent),
        });
        self.sent += 1;
        request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|message| message["role"] == "assistant")
            .map(|message| {
                let blocks = message["content"].as_array().unwrap();
                let thinking = blocks.iter().filter(|block| block["type"] == "thinking");
                match thinking.count() {
                    0 => false,
                    2 => true,
                    _ => panic!("half of a reply's thinking was sent: {message}"),
                }
            })
            .collect()
    }

    /// Folds all but the latest `open` rounds into a label.
    fn fold(&mut self, open: usize) {
        let folded = self.rounds.len() - open;
        self.rounds.drain(..folded);
        self.request.push_str("\n[older rounds folded]");
    }
}

#[test]
fn thinking_written_after_a_fold_goes_back_and_what_was_written_before_it_does_not() {
    let mut work = Loop::new("fold", "claude-opus-5-5");
    assert_eq!(work.round(), [false; 0]);
    assert_eq!(work.round(), [true]);
    assert_eq!(work.round(), [true, true]);
    assert_eq!(work.round(), [true, true, true]);
    // The two rounds left open were written in the conversation before the fold.
    work.fold(2);
    assert_eq!(work.round(), [false, false]);
    assert_eq!(work.round(), [false, false, true]);
    assert_eq!(work.round(), [false, false, true, true]);
    // The same again at the next fold.
    work.fold(3);
    assert_eq!(work.round(), [false, false, false]);
    assert_eq!(work.round(), [false, false, false, true]);
    assert_eq!(work.refusals, 0);
}

#[test]
fn cache_points_that_move_with_every_request_cost_no_thinking() {
    let mut work = Loop::new("cache points", "claude-opus-5-6");
    for n in 0..5 {
        // The request, and the last result of the round before.
        work.points = vec![1, 2 * n + 1];
        assert_eq!(work.round(), vec![true; n]);
    }
    work.points = vec![1];
    work.fold(2);
    assert_eq!(work.round(), [false, false]);
    assert_eq!(work.round(), [false, false, true]);
    assert_eq!(work.refusals, 0);
}

#[test]
fn a_picture_left_out_costs_only_the_thinking_written_right_after_it() {
    let mut work = Loop::new("picture", "claude-sonnet-5-6");
    for _ in 0..4 {
        work.round();
    }
    // Out of the second round's result: the thinking of the third and fourth goes, and
    // what is written from here on follows the second's.
    work.rounds[1].result = "[picture left out]".into();
    assert_eq!(work.round(), [true, true, false, false]);
    assert_eq!(work.round(), [true, true, false, false, true]);
    assert_eq!(work.round(), [true, true, false, false, true, true]);
    // Another one, after the first: the thinking kept past it goes as well.
    work.rounds[4].result = "[picture left out]".into();
    assert_eq!(work.round(), [true, true, false, false, true, false, false]);
    assert_eq!(
        work.round(),
        [true, true, false, false, true, false, false, true]
    );
    assert_eq!(work.refusals, 0);
}

#[test]
fn thinking_written_after_a_refused_one_goes_back_again() {
    let mut work = Loop::new("refused", "claude-fable-5-1");
    for _ in 0..3 {
        work.round();
    }
    // A change that Janus cannot see, as in a chat a gateway stored: refused once, the
    // request goes again without any thinking.
    work.service.written.get_mut("signature-1a").unwrap().0 = Value::Null;
    assert_eq!(work.round(), [false, false, false]);
    assert_eq!(work.refusals, 1);
    // What the answer was written after is known, so nothing is refused again.
    assert_eq!(work.round(), [false, false, false, true]);
    assert_eq!(work.round(), [false, false, false, true, true]);
    work.fold(1);
    assert_eq!(work.round(), [false]);
    assert_eq!(work.round(), [false, true]);
    assert_eq!(work.refusals, 1);
}

#[test]
fn a_service_that_always_refuses_the_thinking_is_no_longer_sent_any() {
    // A gateway that adds the time to every request changes every conversation.
    let mut work = Loop::new("always refused", "claude-haiku-5-5");
    work.round();
    for _ in 0..5 {
        for (conversation, _) in work.service.written.values_mut() {
            *conversation = Value::Null;
        }
        assert!(work.round().iter().all(|sent| !sent));
    }
    assert_eq!(work.refusals, 2);
}

#[test]
fn replies_recorded_without_the_block_before_them_go_back_while_nothing_before_them_changed() {
    let mut work = Loop::new("older version", "claude-mythos-5-2");
    for _ in 0..3 {
        work.round();
    }
    for round in &mut work.rounds {
        for output in &mut round.output {
            if output.get("janus_prefix").is_some() {
                *output = json!({"janus_prefix":output["janus_prefix"]});
            }
        }
    }
    assert_eq!(work.round(), [true, true, true]);
    work.rounds[0].result = "[picture left out]".into();
    assert_eq!(work.round(), [true, false, false, false]);
    assert_eq!(work.round(), [true, false, false, false, true]);
    assert_eq!(work.refusals, 0);
}

#[test]
fn a_reply_joined_to_the_message_before_it_goes_without_its_thinking() {
    let mut work = Loop::new("joined", "claude-opus-5-6");
    work.round();
    work.round();
    // Two messages of the assistant in a row become one, which no reply was written in.
    let mut body = work.body();
    body["messages"]
        .as_array_mut()
        .unwrap()
        .insert(2, json!({"role":"assistant","content":"I will."}));
    for output in [
        work.rounds[0].output.clone(),
        vec![work.rounds[0].output[0].clone()],
    ] {
        body["_janus_history"][0]["output"] = json!(output);
        let mut codec = Codec::new(&work.settings).unwrap();
        let sent = codec.request(&work.settings, &body).unwrap().body;
        assert!(!sent.to_string().contains("signature-0"), "{sent}");
        work.service.check(&sent).unwrap();
    }
}

#[test]
fn a_model_that_does_not_run_the_check_keeps_all_its_thinking() {
    for model in ["claude-opus-5", "claude-sonnet-4-6", "claude-opus-4-8"] {
        let mut work = Loop::new("no check", model);
        for _ in 0..3 {
            work.round();
        }
        for (conversation, after) in work.service.written.values_mut() {
            (*conversation, *after) = (Value::Null, None);
        }
        work.fold(2);
        let mut codec = Codec::new(&work.settings).unwrap();
        let sent = codec.request(&work.settings, &work.body()).unwrap().body;
        assert_eq!(sent.to_string().matches("signature-").count(), 4, "{model}");
    }
}
