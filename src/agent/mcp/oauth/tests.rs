use super::*;
use crate::agent::{
    mcp::{RemoteTool, State, connect, states, stop},
    run_request,
};
use crate::domain::settings::mcp::McpServer;
use std::{
    io::{Read, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

#[test]
fn challenges_name_their_parameters() {
    let challenge = r#"Bearer error="invalid_token", resource_metadata="https://a.example/.well-known/oauth-protected-resource/mcp", scope=read"#;
    assert_eq!(
        parameter(challenge, "resource_metadata").as_deref(),
        Some("https://a.example/.well-known/oauth-protected-resource/mcp")
    );
    assert_eq!(parameter(challenge, "scope").as_deref(), Some("read"));
    assert_eq!(
        parameter(challenge, "error").as_deref(),
        Some("invalid_token")
    );
    assert_eq!(parameter("Bearer xscope=\"no\"", "scope"), None);
    assert_eq!(parameter("Bearer", "scope"), None);
    // PKCE: the SHA-256 of the verifier, base64url without padding.
    assert_eq!(
        challenge_of("dBjftJeZ4CVP-mJ92K9xIZvuu-1nMnfAqP4szEJx1yQ"),
        "qQDa1hEToQKzpEPywLCUK5ya_YZ53RrDjPpgX5ppDME"
    );
    assert_eq!(random_text(32).unwrap().len(), 43);
}

/// What the fake server below has seen and decided.
#[derive(Default)]
struct Fake {
    /// The access token it takes; others are turned away.
    valid: std::sync::Mutex<String>,
    challenge: std::sync::Mutex<String>,
    registered: AtomicUsize,
    refreshed: AtomicUsize,
    done: AtomicBool,
}

/// One server that is both an MCP server asking for sign-in at `/mcp` and its
/// authorization server under `/auth`.
fn fake_server() -> (String, Arc<Fake>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let fake = Arc::new(Fake::default());
    *fake.valid.lock().unwrap() = "tok1".into();
    let (shared, base) = (fake.clone(), origin.clone());
    std::thread::spawn(move || {
        while !shared.done.load(Ordering::Relaxed) {
            let Ok((stream, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            };
            let (shared, base) = (shared.clone(), base.clone());
            std::thread::spawn(move || answer(stream, &shared, &base));
        }
    });
    (format!("{origin}/mcp"), fake)
}

fn answer(mut stream: std::net::TcpStream, fake: &Fake, origin: &str) {
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut data = Vec::new();
    let mut buffer = [0; 4096];
    let (head, body) = loop {
        let count = stream.read(&mut buffer).unwrap_or(0);
        data.extend_from_slice(&buffer[..count]);
        if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&data[..end]).into_owned();
            let length = head
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            while data.len() < end + 4 + length {
                let count = stream.read(&mut buffer).unwrap_or(0);
                if count == 0 {
                    break;
                }
                data.extend_from_slice(&buffer[..count]);
            }
            break (head, String::from_utf8_lossy(&data[end + 4..]).into_owned());
        }
        if count == 0 {
            return;
        }
    };
    let mut words = head.split(' ');
    let (verb, target) = (
        words.next().unwrap_or_default(),
        words.next().unwrap_or_default(),
    );
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let header = |name: &str| {
        head.lines().skip(1).find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.trim()
                .eq_ignore_ascii_case(name)
                .then(|| value.trim().to_owned())
        })
    };
    let form = |text: &str| -> HashMap<String, String> {
        url::form_urlencoded::parse(text.as_bytes())
            .into_owned()
            .collect()
    };
    let json = |value: Value| {
        (
            "200 OK",
            "application/json",
            String::new(),
            value.to_string(),
        )
    };
    let (status, kind, extra, body) = match (verb, path) {
        ("GET", "/.well-known/oauth-protected-resource/mcp") => json(json!({
            "resource": format!("{origin}/mcp"),
            "authorization_servers": [format!("{origin}/auth")],
            "scopes_supported": ["tools"],
        })),
        ("GET", "/.well-known/oauth-authorization-server/auth") => json(json!({
            "issuer": format!("{origin}/auth"),
            "authorization_endpoint": format!("{origin}/auth/authorize"),
            "token_endpoint": format!("{origin}/auth/token"),
            "registration_endpoint": format!("{origin}/auth/register"),
        })),
        ("POST", "/auth/register") => {
            let request: Value = serde_json::from_str(&body).unwrap();
            assert!(
                request["redirect_uris"][0]
                    .as_str()
                    .unwrap()
                    .starts_with("http://127.0.0.1:")
            );
            fake.registered.fetch_add(1, Ordering::Relaxed);
            json(json!({"client_id": "janus-1"}))
        }
        ("GET", "/auth/authorize") => {
            let query = form(query);
            assert_eq!(query["client_id"], "janus-1");
            assert_eq!(query["code_challenge_method"], "S256");
            assert_eq!(query["resource"], format!("{origin}/mcp"));
            assert_eq!(query["scope"], "tools");
            *fake.challenge.lock().unwrap() = query["code_challenge"].clone();
            let back = format!(
                "{}?code=code-1&state={}",
                query["redirect_uri"], query["state"]
            );
            (
                "302 Found",
                "text/plain",
                format!("Location: {back}\r\n"),
                String::new(),
            )
        }
        ("POST", "/auth/token") => {
            let form = form(&body);
            assert_eq!(form["client_id"], "janus-1");
            match form["grant_type"].as_str() {
                "authorization_code" => {
                    assert_eq!(form["code"], "code-1");
                    assert_eq!(
                        challenge_of(&form["code_verifier"]),
                        *fake.challenge.lock().unwrap(),
                        "the verifier answers the challenge"
                    );
                    json(json!({"access_token": "tok1", "refresh_token": "r1", "expires_in": 3600}))
                }
                _ => {
                    assert_eq!(form["refresh_token"], "r1");
                    fake.refreshed.fetch_add(1, Ordering::Relaxed);
                    // Slow enough for requests turned away together to overlap.
                    std::thread::sleep(Duration::from_millis(150));
                    json(json!({"access_token": "tok2", "expires_in": 3600}))
                }
            }
        }
        (_, "/mcp") => {
            let valid = format!("Bearer {}", fake.valid.lock().unwrap());
            if header("authorization").as_deref() != Some(valid.as_str()) {
                (
                    "401 Unauthorized",
                    "text/plain",
                    format!(
                        "WWW-Authenticate: Bearer resource_metadata=\"{origin}/.well-known/oauth-protected-resource/mcp\"\r\n"
                    ),
                    String::new(),
                )
            } else {
                let message: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                let result = |result: Value| {
                    json(json!({"jsonrpc": "2.0", "id": message["id"], "result": result}))
                };
                match message["method"].as_str() {
                    Some("initialize") => result(json!({
                        "protocolVersion": super::super::PROTOCOL_VERSION,
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "signed"},
                    })),
                    Some("tools/list") => result(json!({"tools": [{"name": "whoami"}]})),
                    Some("tools/call") => result(
                        json!({"content": [{"type": "text", "text": header("authorization").unwrap_or_default()}]}),
                    ),
                    _ => ("202 Accepted", "text/plain", String::new(), String::new()),
                }
            }
        }
        _ => ("404 Not Found", "text/plain", String::new(), String::new()),
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
}

