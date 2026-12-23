//! Anthropic's newer models check that the thinking sent back to them still stands in the
//! conversation it was written in. Here a service that runs the check, as documented,
//! reads the requests a tool loop sends.
use super::*;
use crate::inference::{codec::Codec, decoder::Decoder, tests::support::ThinkingCheck};

impl ThinkingCheck {
    /// Answers `body` with two thinking blocks and a tool call, numbered `n`.
    fn answer(&mut self, body: &Value, n: usize, habit: Habit) -> Result<Vec<Value>, String> {
        let (mut conversation, last) = self.check(body)?;
        let [first, second] = ["a", "b"].map(|part| format!("signature-{n}{part}"));
        let mut blocks: Vec<Value> = [&first, &second]
            .map(|signature| match habit {
                Habit::Withholds => json!({"type":"redacted_thinking","data":signature}),
                _ => json!({"type":"thinking","thinking":"","signature":signature}),
            })
            .into();
        self.written
            .insert(first.clone(), (conversation.clone(), last));
        if habit == Habit::BlankText {
            let blank = json!({"type":"text","text":"\n\n"});
            conversation[3] = json!([blank]);
            blocks.insert(1, blank);
        }
        self.written.insert(second, (conversation, Some(first)));
        blocks.push(json!({"type":"tool_use","id":format!("toolu-{n}"),"name":"read","input":{}}));
        Ok(blocks)
    }
}

/// A reply of `blocks` as Anthropic streams it.
fn streamed(blocks: &[Value]) -> String {
    let mut events = vec![
        json!({"type":"message_start","message":{"usage":{"input_tokens":23,"output_tokens":0}}}),
    ];
    for (index, block) in blocks.iter().enumerate() {
        // Signatures and texts follow the start of their block.
        let mut block = block.clone();
        let late = match block["type"].as_str().unwrap() {
            "thinking" => Some(("signature", "signature_delta")),
            "text" => Some(("text", "text_delta")),
            _ => None,
        };
        let delta = late.map(|(field, kind)| {
            let delta = json!({"type":kind,field:block[field]});
            block[field] = json!("");
            json!({"type":"content_block_delta","index":index,"delta":delta})
        });
        events.push(json!({"type":"content_block_start","index":index,"content_block":block}));
        events.extend(delta);
        events.push(json!({"type":"content_block_stop","index":index}));
    }
    events.extend([
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":31}}),
        json!({"type":"message_stop"}),
    ]);
    sse(&events)
}

/// A request in OpenAI's Chat format as OpenRouter passes it on to Anthropic.
fn passed_on(body: &Value) -> Value {
    let listed = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let messages = listed(&body["messages"]).into_iter().map(|message| {
        let mut content = listed(&message["reasoning_details"]);
        for detail in &mut content {
            assert_eq!(detail["type"], "reasoning.text", "{detail}");
            *detail = json!({"type":"thinking","signature":detail["signature"]});
        }
        content.extend(listed(&message["content"]));
        content.extend(listed(&message["tool_calls"]));
        json!({"role":message["role"],"content":content})
    });
    let mut messages: Vec<Value> = messages.collect();
    let system = messages.remove(0)["content"].take();
    json!({"system":system,"tools":body["tools"],"messages":messages})
}

/// A reply of `blocks` as OpenRouter passes it back.
fn passed_back(blocks: &[Value]) -> String {
    let (call, thinking) = blocks.split_last().unwrap();
    let details = thinking.iter().enumerate().map(|(index, block)| {
        json!({"type":"reasoning.text","text":block["thinking"],"signature":block["signature"],"format":"anthropic-claude-v1","index":index})
    });
    let details: Vec<Value> = details.collect();
    let call = json!({"index":0,"id":call["id"],"type":"function","function":{"name":call["name"],"arguments":"{}"}});
    sse(&[
        json!({"choices":[{"delta":{"reasoning_details":details}}]}),
        json!({"choices":[{"delta":{"tool_calls":[call]},"finish_reason":"tool_calls"}]}),
    ]) + "data: [DONE]\n\n"
}

