use super::*;
use std::{
    io::{Read, Write},
    net::TcpListener,
};

fn response(status: u16, body: &str) -> Result<UpdateStatus, String> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let body = body.to_owned();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut request = Vec::new();
        let mut buffer = [0; 1024];
        while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
            let count = stream.read(&mut buffer).unwrap();
            assert!(count > 0 && request.len() < 65536);
            request.extend_from_slice(&buffer[..count]);
        }
        let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
        assert!(request.starts_with("get /releases/latest http/1.1\r\n"));
        assert!(request.contains("accept: application/vnd.github+json\r\n"));
        assert!(request.contains("x-github-api-version: 2022-11-28\r\n"));
        assert!(!request.contains("authorization:"));
        write!(stream, "HTTP/1.1 {status} Response\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let result = runtime.block_on(async {
        let client = client(&NetworkSettings {
            mode: ProxyMode::Direct,
            ..Default::default()
        })
        .unwrap();
        fetch(&client, &format!("http://{address}/releases/latest")).await
    });
    server.join().unwrap();
    result
}

#[test]
fn release_versions_use_semver_precedence_and_exclude_unpublished_releases() {
    let current = env!("CARGO_PKG_VERSION");
    for (tag, expected) in [
        (format!("v{current}"), UpdateStatus::UpToDate),
        (format!("{current}+build.42"), UpdateStatus::UpToDate),
        ("v0.0.1".into(), UpdateStatus::UpToDate),
        ("v99.0.0".into(), UpdateStatus::Available("99.0.0".into())),
    ] {
        let body = serde_json::json!({"tag_name": tag, "draft": false, "prerelease": false});
        assert_eq!(response(200, &body.to_string()).unwrap(), expected);
    }
    for (draft, prerelease) in [(true, false), (false, true)] {
        let body = serde_json::json!({"tag_name": "v99.0.0-beta.1", "draft": draft, "prerelease": prerelease});
        assert_eq!(
            response(200, &body.to_string()).unwrap(),
            UpdateStatus::Unpublished
        );
    }
    assert_eq!(response(404, "{}").unwrap(), UpdateStatus::Unpublished);
}

#[test]
fn failed_checks_never_report_the_installed_version_as_current() {
    for (status, body) in [
        (403, "{}"),
        (429, "{}"),
        (500, "{}"),
        (302, "{}"),
        (200, "invalid json"),
        (
            200,
            r#"{"tag_name":"not-a-version","draft":false,"prerelease":false}"#,
        ),
    ] {
        assert!(response(status, body).is_err(), "HTTP {status}: {body}");
    }
}

#[test]
fn pending_checks_are_not_restarted_and_failures_allow_retry() {
    let (send, receive) = mpsc::channel();
    let mut state = State {
        status: UpdateStatus::Checking,
        pending: Some(receive),
    };
    state.check(&egui::Context::default(), NetworkSettings::default());
    state.poll();
    assert_eq!(state.status, UpdateStatus::Checking);
    send.send(Ok(UpdateStatus::Available("99.0.0".into())))
        .unwrap();
    state.poll();
    assert_eq!(state.status, UpdateStatus::Available("99.0.0".into()));
    assert!(state.pending.is_none());

    let (send, receive) = mpsc::channel();
    state.pending = Some(receive);
    state.status = UpdateStatus::Checking;
    send.send(Err("网络连接失败".into())).unwrap();
    state.poll();
    assert_eq!(state.status, UpdateStatus::Failed("网络连接失败".into()));
    assert!(state.pending.is_none());

    let (send, receive) = mpsc::channel();
    state.pending = Some(receive);
    state.status = UpdateStatus::Checking;
    drop(send);
    state.poll();
    assert!(matches!(state.status, UpdateStatus::Failed(_)));
    assert!(state.pending.is_none());
}