/// A browser for the tests: follows the sign-in page's redirect back to Janus.
fn browse(page: String) {
    std::thread::spawn(move || {
        let mut target = page;
        for _ in 0..3 {
            let url = reqwest::Url::parse(&target).unwrap();
            let mut stream =
                std::net::TcpStream::connect((url.host_str().unwrap(), url.port().unwrap()))
                    .unwrap();
            let path = &url[url::Position::BeforePath..];
            write!(
                stream,
                "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            let mut response = String::new();
            let _ = stream.read_to_string(&mut response);
            match response
                .lines()
                .find_map(|line| line.strip_prefix("Location: "))
            {
                Some(location) => target = location.trim().to_owned(),
                None => {
                    assert!(
                        response.contains("Signed in") || response.contains("已登录"),
                        "{response}"
                    );
                    return;
                }
            }
        }
    });
}

#[test]
fn a_server_that_asks_is_signed_in_to_and_its_token_refreshed() {
    let root = crate::workspace::fixture().canonicalize().unwrap();
    let (url, fake) = fake_server();
    // Written with a placeholder, its sign-in is kept under the address it was reached at.
    let config = McpServer {
        name: "signed".into(),
        url: format!("${{JANUS_TEST_UNSET_ADDRESS:-{url}}}"),
        ..Default::default()
    };
    assert_eq!(super::super::address(&config), config.url);
    let connect_once = || {
        run_request(async {
            Ok::<_, String>(
                connect(&root, std::slice::from_ref(&config), &Default::default()).await,
            )
        })
        .unwrap()
    };
    // Turned away at first: the settings page then offers to sign in.
    assert!(connect_once().is_empty());
    assert!(
        matches!(&states()["signed"], State::Failed(error) if error.contains("Sign") || error.contains("登录"))
    );
    assert_eq!(super::super::address(&config), url);
    assert!(asks_sign_in(&url));
    let network = Default::default();
    let tokens = run_request(sign_in(&url, &network, browse)).unwrap();
    assert_eq!(tokens.access_token, "tok1");
    assert_eq!(tokens.refresh_token.as_deref(), Some("r1"));
    assert!(tokens.renew_at.is_some_and(|at| at > now() + 3000));
    keep(&url, Some(&tokens)).unwrap();
    ASKED.lock().unwrap().remove(&url);
    super::super::reconnect(&url);
    // Connected again, the token goes with every request.
    let tools = connect_once();
    let names: Vec<&str> = tools.iter().map(RemoteTool::name).collect();
    assert_eq!(names, ["mcp__signed__whoami"]);
    let who = run_request(tools[0].run(json!({}))).unwrap();
    assert_eq!(who["result"], "Bearer tok1");
    // A token the server stops taking is refreshed once, and kept, however many requests
    // are turned away with it at once.
    *fake.valid.lock().unwrap() = "tok2".into();
    let answers = run_request(async {
        let (a, b, c) = tokio::join!(
            tools[0].run(json!({})),
            tools[0].run(json!({})),
            tools[0].run(json!({}))
        );
        Ok::<_, String>([a, b, c])
    })
    .unwrap();
    for who in answers {
        assert_eq!(who.unwrap()["result"], "Bearer tok2");
    }
    assert_eq!(fake.refreshed.load(Ordering::Relaxed), 1);
    let kept = saved(&url).unwrap();
    assert_eq!(kept.access_token, "tok2");
    assert_eq!(
        kept.refresh_token.as_deref(),
        Some("r1"),
        "the old refresh token stays"
    );
    // Signing out forgets the tokens and offers to sign in again.
    drop(tools);
    sign_out(&url).unwrap();
    assert!(saved(&url).is_none());
    assert!(asks_sign_in(&url));
    assert_eq!(fake.registered.load(Ordering::Relaxed), 1);
    stop(|r, _| r == root);
    fake.done.store(true, Ordering::Relaxed);
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_file(file());
}

#[test]
fn signing_in_says_why_it_cannot() {
    let network = Default::default();
    // Nothing listens there.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/mcp", closed.local_addr().unwrap());
    drop(closed);
    let error = run_request(sign_in(&url, &network, |_| {})).unwrap_err();
    assert!(!error.is_empty());
    // A browser that comes back with an error ends the wait at once; one from another
    // sign-in is turned away.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let started = std::time::Instant::now();
    let error = runtime
        .block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            std::thread::spawn(move || {
                // A connection left open first holds nothing back.
                let _idle = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
                for query in ["state=other&code=x", "state=s1&error=access_denied"] {
                    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
                    write!(stream, "GET /callback?{query} HTTP/1.1\r\n\r\n").unwrap();
                    let mut response = String::new();
                    let _ = stream.read_to_string(&mut response);
                }
            });
            callback(&listener, "s1").await
        })
        .unwrap_err();
    assert!(error.contains("access_denied"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_refresh_never_brings_back_a_sign_in_that_was_replaced_or_signed_out_of() {
    let tokens = |access: &str| Tokens {
        access_token: access.into(),
        refresh_token: Some("r".into()),
        renew_at: None,
        token_endpoint: "https://a.example/token".into(),
        client_id: "c".into(),
        client_secret: None,
    };
    let url = "https://replace.example/mcp";
    keep(url, Some(&tokens("old"))).unwrap();
    replace(url, &tokens("old"), &tokens("fresh")).unwrap();
    assert_eq!(saved(url).unwrap().access_token, "fresh");
    // Signed out while the refresh was under way.
    keep(url, None).unwrap();
    replace(url, &tokens("fresh"), &tokens("fresher")).unwrap();
    assert!(saved(url).is_none());
    // Signed in again meanwhile.
    keep(url, Some(&tokens("new"))).unwrap();
    replace(url, &tokens("fresh"), &tokens("fresher")).unwrap();
    assert_eq!(saved(url).unwrap().access_token, "new");
    keep(url, None).unwrap();
    // Renewed a minute early, or halfway through a short-lived token.
    let short = super::tokens(
        &json!({"access_token": "a", "expires_in": 30}),
        None,
        String::new(),
        String::new(),
        None,
    )
    .unwrap();
    assert!(!short.expiring());
    assert!(short.renew_at.is_some_and(|at| at <= now() + 15));
}

#[test]
fn codes_and_secrets_go_only_to_secure_addresses() {
    assert!(secure("https://a.example/token"));
    assert!(secure("http://127.0.0.1:8080/token"));
    assert!(secure("http://localhost/token"));
    assert!(secure("http://[::1]/token"));
    for unsafe_address in [
        "http://a.example/token",
        "javascript:alert(1)",
        "file:///etc/passwd",
        "ms-settings:",
        "",
    ] {
        assert!(!secure(unsafe_address), "{unsafe_address}");
    }
    let endpoints = |authorization: &str| Endpoints {
        authorization: authorization.into(),
        token: "https://a.example/token".into(),
        registration: Some("https://a.example/register".into()),
        scope: None,
    };
    assert!(checked(endpoints("https://a.example/authorize")).is_ok());
    let error = checked(endpoints("calculator://open")).err().unwrap();
    assert!(error.contains("calculator://open"), "{error}");
}

#[test]
fn a_refused_refresh_is_not_tried_again_by_every_waiting_request() {
    // A token endpoint that turns every refresh away, counting them.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/token", listener.local_addr().unwrap());
    let tried = Arc::new(AtomicUsize::new(0));
    let count = tried.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            count.fetch_add(1, Ordering::Relaxed);
            let mut buffer = [0; 4096];
            let _ = stream.read(&mut buffer);
            let body = r#"{"error":"invalid_grant"}"#;
            let _ = write!(
                stream,
                "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    let url = "https://refused.example/mcp";
    let tokens = Tokens {
        access_token: "old".into(),
        refresh_token: Some("spent".into()),
        renew_at: None,
        token_endpoint: endpoint,
        client_id: "c".into(),
        client_secret: None,
    };
    keep(url, Some(&tokens)).unwrap();
    let network = Default::default();
    for _ in 0..3 {
        let token = run_request(async { Ok::<_, String>(token(url, &network, Some("old")).await) });
        assert_eq!(token.unwrap().as_deref(), Some("old"));
    }
    assert_eq!(tried.load(Ordering::Relaxed), 1);
    keep(url, None).unwrap();
}

#[test]
fn sign_ins_that_cannot_be_read_are_not_taken_for_none() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("mcp-auth.json");
    assert!(read_saved(&path).unwrap().is_empty(), "missing is none yet");
    // A file that cannot be read now, here a folder in its place, is an error, so that
    // the next sign-in does not write over the others.
    std::fs::create_dir(&path).unwrap();
    assert!(read_saved(&path).is_err());
    assert!(path.is_dir());
}
