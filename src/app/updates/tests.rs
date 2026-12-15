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
        (
            "v99.0.0".into(),
            UpdateStatus::Available {
                version: "99.0.0".into(),
                notes: String::new(),
                download: None,
            },
        ),
    ] {
        let body = serde_json::json!({"tag_name": tag, "draft": false, "prerelease": false});
        assert_eq!(response(200, &body.to_string()).unwrap(), expected);
    }
    for (draft, prerelease) in [(true, false), (false, true), (false, false)] {
        let body = serde_json::json!({"tag_name": "v99.0.0-beta.1", "draft": draft, "prerelease": prerelease});
        assert_eq!(
            response(200, &body.to_string()).unwrap(),
            UpdateStatus::Unpublished
        );
    }
    assert_eq!(response(404, "{}").unwrap(), UpdateStatus::Unpublished);
}

#[test]
fn a_new_release_brings_its_notes_trimmed_and_bounded() {
    let available = |body: serde_json::Value| {
        let release = serde_json::json!({"tag_name": "v99.0.0", "draft": false, "prerelease": false, "body": body});
        response(200, &release.to_string()).unwrap()
    };
    assert_eq!(
        available(serde_json::json!("\n### Added\n\n- A thing\n\n")),
        UpdateStatus::Available {
            version: "99.0.0".into(),
            notes: "### Added\n\n- A thing".into(),
            download: None,
        }
    );
    assert_eq!(
        available(serde_json::Value::Null),
        UpdateStatus::Available {
            version: "99.0.0".into(),
            notes: String::new(),
            download: None,
        }
    );
    let UpdateStatus::Available { notes, .. } =
        available(serde_json::json!("新".repeat(MAX_NOTES + 10)))
    else {
        panic!("not available");
    };
    assert_eq!(notes.chars().count(), MAX_NOTES + 1);
    assert!(notes.ends_with('…'));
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
        ..Default::default()
    };
    state.check(&egui::Context::default(), NetworkSettings::default());
    state.poll();
    assert_eq!(state.status, UpdateStatus::Checking);
    send.send(Ok(UpdateStatus::Available {
        version: "99.0.0".into(),
        notes: String::new(),
        download: None,
    }))
    .unwrap();
    state.poll();
    assert_eq!(
        state.status,
        UpdateStatus::Available {
            version: "99.0.0".into(),
            notes: String::new(),
            download: None,
        }
    );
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

#[test]
fn checks_on_start_stay_quiet_on_failure_and_point_out_versions_not_skipped() {
    let available = || UpdateStatus::Available {
        version: "99.0.0".into(),
        notes: String::new(),
        download: None,
    };
    for (automatic, result, skipped, status, notice) in [
        (
            true,
            Err("offline".to_string()),
            [0; 3],
            UpdateStatus::Idle,
            None,
        ),
        (true, Ok(available()), [0; 3], available(), Some("99.0.0")),
        (
            true,
            Ok(available()),
            [98, 0, 0],
            available(),
            Some("99.0.0"),
        ),
        (true, Ok(available()), [99, 0, 0], available(), None),
        (
            true,
            Ok(UpdateStatus::UpToDate),
            [0; 3],
            UpdateStatus::UpToDate,
            None,
        ),
        (false, Ok(available()), [0; 3], available(), None),
        (
            false,
            Err("offline".to_string()),
            [0; 3],
            UpdateStatus::Failed("offline".into()),
            None,
        ),
    ] {
        let (send, receive) = mpsc::channel();
        let mut state = State {
            pending: Some(receive),
            automatic,
            skipped,
            ..Default::default()
        };
        send.send(result).unwrap();
        state.poll();
        assert_eq!(state.status, status);
        assert_eq!(state.notice.as_deref(), notice);
        assert!(!state.automatic);
    }
    assert_eq!(numbers("1.2.3"), Some([1, 2, 3]));
    assert_eq!(numbers("v1"), None);
}

