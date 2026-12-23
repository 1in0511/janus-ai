use super::*;

#[test]
fn native_model_discovery_uses_vendor_headers_pagination_and_model_filters() {
    for api in [Api::Anthropic, Api::Gemini, Api::Ollama] {
        let responses = match api {
            Api::Anthropic => vec![
                r#"{"data":[{"id":"claude-b","max_input_tokens":1000000,"max_tokens":128000}],"has_more":true,"last_id":"cursor-1"}"#,
                r#"{"data":[{"id":"claude-a"}],"has_more":false}"#,
            ],
            Api::Gemini => vec![
                r#"{"models":[{"name":"models/gemini-b","inputTokenLimit":1048576,"outputTokenLimit":65536,"supportedGenerationMethods":["generateContent"]},{"name":"models/embedding","supportedGenerationMethods":["embedContent"]},{"name":"models/unknown"}],"nextPageToken":"page-2"}"#,
                r#"{"models":[{"name":"models/gemini-a","supportedGenerationMethods":["generateContent"]}]}"#,
            ],
            _ => vec![r#"{"models":[{"name":"local:b"},{"model":"local:a"},{"name":"local:b"}]}"#],
        };
        let (mut settings, server) = scripted_service(
            responses
                .into_iter()
                .map(|s| ("200 OK", "application/json", s))
                .collect(),
        );
        set_protocol(&mut settings, api);
        settings.base_url = settings.base_url.trim_end_matches("/v1").to_owned();
        let names = run_request(crate::inference::fetch_models(&settings))
            .unwrap()
            .0;
        let expected = match api {
            Api::Anthropic => ["claude-a", "claude-b"],
            Api::Gemini => ["gemini-a", "gemini-b"],
            _ => ["local:a", "local:b"],
        };
        assert_eq!(names.models, expected);
        if api == Api::Anthropic {
            assert_eq!(names.contexts["claude-b"].window, 1_000_000);
            assert_eq!(names.contexts["claude-b"].output, Some(128_000));
        }
        if api == Api::Gemini {
            assert_eq!(names.contexts["gemini-b"].window, 1048576);
            assert_eq!(names.contexts["gemini-b"].output, Some(65536));
            assert_eq!(
                names.contexts["gemini-b"].source,
                crate::domain::model::ContextSource::Service
            );
        }
        let requests = server.join().unwrap();
        match api {
            Api::Anthropic => {
                assert!(requests[0].starts_with("GET /v1/models?limit=100 HTTP/1.1"));
                assert!(
                    requests[1].starts_with("GET /v1/models?limit=100&after_id=cursor-1 HTTP/1.1")
                );
                assert!(
                    requests
                        .iter()
                        .all(|r| r.to_lowercase().contains("x-api-key: test-credential"))
                );
            }
            Api::Gemini => {
                assert!(requests[0].starts_with("GET /v1beta/models?pageSize=1000 HTTP/1.1"));
                assert!(
                    requests[1]
                        .starts_with("GET /v1beta/models?pageSize=1000&pageToken=page-2 HTTP/1.1")
                );
                assert!(
                    requests
                        .iter()
                        .all(|r| r.to_lowercase().contains("x-goog-api-key: test-credential"))
                );
            }
            _ => assert!(requests[0].starts_with("GET /api/tags HTTP/1.1")),
        }
    }
}

#[test]
fn a_catalog_fallback_is_not_reported_as_a_successful_connectivity_test() {
    for provider in [Provider::Zai, Provider::MiniMax] {
        let (mut settings, server) = scripted_service(vec![
            ("404 Not Found", "application/json", "{}"),
            ("404 Not Found", "application/json", "{}"),
            (
                "401 Unauthorized",
                "application/json",
                r#"{"error":{"message":"bad test-credential"}}"#,
            ),
        ]);
        settings.provider = provider;
        let models = run_request(crate::inference::fetch_models(&settings))
            .unwrap()
            .0;
        assert!(!models.models.is_empty());
        let error = run_request(crate::inference::test_connection(&settings)).unwrap_err();
        assert!(error.contains("HTTP 401"));
        assert!(!error.contains("test-credential"));
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 3);
        let probe = body(&requests[2]);
        assert_eq!(probe["stream"], false);
        assert_eq!(probe["max_tokens"], 32);
        assert!(probe.get("tools").is_none());
    }
}

