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
}
