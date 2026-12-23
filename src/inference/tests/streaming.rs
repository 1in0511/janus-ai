use super::*;

#[test]
fn decodes_fragmented_unicode_and_done() {
    let source = "data: {\"choices\":[{\"delta\":{\"content\":\"你好\"}}]}\r\n\r\ndata: [DONE]\n\n";
    let mut decoder = Decoder::default();
    let mut result = String::new();
    for byte in source.as_bytes() {
        result.extend(decoder.feed(&[*byte]).unwrap());
    }
    assert_eq!(result, "你好");
    assert!(decoder.done);
}

#[test]
fn accepts_multiline_events_and_ignores_comments() {
    let mut decoder = Decoder::default();
    assert_eq!(
        decoder
            .feed(b":ping\n\ndata: {\"choices\":\ndata: [{\"delta\":{\"content\":\"ok\"}}]}\n\n")
            .unwrap(),
        vec!["ok"]
    );
}

#[test]
fn response_events_decode_unicode_without_duplicating_completed_text() {
    let events = concat!(
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"你好\",\"output_index\":0}\n\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"output\":[{\"content\":[{\"type\":\"output_text\",\"text\":\"你好\"}]}]}}\n\n"
    );
    let mut decoder = Decoder::new(crate::inference::Api::Responses);
    let mut answer = String::new();
    for byte in events.as_bytes() {
        answer.extend(decoder.feed(&[*byte]).unwrap());
    }
    assert_eq!(answer, "你好");
    assert!(decoder.done);
    let mut decoder = Decoder::new(crate::inference::Api::Responses);
    let answer = decoder.feed(b"data: {\"type\":\"response.completed\",\"response\":{\"output\":[{\"content\":[{\"text\":\"final only\"}]}]}}\n\n").unwrap().join("");
    assert_eq!(answer, "final only");
}

#[test]
fn a_responses_reply_stopped_by_its_output_limit_keeps_its_text_and_can_go_on() {
    let mut decoder = Decoder::new(crate::inference::Api::Responses);
    let text = decoder.feed(concat!(
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"partial reply\",\"output_index\":0}\n\n",
        "data: {\"type\":\"response.incomplete\",\"response\":{\"status\":\"incomplete\",\"incomplete_details\":{\"reason\":\"max_output_tokens\"},\"output\":[{\"type\":\"message\",\"content\":[{\"type\":\"output_text\",\"text\":\"partial reply\"}]}]}}\n\n"
    ).as_bytes()).unwrap();
    assert_eq!(text, ["partial reply"]);
    assert!(decoder.error.is_none());
    assert!(decoder.done);
    let turn = decoder
        .into_turn("partial reply".into())
        .validate()
        .unwrap();
    assert!(turn.cut_off());
    assert_eq!(turn.text, "partial reply");
    let Err(error) = turn.whole() else {
        panic!("a reply cut off at the limit is not complete");
    };
    // The conversation offers Continue for this reason.
    assert!(error.contains("finish_reason=length"), "{error}");
    // Anything else left incomplete is still a failure.
    let mut decoder = Decoder::new(crate::inference::Api::Responses);
    decoder.feed(b"data: {\"type\":\"response.incomplete\",\"response\":{\"status\":\"incomplete\",\"incomplete_details\":{\"reason\":\"content_filter\"}}}\n\n").unwrap();
    assert!(decoder.error.as_deref().unwrap().contains("content_filter"));
}

#[test]
fn failed_responses_preserve_partial_text_and_expose_the_failure_reason() {
    let mut decoder = Decoder::new(crate::inference::Api::Responses);
    let partial = decoder.feed(concat!(
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"partial reply\",\"output_index\":0}\n\n",
        "data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"message\":\"upstream disconnected\"}}}\n\n"
    ).as_bytes()).unwrap();
    assert_eq!(partial, ["partial reply"]);
    assert!(
        decoder
            .error
            .as_deref()
            .unwrap()
            .contains("upstream disconnected")
    );
    assert!(!decoder.error_transient, "no code says it is passing");

    // A server error or rate limit reported mid-stream is tried again.
    for code in ["server_error", "rate_limit_exceeded"] {
        let mut decoder = Decoder::new(crate::inference::Api::Responses);
        let event = json!({"type":"response.failed","response":{"error":{"code":code,"message":"An error occurred while processing your request."}}});
        decoder
            .feed(format!("data: {event}\n\n").as_bytes())
            .unwrap();
        assert!(decoder.error_transient, "{code}");
    }
}