#[test]
fn a_server_with_no_models_yet_says_how_to_get_one() {
    let empty = r#"{"models":[]}"#;
    let (mut settings, server) = service("200 OK", empty, 1);
    settings.provider = Provider::Ollama;
    settings.protocol = crate::domain::settings::ApiProtocol::Ollama;
    let error = run_request(crate::inference::test_connection(&settings)).unwrap_err();
    assert!(error.contains("ollama pull"), "{error}");
    server.join().unwrap();
    // One named by hand is what it chats with.
    let (mut settings, server) = service("200 OK", empty, 1);
    settings.provider = Provider::Ollama;
    settings.protocol = crate::domain::settings::ApiProtocol::Ollama;
    settings.custom_models = "qwen3".into();
    run_request(crate::inference::test_connection(&settings)).unwrap();
    server.join().unwrap();
}

#[test]
fn failed_authentication_does_not_return_a_fallback_catalog() {
    let (mut settings, server) = service("403 Forbidden", "{}", 1);
    settings.provider = Provider::Zai;
    assert!(
        run_request(crate::inference::fetch_models(&settings))
            .unwrap_err()
            .contains("403")
    );
    server.join().unwrap();
}

#[test]
fn catalog_connection_tests_require_a_real_authenticated_model_response() {
    for (probe, success) in [
        (
            r#"{"content":[{"type":"text","text":"Hi"}],"stop_reason":"end_turn"}"#,
            true,
        ),
        ("{}", false),
    ] {
        let (mut settings, server) = scripted_service(vec![
            ("404 Not Found", "application/json", "{}"),
            ("200 OK", "application/json", probe),
        ]);
        settings.provider = Provider::MiniMax;
        let result = run_request(crate::inference::test_connection(&settings));
        assert_eq!(result.is_ok(), success, "{result:?}");
        let requests = server.join().unwrap();
        assert_eq!(body(&requests[1])["model"], "MiniMax-M3.1-Flash");
    }
}

