use super::*;
use crate::domain::settings::{NetworkSettings, Provider, ProxyMode, ProxyScope};
use crate::inference::Api;

#[test]
fn configured_generation_timeout_stops_a_connected_stream_without_progress() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        read_request(&mut stream);
        write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n: heartbeat\n\n").unwrap();
        stream.flush().unwrap();
        thread::sleep(Duration::from_millis(1400));
    });
    let settings = Settings {
        connection: crate::domain::settings::ModelService {
            base_url: format!("http://{address}/v1"),
            model: "timeout-fixture".into(),
            ..Default::default()
        },
        requests: crate::domain::settings::RequestSettings {
            idle_seconds: 1,
            total_seconds: 5,
            ..Default::default()
        },
        ..Default::default()
    };
    let started = Instant::now();
    let error = run_request(stream_chat(&settings, &[], |_| {}, |_| {})).unwrap_err();
    assert!(error.contains("连续 1 秒"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(3));
    server.join().unwrap();
}

#[test]
fn explicit_proxy_routes_remote_model_requests_and_loopback_bypasses_it() {
    let (mut settings, server) = service("200 OK", r#"{"data":[{"id":"proxied"}]}"#, 1);
    let proxy = settings.base_url.trim_end_matches("/v1").to_owned();
    settings.base_url = "http://model.invalid/v1".into();
    settings.network = NetworkSettings {
        mode: ProxyMode::Custom,
        scope: ProxyScope::Model,
        proxy_url: proxy,
    };
    assert_eq!(
        run_request(crate::inference::fetch_models(&settings))
            .unwrap()
            .models,
        ["proxied"]
    );
    assert!(server.join().unwrap()[0].starts_with("GET http://model.invalid/v1/models HTTP/1.1"));
    let (mut settings, server) = service("200 OK", r#"{"data":[{"id":"local"}]}"#, 1);
    settings.network = NetworkSettings {
        mode: ProxyMode::Custom,
        scope: ProxyScope::Both,
        proxy_url: "http://127.0.0.1:9".into(),
    };
    assert_eq!(
        run_request(crate::inference::fetch_models(&settings))
            .unwrap()
            .models,
        ["local"]
    );
    assert!(server.join().unwrap()[0].starts_with("GET /v1/models"));
}

#[test]
fn explicit_protocol_is_honored_without_automatic_fallback() {
    let (mut settings, server) = service(
        "404 Not Found",
        r#"{"error":{"message":"unsupported endpoint"}}"#,
        1,
    );
    settings.model = "plain".into();
    set_protocol(&mut settings, Api::Responses);
    let error = run_request(stream_chat(&settings, &[], |_| {}, |_| {})).unwrap_err();
    assert!(error.contains("HTTP 404"), "{error}");
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].starts_with("POST /v1/responses"));
}

#[test]
fn provider_extension_falls_back_when_the_endpoint_is_unsupported() {
    let (mut settings, server) = scripted_service(vec![
        (
            "404 Not Found",
            "application/json",
            r#"{"error":{"message":"unsupported endpoint"}}"#,
        ),
        (
            "200 OK",
            "application/json",
            r#"{"choices":[{"message":{"content":"done"}}]}"#,
        ),
    ]);
    // A preset that speaks Responses, at an address that turns out not to.
    settings.provider = Provider::Xai;
    settings.model = "fallback-fixture".into();
    run_request(stream_chat(&settings, &[], |_| {}, |_| {})).unwrap();
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].starts_with("POST /v1/responses"));
    assert!(requests[1].starts_with("POST /v1/chat/completions"));
}

#[test]
fn global_preferences_reach_chat_and_agent_and_project_instructions_remain_workspace_scoped() {
    let root = crate::workspace::fixture();
    let workspace = crate::workspace::Workspace::open(&root).unwrap();
    workspace
        .write_instructions("Project fixture rule")
        .unwrap();
    for agent in [false, true] {
        let (mut settings, server) = service(
            "200 OK",
            if agent {
                r#"{"choices":[{"message":{"content":"{\"action\":\"answer\",\"answer\":\"done\"}"}}]}"#
            } else {
                r#"{"choices":[{"message":{"content":"done"}}]}"#
            },
            1,
        );
        settings.model = "instruction-fixture".into();
        settings.instructions = "Global fixture rule".into();
        let messages = vec![
            Message {
                replay: None,
                attachments: Vec::new(),
                role: Role::System,
                content: crate::domain::SYSTEM.into(),
                reasoning_content: None,
            },
            Message {
                replay: None,
                attachments: Vec::new(),
                role: Role::User,
                content: "Answer".into(),
                reasoning_content: None,
            },
        ];
        if agent {
            run_request(crate::agent::run(
                &settings,
                &messages,
                &workspace,
                |_| {},
                |_| {},
            ))
            .unwrap();
        } else {
            run_request(stream_chat(&settings, &messages, |_| {}, |_| {})).unwrap();
        }
        let requests = server.join().unwrap();
        let body: Value =
            serde_json::from_str(requests[0].split_once("\r\n\r\n").unwrap().1).unwrap();
        let instructions = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] == "system")
            .filter_map(|m| m["content"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(instructions.contains("Global fixture rule"));
        assert_eq!(instructions.contains("Project fixture rule"), agent);
        assert!(instructions.contains(if agent {
            "interactive assistant"
        } else {
            "No external action tools"
        }));
    }
    fs::remove_dir_all(root).unwrap();
}
