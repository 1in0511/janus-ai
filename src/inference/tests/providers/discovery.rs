use super::*;

#[test]
fn native_model_discovery_uses_vendor_headers_pagination_and_model_filters() {
    for api in [Api::Anthropic, Api::Gemini, Api::Ollama] {
        let responses = match api {
            Api::Anthropic => vec![
                r#"{"data":[{"id":"claude-b"}],"has_more":true,"last_id":"cursor-1"}"#,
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