#[test]
fn a_key_from_the_providers_other_region_is_tried_there_from_the_usual_address_only() {
    use crate::inference::models::TEST_REGIONS;
    let refused = r#"{"error":{"message":"Invalid Authentication"}}"#;
    let listed = r#"{"data":[{"id":"kimi-k2"}]}"#;
    let regions = |usual: &str, other: &str| {
        TEST_REGIONS.with(|regions| {
            *regions.borrow_mut() = Some((usual.to_owned(), other.to_owned()));
        });
    };
    // The usual address refuses the key; the other region takes it, for the model list
    // and for the connection test.
    let (mut settings, usual) = service("401 Unauthorized", refused, 2);
    let (other, there) = service("200 OK", listed, 2);
    settings.provider = Provider::Moonshot;
    regions(&settings.base_url, &other.base_url);
    let (discovery, moved) = run_request(crate::inference::fetch_models(&settings)).unwrap();
    assert_eq!(discovery.models, ["kimi-k2"]);
    assert_eq!(moved.as_deref(), Some(other.base_url.as_str()));
    let moved = run_request(crate::inference::test_connection(&settings)).unwrap();
    assert_eq!(moved.as_deref(), Some(other.base_url.as_str()));
    assert!(
        usual
            .join()
            .unwrap()
            .iter()
            .all(|request| request.starts_with("GET /v1/models"))
    );
    let there = there.join().unwrap();
    assert!(
        there
            .iter()
            .all(|request| request.contains("test-credential"))
    );
    // Refused in both regions, the error is the usual address's.
    let (mut settings, usual) = service("401 Unauthorized", refused, 1);
    let (other, there) = service("403 Forbidden", "{}", 1);
    settings.provider = Provider::Moonshot;
    regions(&settings.base_url, &other.base_url);
    let error = run_request(crate::inference::fetch_models(&settings)).unwrap_err();
    assert!(error.contains("401") && !error.contains("403"), "{error}");
    usual.join().unwrap();
    there.join().unwrap();
    // An address of the user's own, such as a gateway, is never left for another.
    let (mut settings, usual) = service("401 Unauthorized", refused, 1);
    let elsewhere = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    elsewhere.set_nonblocking(true).unwrap();
    settings.provider = Provider::Moonshot;
    regions(
        "https://api.moonshot.ai/v1",
        &format!("http://{}/v1", elsewhere.local_addr().unwrap()),
    );
    assert!(
        run_request(crate::inference::fetch_models(&settings))
            .unwrap_err()
            .contains("401")
    );
    usual.join().unwrap();
    assert_eq!(
        elsewhere.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    TEST_REGIONS.with(|regions| regions.borrow_mut().take());
    // The presets: only providers whose regions keep keys apart, each with another https
    // address.
    for provider in Provider::ALL {
        if let Some(other) = provider.other_region() {
            assert!(other.starts_with("https://") && other != provider.base_url());
        }
    }
    assert_eq!(
        Provider::Moonshot.other_region(),
        Some("https://api.moonshot.cn/v1")
    );
    assert_eq!(
        Provider::Zhipu.other_region(),
        Some(Provider::Zai.base_url())
    );
    assert_eq!(
        Provider::Zai.other_region(),
        Some(Provider::Zhipu.base_url())
    );
    assert_eq!(Provider::DeepSeek.other_region(), None);
}

#[test]
fn a_pasted_endpoint_is_read_as_its_base_and_a_bare_server_is_tried_with_v1() {
    use crate::inference::transport::base_address;
    for (pasted, base) in [
        (
            "https://api.deepseek.com/v1/chat/completions",
            "https://api.deepseek.com/v1",
        ),
        (
            "https://api.example.com/v1/messages/",
            "https://api.example.com/v1",
        ),
        (
            "https://api.example.com/v1/responses",
            "https://api.example.com/v1",
        ),
        (
            " https://api.example.com/v1/models ",
            "https://api.example.com/v1",
        ),
        ("https://api.example.com/v1/", "https://api.example.com/v1"),
        (
            "https://api.example.com/openai/v1",
            "https://api.example.com/openai/v1",
        ),
    ] {
        assert_eq!(base_address(pasted), base, "{pasted}");
    }
    // A full endpoint pasted as the address still reaches the list of models.
    let (mut settings, server) = service("200 OK", r#"{"data":[{"id":"pasted"}]}"#, 1);
    settings.connection.protocol = crate::domain::settings::ApiProtocol::ChatCompletions;
    settings.base_url = format!("{}/chat/completions", settings.base_url);
    let (discovery, moved) = run_request(crate::inference::fetch_models(&settings)).unwrap();
    assert_eq!(
        (discovery.models.as_slice(), moved),
        (["pasted".to_owned()].as_slice(), None)
    );
    assert!(server.join().unwrap()[0].starts_with("GET /v1/models "));
    // A server named alone is tried at /v1 when a connection test finds no models at its
    // own address; loading the models, which runs while the address is typed, is not.
    let not_found = r#"{"error":{"message":"Not Found"}}"#;
    let (mut settings, server) = scripted_service(vec![
        ("404 Not Found", "application/json", not_found),
        ("404 Not Found", "application/json", not_found),
        (
            "200 OK",
            "application/json",
            r#"{"data":[{"id":"versioned"}]}"#,
        ),
    ]);
    settings.connection.protocol = crate::domain::settings::ApiProtocol::ChatCompletions;
    let server_address = settings.base_url.trim_end_matches("/v1").to_owned();
    settings.base_url = format!("{server_address}/");
    assert!(run_request(crate::inference::fetch_models(&settings)).is_err());
    let moved = run_request(crate::inference::test_connection(&settings)).unwrap();
    assert_eq!(moved, Some(format!("{server_address}/v1")));
    let requests = server.join().unwrap();
    let lines: Vec<&str> = requests
        .iter()
        .map(|request| request.lines().next().unwrap())
        .collect();
    assert_eq!(
        lines,
        [
            "GET /models HTTP/1.1",
            "GET /models HTTP/1.1",
            "GET /v1/models HTTP/1.1"
        ]
    );
    // An address with a path of its own, or a Gemini or Ollama one, is not changed.
    let (mut settings, server) = service("404 Not Found", "{}", 1);
    settings.connection.protocol = crate::domain::settings::ApiProtocol::ChatCompletions;
    settings.base_url = format!("{}/openai", settings.base_url.trim_end_matches("/v1"));
    assert!(run_request(crate::inference::fetch_models(&settings)).is_err());
    server.join().unwrap();
    let (mut settings, server) = service("404 Not Found", "{}", 1);
    settings.connection.protocol = crate::domain::settings::ApiProtocol::Ollama;
    settings.base_url = settings.base_url.trim_end_matches("/v1").to_owned();
    assert!(run_request(crate::inference::fetch_models(&settings)).is_err());
    server.join().unwrap();
}

#[test]
fn a_key_refused_at_a_regional_providers_address_points_to_its_other_region() {
    use crate::inference::errors::other_region_hint;
    let hint = |url: &str| other_region_hint(&reqwest::Url::parse(url).unwrap());
    let moonshot = hint("https://api.moonshot.ai/v1/chat/completions").unwrap();
    assert!(
        moonshot.contains("https://api.moonshot.cn/v1"),
        "{moonshot}"
    );
    let back = hint("https://api.moonshot.cn/v1/models").unwrap();
    assert!(back.contains("https://api.moonshot.ai/v1"), "{back}");
    let minimax = hint("https://api.minimax.io/anthropic/v1/messages").unwrap();
    assert!(
        minimax.contains("https://api.minimaxi.com/anthropic/v1"),
        "{minimax}"
    );
    let glm = hint("https://api.z.ai/api/paas/v4/chat/completions").unwrap();
    assert!(
        glm.contains("https://open.bigmodel.cn/api/paas/v4"),
        "{glm}"
    );
    let doubao = hint("https://ark.ap-southeast.bytepluses.com/api/v3/models").unwrap();
    assert!(
        doubao.contains("https://ark.cn-beijing.volces.com/api/v3"),
        "{doubao}"
    );
    for elsewhere in [
        "https://api.deepseek.com/v1/chat/completions",
        "https://api.moonshot.ai/v10/models",
        "https://gateway.example.com/v1/chat/completions",
    ] {
        assert_eq!(hint(elsewhere), None, "{elsewhere}");
    }
}

#[test]
fn ollama_models_are_described_by_what_ollama_shows_of_them() {
    let tags = r#"{"models":[{"name":"qwen3:8b"},{"name":"nomic-embed-text:latest"},{"name":"llama2:7b"},{"name":"gemma3:4b"},{"name":"old:1b"},{"name":"helper:20b"}]}"#;
    // Asked in the order the names sort in.
    let gemma = r#"{"capabilities":["completion","vision"],"model_info":{"general.architecture":"gemma3","gemma3.context_length":131072}}"#;
    let llama = r#"{"capabilities":["completion"],"model_info":{"general.architecture":"llama","llama.context_length":4096}}"#;
    let embed = r#"{"capabilities":["embedding"],"model_info":{"general.architecture":"nomic-bert","nomic-bert.context_length":2048}}"#;
    let old = r#"{"modelfile":"FROM old"}"#;
    let qwen = r#"{"capabilities":["completion","tools","thinking"],"model_info":{"general.architecture":"qwen3","qwen3.context_length":40960}}"#;
    // gpt-oss under a name of its own.
    let helper = r#"{"capabilities":["completion","tools","thinking"],"model_info":{"general.architecture":"gptoss","gptoss.context_length":131072}}"#;
    let (mut settings, server) = scripted_service(
        [tags, gemma, helper, llama, embed, old, qwen]
            .into_iter()
            .map(|s| ("200 OK", "application/json", s))
            .collect(),
    );
    set_protocol(&mut settings, Api::Ollama);
    settings.base_url = settings.base_url.trim_end_matches("/v1").to_owned();
    let found = run_request(crate::inference::fetch_models(&settings))
        .unwrap()
        .0;
    // The embedding model is gone, and the one that calls tools comes first.
    assert_eq!(
        found.models,
        ["helper:20b", "qwen3:8b", "gemma3:4b", "llama2:7b", "old:1b"]
    );
    let context = |name: &str| found.contexts.get(name).cloned();
    // Never more than the fallback window, nor more than the model was trained on.
    assert_eq!(context("qwen3:8b").unwrap().window, 32_768);
    assert_eq!(context("llama2:7b").unwrap().window, 4096);
    assert_eq!(context("gemma3:4b").unwrap().images, Some(true));
    assert_eq!(context("qwen3:8b").unwrap().images, Some(false));
    assert!(context("old:1b").is_none());
    // Ollama refuses tools for a model it does not know to call them.
    assert_eq!(context("qwen3:8b").unwrap().tools, Some(true));
    assert_eq!(context("llama2:7b").unwrap().tools, Some(false));
    // Told to think only where Ollama says the model does, and as that model is told.
    use crate::domain::settings::{ReasoningEffort::*, ReasoningKind::*};
    let thinking = |name: &str| {
        found
            .reasoning
            .get(name)
            .map(|profile| (profile.kind, profile.levels.clone()))
    };
    assert_eq!(thinking("qwen3:8b"), Some((OllamaToggle, vec![Off, On])));
    assert_eq!(
        thinking("helper:20b"),
        Some((OllamaLevel, vec![Low, Medium, High]))
    );
    assert_eq!(thinking("llama2:7b"), Some((OllamaToggle, vec![])));
    assert_eq!(thinking("old:1b"), None);
    assert_eq!(thinking("nomic-embed-text:latest"), None);
    let requests = server.join().unwrap();
    assert!(requests[0].starts_with("GET /api/tags HTTP/1.1"));
    assert!(requests[1].starts_with("POST /api/show HTTP/1.1"));
    assert!(
        requests[1].ends_with(r#"{"model":"gemma3:4b"}"#),
        "{}",
        requests[1]
    );
    assert!(
        requests[6].ends_with(r#"{"model":"qwen3:8b"}"#),
        "{}",
        requests[6]
    );
}

#[test]
fn llama_cpp_gives_the_context_it_was_started_with() {
    let listed = r#"{"object":"list","data":[{"id":"Qwen3-8B-Q4_K_M.gguf","object":"model","owned_by":"llamacpp","meta":{"n_ctx_train":40960}}]}"#;
    let props = r#"{"default_generation_settings":{"id":0,"n_ctx":8192,"params":{}},"total_slots":1,"model_path":"Qwen3-8B-Q4_K_M.gguf","chat_template":"...","modalities":{"vision":true},"build_info":"b6000-abc"}"#;
    let (mut settings, server) = scripted_service(vec![
        ("200 OK", "application/json", listed),
        ("200 OK", "application/json", props),
    ]);
    set_protocol(&mut settings, Api::Chat);
    let found = run_request(crate::inference::fetch_models(&settings))
        .unwrap()
        .0;
    assert_eq!(found.models, ["Qwen3-8B-Q4_K_M.gguf"]);
    // Known as llama.cpp, so a first start may offer it.
    assert_eq!(found.owner.as_deref(), Some("llamacpp"));
    let context = &found.contexts["Qwen3-8B-Q4_K_M.gguf"];
    assert_eq!((context.window, context.images), (8192, Some(true)));
    let requests = server.join().unwrap();
    assert!(
        requests[1].starts_with("GET /props HTTP/1.1"),
        "{}",
        requests[1]
    );

    // A router serving several models is left as it is.
    let listed = r#"{"object":"list","data":[{"id":"a.gguf","owned_by":"llamacpp"},{"id":"b.gguf","owned_by":"llamacpp"}]}"#;
    let (mut settings, server) = scripted_service(vec![("200 OK", "application/json", listed)]);
    set_protocol(&mut settings, Api::Chat);
    let found = run_request(crate::inference::fetch_models(&settings))
        .unwrap()
        .0;
    assert!(found.contexts.is_empty());
    assert_eq!(server.join().unwrap().len(), 1);
}

#[test]
fn vllm_and_sglang_are_known_by_the_owner_their_model_lists_name() {
    for (owner, listed) in [
        (
            Some("vllm"),
            r#"{"object":"list","data":[{"id":"Qwen/Qwen3-8B","object":"model","owned_by":"vllm","root":"Qwen/Qwen3-8B","max_model_len":32768}]}"#,
        ),
        (
            Some("sglang"),
            r#"{"object":"list","data":[{"id":"Qwen/Qwen3-8B","object":"model","owned_by":"sglang","root":"Qwen/Qwen3-8B","max_model_len":32768}]}"#,
        ),
        // A gateway in front of several servers is none of them.
        (
            None,
            r#"{"object":"list","data":[{"id":"a","owned_by":"vllm"},{"id":"b","owned_by":"sglang"}]}"#,
        ),
        (
            None,
            r#"{"object":"list","data":[{"id":"a","owned_by":"vllm"},{"id":"b"}]}"#,
        ),
    ] {
        // On this computer, so LM Studio's own lists are asked for too.
        let (mut settings, server) = scripted_service(vec![
            ("200 OK", "application/json", listed),
            ("404 Not Found", "application/json", "{}"),
            ("404 Not Found", "application/json", "{}"),
        ]);
        set_protocol(&mut settings, Api::Chat);
        let found = run_request(crate::inference::fetch_models(&settings))
            .unwrap()
            .0;
        assert_eq!(found.owner.as_deref(), owner, "{listed}");
        if owner.is_some() {
            assert_eq!(found.contexts["Qwen/Qwen3-8B"].window, 32768);
        }
        server.join().unwrap();
    }
}

#[test]
fn lm_studio_models_are_described_by_its_own_api() {
    // LM Studio 0.4: the context a loaded model runs with is named.
    let listed = r#"{"data":[{"id":"google/gemma-4-26b-a4b"},{"id":"deepseek/deepseek-r1"},{"id":"text-embedding-nomic-embed-text-v1.5"},{"id":"other"},{"id":"openai/gpt-oss-20b"},{"id":"qwen/qwen4-35b-a3b"},{"id":"meta/llama-3.1-8b"}]}"#;
    let described = r#"{"models":[
        {"type":"llm","key":"google/gemma-4-26b-a4b","loaded_instances":[{"id":"google/gemma-4-26b-a4b","config":{"context_length":4096}}],"max_context_length":262144,"capabilities":{"vision":true,"trained_for_tool_use":true,"reasoning":{"allowed_options":["off","on"],"default":"on"}}},
        {"type":"llm","key":"deepseek/deepseek-r1","loaded_instances":[],"max_context_length":131072,"capabilities":{"vision":false,"trained_for_tool_use":true,"reasoning":{"allowed_options":["on"],"default":"on"}}},
        {"type":"llm","key":"openai/gpt-oss-20b","loaded_instances":[],"max_context_length":131072,"capabilities":{"vision":false,"trained_for_tool_use":true,"reasoning":{"allowed_options":["low","medium","high"],"default":"medium"}}},
        {"type":"llm","key":"qwen/qwen4-35b-a3b","loaded_instances":[],"max_context_length":262144,"capabilities":{"vision":false,"trained_for_tool_use":true,"reasoning":{"allowed_options":["off","low","high","xhigh","on"],"default":"high"}}},
        {"type":"llm","key":"meta/llama-3.1-8b","loaded_instances":[],"max_context_length":131072,"capabilities":{"vision":false,"trained_for_tool_use":true}},
        {"type":"embedding","key":"text-embedding-nomic-embed-text-v1.5","loaded_instances":[],"max_context_length":2048}
    ]}"#;
    let (mut settings, server) = scripted_service(vec![
        ("200 OK", "application/json", listed),
        ("200 OK", "application/json", described),
    ]);
    set_protocol(&mut settings, Api::Chat);
    let found = run_request(crate::inference::fetch_models(&settings))
        .unwrap()
        .0;
    assert_eq!(
        found.models,
        [
            "deepseek/deepseek-r1",
            "google/gemma-4-26b-a4b",
            "meta/llama-3.1-8b",
            "openai/gpt-oss-20b",
            "qwen/qwen4-35b-a3b",
            "other"
        ]
    );
    let gemma = &found.contexts["google/gemma-4-26b-a4b"];
    assert_eq!((gemma.window, gemma.images), (4096, Some(true)));
    let r1 = &found.contexts["deepseek/deepseek-r1"];
    assert_eq!((r1.window, r1.images), (32_768, Some(false)));
    assert!(!found.contexts.contains_key("other"));
    // From 0.4.8 each model's reasoning options are named, as `reasoning_effort` takes them.
    use crate::domain::settings::{ReasoningEffort::*, ReasoningKind::EffortOnly};
    let levels = |name: &str| {
        found.reasoning.get(name).map(|profile| {
            assert_eq!(profile.kind, EffortOnly);
            profile.levels.clone()
        })
    };
    assert_eq!(levels("google/gemma-4-26b-a4b"), Some(vec![Off, On]));
    assert_eq!(levels("openai/gpt-oss-20b"), Some(vec![Low, Medium, High]));
    assert_eq!(
        levels("qwen/qwen4-35b-a3b"),
        Some(vec![Off, Low, High, Xhigh])
    );
    let default = |name: &str| found.reasoning[name].default;
    assert_eq!(default("openai/gpt-oss-20b"), Some(Medium));
    assert_eq!(default("qwen/qwen4-35b-a3b"), Some(High));
    assert_eq!(default("google/gemma-4-26b-a4b"), None);
    // R1 always thinks, and a model without options does not think.
    assert_eq!(levels("deepseek/deepseek-r1"), Some(vec![]));
    assert_eq!(levels("meta/llama-3.1-8b"), Some(vec![]));
    assert_eq!(levels("other"), None);
    let requests = server.join().unwrap();
    assert!(
        requests[1].starts_with("GET /api/v1/models HTTP/1.1"),
        "{}",
        requests[1]
    );

    // LM Studio 0.3: version 1 is not there; version 0 says the kind of each model.
    let listed = r#"{"data":[{"id":"qwen2-vl-7b-instruct"},{"id":"meta-llama-3.1-8b-instruct"},{"id":"text-embedding-nomic-embed-text-v1.5"}]}"#;
    let described = r#"{"object":"list","data":[
        {"id":"qwen2-vl-7b-instruct","type":"vlm","state":"not-loaded","max_context_length":32768},
        {"id":"meta-llama-3.1-8b-instruct","type":"llm","state":"loaded","max_context_length":131072},
        {"id":"text-embedding-nomic-embed-text-v1.5","type":"embeddings","state":"not-loaded","max_context_length":2048}
    ]}"#;
    let (mut settings, server) = scripted_service(vec![
        ("200 OK", "application/json", listed),
        (
            "404 Not Found",
            "application/json",
            r#"{"error":"Unexpected endpoint or method."}"#,
        ),
        ("200 OK", "application/json", described),
    ]);
    set_protocol(&mut settings, Api::Chat);
    let found = run_request(crate::inference::fetch_models(&settings))
        .unwrap()
        .0;
    assert_eq!(
        found.models,
        ["meta-llama-3.1-8b-instruct", "qwen2-vl-7b-instruct"]
    );
    assert_eq!(found.contexts["qwen2-vl-7b-instruct"].images, Some(true));
    assert_eq!(found.contexts["meta-llama-3.1-8b-instruct"].window, 32_768);
    assert_eq!(
        found.contexts["meta-llama-3.1-8b-instruct"].images,
        Some(false)
    );
    // Version 0 names no reasoning options, so the names are judged as before.
    assert!(found.reasoning.is_empty());
    assert_eq!(found.owner, None);
    let requests = server.join().unwrap();
    assert!(
        requests[2].starts_with("GET /api/v0/models HTTP/1.1"),
        "{}",
        requests[2]
    );
}

