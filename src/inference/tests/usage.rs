use super::*;
use crate::{domain::settings::Provider, inference::Api};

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

/// The usage recorded for a whole reply of `provider`, which reports `usage`.
fn recorded(provider: Provider, api: Api, usage: Value) -> crate::domain::execution::Usage {
    let mut settings = support::codec_settings(api);
    settings.connection.provider = provider;
    let mut codec = crate::inference::codec::Codec::new(&settings).unwrap();
    codec
        .request(&settings, &json!({"messages":[],"stream":false}))
        .unwrap();
    let reply = match api {
        Api::Anthropic => {
            json!({"content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn","usage":usage})
        }
        Api::Responses => {
            json!({"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"ok"}]}],"usage":usage})
        }
        _ => json!({"choices":[{"message":{"content":"ok"},"finish_reason":"stop"}],"usage":usage}),
    };
    let mut decoder = Decoder::with_codec(codec);
    let value = decoder.convert_complete(reply).unwrap();
    decoder.capture_complete(&value);
    decoder.into_turn("ok".into()).usage.recorded().unwrap()
}

#[test]
fn cached_and_written_tokens_are_kept_apart_from_the_rest_of_the_input() {
    let openai = json!({"prompt_tokens":1000,"completion_tokens":10,"prompt_tokens_details":{"cached_tokens":700,"cache_write_tokens":200}});
    let responses = json!({"input_tokens":1000,"output_tokens":10,"total_tokens":1010,"input_tokens_details":{"cached_tokens":700,"cache_write_tokens":200}});
    let claude = json!({"input_tokens":100,"cache_creation_input_tokens":200,"cache_read_input_tokens":700,"output_tokens":10});
    let alibaba = json!({"prompt_tokens":1000,"completion_tokens":10,"prompt_tokens_details":{"cached_tokens":700,"cache_creation_input_tokens":200}});
    for (provider, api, usage) in [
        (Provider::OpenAi, Api::Chat, openai),
        (Provider::OpenAi, Api::Responses, responses),
        (Provider::Anthropic, Api::Anthropic, claude),
        (Provider::Qwen, Api::Chat, alibaba),
    ] {
        let used = recorded(provider, api, usage);
        assert_eq!((used.input, used.output), (1000, 10), "{provider:?}");
        assert_eq!((used.cached, used.cache_write), (700, 200), "{provider:?}");
        assert_eq!(used.total(), 1010);
    }
    // No more than the input is counted, whatever a service says of its parts.
    let details = json!({"cached_tokens":700,"cache_write_tokens":500});
    let wrong =
        json!({"prompt_tokens":1000,"completion_tokens":10,"prompt_tokens_details":details});
    let used = recorded(Provider::OpenAi, Api::Chat, wrong);
    assert_eq!((used.cached, used.cache_write), (700, 300));
    // Anthropic sends the input with the start of the reply, and the output at its end.
    let source = concat!(
        "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":100,\"cache_creation_input_tokens\":200,\"cache_read_input_tokens\":700,\"output_tokens\":1}}}\n\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"ok\"}}\n\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":10}}\n\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );
    let mut decoder = Decoder::new(Api::Anthropic);
    let text = decoder.feed(source.as_bytes()).unwrap().concat();
    let usage = decoder.into_turn(text).usage;
    let used = usage.recorded().unwrap();
    assert_eq!(
        (used.input, used.cached, used.cache_write),
        (1000, 700, 200)
    );
    assert_eq!(
        usage.summary().as_deref(),
        Some("输入 1000 tokens（缓存 70%） · 输出 10 tokens")
    );
}

#[test]
fn cached_tokens_are_found_where_kimi_and_deepseek_count_them() {
    for usage in [
        json!({"prompt_tokens":1000,"completion_tokens":10,"cached_tokens":700}),
        json!({"prompt_tokens":1000,"completion_tokens":10,"cached_tokens":700,"prompt_tokens_details":{"cached_tokens":0}}),
        json!({"prompt_tokens":1000,"completion_tokens":10,"prompt_cache_hit_tokens":700,"prompt_cache_miss_tokens":300}),
    ] {
        let used = recorded(Provider::Moonshot, Api::Chat, usage.clone());
        assert_eq!((used.input, used.cached), (1000, 700), "{usage}");
    }
}

#[test]
fn what_openrouter_charged_is_kept_with_the_call() {
    let usage = |more: Value| {
        let mut usage = json!({"prompt_tokens":1000,"completion_tokens":10,"input_tokens":1000,"output_tokens":10,"cost":0.0123456789});
        for (key, value) in more.as_object().unwrap() {
            usage[key.as_str()] = value.clone();
        }
        usage
    };
    for api in [Api::Chat, Api::Responses, Api::Anthropic] {
        let used = recorded(Provider::OpenRouter, api, usage(json!({})));
        assert_eq!(used.charged, Some(12_345_679), "{api:?}");
    }
    // With the user's own key OpenRouter takes a fee, and the provider bills the rest.
    let upstream = json!({"cost":0.001,"cost_details":{"upstream_inference_cost":0.02}});
    for (own, charged) in [(true, 21_000_000), (false, 1_000_000)] {
        let mut more = upstream.clone();
        more["is_byok"] = json!(own);
        let used = recorded(Provider::OpenRouter, Api::Chat, usage(more));
        assert_eq!(used.charged, Some(charged), "{own}");
    }
    // A charge that is none is unknown, not nothing.
    for cost in [json!(null), json!(-0.5)] {
        let used = recorded(Provider::OpenRouter, Api::Chat, usage(json!({"cost":cost})));
        assert_eq!(used.charged, None, "{cost}");
    }
    // Another service may count in credits or its own currency.
    let used = recorded(Provider::OpenAi, Api::Chat, usage(json!({})));
    assert_eq!(used.charged, None);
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