/// What a service does with the thinking in its replies.
#[derive(Clone, Copy, PartialEq)]
enum Habit {
    Shows,
    /// Keeps from the reader what the model thinks.
    Withholds,
    /// Writes blank text between the two blocks.
    BlankText,
}

struct Round {
    n: usize,
    output: Vec<Value>,
    result: String,
}

/// A request's tool loop: every round goes out with the ones before it.
struct Loop {
    settings: Settings,
    service: ThinkingCheck,
    instructions: String,
    /// What the one tool says it does.
    tool: String,
    request: String,
    rounds: Vec<Round>,
    /// The messages that end a cached part, by their place.
    points: Vec<usize>,
    habit: Habit,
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
            service: ThinkingCheck::default(),
            instructions: "Be brief.".into(),
            tool: "Reads.".into(),
            request: "Read the files.".into(),
            rounds: Vec::new(),
            points: Vec::new(),
            habit: Habit::Shows,
            sent: 0,
            refusals: 0,
        }
    }

    /// The same through OpenRouter, which speaks OpenAI's Chat format.
    fn through_openrouter(name: &str, model: &str) -> Self {
        let mut work = Self::new(name, model);
        set_protocol(&mut work.settings, Api::Chat);
        work.settings.connection.provider = Provider::OpenRouter;
        work.settings.connection.base_url = Provider::OpenRouter.base_url().into();
        work
    }

    fn body(&self) -> Value {
        let mut messages = vec![
            json!({"role":"system","content":self.instructions}),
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
            "tools":[{"type":"function","function":{"name":"read","description":self.tool,"parameters":{"type":"object"}}}],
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
        let direct = self.settings.connection.provider == Provider::Anthropic;
        let arrived = |request: &Value| {
            if direct {
                request.clone()
            } else {
                passed_on(request)
            }
        };
        let blocks = loop {
            match self
                .service
                .answer(&arrived(&request), self.sent, self.habit)
            {
                Ok(blocks) => break blocks,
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
        let reply = if direct {
            streamed(&blocks)
        } else {
            passed_back(&blocks)
        };
        let mut decoder = Decoder::with_codec(codec);
        let text = decoder.feed(reply.as_bytes()).unwrap().concat();
        self.rounds.push(Round {
            n: self.sent,
            output: decoder.into_turn(text).output,
            result: format!("file {}", self.sent),
        });
        self.sent += 1;
        arrived(&request)["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|message| message["role"] == "assistant")
            .map(|message| {
                let blocks = message["content"].as_array().unwrap();
                let thinking = |block: &&Value| {
                    matches!(
                        block["type"].as_str(),
                        Some("thinking" | "redacted_thinking")
                    )
                };
                match (blocks.iter().filter(thinking).count(), self.habit) {
                    (0, _) => false,
                    // The service refuses the blank text, and with it gone the second.
                    (1, Habit::BlankText) | (2, Habit::Shows | Habit::Withholds) => true,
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

    /// Leaves of the records what older versions kept: not which thinking came before.
    fn record_as_older_versions(&mut self) {
        for output in self.rounds.iter_mut().flat_map(|round| &mut round.output) {
            if output.get("janus_prefix").is_some() {
                *output = json!({"janus_prefix":output["janus_prefix"]});
            }
        }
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
fn thinking_goes_with_the_instructions_and_the_tools_it_was_written_under() {
    for change in ["instructions", "tools"] {
        let mut work = Loop::new(change, "claude-sonnet-5-5");
        for _ in 0..2 {
            work.round();
        }
        match change {
            "tools" => work.tool = "Reads a file.".into(),
            _ => work.instructions = "Be thorough.".into(),
        }
        assert_eq!(work.round(), [false, false], "{change}");
        assert_eq!(work.round(), [false, false, true], "{change}");
        assert_eq!(work.refusals, 0, "{change}");
    }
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
    for habit in [Habit::Shows, Habit::Withholds] {
        let mut work = Loop::new("picture", "claude-sonnet-5-6");
        work.habit = habit;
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
    // Another one after the service took thinking again is no more of a reason to keep
    // all of it back from then on.
    work.service.written.get_mut("signature-6a").unwrap().0 = Value::Null;
    assert_eq!(work.round(), [false, false, false]);
    assert_eq!(work.round(), [false, false, false, true]);
    assert_eq!(work.refusals, 2);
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
    work.record_as_older_versions();
    assert_eq!(work.round(), [true, true, true]);
    // The oldest say nothing of what stood before them.
    let first = &mut work.rounds[0].output;
    first.retain(|output| output.get("janus_prefix").is_none());
    assert_eq!(work.round(), [true, true, true, true]);
    work.rounds[0].result = "[picture left out]".into();
    assert_eq!(work.round(), [true, false, false, false, false]);
    assert_eq!(work.round(), [true, false, false, false, false, true]);
    assert_eq!(work.refusals, 0);
}

#[test]
fn thinking_an_older_version_got_after_a_fold_is_not_taken_to_follow_on_itself() {
    let mut work = Loop::new("older version after a fold", "claude-mythos-5-1");
    work.round();
    work.round();
    work.fold(1);
    work.round();
    work.round();
    // Older versions sent no thinking at all from the first that no longer stood where it
    // was written: the last reply was written without the one before it, which the
    // records do not tell.
    work.service.written.get_mut("signature-3a").unwrap().1 = None;
    work.record_as_older_versions();
    assert_eq!(work.round(), [false, false, false]);
    assert_eq!(work.round(), [false, false, false, true]);
    assert_eq!(work.refusals, 0);
}

#[test]
fn thinking_written_after_blank_text_is_left_out_with_it() {
    let mut work = Loop::new("blank text", "claude-opus-5-5");
    work.habit = Habit::BlankText;
    for n in 0..4 {
        assert_eq!(work.round(), vec![true; n]);
    }
    work.fold(1);
    assert_eq!(work.round(), [false]);
    assert_eq!(work.round(), [false, true]);
    assert_eq!(work.refusals, 0);
}

#[test]
fn thinking_sent_back_through_openrouter_is_held_to_the_same_rules() {
    let mut work = Loop::through_openrouter("openrouter", "anthropic/claude-opus-5.6");
    for n in 0..4 {
        work.points = vec![1, 2 * n + 1];
        assert_eq!(work.round(), vec![true; n]);
    }
    work.points = vec![1];
    work.fold(2);
    assert_eq!(work.round(), [false, false]);
    assert_eq!(work.round(), [false, false, true]);
    assert_eq!(work.refusals, 0);
    // OpenRouter passes a refusal on as well: the request goes again without thinking.
    work.service.written.get_mut("signature-4a").unwrap().0 = Value::Null;
    assert_eq!(work.round(), [false, false, false, false]);
    assert_eq!(work.refusals, 1);
    assert_eq!(work.round(), [false, false, false, false, true]);
    assert_eq!(work.refusals, 1);
}

#[test]
fn refused_thinking_is_left_out_of_openai_s_responses_format_too() {
    let mut settings = crate::inference::tests::support::codec_settings(Api::Responses);
    settings.connection.provider = Provider::OpenRouter;
    settings.connection.base_url = Provider::OpenRouter.base_url().into();
    settings.connection.model = "anthropic/claude-opus-5.6".into();
    settings.connection.api_key = "responses".into();
    let output = [
        json!({"type":"reasoning","summary":[],"encrypted_content":"signature-0"}),
        json!({"type":"function_call","call_id":"toolu-0","name":"read","arguments":"{}"}),
    ];
    let body = json!({
        "model":settings.model, "stream":true,
        "messages":[
            {"role":"user","content":"Read the file."},
            {"role":"assistant","content":"","tool_calls":[{"id":"toolu-0","type":"function","function":{"name":"read","arguments":"{}"}}]},
            {"role":"tool","tool_call_id":"toolu-0","content":"file 0"},
        ],
        "_janus_history":[{"output":[{"janus_provider_output":output}]}],
    });
    let mut codec = Codec::new(&settings).unwrap();
    let mut expected = codec.request(&settings, &body).unwrap().body;
    let left_out = expected["input"].as_array_mut().unwrap().remove(1);
    assert_eq!(left_out["encrypted_content"], "signature-0");
    let refusal = "input.1: The block is bound to a different conversation";
    let again = codec.retry(&settings, &body, 400, refusal).unwrap();
    assert_eq!(again.expect("another request").body, expected);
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