#[test]
fn pictures_a_model_draws_go_into_its_reply_as_saved_files() {
    use crate::domain::settings::{ModelService, Provider};
    use crate::inference::{Api, decoder::response_text};
    let pixel = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let data_url = format!("data:image/png;base64,{pixel}");

    // Gemini, streamed: the picture follows the text, its thinking drafts are left out,
    // and none of it is kept for replay.
    let mut decoder = Decoder::new(Api::Gemini);
    let frame = json!({"candidates":[{"content":{"parts":[
        {"thought":true,"inlineData":{"mimeType":"image/png","data":pixel}},
        {"text":"Here it is."},
        {"inlineData":{"mimeType":"image/png","data":pixel}}
    ]},"finishReason":"STOP"}]});
    let text = decoder
        .feed(format!("data: {frame}\n\n").as_bytes())
        .unwrap()
        .join("");
    assert!(
        text.starts_with("Here it is.\n\n![图片](<file://"),
        "{text}"
    );
    assert_eq!(text.matches("![").count(), 1);
    let saved = text.clone();
    let turn = decoder.into_turn(text);
    assert!(!serde_json::to_string(&turn.output).unwrap().contains(pixel));

    // Gemini, whole.
    let mut decoder = Decoder::new(Api::Gemini);
    let value = decoder.convert_complete(frame).unwrap();
    assert_eq!(response_text(&value), saved);
    decoder.capture_complete(&value);
    let turn = decoder.into_turn(saved.clone());
    assert!(!serde_json::to_string(&turn.output).unwrap().contains(pixel));

    // OpenRouter and the gateways like it list pictures under `images`.
    let picture = saved.trim_start_matches("Here it is.");
    let mut decoder = Decoder::new(Api::Chat);
    let frame = json!({"choices":[{"delta":{"content":null,"images":[{"type":"image_url","image_url":{"url":data_url}}]}}]});
    let text = decoder
        .feed(format!("data: {frame}\n\ndata: [DONE]\n\n").as_bytes())
        .unwrap()
        .join("");
    assert_eq!(text, picture);
    let mut decoder = Decoder::new(Api::Chat);
    let value = decoder
        .convert_complete(json!({"choices":[{"message":{"role":"assistant","content":"Done.","images":[{"type":"image_url","image_url":{"url":data_url}}]},"finish_reason":"stop"}]}))
        .unwrap();
    assert_eq!(response_text(&value), format!("Done.{picture}"));
    decoder.capture_complete(&value);
    let turn = decoder.into_turn(String::new());
    assert!(!serde_json::to_string(&turn.output).unwrap().contains(pixel));

    // OpenRouter is asked for pictures only from a model that draws them, and Gemini's
    // drawing model is not asked to think.
    for (model, asked) in [
        ("google/gemini-2.5-flash-image", true),
        ("openai/gpt-5.1", false),
    ] {
        let mut settings = crate::domain::settings::Settings {
            connection: ModelService {
                provider: Provider::OpenRouter,
                model: model.into(),
                ..Default::default()
            },
            ..Default::default()
        };
        support::set_protocol(&mut settings, Api::Chat);
        let body = support::request_body(&settings, &[], Api::Chat);
        assert_eq!(body.get("modalities").is_some(), asked, "{model}");
    }
    for (model, thinks) in [
        ("gemini-2.5-flash-image", false),
        ("gemini-2.5-flash", true),
        ("gemini-3-pro-image-preview", true),
    ] {
        let mut settings = support::codec_settings(Api::Gemini);
        settings.connection.provider = Provider::Gemini;
        settings.connection.model = model.into();
        let body = support::request_body(&settings, &[], Api::Gemini);
        assert_eq!(
            body.pointer("/generationConfig/thinkingConfig").is_some(),
            thinks,
            "{model}"
        );
    }
}