#[test]
fn a_listed_model_starts_at_the_level_openrouter_names_for_it() {
    use crate::domain::settings::{ReasoningEffort::*, ReasoningProfile};
    let (mut settings, server) = service(
        "200 OK",
        r#"{"data":[
            {"id":"vendor/thinker","reasoning":{"mandatory":false,"default_effort":"medium","supported_efforts":["high","medium","low","none"]}},
            {"id":"vendor/on-request","reasoning":{"mandatory":false,"default_effort":"none","supported_efforts":["high","low","none"]}},
            {"id":"anthropic/claude-opus-4.8","reasoning":{"mandatory":false,"default_effort":"high","supported_efforts":["max","xhigh","high","medium","low"]}}
        ]}"#,
        1,
    );
    settings.provider = Provider::OpenRouter;
    let found = run_request(crate::inference::fetch_models(&settings))
        .unwrap()
        .0;
    server.join().unwrap();
    settings.reasoning_profiles = found.reasoning;
    for (model, level) in [
        ("vendor/thinker", Medium),
        ("vendor/on-request", Low),
        // What the vendor recommends for agent work goes before that.
        ("anthropic/claude-opus-4.8", Xhigh),
    ] {
        settings.model = model.into();
        let profile = ReasoningProfile::for_service(&settings).unwrap();
        assert_eq!(profile.selected(&settings), level, "{model}");
    }
}

