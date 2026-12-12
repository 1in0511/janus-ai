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
    let Err(error) = decoder.into_turn("partial reply".into()).validate() else {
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
