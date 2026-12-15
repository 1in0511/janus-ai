use super::*;
use crate::agent::{
    mcp::{PROTOCOL_VERSION, RemoteTool, State, connect, states, stop},
    run_request,
};
use std::{
    collections::HashMap,
    io::{Read, Write},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

#[test]
fn events_become_one_message_a_line_and_endpoints_stay_on_the_site() {
    let mut events = Events::default();
    let mut lines = events.take(b"event: endpoint\r\ndata: /messages?s=1\r\n\r\n: comment\n\nda");
    lines.extend(events.take(b"ta: {\"a\":\ndata: 1}\n\nevent: other\ndata: {}\n\n"));
    lines.extend(events.take(b"event: message\ndata: [1, 2]\n\n"));
    // A line that comes in many pieces.
    for piece in [&b"data: [3,"[..], b" 4", b"]", b"\n", b"\n"] {
        lines.extend(events.take(piece));
    }
    assert_eq!(
        lines,
        [
            format!("{ENDPOINT}/messages?s=1"),
            "{\"a\":1}".into(),
            "[1,2]".into(),
            "[3,4]".into()
        ]
    );
    let stream = "https://a.example/mcp/sse";
    assert_eq!(
        resolve(stream, "/messages?s=1").as_deref(),
        Some("https://a.example/messages?s=1")
    );
    assert_eq!(
        resolve(stream, "messages").as_deref(),
        Some("https://a.example/mcp/messages")
    );
    assert_eq!(resolve(stream, "https://b.example/messages"), None);
    assert_eq!(resolve(stream, "http://a.example/messages"), None);
    // A byte order mark first, lines ending in CR alone or in a CRLF split between
    // pieces, and events without data, which are not dispatched.
    let mut events = Events::default();
    let mut lines = events.take(b"\xEF\xBB");
    lines.extend(events.take(b"\xBFevent: endpoint\rdata: /m\r\r"));
    lines.extend(events.take(b"event: endpoint\r\n\r\ndata: 1\r"));
    lines.extend(events.take(b"\n\r\n"));
    assert_eq!(lines, [format!("{ENDPOINT}/m"), "1".into()]);
}

/// What the fake server below was sent, and the stream it answers on.
#[derive(Default)]
struct Fake {
    posted: Mutex<Vec<(Value, HashMap<String, String>)>>,
    stream: Mutex<Option<std::net::TcpStream>>,
    done: AtomicBool,
    /// How many messages were posted to the stream's own address.
    refused: std::sync::atomic::AtomicUsize,
}

impl Fake {
    fn send(&self, event: &str) {
        if let Some(stream) = &mut *self.stream.lock().unwrap() {
            let _ = stream.write_all(event.as_bytes());
            let _ = stream.flush();
        }
    }
}

/// A server on the older transport: the event stream at `/sse`, which names `endpoint`
/// for messages; with `close` it ends the stream after saying where.
fn fake_sse(endpoint: &'static str, close: bool) -> (String, Arc<Fake>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/sse", listener.local_addr().unwrap());
    let fake = Arc::new(Fake::default());
    let shared = fake.clone();
    std::thread::spawn(move || {
        while !shared.done.load(Ordering::Relaxed) {
            let Ok((stream, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            };
            let shared = shared.clone();
            std::thread::spawn(move || answer(stream, &shared, endpoint, close));
        }
    });
    (url, fake)
}

fn answer(mut stream: std::net::TcpStream, fake: &Fake, endpoint: &str, close: bool) {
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
            break (head, data[end + 4..].to_vec());
        }
        if count == 0 {
            return;
        }
    };
    let headers: HashMap<String, String> = head
        .lines()
        .skip(1)
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    if head.starts_with("GET /sse ") {
        assert_eq!(headers["accept"], "text/event-stream");
        // Kept before the endpoint is named, so no answer can come before there is a
        // stream to send it on.
        if !close {
            *fake.stream.lock().unwrap() = stream.try_clone().ok();
        }
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n\r\n: hello\n\nevent: endpoint\ndata: {endpoint}\n\n"
        );
        if close {
            return;
        }
        while !fake.done.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(20));
        }
        return;
    }
    let message: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    if head.starts_with("POST /sse ") {
        // As Express answers a path that takes only a GET.
        fake.refused.fetch_add(1, Ordering::Relaxed);
        let said = "Cannot POST /sse";
        let _ = write!(
            stream,
            "HTTP/1.1 404 Not Found\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{said}",
            said.len()
        );
        return;
    }
    let (status, said) = match message["params"]["name"].as_str() {
        Some("broken") => ("500 Internal Server Error", ""),
        Some("forget") => ("404 Not Found", "Could not find session"),
        _ if head.contains("refuse=1") => ("500 Internal Server Error", "not today"),
        _ => ("202 Accepted", ""),
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{said}",
        said.len()
    );
    drop(stream);
    fake.posted
        .lock()
        .unwrap()
        .push((message.clone(), headers.clone()));
    if status != "202 Accepted" {
        return;
    }
    let id = message["id"].clone();
    let result = |result: Value| json!({"jsonrpc":"2.0","id":id,"result":result}).to_string();
    match message["method"].as_str() {
        Some("initialize") => fake.send(&format!(
            "event: message\ndata: {}\n\n",
            result(json!({"protocolVersion": PROTOCOL_VERSION, "capabilities": {"tools": {}}, "serverInfo": {"name": "old"}}))
        )),
        Some("tools/list") => {
            // A request of the server's own first, then the answer over two lines,
            // arriving in two pieces.
            fake.send(&format!(
                "event: message\ndata: {}\n\n",
                json!({"jsonrpc":"2.0","id":"srv-1","method":"ping"})
            ));
            let answer = result(json!({"tools":[{"name":"whoami"},{"name":"broken"},{"name":"forget"}]}));
            let (first, second) = answer.split_at(answer.find("\"result\"").unwrap());
            fake.send(&format!("data: {first}\ndata: {}", &second[..5]));
            std::thread::sleep(Duration::from_millis(30));
            fake.send(&format!("{}\n\n", &second[5..]));
        }
        Some("tools/call") => fake.send(&format!(
            "data: {}\n\n",
            result(json!({"content":[{"type":"text","text":
                headers.get("authorization").cloned().unwrap_or_default()}]}))
        )),
        _ => {}
    }
}