#[test]
fn together_s_bare_list_and_ollama_at_the_address_for_openai_s_format_are_read() {
    // Together lists its models as a bare array.
    let (mut settings, server) = scripted_service(vec![(
        "200 OK",
        "application/json",
        r#"[{"id":"m-b","context_length":131072},{"id":"m-a"}]"#,
    )]);
    set_protocol(&mut settings, Api::Chat);
    let found = run_request(crate::inference::fetch_models(&settings))
        .unwrap()
        .0;
    assert_eq!(found.models, ["m-a", "m-b"]);
    assert!(server.join().unwrap()[0].starts_with("GET /v1/models HTTP/1.1"));
    // Ollama's own API sits beside `…:11434/v1`, the address tools for OpenAI's format
    // give it.
    let show = r#"{"capabilities":["completion","tools"],"model_info":{"general.architecture":"qwen3","qwen3.context_length":40960}}"#;
    let (mut settings, server) = scripted_service(vec![
        (
            "200 OK",
            "application/json",
            r#"{"models":[{"name":"local:a"}]}"#,
        ),
        ("200 OK", "application/json", show),
    ]);
    set_protocol(&mut settings, Api::Ollama);
    assert!(settings.base_url.ends_with("/v1"));
    let found = run_request(crate::inference::fetch_models(&settings))
        .unwrap()
        .0;
    assert_eq!(found.models, ["local:a"]);
    let requests = server.join().unwrap();
    assert!(requests[0].starts_with("GET /api/tags HTTP/1.1"));
    assert!(requests[1].starts_with("POST /api/show HTTP/1.1"));
}

