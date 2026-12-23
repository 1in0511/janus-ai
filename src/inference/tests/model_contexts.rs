use super::*;
use crate::domain::{
    model::{ContextSource, ModelContext, ModelContexts},
    settings::{NetworkSettings, ProxyMode, ProxyScope},
};

#[test]
fn catalog_failure_preserves_model_names_and_previously_discovered_contexts() {
    let (mut settings, server) = service("200 OK", r#"{"data":[{"id":"cached-model"}]}"#, 1);
    settings.model_contexts.insert(
        "cached-model".into(),
        ModelContext::new(128000, None, ContextSource::ModelsDev).unwrap(),
    );
    settings.reasoning_profiles.insert(
        "cached-model".into(),
        crate::domain::settings::ReasoningProfile {
            kind: crate::domain::settings::ReasoningKind::OpenAi,
            levels: vec![crate::domain::settings::ReasoningEffort::Low],
            budget: None,
            controls: Default::default(),
            default: None,
        },
    );
    let (catalog, catalog_server) = service("503 Service Unavailable", "{}", 1);
    let (sender, receiver) = mpsc::channel();
    crate::agent::spawn_models_from(
        settings,
        3,
        Arc::new(move |event| {
            sender.send(event).unwrap();
        }),
        &catalog.base_url,
    );
    let mut names_received = false;
    loop {
        match receiver.recv_timeout(Duration::from_secs(5)) {
            Ok(Event::Models { result, .. }) => {
                assert_eq!(result.unwrap(), ["cached-model"]);
                names_received = true;
            }
            Ok(Event::ModelReasoning { profiles, .. }) => {
                assert_eq!(
                    profiles["cached-model"].levels,
                    [crate::domain::settings::ReasoningEffort::Low]
                );
            }
            Ok(Event::ModelContexts { contexts, .. }) => {
                assert!(names_received);
                assert_eq!(contexts["cached-model"].window, 128000);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            event => panic!("unexpected model-discovery event: {event:?}"),
        }
    }
    server.join().unwrap();
    catalog_server.join().unwrap();
}

#[test]
fn catalog_requests_use_the_catalog_proxy_route_without_model_authentication() {
    let (mut settings, proxy) = service(
        "200 OK",
        r#"{"openai":{"models":{"gpt-5.4":{"limit":{"context":400000,"input":272000},"reasoning":true,"reasoning_options":[{"type":"effort","values":["none","low","high","xhigh"]}]}}}}"#,
        1,
    );
    settings.network = NetworkSettings {
        mode: ProxyMode::Custom,
        scope: ProxyScope::Model,
        proxy_url: settings.base_url.trim_end_matches("/v1").into(),
        ..Default::default()
    };
    settings.base_url = "http://127.0.0.1:11434/v1".into();
    let (contexts, profiles, _) = run_request(async {
        Ok(crate::inference::enrich_models(
            &settings,
            &["gpt-5.4".into()],
            &ModelContexts::new(),
            "http://catalog.invalid/api.json",
        )
        .await)
    })
    .unwrap();
    assert_eq!(contexts["gpt-5.4"].window, 400000);
    assert_eq!(
        profiles["gpt-5.4"].levels,
        [
            crate::domain::settings::ReasoningEffort::Off,
            crate::domain::settings::ReasoningEffort::Low,
            crate::domain::settings::ReasoningEffort::High,
            crate::domain::settings::ReasoningEffort::Xhigh,
        ]
    );
    let requests = proxy.join().unwrap();
    assert!(requests[0].starts_with("GET http://catalog.invalid/api.json HTTP/1.1"));
    assert!(!requests[0].to_lowercase().contains("authorization:"));
    assert!(!requests[0].contains("test-credential"));
}

#[test]
fn service_capabilities_override_catalog_levels_after_background_enrichment() {
    let (settings, server) = service(
        "200 OK",
        r#"{"data":[{"id":"gpt-5.4","reasoning":{"supported_efforts":["low","high"]}}]}"#,
        1,
    );
    let (catalog, catalog_server) = service(
        "200 OK",
        r#"{"openai":{"models":{"gpt-5.4":{"limit":{"context":400000},"reasoning":true,"reasoning_options":[{"type":"effort","values":["none","low","medium","high","xhigh"]}]}}}}"#,
        1,
    );
    let (sender, receiver) = mpsc::channel();
    crate::agent::spawn_models_from(
        settings,
        7,
        Arc::new(move |event| {
            sender.send(event).unwrap();
        }),
        &catalog.base_url,
    );
    let mut updates = 0;
    while let Ok(event) = receiver.recv_timeout(Duration::from_secs(5)) {
        if let Event::ModelReasoning { profiles, .. } = event {
            assert_eq!(
                profiles["gpt-5.4"].levels,
                [
                    crate::domain::settings::ReasoningEffort::Low,
                    crate::domain::settings::ReasoningEffort::High,
                ]
            );
            updates += 1;
        }
    }
    assert_eq!(updates, 2);
    server.join().unwrap();
    catalog_server.join().unwrap();
}

#[test]
fn dated_aliases_fill_recent_cache_misses_while_native_limits_and_model_ids_stay_intact() {
    let (mut settings, server) = service(
        "200 OK",
        r#"{"data":[{"id":"deepseek-v4.1-flash-1017"},{"id":"gpt-5.4-high","context_length":64000,"architecture":{"input_modalities":["text","image"]},"pricing":{"prompt":"0.00000125","completion":"0.00001","input_cache_read":"0.000000125"}}]}"#,
        1,
    );
    settings.provider = crate::domain::settings::Provider::DeepSeek;
    settings.known_models = vec!["deepseek-v4.1-flash-1017".into(), "gpt-5.4-high".into()];
    settings.model_contexts_updated_at = crate::domain::now();
    let (catalog, catalog_server) = service(
        "200 OK",
        r#"{"alibaba-cn":{"models":{"deepseek-v4.1-flash":{"limit":{"context":1000000}}}},"openai":{"models":{"gpt-5.4":{"limit":{"context":1050000}}}}}"#,
        1,
    );
    let (sender, receiver) = mpsc::channel();
    crate::agent::spawn_models_from(
        settings,
        5,
        Arc::new(move |event| {
            sender.send(event).unwrap();
        }),
        &catalog.base_url,
    );
    let mut enriched = false;
    loop {
        match receiver.recv_timeout(Duration::from_secs(5)) {
            Ok(Event::Models { result, .. }) => {
                assert_eq!(
                    result.unwrap(),
                    ["deepseek-v4.1-flash-1017", "gpt-5.4-high"]
                );
            }
            Ok(Event::ModelReasoning { .. }) => {}
            Ok(Event::ModelContexts { contexts, .. }) => {
                assert_eq!(contexts["gpt-5.4-high"].window, 64000);
                assert_eq!(contexts["gpt-5.4-high"].source, ContextSource::Service);
                // A gateway's own per-token prices become prices per million tokens.
                let price = contexts["gpt-5.4-high"].price.as_ref().unwrap();
                assert!((price.input - 1.25).abs() < 1e-9 && (price.output - 10.).abs() < 1e-9);
                assert!((price.cache_read.unwrap() - 0.125).abs() < 1e-9);
                assert_eq!(contexts["gpt-5.4-high"].images, Some(true));
                if let Some(context) = contexts.get("deepseek-v4.1-flash-1017") {
                    assert_eq!(context.window, 1000000);
                    assert_eq!(context.source, ContextSource::ModelsDevAlias);
                    enriched = true;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            event => panic!("unexpected model-discovery event: {event:?}"),
        }
    }
    assert!(enriched);
    server.join().unwrap();
    catalog_server.join().unwrap();
}

#[test]
fn a_model_on_a_server_of_ones_own_gets_the_thinking_setting_its_name_calls_for_now() {
    use crate::domain::settings::{
        ReasoningEffort::{High, Low, Medium, Off, On},
        ReasoningKind, ReasoningProfile,
    };
    // vLLM on this computer, which tells nothing of how its models think.
    let (mut settings, server) = scripted_service(vec![
        (
            "200 OK",
            "application/json",
            r#"{"data":[{"id":"Qwen/Qwen3-8B"}]}"#,
        ),
        ("404 Not Found", "application/json", "{}"),
        ("404 Not Found", "application/json", "{}"),
    ]);
    settings.model = "Qwen/Qwen3-8B".into();
    // Saved from a listing before Janus knew how such a server takes the switch.
    settings.reasoning_profiles.insert(
        "Qwen/Qwen3-8B".into(),
        ReasoningProfile {
            kind: ReasoningKind::QwenBudget,
            levels: vec![Off, Low, Medium, High],
            budget: None,
            controls: Default::default(),
            default: None,
        },
    );
    let (catalog, catalog_server) = service("503 Service Unavailable", "{}", 1);
    let (sender, receiver) = mpsc::channel();
    crate::agent::spawn_models_from(
        settings,
        3,
        Arc::new(move |event| {
            sender.send(event).unwrap();
        }),
        &catalog.base_url,
    );
    let mut last = None;
    loop {
        match receiver.recv_timeout(Duration::from_secs(10)) {
            Ok(Event::ModelReasoning { profiles, .. }) => last = Some(profiles),
            Ok(_) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(error) => panic!("model discovery did not finish: {error}"),
        }
    }
    let profile = &last.unwrap()["Qwen/Qwen3-8B"];
    assert_eq!(profile.kind, ReasoningKind::QwenToggle);
    assert_eq!(profile.levels, [Off, On]);
    server.join().unwrap();
    catalog_server.join().unwrap();
}