#[test]
fn a_server_on_the_older_transport_lists_and_runs_its_tools() {
    let root = crate::workspace::fixture().canonicalize().unwrap();
    let (url, fake) = fake_sse("/messages?session=abc", false);
    let config = McpServer {
        name: "old".into(),
        url,
        headers: [("Authorization".to_owned(), "Bearer secret".to_owned())].into(),
        sse: true,
        ..Default::default()
    };
    let tools = run_request(async {
        Ok::<_, String>(connect(&root, std::slice::from_ref(&config), &Default::default()).await)
    })
    .unwrap();
    let names: Vec<&str> = tools.iter().map(RemoteTool::name).collect();
    assert_eq!(
        names,
        ["mcp__old__whoami", "mcp__old__broken", "mcp__old__forget"],
        "{:?}",
        states()
    );
    let who = run_request(tools[0].run(json!({}))).unwrap();
    assert_eq!(who["result"], "Bearer secret");
    // A message the server will not take is answered at once, not waited on.
    let started = std::time::Instant::now();
    let error = run_request(tools[1].run(json!({}))).unwrap_err();
    assert!(error.contains("HTTP 500"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(5));
    {
        let posted = fake.posted.lock().unwrap();
        assert!(
            posted
                .iter()
                .any(|(message, _)| message["id"] == "srv-1" && message["result"].is_object()),
            "the server's ping was answered"
        );
        assert!(
            posted
                .iter()
                .any(|(message, _)| message["method"] == "notifications/initialized")
        );
    }
    // A server that no longer knows the session ends the connection, saying why, and
    // the next request connects again.
    assert!(run_request(tools[2].run(json!({}))).is_err());
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !matches!(&states()["old"], State::Failed(reason) if reason.contains("HTTP 404: Could not find session"))
    {
        assert!(
            std::time::Instant::now() < deadline,
            "{:?}",
            states()["old"]
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let again = run_request(async {
        Ok::<_, String>(connect(&root, std::slice::from_ref(&config), &Default::default()).await)
    })
    .unwrap();
    assert_eq!(again.len(), 3);
    assert_eq!(
        run_request(again[0].run(json!({}))).unwrap()["result"],
        "Bearer secret"
    );
    drop((tools, again));
    stop(|r, _| r == root);
    fake.done.store(true, Ordering::Relaxed);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_stream_that_ends_or_points_elsewhere_says_why() {
    let root = crate::workspace::fixture().canonicalize().unwrap();
    let check = |name: &str, endpoint: &'static str, close: bool, expected: &[&str]| {
        let (url, fake) = fake_sse(endpoint, close);
        let config = McpServer {
            name: name.into(),
            url,
            sse: true,
            ..Default::default()
        };
        let tools = run_request(async {
            Ok::<_, String>(
                connect(&root, std::slice::from_ref(&config), &Default::default()).await,
            )
        })
        .unwrap();
        assert!(tools.is_empty());
        // The failure, and its reason, are filled in a moment after `connect` returns;
        // on a busy machine the server can still read as starting.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let state = states()[name].clone();
            match &state {
                State::Failed(error) if expected.iter().any(|e| error.contains(e)) => break,
                State::Failed(_) | State::Starting => {}
                State::Ready { .. } => panic!("{name}: {state:?}"),
            }
            assert!(std::time::Instant::now() < deadline, "{name}: {state:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
        fake.done.store(true, Ordering::Relaxed);
    };
    check(
        "elsewhere",
        "http://example.com/messages",
        false,
        &["same site", "同一站点"],
    );
    check(
        "refused",
        "/messages?refuse=1",
        false,
        &["HTTP 500: not today"],
    );
    check(
        "ended",
        "/messages",
        true,
        &["closed the event stream", "关闭了事件流"],
    );
    stop(|r, _| r == root);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_server_on_the_older_transport_is_found_without_being_named() {
    let root = crate::workspace::fixture().canonicalize().unwrap();
    let (url, fake) = fake_sse("/messages?session=abc", false);
    // Set up with no "type", at an address that could be either transport's.
    let config = McpServer {
        name: "unnamed".into(),
        url,
        headers: [("Authorization".to_owned(), "Bearer secret".to_owned())].into(),
        ..Default::default()
    };
    let tools = run_request(async {
        Ok::<_, String>(connect(&root, std::slice::from_ref(&config), &Default::default()).await)
    })
    .unwrap();
    assert_eq!(tools.len(), 3, "{:?}", states());
    assert_eq!(fake.refused.load(Ordering::Relaxed), 1);
    let who = run_request(tools[0].run(json!({}))).unwrap();
    assert_eq!(who["result"], "Bearer secret");
    drop(tools);
    stop(|r, _| r == root);
    fake.done.store(true, Ordering::Relaxed);

    // An address that offers neither keeps the first answer, which says what is wrong.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut buffer = [0; 4096];
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let count = stream.read(&mut buffer).unwrap_or(0);
            let answer: &[u8] = match buffer[..count].starts_with(b"GET ") {
                true => b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 6\r\nConnection: close\r\n\r\nno GET",
                false => b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nnot here!",
            };
            let _ = stream.write_all(answer);
        }
    });
    let wrong = McpServer {
        name: "wrong".into(),
        url: format!("http://{address}/mcp"),
        ..Default::default()
    };
    let none = run_request(async {
        Ok::<_, String>(connect(&root, std::slice::from_ref(&wrong), &Default::default()).await)
    })
    .unwrap();
    assert!(none.is_empty());
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !matches!(&states()["wrong"], State::Failed(reason) if reason.contains("HTTP 404: not here!"))
    {
        assert!(
            std::time::Instant::now() < deadline,
            "{:?}",
            states()["wrong"]
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    stop(|r, _| r == root);

    // One that offers an event stream but does not speak the older transport either,
    // as a newer server taking every method may, still says what it first answered.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut buffer = [0; 4096];
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let count = stream.read(&mut buffer).unwrap_or(0);
            let answer: &[u8] = match buffer[..count].starts_with(b"GET ") {
                true => b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                false => b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nnot here!",
            };
            let _ = stream.write_all(answer);
        }
    });
    let stateless = McpServer {
        name: "stateless".into(),
        url: format!("http://{address}/mcp"),
        ..Default::default()
    };
    let none = run_request(async {
        Ok::<_, String>(connect(&root, std::slice::from_ref(&stateless), &Default::default()).await)
    })
    .unwrap();
    assert!(none.is_empty());
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while !matches!(&states()["stateless"], State::Failed(reason) if reason.contains("HTTP 404: not here!") && reason.contains("SSE"))
    {
        assert!(
            std::time::Instant::now() < deadline,
            "{:?}",
            states()["stateless"]
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    stop(|r, _| r == root);
    let _ = std::fs::remove_dir_all(&root);
}