#[test]
fn openrouter_lists_what_cache_writes_and_longer_prompts_cost() {
    use crate::inference::{models::native_context, native};
    let mut settings = support::codec_settings(Api::Chat);
    settings.connection.provider = Provider::OpenRouter;
    let service = native::model::ModelService::from(&settings.connection);
    let list = json!({"data":[
        {"id":"lab/fixture","context_length":1_000_000,"pricing":{
            "prompt":"0.0000025","completion":"0.000015","input_cache_read":"0.00000025","input_cache_write":"0.000003125",
            "overrides":[
                {"min_prompt_tokens":272_000,"prompt":"0.000005","completion":"0.0000225","input_cache_read":"0.0000005"},
                {"utc_start":1600,"utc_end":30,"prompt":"0.000001"}
            ]
        }},
        {"id":"openrouter/auto","context_length":2_000_000,"pricing":{"prompt":"-1","completion":"-1"}}
    ]});
    let models = native::discovery::response(&service, service.api(), list).unwrap();
    let price = |index: usize| native_context(&models["models"][index]).unwrap().price;
    let rates = |price: &crate::domain::model::Price| {
        [
            Some(price.input),
            Some(price.output),
            price.cache_read,
            price.cache_write,
        ]
        .map(|rate| (rate.unwrap() * 1e6).round() / 1e6)
    };
    let listed = price(0).unwrap();
    assert_eq!(rates(&listed), [2.5, 15., 0.25, 3.125]);
    // An entry names what is different; one for certain hours is no price of a length.
    assert_eq!(listed.steps.len(), 1);
    assert_eq!(listed.steps[0].over, 272_000);
    assert_eq!(rates(&listed.steps[0].price), [5., 22.5, 0.5, 3.125]);
    // What a router charges depends on the model it picks.
    assert_eq!(price(1), None);
}