#[test]
fn an_event_of_megabytes_arriving_in_pieces_is_read_whole() {
    let text = "x".repeat(3 << 20);
    let event = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({"choices":[{"delta":{"content":text}}]})
    );
    let mut decoder = Decoder::default();
    let mut answer = String::new();
    let started = std::time::Instant::now();
    for piece in event.as_bytes().chunks(16 << 10) {
        answer.extend(decoder.feed(piece).unwrap());
    }
    assert_eq!(answer.len(), text.len());
    assert!(decoder.done);
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
}

#[test]
fn a_responses_error_event_says_what_went_wrong() {
    // The documented shape: code and message at the top of the event.
    let mut decoder = Decoder::new(crate::inference::Api::Responses);
    decoder
        .feed(b"data: {\"type\":\"error\",\"code\":\"server_is_overloaded\",\"message\":\"The server is overloaded.\",\"param\":null,\"sequence_number\":2}\n\n")
        .unwrap();
    assert_eq!(decoder.error.as_deref(), Some("The server is overloaded."));
    assert!(decoder.error_transient);
    // The nested shape seen from some services.
    let mut decoder = Decoder::new(crate::inference::Api::Responses);
    decoder
        .feed(b"data: {\"type\":\"error\",\"error\":{\"code\":\"invalid_prompt\",\"message\":\"Bad prompt.\"}}\n\n")
        .unwrap();
    assert_eq!(decoder.error.as_deref(), Some("Bad prompt."));
    assert!(!decoder.error_transient);
}

#[test]
fn a_refusal_beside_empty_content_is_shown() {
    let mut decoder = Decoder::default();
    let text = decoder
        .feed(b"data: {\"choices\":[{\"delta\":{\"content\":\"\",\"refusal\":\"I can't help with that.\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n")
        .unwrap()
        .concat();
    assert_eq!(text, "I can't help with that.");
    let complete = serde_json::json!({"choices":[{"message":{"content":"","refusal":"No."}}]});
    assert_eq!(crate::inference::decoder::response_text(&complete), "No.");
}

#[test]
fn a_request_too_long_said_inside_the_stream_is_marked_for_refitting() {
    // OpenAI's Responses API fails a streamed request this way.
    let mut decoder = Decoder::new(crate::inference::Api::Responses);
    decoder
        .feed(b"data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"code\":\"context_length_exceeded\",\"message\":\"Your input exceeds the context window of this model.\"}}}\n\n")
        .unwrap();
    assert!(decoder.error_context_limit);
    assert!(!decoder.error_transient);
    // llama.cpp's server, on a line of its own beside the usual `data:` ones.
    let mut decoder = Decoder::new(crate::inference::Api::Chat);
    decoder
        .feed(b"error: {\"code\":400,\"message\":\"the request exceeds the available context size, try increasing it\",\"type\":\"exceed_context_size_error\",\"n_prompt_tokens\":9000,\"n_ctx\":4096}\n\ndata: [DONE]\n\n")
        .unwrap();
    assert!(decoder.error_context_limit);
    assert!(
        decoder
            .error
            .as_deref()
            .is_some_and(|error| error.contains("available context size")),
        "{:?}",
        decoder.error
    );
    // Claude stops when the window fills up, and Zhipu's GLM.
    for reason in ["context_window_exceeded", "model_context_window_exceeded"] {
        let turn = crate::inference::types::Turn {
            finish_reason: Some(reason.into()),
            ..Default::default()
        };
        let error = turn.validate().err().unwrap();
        assert!(
            error.contains(crate::inference::CONTEXT_LIMIT_TAG),
            "{error}"
        );
    }
    // Words other services use.
    for text in [
        "Invalid request: Your request exceeded model token limit: 131072",
        "Range of input length should be [1, 98304]",
        "Prompt exceeds max length",
        "exceed_context_size_error the request exceeds the available context size, try increasing it",
        "Trying to keep the first 9120 tokens when context the overflows. However, the model is loaded with context length of only 4096 tokens, which is not enough. Try to load the model with a larger context length, or provide a shorter input",
        "The input (40000 tokens) is longer than the model's context length (32768 tokens).",
    ] {
        assert!(
            crate::inference::native::decode::mentions_context_limit(text),
            "{text}"
        );
    }
}