#[test]
fn a_check_asked_for_while_the_one_on_start_runs_shows_its_failure() {
    let (send, receive) = mpsc::channel();
    let mut state = State {
        status: UpdateStatus::Checking,
        pending: Some(receive),
        automatic: true,
        ..Default::default()
    };
    state.check(&egui::Context::default(), NetworkSettings::default());
    send.send(Err("offline".into())).unwrap();
    state.poll();
    assert_eq!(state.status, UpdateStatus::Failed("offline".into()));
}

#[test]
fn the_installer_offered_is_the_kind_janus_was_installed_from() {
    use std::path::Path;
    assert_eq!(
        installer_for("2.0.0", "macos", "aarch64", false).as_deref(),
        Some("Janus-2.0.0-macos-arm64.dmg")
    );
    assert_eq!(
        installer_for("2.0.0", "linux", "x86_64", true).as_deref(),
        Some("Janus-2.0.0-linux-x86_64.deb")
    );
    assert_eq!(
        installer_for("2.0.0", "linux", "x86_64", false).as_deref(),
        Some("Janus-2.0.0-linux-x86_64.tar.gz")
    );
    assert_eq!(
        installer_for("2.0.0", "windows", "x86_64", true).as_deref(),
        Some("Janus-2.0.0-windows-x86_64.msi")
    );
    assert_eq!(
        installer_for("2.0.0", "windows", "x86_64", false).as_deref(),
        Some("Janus-2.0.0-windows-x86_64.zip")
    );
    assert_eq!(
        installer_for("2.0.0", "linux", "riscv64", true),
        None,
        "no build for it"
    );
    assert_eq!(installer_for("2.0.0", "freebsd", "x86_64", false), None);

    // The Debian package's files, as dpkg lists them; the tarball's install.sh can put
    // Janus in /usr too.
    let list = "/.\n/usr\n/usr/bin\n/usr/bin/janus\n/usr/share/applications/local.janus.desktop\n";
    assert!(listed_by_dpkg(Path::new("/usr/bin/janus"), list));
    assert!(!listed_by_dpkg(Path::new("/usr/local/bin/janus"), list));
    assert!(!listed_by_dpkg(Path::new("/usr/bin/janus"), ""));

    assert!(within_folder(
        Path::new("/opt/Janus/janus"),
        Path::new("/opt/janus")
    ));
    assert!(!within_folder(Path::new("/opt/Janus/janus"), Path::new("")));
    assert!(!within_folder(
        Path::new("/opt/Janus2/janus"),
        Path::new("/opt/Janus")
    ));
    #[cfg(windows)]
    {
        assert!(within_folder(
            Path::new(r"D:\Apps\Janus\janus.exe"),
            Path::new(r"d:\apps\janus\")
        ));
        assert!(!within_folder(
            Path::new(r"D:\tools\Janus\janus.exe"),
            Path::new(r"C:\Program Files")
        ));
    }
}

#[test]
fn a_new_release_offers_its_installer_for_this_computer_from_github_only() {
    let Some(name) = installer("99.0.0") else {
        return;
    };
    let download = |url: &str| {
        let release = serde_json::json!({
            "tag_name": "v99.0.0", "draft": false, "prerelease": false,
            "assets": [
                {"name": "SHA256SUMS", "browser_download_url": "https://github.com/1in0511/janus-ai/releases/download/v99.0.0/SHA256SUMS"},
                {"name": name, "browser_download_url": url},
            ],
        });
        match response(200, &release.to_string()).unwrap() {
            UpdateStatus::Available { download, .. } => download,
            other => panic!("{other:?}"),
        }
    };
    let address = format!("https://github.com/1in0511/janus-ai/releases/download/v99.0.0/{name}");
    assert_eq!(download(&address), Some(address.clone()));
    assert_eq!(download(&format!("https://example.com/{name}")), None);
    // A release without one is still offered, from its page.
    let release = serde_json::json!({"tag_name": "v99.0.0", "draft": false, "prerelease": false, "assets": []});
    assert!(matches!(
        response(200, &release.to_string()).unwrap(),
        UpdateStatus::Available { download: None, .. }
    ));
}
