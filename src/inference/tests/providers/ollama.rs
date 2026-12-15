use super::*;

/// Run against a real local provider using a disposable workspace and synthetic inputs.
#[test]
#[ignore = "requires a running local Ollama with the selected tool-capable model"]
fn live_workspace_request() {
    let root = tempfile::tempdir().unwrap();
    let workspace = crate::workspace::Workspace::open(root.path()).unwrap();
    fs::write(root.path().join("sample.txt"), "alpha\nbeta\n").unwrap();
    let settings = Settings {
        connection: crate::domain::settings::ModelService {
            provider: Provider::Ollama,
            base_url: "http://127.0.0.1:11434".into(),
            model: std::env::var("JANUS_BENCH_MODEL").unwrap_or_else(|_| "qwen3:1.7b".into()),
            max_output_tokens: Some(
                std::env::var("JANUS_BENCH_OUTPUT")
                    .ok()
                    .map(|s| s.parse().unwrap())
                    .unwrap_or(512),
            ),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut input = messages();
    input[1].content = std::env::var("JANUS_BENCH_TASK")
        .unwrap_or_else(|_| "What is 17 + 25? Reply with just the number.".into());
    let mut answer = String::new();
    run_request(crate::agent::run(
        &settings,
        &input,
        &workspace,
        |s| answer.push_str(&s),
        |_| {},
    ))
    .unwrap();
    println!("BENCH_ANSWER {answer}");
    assert_eq!(
        fs::read_to_string(root.path().join("sample.txt")).unwrap(),
        "alpha\nbeta\n"
    );
    if let Ok(expected) = std::env::var("JANUS_BENCH_EXPECT") {
        assert!(answer.contains(&expected), "missing expected answer");
    }
}

#[test]
fn ollama_ndjson_preserves_object_arguments_and_tool_names_on_archive_replay() {
    let first = [
        json!({"message":{"role":"assistant","content":"","thinking":"检查工作区"},"done":false}),
        json!({"message":{"role":"assistant","content":"","tool_calls":[{"function":{"name":"write_file","arguments":{"path":"native.txt","content":"ok"}}}]},"done":false}),
        json!({"message":{"role":"assistant","content":""},"done":true,"done_reason":"stop","prompt_eval_count":15,"eval_count":20}),
    ].iter().map(|v| format!("{v}\n")).collect::<String>();
    let final_reply =
        r#"{"message":{"role":"assistant","content":"完成"},"done":true,"done_reason":"stop"}"#;
    let (mut settings, server) = scripted_service(vec![
        ("200 OK", "application/x-ndjson", &first),
        ("200 OK", "application/json", final_reply),
    ]);
    settings.provider = Provider::Ollama;
    settings.base_url = settings.base_url.trim_end_matches("/v1").to_owned();
    settings.model = "qwen-fixture".into();
    let root = crate::workspace::fixture();
    let mut answer = String::new();
    run_request(crate::inference::tests::support::archived_exchange(
        &settings,
        &messages(),
        &crate::workspace::Workspace::open(&root).unwrap(),
        |delta| answer.push_str(&delta),
        |_| {},
    ))
    .unwrap();
    assert_eq!(answer, "完成");
    assert!(!root.join("native.txt").exists());
    let requests = server.join().unwrap();
    assert!(
        requests
            .iter()
            .all(|request| request.starts_with("POST /api/chat HTTP/1.1"))
    );
    let followup = body(&requests[1]);
    let history = followup["messages"].as_array().unwrap();
    assert_eq!(history[history.len() - 2]["thinking"], "检查工作区");
    assert_eq!(
        history[history.len() - 2]["tool_calls"][0]["function"]["arguments"],
        json!({"path":"native.txt","content":"ok"})
    );
    assert_eq!(history.last().unwrap()["tool_name"], "write_file");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn ollama_byte_fragmentation_keeps_thinking_out_of_text_and_requires_done() {
    let mut decoder = Decoder::new(Api::Ollama);
    let source = "{\"message\":{\"thinking\":\"思考\",\"content\":\"\"},\"done\":false}\n{\"message\":{\"content\":\"回答\"},\"done\":true,\"prompt_eval_count\":12,\"eval_count\":5}";
    let mut text = String::new();
    for byte in source.bytes() {
        text.extend(decoder.feed(&[byte]).unwrap());
    }
    text.extend(decoder.feed(b"\n").unwrap());
    assert!(decoder.done);
    let turn = decoder.into_turn(text).validate().unwrap();
    assert_eq!(turn.text, "回答");
    assert_eq!(turn.thinking, "思考");
    assert_eq!(
        turn.usage.summary().as_deref(),
        Some("输入 12 tokens · 输出 5 tokens")
    );
}

#[test]
fn ollama_says_how_much_of_the_prompt_its_cache_held() {
    let mut decoder = Decoder::new(Api::Ollama);
    let source = "{\"message\":{\"content\":\"ok\"},\"done\":true,\"prompt_eval_count\":900,\"prompt_eval_cached_count\":850,\"eval_count\":5}\n";
    let text: String = decoder.feed(source.as_bytes()).unwrap().concat();
    let turn = decoder.into_turn(text).validate().unwrap();
    assert_eq!(turn.usage.input_tokens(), Some(900));
    assert_eq!(turn.usage.cached_tokens(), Some(850));
}
