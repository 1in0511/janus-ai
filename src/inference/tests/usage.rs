use super::*;

#[test]
fn anthropic_cached_input_is_counted_for_context_budgeting() {
    let mut decoder = Decoder::new(crate::inference::Api::Anthropic);
    let value=decoder.convert_complete(json!({"content":[{"type":"text","text":"done"}],"stop_reason":"end_turn","usage":{"input_tokens":100,"cache_creation_input_tokens":200,"cache_read_input_tokens":1000,"output_tokens":10}})).unwrap();
    decoder.capture_complete(&value);
    assert_eq!(
        decoder.into_turn("done".into()).usage.input_tokens(),
        Some(1300)
    );
}

#[test]
fn groq_stream_usage_is_read_from_its_vendor_extension() {
    let source = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}],\"x_groq\":{\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":7,\"total_tokens\":17}}}\n\n",
        "data: [DONE]\n\n"
    );
    let mut decoder = Decoder::default();
    let text = decoder.feed(source.as_bytes()).unwrap().concat();
    let turn = decoder.into_turn(text);
    assert_eq!(turn.text, "done");
    assert_eq!(
        turn.usage.summary().as_deref(),
        Some("输入 10 tokens · 输出 7 tokens")
    );
}

#[test]
fn kimi_stream_usage_is_read_from_its_last_choice() {
    // Kimi reports usage inside the choice; another service sends an empty reason
    // beside its usage, or an empty event to keep the connection open.
    let source = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"length\"}],\"usage\":null}\n\n",
        "data: \n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"\",\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":7,\"total_tokens\":17}}]}\n\n",
        "data: [DONE]\n\n"
    );
    let mut decoder = Decoder::default();
    let text = decoder.feed(source.as_bytes()).unwrap().concat();
    let turn = decoder.into_turn(text);
    assert_eq!(turn.text, "done");
    assert_eq!(turn.finish_reason.as_deref(), Some("length"));
    assert_eq!(
        turn.usage.summary().as_deref(),
        Some("输入 10 tokens · 输出 7 tokens")
    );
}

#[test]
fn provider_token_usage_reaches_the_log_for_streaming_and_json_apis() {
    let cases = [
        (
            "deepseek-usage-stream-fixture",
            "text/event-stream",
            concat!(
                "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"正在思考\"}}],\"usage\":null}\n\n",
                "data: {\"choices\":[{\"delta\":{\"content\":\"完成\"},\"finish_reason\":\"stop\"}],\"usage\":{\"completion_tokens\":12}}\n\n",
                "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":17,\"total_tokens\":27,\"completion_tokens_details\":{\"reasoning_tokens\":11}}}\n\n",
                "data: [DONE]\n\n"
            ),
        ),
        (
            "deepseek-usage-json-fixture",
            "application/json",
            r#"{"choices":[{"message":{"content":"完成"}}],"usage":{"prompt_tokens":10,"completion_tokens":17,"total_tokens":27,"completion_tokens_details":{"reasoning_tokens":11}}}"#,
        ),
        (
            "codex-usage-stream-fixture",
            "text/event-stream",
            concat!(
                "data: {\"type\":\"response.output_text.delta\",\"delta\":\"完成\",\"output_index\":0}\n\n",
                "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":10,\"output_tokens\":17,\"total_tokens\":27,\"output_tokens_details\":{\"reasoning_tokens\":11}}}}\n\n"
            ),
        ),
        (
            "codex-usage-json-fixture",
            "application/json",
            r#"{"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"完成"}]}],"usage":{"input_tokens":10,"output_tokens":17,"total_tokens":27,"output_tokens_details":{"reasoning_tokens":11}}}"#,
        ),
    ];
    for (model, content_type, body) in cases {
        let (mut settings, server) = scripted_service(vec![("200 OK", content_type, body)]);
        settings.model = model.into();
        let mut answer = String::new();
        let mut steps = Vec::new();
        run_request(stream_chat(
            &settings,
            &[],
            |text| answer.push_str(&text),
            |step| step.record(&mut steps),
        ))
        .unwrap();
        assert_eq!(answer, "完成");
        let final_step = steps.last().unwrap();
        let suffix = match model {
            "deepseek-usage-stream-fixture" => " · 结束原因：stop",
            "codex-usage-stream-fixture" | "codex-usage-json-fixture" => " · 结束原因：completed",
            _ => "",
        };
        assert_eq!(
            final_step.detail,
            format!(
                "模型已完成回复 · 输入 10 tokens · 输出 17 tokens · 其中思考 11 tokens{suffix}"
            ),
            "{model}"
        );
        assert!(steps.iter().all(|step| !step.detail.contains("字节")));
        let requests = server.join().unwrap();
        let body: Value =
            serde_json::from_str(requests[0].split_once("\r\n\r\n").unwrap().1).unwrap();
        if model.starts_with("deepseek") {
            assert_eq!(body["stream_options"]["include_usage"], true);
        } else {
            assert!(body.get("stream_options").is_none());
        }
    }
}

#[test]
fn absent_usage_keeps_progress_without_inventing_a_token_count() {
    let source = concat!(
        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"正在思考\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"完成\"},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (mut settings, server) = scripted_service(vec![("200 OK", "text/event-stream", source)]);
    settings.model = "no-usage-fixture".into();
    let mut steps = Vec::new();
    run_request(stream_chat(
        &settings,
        &[],
        |_| {},
        |step| step.record(&mut steps),
    ))
    .unwrap();
    assert!(steps.iter().any(|step| step.detail == "模型正在思考"));
    assert!(
        steps
            .iter()
            .all(|step| !step.detail.contains("字节") && !step.detail.contains("tokens"))
    );
    assert_eq!(
        steps.last().unwrap().detail,
        "模型已完成回复 · 结束原因：stop"
    );
    server.join().unwrap();
}