#[test]
fn an_answer_gemini_got_wrong_is_one_to_ask_for_again() {
    for reason in [
        "MALFORMED_FUNCTION_CALL",
        "UNEXPECTED_TOOL_CALL",
        "MALFORMED_RESPONSE",
    ] {
        let reply = json!({"candidates":[{"content":{"parts":[]},"finishReason":reason}]});
        let mut decoder = Decoder::new(crate::inference::Api::Gemini);
        decoder
            .feed(format!("data: {reply}\n\n").as_bytes())
            .unwrap();
        assert!(decoder.error.is_some());
        assert!(decoder.error_unusable, "{reason}");
        let whole = decoder.convert_complete(reply).unwrap();
        assert!(crate::inference::errors::unusable(&whole), "{reason}");
    }
}

#[test]
fn chat_tool_calls_come_together_however_their_parts_are_numbered() {
    let calls = |source: &str| {
        let mut decoder = Decoder::default();
        decoder.feed(source.as_bytes()).unwrap();
        decoder
            .tool_calls
            .values()
            .map(|call| (call.id.clone(), call.name.clone(), call.arguments.clone()))
            .collect::<Vec<_>>()
    };
    // The id and name repeated with every part of the arguments.
    let repeated = calls(concat!(
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"read_file\",\"arguments\":\"\\\"a.rs\\\"}\"}}]}}]}\n\n",
    ));
    assert_eq!(
        repeated,
        [(
            "call_1".into(),
            "read_file".into(),
            r#"{"path":"a.rs"}"#.into()
        )]
    );
    // Parallel calls all numbered 0, each with an id of its own.
    let parallel = calls(concat!(
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_a\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\\\"a\\\"}\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_b\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\\\"b\\\"}\"}}]}}]}\n\n",
    ));
    assert_eq!(parallel.len(), 2, "{parallel:?}");
    assert_eq!(parallel[1].2, r#"{"path":"b"}"#);
    // Parts with no index add to the call they belong to.
    let unnumbered = calls(concat!(
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"id\":\"call_x\",\"function\":{\"name\":\"list_directory\",\"arguments\":\"{\\\"path\\\"\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"function\":{\"arguments\":\":\\\".\\\"}\"}}]}}]}\n\n",
    ));
    assert_eq!(
        unnumbered,
        [(
            "call_x".into(),
            "list_directory".into(),
            r#"{"path":"."}"#.into()
        )]
    );
}

#[test]
fn a_whole_reply_is_sent_back_without_the_thinking_janus_read_out_of_it() {
    use crate::inference::native::{decode::complete, model::Api};
    let reply = json!({"choices":[{"message":{"role":"assistant","content":"Done.","reasoning":"Checked first.","tool_calls":[{"id":"c1","type":"function","function":{"name":"read_file","arguments":"{}"}}]}}]});
    let decoded = complete(Api::Chat, reply).unwrap();
    assert_eq!(
        decoded["response"]["choices"][0]["message"]["reasoning_text"],
        "Checked first."
    );
    let kept = &decoded["opaque"][0];
    assert!(kept.get("reasoning_text").is_none(), "{kept}");
    assert_eq!(kept["reasoning"], "Checked first.");
    assert_eq!(kept["tool_calls"][0]["id"], "c1");
}

#[test]
fn a_gateway_passes_on_the_reason_of_the_service_behind_it() {
    use crate::inference::native::decode::http_error;
    // As OpenRouter answers for a provider that refused the request.
    let raw = r#"{"type":"error","error":{"type":"invalid_request_error","message":"prompt is too long: 215000 tokens > 200000 maximum"}}"#;
    let body = json!({"error":{"code":400,"message":"Provider returned error","metadata":{"provider_name":"Anthropic","raw":raw}}});
    let refused = http_error(&json!({"status":400,"body":body}));
    assert_eq!(
        refused["message"],
        "Provider returned error (Anthropic: prompt is too long: 215000 tokens > 200000 maximum)"
    );
    assert_eq!(refused["context_limit"], true);
    // The same inside a stream, and a reason that is plain text.
    assert!(crate::inference::errors::context_limit(&body));
    let plain = json!({"error":{"message":"Provider returned error","metadata":{"raw":"upstream timed out"}}});
    assert_eq!(
        crate::inference::errors::service_message(&plain).as_deref(),
        Some("Provider returned error (upstream timed out)")
    );
    assert_eq!(
        crate::inference::errors::service_message(&json!({"error":{"message":"Bad"}})).as_deref(),
        Some("Bad")
    );
}

#[test]
fn quota_used_up_is_final_and_a_wait_gemini_asks_for_is_kept() {
    use crate::inference::native::decode::http_error;
    let openai = http_error(
        &json!({"status":429,"body":{"error":{"message":"You exceeded your current quota, please check your plan and billing details.","type":"insufficient_quota","code":"insufficient_quota"}}}),
    );
    assert_eq!(openai["quota"], true);
    // Kimi's account out of credit, and Zhipu's balance used up, with its code as text
    // or as a number.
    for body in [
        json!({"error":{"message":"Your account is suspended, please check your plan and billing details","type":"exceeded_current_quota_error"}}),
        json!({"error":{"code":"1113","message":"余额不足或无可用资源包,请充值。"}}),
        json!({"error":{"code":1113,"message":"余额不足或无可用资源包,请充值。"}}),
        json!({"type":"error","error":{"type":"invalid_request_error","message":"Your credit balance is too low to access the Anthropic API. Please go to Plans & Billing to upgrade or purchase credits."}}),
        json!({"error":{"code":"Arrearage","type":"Arrearage","message":"Access denied, please make sure your account is in good standing."}}),
    ] {
        assert_eq!(
            http_error(&json!({"status":429,"body":body}))["quota"],
            true,
            "{body}"
        );
    }
    let gemini = |quota_id: &str| {
        http_error(
            &json!({"status":429,"body":{"error":{"code":429,"message":"You exceeded your current quota.","status":"RESOURCE_EXHAUSTED","details":[
                {"@type":"type.googleapis.com/google.rpc.QuotaFailure","violations":[{"quotaId":quota_id}]},
                {"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"45s"}
            ]}}}),
        )
    };
    let minute = gemini("GenerateRequestsPerMinutePerProjectPerModel-FreeTier");
    assert_eq!(minute["quota"], false);
    assert_eq!(minute["retry_seconds"], 45.0);
    assert_eq!(
        gemini("GenerateRequestsPerDayPerProjectPerModel-FreeTier")["quota"],
        true
    );
    let busy = http_error(
        &json!({"status":429,"body":{"error":{"message":"Rate limit reached","type":"requests","code":"rate_limit_exceeded"}}}),
    );
    assert_eq!(busy["quota"], false);
    // A wait too long to be a time is left out: turned into one, it panicked the thread
    // that listed models or tested the connection, which then never finished.
    for delay in ["1e300s", "-5s", "NaNs", "infs"] {
        let odd = http_error(
            &json!({"status":429,"body":{"error":{"code":429,"message":"slow down","details":[{"retryDelay":delay}]}}}),
        );
        assert!(odd["retry_seconds"].is_null(), "{delay}: {odd}");
    }
}

#[test]
fn a_validation_error_list_names_each_refused_field_and_what_is_wrong() {
    use crate::inference::native::decode::http_error;
    let refused = http_error(&json!({"status":422,"body":{"detail":[
        {"type":"extra_forbidden","loc":["body","messages",1,"reasoning_content"],"msg":"Extra inputs are not permitted"},
        {"type":"missing","loc":[],"msg":"Field required"}
    ]}}));
    assert_eq!(
        refused["message"],
        "body.messages.1.reasoning_content: Extra inputs are not permitted; Field required"
    );
    let plain = http_error(&json!({"status":422,"body":{"detail":"Not allowed"}}));
    assert_eq!(plain["message"], "Not allowed");
}
