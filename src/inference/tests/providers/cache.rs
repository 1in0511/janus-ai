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

/// The body sent for a request as the agent prepares it.
fn encoded(settings: &Settings, canonical: &Value) -> Value {
    let mut codec = Codec::new(settings).unwrap();
    let body = codec.request(settings, canonical).unwrap().body;
    assert!(!body.to_string().contains("_janus"), "{body}");
    body
}

/// The request sent for `messages` with those at `points` marked.
fn sent(settings: &Settings, mut messages: Vec<Value>, points: &[usize]) -> Value {
    for &point in points {
        messages[point][CACHE_POINT] = json!(true);
    }
    let canonical = json!({"model":settings.model,"stream":true,"messages":messages});
    encoded(settings, &canonical)
}

/// A request of chat 7, with the key that finds its cache.
fn keyed(settings: &Settings) -> Value {
    let mut body = crate::inference::protocol::request_body(settings, &messages());
    body["_janus_cache_key"] = json!(crate::inference::cache_key(settings, 7));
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

fn openrouter(model: &str) -> Settings {
    let mut settings = codec_settings(Api::Chat);
    settings.connection.provider = Provider::OpenRouter;
    settings.connection.base_url = Provider::OpenRouter.base_url().into();
    settings.connection.model = model.into();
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
    // Nor has a picture sent without a word, where only texts can carry a mark.
    let mut messages = conversation();
    messages.truncate(4);
    messages[3]["content"][0]["text"] = json!(" \n");
    let settings = openrouter("anthropic/claude-opus-5.6");
    let body = sent(&settings, messages, &[3]);
    assert_eq!(marks(&body), ["Be brief.", "It is set up."]);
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
fn openrouter_is_sent_marks_for_the_models_it_caches_no_other_way() {
    for model in [
        "anthropic/claude-opus-5.6",
        "anthropic/claude-haiku-5.5:beta",
        "qwen/qwen3.7-max",
        "qwen/qwen-plus",
        "qwen/qwen3-coder-flash",
    ] {
        let settings = openrouter(model);
        let body = sent(&settings, conversation(), &[3]);
        assert_eq!(
            marks(&body),
            ["Be brief.", "Match this.", "fn main() {}"],
            "{model}"
        );
        // Four at most here too, and none where a message has no text to carry it.
        let body = sent(&settings, conversation(), &[1, 2, 3, 4, 5]);
        assert_eq!(
            marks(&body),
            [
                "Be brief.",
                "Match this.",
                "1. read main.rs",
                "fn main() {}"
            ],
            "{model}"
        );
        assert_eq!(body["messages"][4]["content"], "");
    }
    // The address chosen under another preset is OpenRouter's all the same.
    let mut settings = openrouter("anthropic/claude-opus-5.6");
    settings.connection.provider = Provider::OpenAi;
    assert_eq!(marks(&sent(&settings, conversation(), &[])).len(), 2);
    // Elsewhere the field may be refused, and other models are cached without marks.
    settings.connection.base_url = "https://fixture.example/v1".into();
    let mut others = vec![settings];
    others.extend(
        [
            "openai/gpt-6.1",
            "google/gemini-3.1-pro",
            "qwen/qwen3.5-plus-02-15",
            "qwen/qwen3-235b-a22b",
        ]
        .map(openrouter),
    );
    for settings in others {
        let body = sent(&settings, conversation(), &[3]);
        assert_eq!(marks(&body).len(), 0, "{}", settings.model);
        assert_eq!(body["messages"][0]["content"], "Be brief.");
    }
}

#[test]
fn alibaba_is_sent_marks_for_the_models_it_serves_itself() {
    let at = |address: &str, model: &str| {
        let mut settings = codec_settings(Api::Chat);
        settings.connection.provider = Provider::Qwen;
        settings.connection.base_url = address.into();
        settings.connection.model = model.into();
        settings
    };
    let home = Provider::Qwen.base_url();
    let abroad = "https://dashscope-intl.aliyuncs.com/compatible-mode/v1";
    for model in [
        "qwen3.6-plus",
        "qwen3.5-flash",
        "qwen3.8-max-0902",
        "qwen4-max",
        "qwen-plus-latest",
        "qwen3-coder-plus",
        "Qwen3-VL-Plus",
    ] {
        let mut settings = at(home, model);
        let marked = |settings: &Settings| marks(&sent(settings, conversation(), &[3]));
        let expected = ["Be brief.", "Match this.", "fn main() {}"];
        assert_eq!(marked(&settings), expected, "{model}");
        // The address is what counts, under whatever name it was set up.
        settings.connection.provider = Provider::OpenAi;
        settings.connection.base_url = abroad.into();
        assert_eq!(marked(&settings), expected, "{model}");
    }
    for settings in [
        at(home, "qwen-max"),
        at(home, "qwen3.5-122b-a10b"),
        at(home, "qwen-mt-plus"),
        at(home, "qwen3-coder"),
        at(home, "deepseek-v4.1-flash"),
        at(home, "glm-5.3"),
        // A relay or a server of one's own under this name may refuse them.
        at("https://fixture.example/v1", "qwen3.6-plus"),
    ] {
        let body = sent(&settings, conversation(), &[3]);
        assert_eq!(marks(&body).len(), 0, "{}", settings.model);
        assert_eq!(body["messages"][0]["content"], "Be brief.");
    }
}

#[test]
fn a_message_keeps_its_form_when_the_mark_on_it_moves_on() {
    let settings = openrouter("anthropic/claude-sonnet-5.6");
    let bare = |mut body: Value| {
        let messages = body["messages"].as_array_mut().unwrap();
        for parts in messages
            .iter_mut()
            .filter_map(|m| m["content"].as_array_mut())
        {
            for part in parts {
                part.as_object_mut().unwrap().remove("cache_control");
            }
        }
        messages.iter().map(Value::to_string).collect::<Vec<_>>()
    };
    let before = bare(sent(&settings, conversation(), &[3]));
    let mut longer = conversation();
    longer.extend_from_slice(&conversation()[5..]);
    let after = bare(sent(&settings, longer, &[3]));
    assert_eq!(after.len(), before.len() + 2);
    assert_eq!(after[..before.len()], before);
}

#[test]
fn a_conversation_stays_at_one_of_openrouter_s_providers() {
    for api in [Api::Chat, Api::Responses, Api::Anthropic] {
        let mut settings = openrouter("deepseek/deepseek-v4");
        set_protocol(&mut settings, api);
        let key = crate::inference::cache_key(&settings, 7);
        let body = encoded(&settings, &keyed(&settings));
        assert_eq!(body["session_id"], json!(key), "{api:?}");
        // Another service may refuse the field.
        let settings = codec_settings(api);
        let body = encoded(&settings, &keyed(&settings));
        assert!(body.get("session_id").is_none(), "{body}");
    }
    // The service's own parameters are sent in place of Janus's.
    let reply = r#"{"choices":[{"message":{"content":"ok"},"finish_reason":"stop"}]}"#;
    let (mut settings, server) = scripted_service(vec![("200 OK", "application/json", reply)]);
    settings.connection.provider = Provider::OpenRouter;
    settings.connection.model = "anthropic/claude-opus-5.6".into();
    settings.connection.parameters =
        r#"{"session_id":"mine","cache_control":{"type":"ephemeral","ttl":"1h"}}"#.into();
    let canonical = keyed(&settings);
    run_request(crate::inference::request_turn(
        &settings,
        || canonical.clone(),
        |_| {},
        |_| {},
    ))
    .unwrap();
    let request = body(&server.join().unwrap()[0]);
    assert_eq!(request["session_id"], "mine");
    assert_eq!(request["cache_control"]["ttl"], "1h");
    let system = &request["messages"][0]["content"][0];
    assert_eq!(system["cache_control"]["ttl"], "1h");
    assert_eq!(
        request["messages"][1]["content"][0].get("cache_control"),
        None
    );
}

#[test]
fn the_cache_key_reaches_the_chat_services_whose_own_clients_send_it() {
    let chat = |provider: Provider, address: &str| {
        let mut settings = codec_settings(Api::Chat);
        settings.connection.provider = provider;
        settings.connection.base_url = address.into();
        settings
    };
    for settings in [
        chat(Provider::Moonshot, Provider::Moonshot.base_url()),
        chat(Provider::Moonshot, "https://api.moonshot.cn/v1"),
        chat(Provider::Mistral, Provider::Mistral.base_url()),
        // Set up by their addresses under OpenAI's name.
        chat(Provider::OpenAi, Provider::Mistral.base_url()),
        chat(Provider::OpenAi, "https://api.moonshot.cn/v1"),
        chat(Provider::OpenAi, "https://api.kimi.com/coding/v1"),
        chat(Provider::OpenAi, "https://api.cerebras.ai/v1"),
    ] {
        let key = crate::inference::cache_key(&settings, 7);
        let body = encoded(&settings, &keyed(&settings));
        assert_eq!(
            body["prompt_cache_key"],
            json!(key),
            "{}",
            settings.base_url
        );
        assert!(body.get("session_id").is_none(), "{body}");
    }
    for provider in Provider::ALL {
        if matches!(
            provider,
            Provider::OpenAi | Provider::Moonshot | Provider::Mistral
        ) {
            continue;
        }
        let settings = chat(provider, provider.base_url());
        let body = encoded(&settings, &keyed(&settings));
        assert!(body.get("prompt_cache_key").is_none(), "{provider:?}");
    }
}

#[test]
fn openai_is_told_which_part_of_a_request_later_ones_repeat() {
    let responses = |address: &str, model: &str| {
        let mut settings = codec_settings(Api::Responses);
        settings.connection.base_url = address.into();
        settings.connection.model = model.into();
        settings
    };
    let official = Provider::OpenAi.base_url();
    // On the texts and pictures of the user alone: a reply and a result carry no mark.
    let points = [1, 2, 3, 5, 6];
    for model in ["gpt-5.6-sol", "gpt-5.10", "gpt-6-luna", "GPT-6.1-terra"] {
        let settings = responses(official, model);
        let body = sent(&settings, conversation(), &points);
        let mark = json!({"mode":"explicit"});
        let input = &body["input"];
        assert_eq!(input[0]["content"][0]["prompt_cache_breakpoint"], mark);
        assert_eq!(input[2]["content"][1]["prompt_cache_breakpoint"], mark);
        assert_eq!(input[2]["content"][1]["type"], "input_image");
        let marks = body.to_string().matches("prompt_cache_breakpoint").count();
        assert_eq!(marks, 2, "{body}");
        let plain = sent(&settings, conversation(), &[]);
        assert!(!plain.to_string().contains("prompt_cache_breakpoint"));
    }
    for settings in [
        responses(official, "gpt-5.5"),
        responses(official, "o3"),
        responses(official, "gpt-realtime-2"),
        responses("https://fixture.example/v1", "gpt-5.6-sol"),
    ] {
        let body = sent(&settings, conversation(), &points);
        assert_eq!(body, sent(&settings, conversation(), &[]));
    }
}

#[test]
fn a_service_that_refuses_what_only_serves_the_cache_is_asked_without_it() {
    let whole = |api| match api {
        Api::Anthropic => {
            r#"{"type":"message","content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn"}"#
        }
        _ => {
            r#"{"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"ok"}]}]}"#
        }
    };
    for (api, model, refusal, field) in [
        (
            Api::Anthropic,
            "without-marks",
            r#"{"error":{"message":"system.0.cache_control: Extra inputs are not permitted"}}"#,
            "cache_control",
        ),
        (
            Api::Responses,
            "without-a-key",
            r#"{"error":{"message":"Unrecognized request argument supplied: prompt_cache_key"}}"#,
            "prompt_cache_key",
        ),
    ] {
        let (mut settings, server) = scripted_service(vec![
            ("400 Bad Request", "application/json", refusal),
            ("200 OK", "application/json", whole(api)),
            ("200 OK", "application/json", whole(api)),
        ]);
        set_protocol(&mut settings, api);
        settings.connection.model = model.into();
        let canonical = keyed(&settings);
        // The next request is sent without it at once.
        for _ in 0..2 {
            let turn = run_request(crate::inference::request_turn(
                &settings,
                || canonical.clone(),
                |_| {},
                |_| {},
            ));
            assert_eq!(turn.unwrap().text, "ok");
        }
        let requests = server.join().unwrap();
        let carried = requests.iter().map(|r| body(r).to_string().contains(field));
        assert_eq!(carried.collect::<Vec<_>>(), [true, false, false], "{field}");
    }
}

#[test]
fn only_the_field_for_the_cache_that_was_refused_is_left_out() {
    let mut openai = codec_settings(Api::Responses);
    openai.connection.base_url = Provider::OpenAi.base_url().into();
    openai.connection.model = "gpt-5.6-sol".into();
    let openrouter = openrouter("anthropic/claude-opus-5.6");
    for (settings, refused, taken) in [
        (&openai, "prompt_cache_breakpoint", "prompt_cache_key"),
        (&openai, "prompt_cache_key", "prompt_cache_breakpoint"),
        (&openrouter, "cache_control", "session_id"),
        (&openrouter, "session_id", "cache_control"),
    ] {
        let mut canonical = keyed(settings);
        for message in canonical["messages"].as_array_mut().unwrap() {
            message[CACHE_POINT] = json!(true);
        }
        let mut codec = Codec::new(settings).unwrap();
        let sent = codec.request(settings, &canonical).unwrap().body;
        let sent = sent.to_string();
        assert!(sent.contains(refused) && sent.contains(taken), "{sent}");
        let refusal = format!("Unknown parameter: '{refused}'.");
        let again = codec.retry(settings, &canonical, 400, &refusal).unwrap();
        let again = again.expect("asked again without it").body.to_string();
        assert!(!again.contains(refused) && again.contains(taken), "{again}");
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
