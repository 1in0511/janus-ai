use super::*;

#[test]
fn provider_presets_use_valid_official_urls_and_the_right_wire_protocol() {
    for provider in Provider::ALL {
        let settings = Settings {
            connection: crate::domain::settings::ModelService {
                provider,
                base_url: provider.base_url().into(),
                model: "fixture".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let url = endpoint(&settings.base_url, "models").unwrap();
        assert!(url.query().is_none() && url.username().is_empty());
        let api = support::wire_api(&settings);
        let expected = match provider {
            Provider::OpenAi | Provider::Xai => Api::Responses,
            Provider::Anthropic | Provider::MiniMax => Api::Anthropic,
            Provider::Gemini => Api::Gemini,
            Provider::Ollama => Api::Ollama,
            _ => Api::Chat,
        };
        assert_eq!(api, expected, "{provider:?}");
    }
}

#[test]
fn qwen_kimi_glm_deepseek_and_other_official_compatible_apis_keep_tools_and_reasoning() {
    for provider in [
        Provider::DeepSeek,
        Provider::Qwen,
        Provider::Moonshot,
        Provider::Zhipu,
        Provider::Zai,
        Provider::Doubao,
        Provider::Groq,
        Provider::Together,
        Provider::OpenRouter,
        Provider::SiliconFlow,
        Provider::Mistral,
        Provider::Tencent,
        Provider::Qianfan,
        Provider::StepFun,
        Provider::Fireworks,
        Provider::Nvidia,
        Provider::HuggingFace,
        Provider::ModelScope,
    ] {
        let first = json!({"choices":[{"message":{"content":"","reasoning_content":"Check the directory","tool_calls":[{"id":"listFix01","type":"function","function":{"name":"list_directory","arguments":"{\"path\":\".\"}"}}]},"finish_reason":"tool_calls"}]});
        let first = first.to_string();
        let (mut settings, server) = scripted_service(vec![
            ("200 OK", "application/json", &first),
            (
                "200 OK",
                "application/json",
                r#"{"choices":[{"message":{"content":"done"},"finish_reason":"stop"}]}"#,
            ),
        ]);
        settings.provider = provider;
        settings.model = "fixture".into();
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
        assert_eq!(answer, "done");
        let requests = server.join().unwrap();
        for request in &requests {
            assert!(request.starts_with("POST /v1/chat/completions HTTP/1.1"));
            assert!(
                request
                    .to_lowercase()
                    .contains("authorization: bearer test-credential")
            );
        }
        let followup = body(&requests[1]);
        assert!(followup["tools"][0]["function"]["parameters"].is_object());
        let history = followup["messages"].as_array().unwrap();
        assert_eq!(
            history[history.len() - 2]["reasoning_content"],
            "Check the directory"
        );
        assert_eq!(history.last().unwrap()["tool_call_id"], "listFix01");
        assert_eq!(
            followup.get("stream_options").is_none(),
            matches!(
                provider,
                Provider::Mistral | Provider::Groq | Provider::Together
            )
        );
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn provider_and_token_limits_are_saved_per_service() {
    let mut settings = Settings {
        connection: crate::domain::settings::ModelService {
            provider: Provider::Anthropic,
            max_output_tokens: Some(4096),
            ..Default::default()
        },
        ..Default::default()
    };
    let first = settings.id;
    settings.add_service();
    settings.provider = Provider::Gemini;
    let mut restored: Settings =
        serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
    assert_eq!(restored.provider, Provider::Gemini);
    assert!(restored.switch_service(first));
    assert_eq!(restored.provider, Provider::Anthropic);
    assert_eq!(restored.max_output_tokens, Some(4096));
}

#[test]
fn native_json_errors_are_reported_and_credentials_are_redacted() {
    for protocol in [Api::Anthropic, Api::Gemini, Api::Ollama] {
        let (mut settings, server) = service(
            "200 OK",
            r#"{"error":{"message":"invalid test-credential"}}"#,
            1,
        );
        set_protocol(&mut settings, protocol);
        settings.model = "fixture".into();
        let error = run_request(stream_chat(&settings, &messages(), |_| {}, |_| {})).unwrap_err();
        assert!(!error.contains("test-credential"));
        assert!(error.contains("invalid"));
        server.join().unwrap();
    }
}

#[test]
fn google_s_openai_compatible_address_for_gemini_speaks_chat_completions() {
    for (provider, base, expected) in [
        (
            Provider::Gemini,
            "https://generativelanguage.googleapis.com/v1beta",
            Api::Gemini,
        ),
        (
            Provider::Gemini,
            "https://generativelanguage.googleapis.com/v1beta/openai/",
            Api::Chat,
        ),
        (
            Provider::OpenAi,
            "https://generativelanguage.googleapis.com/v1beta/openai",
            Api::Chat,
        ),
        (
            Provider::OpenAi,
            "https://generativelanguage.googleapis.com/v1beta",
            Api::Gemini,
        ),
    ] {
        let settings = Settings {
            connection: crate::domain::settings::ModelService {
                provider,
                base_url: base.into(),
                model: "gemini-2.5-flash".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(support::wire_api(&settings), expected, "{base}");
    }
}

#[test]
fn custom_minimax_urls_keep_bearer_auth_while_claude_uses_api_key() {
    for (base, bearer) in [
        ("https://api.minimax.io/anthropic/v1", true),
        ("https://api.minimaxi.com/anthropic/v1", true),
        ("https://api.anthropic.com/v1", false),
        ("https://api.minimax.io.example/anthropic/v1", false),
    ] {
        let settings = Settings {
            connection: crate::domain::settings::ModelService {
                base_url: base.into(),
                api_key: "fixture".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let api = support::wire_api(&settings);
        assert_eq!(api, Api::Anthropic);
        let request = crate::inference::transport::authenticate(
            reqwest::Client::new().get(base),
            &{
                let codec = crate::inference::codec::Codec::new(&settings).unwrap();
                codec.auth()
            },
            &settings,
        )
        .unwrap()
        .build()
        .unwrap();
        assert_eq!(request.headers().get("authorization").is_some(), bearer);
        assert_eq!(request.headers().get("x-api-key").is_some(), !bearer);
    }
}

#[test]
fn incomplete_native_json_cannot_execute_prepared_tools() {
    for (protocol, response) in [
        (
            Api::Anthropic,
            json!({"content":[{"type":"tool_use","id":"toolu-1","name":"write_file","input":{"path":"native.txt","content":"bad"}}]}),
        ),
        (
            Api::Gemini,
            json!({"candidates":[{"content":{"parts":[{"functionCall":{"name":"write_file","args":{"path":"native.txt","content":"bad"}}}]}}]}),
        ),
        (
            Api::Ollama,
            json!({"message":{"tool_calls":[{"function":{"name":"write_file","arguments":{"path":"native.txt","content":"bad"}}}]},"done":false}),
        ),
    ] {
        let response = response.to_string();
        let (mut settings, server) = service("200 OK", &response, 1);
        set_protocol(&mut settings, protocol);
        settings.model = "fixture".into();
        let root = crate::workspace::fixture();
        let error = run_request(crate::agent::run(
            &settings,
            &messages(),
            &crate::workspace::Workspace::open(&root).unwrap(),
            |_| {},
            |_| {},
        ))
        .unwrap_err();
        assert!(error.contains("完成标记"));
        assert!(!root.join("native.txt").exists());
        server.join().unwrap();
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn a_conversation_cache_key_reaches_only_protocols_that_accept_it() {
    let source = |settings: &Settings| {
        let mut body = crate::inference::protocol::request_body(
            settings,
            &[Message::text(Role::User, "goal")],
        );
        body["_janus_cache_key"] = json!(crate::inference::cache_key(settings, 7));
        body
    };
    let encode = |settings: &Settings| {
        let mut codec = crate::inference::codec::Codec::new(settings).unwrap();
        codec.request(settings, &source(settings)).unwrap().body
    };
    let responses = support::codec_settings(Api::Responses);
    let key = crate::inference::cache_key(&responses, 7);
    assert_eq!(encode(&responses)["prompt_cache_key"], json!(key));
    // Stable for the conversation, different for another one.
    assert_eq!(key, crate::inference::cache_key(&responses, 7));
    assert_ne!(key, crate::inference::cache_key(&responses, 8));
    let mut openai_chat = support::codec_settings(Api::Chat);
    openai_chat.provider = Provider::OpenAi;
    openai_chat.base_url = Provider::OpenAi.base_url().into();
    assert!(encode(&openai_chat)["prompt_cache_key"].is_string());
    // An OpenAI-compatible gateway's Chat endpoint may reject unknown fields.
    let custom_chat = support::codec_settings(Api::Chat);
    let body = encode(&custom_chat);
    assert!(body.get("prompt_cache_key").is_none(), "{body}");
    assert!(!body.to_string().contains("_janus_cache_key"), "{body}");
}

#[test]
fn the_cache_key_travels_as_a_body_field_and_a_session_header() {
    // Observed on a Responses gateway: the prompt cache hit only with both.
    let (mut settings, server) = support::scripted_service(vec![(
        "200 OK",
        "application/json",
        r#"{"choices":[{"message":{"content":"ok"},"finish_reason":"stop"}]}"#,
    )]);
    support::set_protocol(&mut settings, Api::Responses);
    settings.model = "fixture".into();
    let key = crate::inference::cache_key(&settings, 3);
    let mut body =
        crate::inference::protocol::request_body(&settings, &[Message::text(Role::User, "hi")]);
    body["_janus_cache_key"] = json!(key);
    // Only the outbound request matters here, not how the fixture reply decodes.
    let _ = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(crate::inference::request_turn(
            &settings,
            || body.clone(),
            |_| {},
            |_| {},
        ));
    let request = server.join().unwrap().remove(0);
    let (head, payload) = request.split_once("\r\n\r\n").unwrap();
    assert!(
        head.to_ascii_lowercase()
            .contains(&format!("session-id: {key}")),
        "{head}"
    );
    let payload: Value = serde_json::from_str(payload).unwrap();
    assert_eq!(payload["prompt_cache_key"], json!(key));
}

#[test]
fn openai_at_another_address_is_a_gateway_with_the_old_custom_behaviour() {
    let encode = |base_url: &str| {
        let mut settings = support::codec_settings(Api::Native);
        settings.provider = Provider::OpenAi;
        settings.base_url = base_url.into();
        settings.model = "m".into();
        settings.max_output_tokens = Some(100);
        let mut codec = crate::inference::codec::Codec::new(&settings).unwrap();
        let source =
            crate::inference::protocol::request_body(&settings, &[Message::text(Role::User, "hi")]);
        (
            support::wire_api(&settings),
            codec.request(&settings, &source).unwrap().body,
        )
    };
    // OpenAI's own API speaks Responses.
    let (api, _) = encode(Provider::OpenAi.base_url());
    assert_eq!(api, Api::Responses);
    // A gateway is detected as Chat Completions and gets the long-standing token field.
    let (api, body) = encode("https://gateway.example/v1");
    assert_eq!(api, Api::Chat);
    assert_eq!(body["max_tokens"], 100);
    assert!(body.get("max_completion_tokens").is_none(), "{body}");
}

#[test]
fn openai_keeps_its_protocol_at_its_regional_addresses_and_azure_uses_it_for_models_that_need_it() {
    let api = |base_url: &str, model: &str| {
        let mut settings = support::codec_settings(Api::Native);
        settings.provider = Provider::OpenAi;
        settings.base_url = base_url.into();
        settings.model = model.into();
        support::wire_api(&settings)
    };
    for base_url in [
        "https://eu.api.openai.com/v1",
        "https://us.api.openai.com/v1/",
        "https://westeurope.privatelink.api.openai.com/v1",
    ] {
        assert_eq!(api(base_url, "gpt-4.1"), Api::Responses, "{base_url}");
    }
    // A name that only looks like OpenAI's is a gateway, which is asked in the format
    // every gateway knows, whatever the model.
    for base_url in [
        "https://api.openai.com.example/v1",
        "https://notapi.openai.com.example/v1",
        "https://gateway.example/v1",
    ] {
        assert_eq!(api(base_url, "gpt-5.4"), Api::Chat, "{base_url}");
    }
    for base_url in [
        "https://fixture.openai.azure.com/openai/v1",
        "https://fixture.services.ai.azure.com/openai/v1/",
        "https://fixture.cognitiveservices.azure.com/openai/v1",
    ] {
        for model in [
            "gpt-5.4",
            "gpt-5.4-mini",
            "gpt-5.5-2026-04-23",
            "GPT-5.6-sol",
            "gpt-6-luna",
            "gpt-6.1-terra",
            "gpt-5-pro",
            "gpt-5.2-pro",
            "o3-pro",
            "gpt-5.3-codex",
        ] {
            assert_eq!(api(base_url, model), Api::Responses, "{base_url} {model}");
        }
        for model in [
            "gpt-5",
            "gpt-5-mini",
            "gpt-5.1",
            "gpt-5.2",
            "gpt-4.1",
            "gpt-oss-120b",
            "o3-mini",
            "o3-production",
            "team-deployment",
        ] {
            assert_eq!(api(base_url, model), Api::Chat, "{base_url} {model}");
        }
    }
    // A protocol chosen in Settings stays.
    let mut settings = support::codec_settings(Api::Chat);
    settings.provider = Provider::OpenAi;
    settings.base_url = "https://fixture.openai.azure.com/openai/v1".into();
    settings.model = "gpt-5.4".into();
    assert_eq!(support::wire_api(&settings), Api::Chat);
}

#[test]
fn openai_and_xai_send_reasoning_back_encrypted_and_others_are_not_asked() {
    let tools = json!([{"type":"function","function":{"name":"read_file","description":"Read","parameters":{"type":"object","properties":{}}}}]);
    for (provider, asked) in [
        (Provider::OpenAi, true),
        (Provider::Xai, true),
        (Provider::DeepSeek, false),
    ] {
        let mut settings = support::codec_settings(Api::Responses);
        settings.provider = provider;
        settings.model = "fixture".into();
        let mut body =
            crate::inference::protocol::request_body(&settings, &[Message::text(Role::User, "hi")]);
        body["tools"] = tools.clone();
        let mut codec = crate::inference::codec::Codec::new(&settings).unwrap();
        codec.use_test_api(Api::Responses);
        let sent = codec.request(&settings, &body).unwrap().body;
        assert_eq!(
            sent["include"] == json!(["reasoning.encrypted_content"]),
            asked,
            "{provider:?}"
        );
    }
}
