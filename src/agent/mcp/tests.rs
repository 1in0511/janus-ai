use super::*;
use crate::agent::run_request;
use std::io::{BufRead, Write};

/// A server for the tests below, run as this test binary in a child process: it speaks
/// MCP on stdio when `JANUS_FAKE_MCP` is set, and does nothing in an ordinary test run.
#[test]
#[ignore = "run by the MCP tests as a child process"]
fn fake_server() {
    if std::env::var_os("JANUS_FAKE_MCP").is_none() {
        return;
    }
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut write = |message: Value| {
        writeln!(stdout, "{message}").unwrap();
        stdout.flush().unwrap();
    };
    // Logs on standard output are not JSON-RPC and must be skipped, even in another
    // code page than UTF-8.
    write(json!("fake server starting"));
    {
        let mut raw = std::io::stdout();
        raw.write_all(b"\xd5\xfd\xd4\xda\xc6\xf4\xb6\xaf\n")
            .unwrap();
        raw.flush().unwrap();
    }
    let bare = std::env::var_os("FAKE_NO_TOOLS").is_some();
    // A process of its own that outlives its input, as a browser a server opened.
    #[cfg(unix)]
    if let Some(file) = std::env::var_os("FAKE_CHILD_PID_FILE") {
        // Never waited for: it is meant to outlive this server.
        #[allow(clippy::zombie_processes)]
        let child = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        std::fs::write(file, child.id().to_string()).unwrap();
    }
    if let Some(file) = std::env::var_os("FAKE_PID_FILE") {
        std::fs::write(file, std::process::id().to_string()).unwrap();
    }
    eprintln!("fake server log line");
    let mut roots = Value::Null;
    let mut cancelled = Vec::new();
    // Once its tools changed, listing them fails.
    let mut changed = false;
    // Once grown, it lists one more tool.
    let mut grown = false;
    for line in stdin.lock().lines() {
        let Ok(message) = serde_json::from_str::<Value>(&line.unwrap()) else {
            continue;
        };
        let id = message["id"].clone();
        let reply = |result: Value| json!({"jsonrpc":"2.0","id":id,"result":result});
        match message["method"].as_str() {
            // A server that never gets going.
            Some("initialize") if std::env::var_os("FAKE_SILENT").is_some() => {}
            Some("initialize") => write(reply(json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": if bare { json!({"prompts": {}}) } else { json!({"tools": {"listChanged": true}}) },
                "serverInfo": {"name": "fake", "version": "1"},
            }))),
            Some("tools/list") if bare || changed => write(
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}}),
            ),
            Some("notifications/initialized") => {
                write(json!({"jsonrpc":"2.0","id":"roots-1","method":"roots/list"}))
            }
            Some("tools/list") if message["params"]["cursor"].is_null() => {
                let mut tools = vec![json!({
                    "name": "echo",
                    "description": "Repeats the text.",
                    "inputSchema": {"$schema": "http://json-schema.org/draft-07/schema#", "type": "object", "properties": {"text": {"type": "string"}}},
                })];
                // Tools that have much to say of themselves.
                if std::env::var_os("FAKE_WORDY").is_some() {
                    let words = "It goes on and on about it. ".repeat(60);
                    tools.extend((0..16).map(|number| {
                        json!({
                            "name": format!("wordy_{number}"),
                            "description": format!("Says {number}. {words}"),
                            "inputSchema": {"type": "object"},
                        })
                    }));
                }
                if grown {
                    // Not at once, as a real server takes a moment.
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    tools.push(json!({"name": "added", "inputSchema": {"type": "object"}}));
                }
                write(reply(json!({"tools": tools, "nextCursor": "2"})))
            }
            Some("tools/list") => write(reply(json!({"tools": [
                {"name": "fail", "inputSchema": {"type": "object"}},
                {"name": "where.am/i", "annotations": {"readOnlyHint": true}},
            ]}))),
            Some("tools/call") => {
                let arguments = &message["params"]["arguments"];
                let result = match message["params"]["name"].as_str() {
                    // Never answers, until the client gives up on it.
                    Some("echo") if arguments["text"] == "wait" => continue,
                    Some("echo") if arguments["text"] == "grow" => {
                        grown = true;
                        write(json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"}));
                        json!({"content": [{"type": "text", "text": "grown"}]})
                    }
                    Some("echo") if arguments["text"] == "change" => {
                        changed = true;
                        write(json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"}));
                        json!({"content": [{"type": "text", "text": "changed"}]})
                    }
                    Some("echo") if arguments["text"] == "picture" => {
                        use base64::Engine as _;
                        let mut png = std::io::Cursor::new(Vec::new());
                        image::RgbImage::from_pixel(3, 2, image::Rgb([0, 0, 255]))
                            .write_to(&mut png, image::ImageFormat::Png)
                            .unwrap();
                        let data = base64::engine::general_purpose::STANDARD.encode(png.get_ref());
                        json!({"content": [
                            {"type": "text", "text": "a picture"},
                            {"type": "image", "data": data, "mimeType": "image/png"},
                        ]})
                    }
                    Some("echo") => json!({"content": [
                        {"type": "text", "text": format!("{}:{}", arguments["text"].as_str().unwrap_or_default(), std::env::var("FAKE_TOKEN").unwrap_or_default())},
                        {"type": "image", "data": "AAAA", "mimeType": "image/png"},
                    ]}),
                    Some("fail") => {
                        json!({"content": [{"type": "text", "text": "broken"}], "isError": true})
                    }
                    Some("where.am/i") => json!({"structuredContent": {
                        "cwd": std::env::current_dir().unwrap(),
                        "roots": roots,
                        "cancelled": cancelled,
                    }}),
                    _ => {
                        write(
                            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":"no such tool"}}),
                        );
                        continue;
                    }
                };
                write(reply(result))
            }
            None if id == "roots-1" => roots = message["result"]["roots"].clone(),
            Some("notifications/cancelled") => cancelled.push(message["params"].clone()),
            Some("exit") => std::process::exit(3),
            _ => {}
        }
    }
    // A server that goes on once its input closes, as some do.
    if std::env::var_os("FAKE_IGNORE_EOF").is_some() {
        std::thread::sleep(std::time::Duration::from_secs(60));
    }
}

pub(crate) fn fake(name: &str) -> McpServer {
    McpServer {
        name: name.into(),
        command: std::env::current_exe().unwrap().display().to_string(),
        args: [
            "--exact",
            "agent::mcp::tests::fake_server",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
            "-q",
        ]
        .map(String::from)
        .into(),
        env: [("JANUS_FAKE_MCP", "1"), ("FAKE_TOKEN", "t0k")]
            .map(|(k, v)| (k.into(), v.into()))
            .into(),
        ..Default::default()
    }
}

fn workspace_root() -> PathBuf {
    let root = crate::workspace::fixture();
    root.canonicalize().unwrap()
}

#[test]
fn a_server_program_lists_its_tools_page_by_page_and_runs_them() {
    let root = workspace_root();
    let tools = run_request(async {
        Ok::<_, String>(connect(&root, &[fake("fake")], &Default::default()).await)
    })
    .unwrap();
    let names: Vec<&str> = tools.iter().map(RemoteTool::name).collect();
    assert_eq!(
        names,
        [
            "mcp__fake__echo",
            "mcp__fake__fail",
            "mcp__fake__where_am_i"
        ]
    );
    let echo = &tools[0].definition;
    assert!(echo["description"].as_str().unwrap().contains("Repeats"));
    assert!(echo["parameters"].get("$schema").is_none());
    assert_eq!(tools[2].definition["parameters"]["type"], "object");
    assert_eq!(states()["fake"], State::Ready { tools: 3 });

    let echoed = run_request(tools[0].run(json!({"text": "hi"}))).unwrap();
    assert_eq!(echoed["result"], "hi:t0k\n[image image/png: not shown]");
    // For a model that takes pictures, the first one comes back to send after the round.
    let (shown, picture) = run_request(tools[0].call(json!({"text": "picture"}), true)).unwrap();
    assert_eq!(
        shown["result"],
        "a picture\n[image image/png, 3x2: it follows in the next message]"
    );
    let picture = picture.expect("the picture is passed on");
    assert_eq!(
        (picture.media_type.as_str(), picture.name.as_str()),
        ("image/png", "fake echo")
    );
    let (shown, none) = run_request(tools[0].call(json!({"text": "hi"}), true)).unwrap();
    assert!(none.is_none());
    assert!(
        shown["result"].as_str().unwrap().contains("not shown, "),
        "{shown}"
    );
    assert_eq!(run_request(tools[1].run(json!({}))).unwrap_err(), "broken");
    // Started outside the workspace, where a package the model wrote could take the
    // server's place, and told the workspace as its root.
    let place = run_request(tools[2].run(json!({}))).unwrap();
    assert_eq!(
        PathBuf::from(place["result"]["cwd"].as_str().unwrap())
            .canonicalize()
            .unwrap(),
        crate::agent::mcp::unrooted_directory()
            .canonicalize()
            .unwrap()
    );
    assert_eq!(place["result"]["roots"][0]["uri"], file_uri(&root));
    assert_eq!(place["result"]["cancelled"], json!([]));

    // A call given up on, as when the user stops the request, is cancelled at the
    // server, and the next call is answered as usual.
    let stopped = run_request(async {
        Ok::<_, String>(
            tokio::time::timeout(
                Duration::from_millis(200),
                tools[0].run(json!({"text": "wait"})),
            )
            .await
            .is_err(),
        )
    })
    .unwrap();
    assert!(stopped);
    let place = run_request(tools[2].run(json!({}))).unwrap();
    let cancelled = place["result"]["cancelled"].as_array().unwrap();
    assert_eq!(cancelled.len(), 1, "{place}");
    assert!(cancelled[0]["requestId"].as_u64().is_some());
    assert!(cancelled[0]["reason"].is_string());

    // A second workspace chat reuses the running server.
    let again = run_request(async {
        Ok::<_, String>(connect(&root, &[fake("fake")], &Default::default()).await)
    })
    .unwrap();
    assert!(Arc::ptr_eq(&again[0].live(), &tools[0].live()));

    // A tool switched off is no longer offered, and the server keeps running.
    let mut fewer = fake("fake");
    fewer.disabled_tools.insert("fail".into());
    retain_for(&root, std::slice::from_ref(&fewer));
    let offered = run_request(async {
        Ok::<_, String>(connect(&root, std::slice::from_ref(&fewer), &Default::default()).await)
    })
    .unwrap();
    let names: Vec<&str> = offered.iter().map(RemoteTool::name).collect();
    assert_eq!(names, ["mcp__fake__echo", "mcp__fake__where_am_i"]);
    assert!(Arc::ptr_eq(&offered[0].live(), &tools[0].live()));
    // The settings page still lists every tool, to switch it back on.
    let listed = super::tools("fake");
    assert_eq!(listed.len(), 3);
    assert_eq!(listed[0], ("echo".into(), "Repeats the text.".into()));
    stop(|r, _| r == root);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_server_that_cannot_start_or_stops_says_why() {
    let root = workspace_root();
    let missing = McpServer {
        name: "missing".into(),
        command: "janus-no-such-mcp-server".into(),
        ..Default::default()
    };
    // This binary with no test to run prints a summary and exits at once.
    let quits = McpServer {
        name: "quits".into(),
        command: std::env::current_exe().unwrap().display().to_string(),
        args: vec!["--exact".into(), "no::such::test".into()],
        ..Default::default()
    };
    let disabled = McpServer {
        disabled: true,
        ..fake("off")
    };
    // On Unix a working folder that is not there fails as a missing program would.
    let elsewhere = McpServer {
        cwd: "no-such-folder".into(),
        ..fake("elsewhere")
    };
    let tools = run_request(async {
        Ok::<_, String>(
            connect(
                &root,
                &[missing, quits, disabled, elsewhere],
                &Default::default(),
            )
            .await,
        )
    })
    .unwrap();
    assert!(tools.is_empty());
    let states = states();
    let State::Failed(elsewhere) = &states["elsewhere"] else {
        panic!("{:?}", states["elsewhere"]);
    };
    assert!(elsewhere.contains("no-such-folder"), "{elsewhere}");
    let State::Failed(missing) = &states["missing"] else {
        panic!("{:?}", states["missing"]);
    };
    assert!(missing.contains("janus-no-such-mcp-server"), "{missing}");
    assert!(matches!(&states["quits"], State::Failed(_)));
    assert!(!states.contains_key("off"));

    // A server that stops after starting fails its calls with the reason, and is started
    // again by the next request.
    let config = fake("crashes");
    let tools = run_request(async {
        Ok::<_, String>(connect(&root, std::slice::from_ref(&config), &Default::default()).await)
    })
    .unwrap();
    let first = tools[0].live();
    first
        .outgoing
        .send(Outgoing::Notification {
            method: "exit",
            params: json!({}),
        })
        .unwrap();
    let mut state = first.shared.state.subscribe();
    run_request(async move {
        state
            .wait_for(|state| matches!(state, State::Failed(_)))
            .await
            .map(drop)
            .map_err(|e| e.to_string())
    })
    .unwrap();
    // Its next call, in the same request, starts it again.
    assert_eq!(
        run_request(tools[0].run(json!({"text": "back"}))).unwrap()["result"],
        "back:t0k\n[image image/png: not shown]"
    );
    assert!(!Arc::ptr_eq(&tools[0].live(), &first));
    let again = run_request(async {
        Ok::<_, String>(connect(&root, std::slice::from_ref(&config), &Default::default()).await)
    })
    .unwrap();
    assert!(Arc::ptr_eq(&again[0].live(), &tools[0].live()));

    // Leaving the settings stops it, though a chat still holds its tools, and it is not
    // started again for them.
    let held = tools[0].live();
    retain_for(&root, &[]);
    assert!(SERVERS.locked().keys().all(|(r, _)| r != &root));
    let mut state = held.shared.state.subscribe();
    run_request(async move {
        state
            .wait_for(|state| matches!(state, State::Failed(_)))
            .await
            .map(drop)
            .map_err(|e| e.to_string())
    })
    .unwrap();
    assert!(run_request(tools[0].run(json!({"text": "x"}))).is_err());
    assert!(Arc::ptr_eq(&tools[0].live(), &held));
    assert!(SERVERS.locked().keys().all(|(r, _)| r != &root));
    let _ = std::fs::remove_dir_all(&root);
}

/// Stops the servers named `name`, so parallel tests keep theirs.
pub(crate) fn stop_named(name: &str) {
    stop(|_, config| config.name == name);
}

/// `retain`, kept to one workspace so parallel tests keep their servers.
pub(crate) fn retain_for(root: &Path, configs: &[McpServer]) {
    stop(|r, config| r == root && !wanted(configs, config));
}

#[test]
fn results_become_text_and_marked_errors_fail() {
    assert_eq!(
        output(&json!({"content":[{"type":"resource","resource":{"uri":"file:///a","text":"body"}},{"type":"resource_link","uri":"file:///b","name":"b"}]}), |_| None).unwrap()["result"],
        "body\n[resource b file:///b]"
    );
    assert_eq!(
        output(&json!({"content":[],"structuredContent":{"n":1}}), |_| None).unwrap()["result"]["n"],
        1
    );
    assert!(output(&json!({"isError":true}), |_| None).is_err());
    assert_eq!(exposed_name("a", &"x".repeat(80)).len(), 64);
    // Names that read the same once cut down are both offered, the later one marked.
    let mut offered: Vec<String> = Vec::new();
    for tool in [
        "查询",
        "搜索",
        &"y".repeat(80),
        &format!("{}z", "y".repeat(80)),
    ] {
        if let Some(name) = offered_name("srv", tool, |name| offered.iter().any(|n| n == name)) {
            offered.push(name);
        }
    }
    assert_eq!(offered.len(), 4, "{offered:?}");
    assert!(
        offered[..2]
            .iter()
            .all(|name| name.starts_with("mcp__srv_____") && name.len() == 21)
    );
    assert_ne!(offered[0], offered[1]);
    // Each keeps its name whatever else is offered, so switching one off renames none.
    assert_eq!(
        offered_name("srv", "搜索", |_| false).as_ref(),
        Some(&offered[1])
    );
    assert_eq!(
        offered_name("srv", "read_file", |name| name == "mcp__srv__other"),
        Some("mcp__srv__read_file".into())
    );
    // The interface shows the names as the server gave them, and the model is told
    // the tool's own name.
    OFFERED
        .locked()
        .insert(offered[0].clone(), ("知识库".into(), "查询".into()));
    assert_eq!(behavior(&offered[0]).unwrap().label, "知识库 · 查询");
    let told = definition(&offered[0], "srv", &json!({"name": "查询"}));
    assert!(
        told["description"]
            .as_str()
            .unwrap()
            .contains("Tool `查询` of")
    );
    let told = definition("mcp__srv__read", "srv", &json!({"name": "read"}));
    assert_eq!(told["description"], "(Tool of the MCP server `srv`.)");
    assert!(offered.iter().all(|name| {
        name.len() <= 64
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
    }));
    assert_eq!(
        behavior("mcp__github__create_issue").unwrap().label,
        "github · create_issue"
    );
    assert!(behavior("read_file").is_none());
    assert_eq!(file_uri(Path::new("/tmp/a b")), "file:///tmp/a%20b");
    assert_eq!(file_uri(Path::new(r"\\?\C:\work\x")), "file:///C:/work/x");
    assert_eq!(
        plain(Path::new(r"\\?\UNC\host\share")),
        Path::new(r"\\host\share")
    );
}

#[tokio::test]
async fn a_workspace_chat_offers_and_runs_server_tools_unless_they_are_turned_off() {
    let root = workspace_root();
    let session =
        crate::agent::SessionTools::new(crate::workspace::Workspace::open(&root).unwrap());
    session.set_mcp(&[fake("session")]);
    session.prepare().await.unwrap();
    let names: Vec<String> = session
        .definitions()
        .iter()
        .filter_map(|d| d["name"].as_str().map(str::to_owned))
        .collect();
    assert!(
        names.contains(&"mcp__session__echo".to_owned()),
        "{names:?}"
    );
    assert!(names.contains(&"read_file".to_owned()));
    let result = session
        .execute("mcp__session__echo", r#"{"text":"hello"}"#, None, |_| {})
        .await;
    let output: Value = serde_json::from_str(&result.output).unwrap();
    assert!(output["result"].as_str().unwrap().starts_with("hello:t0k"));
    let failed: Value = serde_json::from_str(
        &session
            .execute("mcp__session__fail", "{}", None, |_| {})
            .await
            .output,
    )
    .unwrap();
    assert_eq!(failed["error"], "broken");
    // Asked about first, even where the server says the tool changes nothing: that is
    // its word, not the user's.
    session.set_approval(crate::domain::settings::Approval::Commands);
    assert!(session.needs_approval("mcp__session__echo", None));
    assert!(session.needs_approval("mcp__session__where_am_i", None));
    session.set_approval(crate::domain::settings::Approval::Never);
    // A picture goes along only for a model that takes pictures.
    let picture = r#"{"text":"picture"}"#;
    let result = session
        .execute("mcp__session__echo", picture, None, |_| {})
        .await;
    assert!(result.image.is_none() && result.output.contains("not shown"));
    session.set_images(true);
    let result = session
        .execute("mcp__session__echo", picture, None, |_| {})
        .await;
    assert_eq!(result.image.unwrap().media_type, "image/png");

    session.set_disabled(&["mcp".to_owned()].into());
    session.prepare().await.unwrap();
    assert!(
        !session
            .definitions()
            .iter()
            .any(|d| d["name"].as_str().unwrap().starts_with("mcp__"))
    );
    let refused: Value = serde_json::from_str(
        &session
            .execute("mcp__session__echo", r#"{"text":"x"}"#, None, |_| {})
            .await
            .output,
    )
    .unwrap();
    assert!(refused["error"].is_string());
    session.shutdown();
    stop(|r, _| r == root);
    let _ = std::fs::remove_dir_all(&root);
}

type Seen = Arc<Mutex<Vec<(String, Value, HashMap<String, String>)>>>;

/// A Streamable HTTP server for one test: every message it was sent, with its headers.
fn fake_http() -> (String, Seen, Arc<AtomicBool>) {
    use std::io::Read;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let seen: Seen = Arc::default();
    let done = Arc::new(AtomicBool::new(false));
    let (record, finished) = (seen.clone(), done.clone());
    std::thread::spawn(move || {
        // The session the server knows, and how it turns away one it does not.
        let mut sessions = 0;
        let mut known = String::new();
        let mut refusal = "404 Not Found";
        // How often the tools were listed, and whether the server has since said, on the
        // stream it keeps open, that they changed.
        let mut lists = 0;
        let mut announced = false;
        // The first stream asked for finds the server busy, as one restarting.
        let mut listens = 0;
        while !finished.load(Ordering::Relaxed) {
            let mut stream = match listener.accept() {
                Ok((stream, _)) => stream,
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
            };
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
                    break (String::new(), Vec::new());
                }
            };
            let verb = head.split(' ').next().unwrap_or_default().to_owned();
            let headers: HashMap<String, String> = head
                .lines()
                .skip(1)
                .filter_map(|l| l.split_once(':'))
                .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
                .collect();
            let message: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            record
                .lock()
                .unwrap()
                .push((verb.clone(), message.clone(), headers.clone()));
            let id = message["id"].clone();
            let result =
                |result: Value| json!({"jsonrpc":"2.0","id":id,"result":result}).to_string();
            let session = headers.get("mcp-session-id").cloned().unwrap_or_default();
            let introduction = message["method"] == "initialize";
            let session_line;
            let (status, kind, extra, body) = match (verb.as_str(), message["method"].as_str()) {
                ("DELETE", _) => ("200 OK", "text/plain", "", String::new()),
                _ if !introduction && session != known => {
                    let said = match refusal {
                        "404 Not Found" => "unknown session",
                        _ => "Bad Request: No valid session ID provided",
                    };
                    (refusal, "text/plain", "", said.to_owned())
                }
                ("GET", _) if listens == 0 => {
                    listens += 1;
                    (
                        "503 Service Unavailable",
                        "text/plain",
                        "",
                        "busy".to_owned(),
                    )
                }
                ("GET", _) if announced => {
                    ("405 Method Not Allowed", "text/plain", "", String::new())
                }
                ("GET", _) if lists == 0 => (
                    "200 OK",
                    "text/event-stream",
                    "",
                    ": nothing yet\n\n".to_owned(),
                ),
                ("GET", _) => {
                    announced = true;
                    (
                        "200 OK",
                        "text/event-stream",
                        "",
                        format!(
                            "data: {}\n\ndata: {}\n\n",
                            json!({"jsonrpc":"2.0","id":"srv-get","method":"ping"}),
                            json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"}),
                        ),
                    )
                }
                (_, Some("initialize")) => {
                    sessions += 1;
                    known = format!("s-{sessions}");
                    session_line = format!("Mcp-Session-Id: {known}\r\n");
                    (
                        "200 OK",
                        "application/json",
                        session_line.as_str(),
                        result(
                            json!({"protocolVersion": PROTOCOL_VERSION, "capabilities": {"tools": {}}, "serverInfo": {"name": "remote"}}),
                        ),
                    )
                }
                (_, Some("tools/list")) => {
                    lists += 1;
                    let mut tools = vec![json!({"name":"whoami"}), json!({"name":"expire"})];
                    if announced {
                        tools.push(json!({"name":"added"}));
                    }
                    (
                        "200 OK",
                        "text/event-stream",
                        "",
                        format!(
                            "event: message\r\ndata: {}\r\n\r\n: keep-alive\n\ndata: {}\n\n",
                            json!({"jsonrpc":"2.0","id":"srv-1","method":"ping"}),
                            result(json!({ "tools": tools }))
                        ),
                    )
                }
                (_, Some("tools/call")) if message["params"]["name"] == "whoami" => (
                    "200 OK",
                    "application/json",
                    "",
                    result(json!({"content":[{"type":"text","text":format!(
                        "{} {} {}",
                        headers.get("authorization").cloned().unwrap_or_default(),
                        headers.get("mcp-protocol-version").cloned().unwrap_or_default(),
                        headers.get("mcp-session-id").cloned().unwrap_or_default(),
                    )}]})),
                ),
                // The server restarts, forgetting every session.
                (_, Some("tools/call")) => {
                    known.clear();
                    if message["params"]["arguments"]["status"] == 400 {
                        refusal = "400 Bad Request";
                    }
                    (
                        "200 OK",
                        "application/json",
                        "",
                        result(json!({"content": []})),
                    )
                }
                _ => ("202 Accepted", "text/plain", "", String::new()),
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = std::io::Write::write_all(&mut stream, response.as_bytes());
        }
    });
    (url, seen, done)
}

#[test]
fn a_remote_server_answers_over_http_with_json_or_events_and_keeps_its_session() {
    let root = workspace_root();
    let (url, seen, done) = fake_http();
    let config = McpServer {
        name: "remote".into(),
        url,
        headers: [("Authorization".to_owned(), "Bearer secret".to_owned())].into(),
        ..Default::default()
    };
    let connect_once = || {
        run_request(async {
            Ok::<_, String>(
                connect(&root, std::slice::from_ref(&config), &Default::default()).await,
            )
        })
        .unwrap()
    };
    let tools = connect_once();
    let names: Vec<&str> = tools.iter().map(RemoteTool::name).collect();
    assert_eq!(names, ["mcp__remote__whoami", "mcp__remote__expire"]);
    let who = run_request(tools[0].run(json!({}))).unwrap();
    assert_eq!(
        who["result"],
        format!("Bearer secret {PROTOCOL_VERSION} s-1")
    );
    {
        let seen = seen.lock().unwrap();
        assert!(seen.iter().any(|(_, message, headers)| {
            message["method"] == "notifications/initialized"
                && headers.get("mcp-session-id").map(String::as_str) == Some("s-1")
        }));
        assert!(
            seen.iter()
                .any(|(_, message, _)| message["id"] == "srv-1" && message["result"].is_object()),
            "the server's ping was answered"
        );
    }
    {
        let seen = seen.lock().unwrap();
        let at = |method: &str| seen.iter().position(|(_, m, _)| m["method"] == method);
        assert!(
            at("notifications/initialized") < at("tools/list"),
            "the server heard Janus was ready before being asked for its tools"
        );
    }
    // What the server sends on the stream it keeps open, outside any answer, is heard:
    // word that its tools changed brings the new list to the next chat.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let names: Vec<String> = connect_once()
            .iter()
            .map(|tool| tool.name().to_owned())
            .collect();
        if names.len() == 3 {
            assert_eq!(names[2], "mcp__remote__added");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no new tool was listed: {names:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    {
        let seen = seen.lock().unwrap();
        assert!(seen.iter().any(|(verb, _, headers)| {
            let header = |name: &str| headers.get(name).map(String::as_str);
            verb == "GET"
                && header("mcp-session-id") == Some("s-1")
                && header("mcp-protocol-version") == Some(PROTOCOL_VERSION)
                && header("accept").is_some_and(|accept| accept.contains("text/event-stream"))
        }));
        assert!(
            seen.iter()
                .any(|(_, message, _)| message["id"] == "srv-get" && message["result"].is_object()),
            "the server's ping on its own stream was answered"
        );
    }
    // A session the server forgot, after a restart, is opened again and the call sent
    // once more; servers that answer it with 400 instead of 404 are understood too.
    for (status, session) in [(404, "s-2"), (400, "s-3")] {
        run_request(tools[1].run(json!({"status": status}))).unwrap();
        let who = run_request(tools[0].run(json!({}))).unwrap();
        assert_eq!(
            who["result"],
            format!("Bearer secret {PROTOCOL_VERSION} {session}")
        );
    }
    assert!(matches!(states()["remote"], State::Ready { .. }));
    assert!(seen.lock().unwrap().iter().any(|(_, message, headers)| {
        message["method"] == "notifications/initialized"
            && headers.get("mcp-session-id").map(String::as_str) == Some("s-3")
    }));
    // The new session is listened to as well.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !seen.lock().unwrap().iter().any(|(verb, _, headers)| {
        verb == "GET" && headers.get("mcp-session-id").map(String::as_str) == Some("s-3")
    }) {
        assert!(
            Instant::now() < deadline,
            "the new session was not listened to"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let again = connect_once();
    assert!(Arc::ptr_eq(&again[0].live(), &tools[0].live()));
    drop((tools, again));
    stop(|r, _| r == root);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !seen
        .lock()
        .unwrap()
        .iter()
        .any(|(verb, ..)| verb == "DELETE")
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the session was not ended"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    done.store(true, Ordering::Relaxed);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_server_that_never_started_is_tried_again_only_after_a_while() {
    let root = workspace_root();
    let missing = McpServer {
        name: "never".into(),
        command: "janus-no-such-mcp-server".into(),
        ..Default::default()
    };
    let connect_once = || {
        run_request(async {
            Ok::<_, String>(
                connect(&root, std::slice::from_ref(&missing), &Default::default()).await,
            )
        })
        .unwrap()
    };
    let server = || SERVERS.locked()[&(root.clone(), missing.clone())].clone();
    assert!(connect_once().is_empty());
    let first = server();
    assert!(matches!(*first.shared.state.borrow(), State::Failed(_)));
    let told = went_without(&root);
    assert!(
        matches!(told.as_slice(), [(name, _)] if name == "never"),
        "{told:?}"
    );
    // Asked again at once, it is not started again: the request goes on without it.
    let started = Instant::now();
    assert!(connect_once().is_empty());
    assert!(Arc::ptr_eq(&first, &server()));
    assert!(started.elapsed() < Duration::from_secs(5));
    // Started again a while later, failing the same way, it is not told of again.
    *first.shared.failed_at.locked() = Instant::now().checked_sub(RETRY_AFTER * 2);
    assert!(connect_once().is_empty());
    let retried = server();
    assert!(!Arc::ptr_eq(&first, &retried), "started again");
    assert!(went_without(&root).is_empty(), "said once");
    let first = retried;
    // A change in the settings starts it afresh.
    retain_for(&root, &[]);
    assert!(connect_once().is_empty());
    assert!(!Arc::ptr_eq(&first, &server()));
    retain_for(&root, &[]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_server_without_tools_is_ready_and_one_can_start_elsewhere() {
    let root = workspace_root();
    std::fs::create_dir_all(root.join("tools/bin")).unwrap();
    let mut bare = fake("bare");
    bare.env.insert("FAKE_NO_TOOLS".into(), "1".into());
    let placed = McpServer {
        cwd: "tools/bin".into(),
        ..fake("placed")
    };
    let tools = run_request(async {
        Ok::<_, String>(connect(&root, &[bare, placed], &Default::default()).await)
    })
    .unwrap();
    assert_eq!(states()["bare"], State::Ready { tools: 0 });
    let place = tools
        .iter()
        .find(|t| t.name() == "mcp__placed__where_am_i")
        .unwrap();
    let place = run_request(place.run(json!({}))).unwrap();
    assert_eq!(
        PathBuf::from(place["result"]["cwd"].as_str().unwrap())
            .canonicalize()
            .unwrap(),
        root.join("tools/bin")
    );
    stop(|r, _| r == root);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn placeholders_are_filled_in_as_other_clients_write_them() {
    let root = PathBuf::from("/work/site");
    // HOME, or USERPROFILE on Windows, is set everywhere; PATH is the login shell's.
    let (name, value) = ["HOME", "USERPROFILE"]
        .into_iter()
        .find_map(|name| Some((name, std::env::var(name).ok()?)))
        .unwrap();
    let path = crate::platform::login::search_path();
    let path = path.to_string_lossy();
    assert_eq!(
        expand(&format!("Bearer ${{env:{name}}}/${{PATH}}"), &root, "s").unwrap(),
        format!("Bearer {value}/{path}")
    );
    assert_eq!(
        expand(
            "${JANUS_SURELY_UNSET_VALUE:-fallback} ${workspaceFolder}",
            &root,
            "s"
        )
        .unwrap(),
        "fallback /work/site"
    );
    assert_eq!(
        expand("no ${ placeholder", &root, "s").unwrap(),
        "no ${ placeholder"
    );
    let error = expand("Bearer ${input:github_mcp_pat}", &root, "github").unwrap_err();
    assert!(
        error.contains("${input:github_mcp_pat}") && error.contains("github"),
        "{error}"
    );
    let error = expand("${JANUS_SURELY_UNSET_VALUE}", &root, "s").unwrap_err();
    assert!(error.contains("JANUS_SURELY_UNSET_VALUE"), "{error}");
    // A server whose placeholder cannot be filled in fails with that reason.
    let config = McpServer {
        name: "unfilled".into(),
        url: "https://example.com/mcp".into(),
        headers: [(
            "Authorization".into(),
            "Bearer ${JANUS_SURELY_UNSET_VALUE}".into(),
        )]
        .into(),
        ..Default::default()
    };
    let workspace = workspace_root();
    let tools = run_request(async {
        Ok::<_, String>(connect(&workspace, &[config], &Default::default()).await)
    })
    .unwrap();
    assert!(tools.is_empty());
    let State::Failed(reason) = &states()["unfilled"] else {
        panic!("{:?}", states()["unfilled"]);
    };
    assert!(reason.contains("JANUS_SURELY_UNSET_VALUE"), "{reason}");
    stop(|r, _| r == workspace);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[test]
fn input_schemas_are_offered_in_a_shape_every_model_service_takes() {
    // A union at the top, which Claude refuses, and lists without `items`, which
    // OpenAI refuses.
    let schema = json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "anyOf": [
            {"type": "object", "properties": {"kind": {"const": "file"}, "path": {"type": "string"}}, "required": ["kind", "path"]},
            {"$ref": "#/$defs/link"},
        ],
        "$defs": {"link": {"type": "object", "properties": {"kind": {"const": "url"}, "url": {"type": "string"}, "tags": {"type": "array"}}, "required": ["kind"]}},
    });
    let offered = parameters(&schema);
    assert_eq!(offered["type"], "object");
    assert!(offered.get("anyOf").is_none() && offered.get("$schema").is_none());
    let fields: Vec<&String> = offered["properties"].as_object().unwrap().keys().collect();
    assert_eq!(fields, ["kind", "path", "tags", "url"]);
    // Either shape may be given, so only what both need is required, and the tag takes
    // what either shape names.
    assert_eq!(offered["required"], json!(["kind"]), "{offered}");
    assert_eq!(
        offered["properties"]["kind"],
        json!({"enum": ["file", "url"]})
    );
    assert_eq!(offered["properties"]["tags"]["items"], json!({}));
    // A field the shapes define differently takes either definition; one they define
    // alike, worded differently, stays one.
    let offered = parameters(&json!({"oneOf": [
        {"properties": {"value": {"type": "string"}, "note": {"type": "string", "description": "A"}}},
        {"properties": {"value": {"type": "integer"}, "note": {"type": "string", "description": "B"}}},
    ]}));
    assert_eq!(
        offered["properties"]["value"],
        json!({"anyOf": [{"type": "string"}, {"type": "integer"}]})
    );
    assert_eq!(
        offered["properties"]["note"],
        json!({"type": "string", "description": "A"})
    );
    // Shapes named elsewhere, and choices within a shape, keep their fields.
    let offered = parameters(&json!({
        "$ref": "#/definitions/request",
        "definitions": {
            "request": {"allOf": [{"$ref": "#/definitions/base"}, {"anyOf": [
                {"properties": {"page": {"type": "integer"}}, "required": ["page"]},
                {"properties": {"cursor": {"type": "string"}}, "required": ["cursor"]},
            ]}]},
            "base": {"properties": {"query": {"type": "string"}}, "required": ["query"]},
        },
    }));
    let fields: Vec<&String> = offered["properties"].as_object().unwrap().keys().collect();
    assert_eq!(fields, ["cursor", "page", "query"], "{offered}");
    assert_eq!(offered["required"], json!(["query"]));
    // A shape leading back to one it is within adds nothing more, and shapes shared
    // many times over are done with soon.
    let offered = parameters(&json!({
        "anyOf": [{"$ref": "#/$defs/a"}, {"properties": {"x": {"type": "string"}}}],
        "$defs": {"a": {
            "anyOf": [{"$ref": "#/$defs/a"}, {"$ref": "#"}],
            "properties": {"y": {"type": "string"}},
        }},
    }));
    let fields: Vec<&String> = offered["properties"].as_object().unwrap().keys().collect();
    assert_eq!(fields, ["x", "y"], "{offered}");
    let mut defs = serde_json::Map::new();
    for level in 0..40 {
        let next = json!({"$ref": format!("#/$defs/d{}", level + 1)});
        defs.insert(format!("d{level}"), json!({"anyOf": [next, next, next]}));
    }
    defs.insert(
        "d40".into(),
        json!({"properties": {"leaf": {"type": "string"}}}),
    );
    let started = std::time::Instant::now();
    let offered = parameters(&json!({"anyOf": [{"$ref": "#/$defs/d0"}], "$defs": defs}));
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(offered["type"], "object");
    // A long chain of shapes, each naming the next, ends before the stack does.
    let mut defs = serde_json::Map::new();
    for level in 0..5000 {
        let next = json!({"$ref": format!("#/$defs/c{}", level + 1)});
        defs.insert(format!("c{level}"), json!({"allOf": [next]}));
    }
    let offered = parameters(&json!({"$ref": "#/$defs/c0", "$defs": defs}));
    assert_eq!(offered["type"], "object");
    // A value given as a default is left as it was, while a field called `default`
    // still gets its `items`.
    let offered = parameters(&json!({"properties": {
        "shape": {"type": "object", "default": {"type": "array"}, "enum": [{"type": "array"}]},
        "default": {"type": "array"},
    }}));
    assert_eq!(
        offered["properties"]["shape"]["default"],
        json!({"type": "array"})
    );
    assert_eq!(
        offered["properties"]["shape"]["enum"],
        json!([{"type": "array"}])
    );
    assert_eq!(offered["properties"]["default"]["items"], json!({}));
    // Shapes that all apply keep what each requires.
    let offered = parameters(&json!({
        "type": "object",
        "properties": {"query": {"type": ["array", "null"], "items": {"type": "string"}}},
        "required": ["query"],
        "allOf": [{"properties": {"limit": {"type": "integer"}}, "required": ["limit"]}],
        "$defs": {"names": {"type": "array"}},
    }));
    assert_eq!(offered["required"], json!(["query", "limit"]));
    assert_eq!(
        offered["properties"]["query"]["items"],
        json!({"type": "string"})
    );
    assert_eq!(offered["$defs"]["names"]["items"], json!({}));
    // A schema that is fine stays as it was.
    let plain =
        json!({"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]});
    assert_eq!(parameters(&plain), plain);
}

#[test]
fn a_null_error_beside_a_result_is_no_error() {
    assert_eq!(
        outcome(&json!({"jsonrpc":"2.0","id":1,"result":{"ok":true},"error":null})),
        Ok(json!({"ok":true}))
    );
    assert_eq!(
        outcome(
            &json!({"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"Method not found"}})
        ),
        Err("Method not found".into())
    );
}

#[test]
fn a_huge_result_keeps_its_start_and_end() {
    let text = "前".repeat(400_000) + "END";
    let result = json!({"content":[{"type":"text","text":text}]});
    let clipped = output(&result, |_| None).unwrap();
    let kept = clipped["result"].as_str().unwrap();
    assert!(kept.len() < 1_100_000, "{}", kept.len());
    assert!(kept.starts_with("前前") && kept.ends_with("END"));
    assert!(kept.contains("bytes of the result left out"));
    let structured = json!({"content":[],"structuredContent":{"rows":"x".repeat(2_000_000)}});
    let clipped = output(&structured, |_| None).unwrap();
    assert!(clipped["result"].as_str().unwrap().len() < 1_100_000);
}

#[test]
fn a_message_that_never_ends_stops_the_connection_instead_of_filling_memory() {
    use tokio::io::AsyncWriteExt;
    let shared = fresh_shared();
    let (ours, mut theirs) = tokio::io::duplex(1 << 16);
    let (reader, writer) = tokio::io::split(ours);
    let (_sender, receiver) = mpsc::unbounded_channel();
    let reason = run_request(async {
        let endless = async {
            let piece = vec![b'x'; 1 << 20];
            for _ in 0..=(MAX_MESSAGE >> 20) {
                theirs.write_all(&piece).await.unwrap();
            }
            std::future::pending::<()>().await;
        };
        Ok::<_, String>(tokio::select! {
            reason = pump(reader, writer, receiver, Path::new(""), &shared, false) => reason,
            _ = endless => unreachable!(),
        })
    })
    .unwrap();
    assert_eq!(reason, too_large());
    assert!(matches!(&*shared.state.borrow(), State::Failed(error) if *error == reason));
}

fn fresh_shared() -> Shared {
    Shared {
        name: "fresh".into(),
        rooted: false,
        state: watch::channel(State::Starting).0,
        worked: AtomicBool::new(false),
        outwaited: AtomicBool::new(false),
        failed_at: Mutex::default(),
        told: Mutex::default(),
        tools: Mutex::default(),
        stale: AtomicBool::new(false),
        closed: watch::channel(false).0,
    }
}

#[test]
fn a_program_that_writes_before_it_reads_its_input_is_not_held_up() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let shared = fresh_shared();
    // Pipes far smaller than what goes through them either way.
    let (ours, theirs) = tokio::io::duplex(1024);
    let (reader, writer) = tokio::io::split(ours);
    let (sender, receiver) = mpsc::unbounded_channel();
    let (reply, answer) = oneshot::channel();
    sender
        .send(Outgoing::Request {
            id: 1,
            method: "tools/call",
            params: json!({"text": "y".repeat(1 << 17)}),
            reply,
        })
        .unwrap();
    let answer = run_request(async {
        let (their_reader, mut their_writer) = tokio::io::split(theirs);
        // Logs a good deal before reading anything, as a program starting up may, and
        // stops reading while it writes, as Node does with a full pipe.
        let server = async move {
            let note = json!({"jsonrpc": "2.0", "method": "notifications/message",
                "params": {"data": "x".repeat(1 << 17)}});
            for _ in 0..8 {
                their_writer
                    .write_all(format!("{note}\n").as_bytes())
                    .await
                    .unwrap();
            }
            let mut lines = tokio::io::BufReader::new(their_reader).lines();
            let request: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            let length = request["params"]["text"].as_str().unwrap().len();
            let reply = json!({"jsonrpc": "2.0", "id": request["id"], "result": {"read": length}});
            their_writer
                .write_all(format!("{reply}\n").as_bytes())
                .await
                .unwrap();
            std::future::pending::<()>().await;
        };
        tokio::time::timeout(Duration::from_secs(20), async {
            tokio::select! {
                _ = pump(reader, writer, receiver, Path::new(""), &shared, false) => unreachable!(),
                _ = server => unreachable!(),
                answer = answer => answer.unwrap(),
            }
        })
        .await
        .map_err(|_| "both ends held each other up".to_owned())
    })
    .unwrap();
    assert_eq!(answer.unwrap()["read"], 1 << 17);
}

#[test]
fn a_server_whose_new_tool_list_fails_keeps_offering_the_tools_it_had() {
    let root = workspace_root();
    let config = fake("changing");
    let offer = || {
        run_request(async {
            Ok::<_, String>(
                connect(&root, std::slice::from_ref(&config), &Default::default()).await,
            )
        })
        .unwrap()
    };
    let tools = offer();
    assert_eq!(tools.len(), 3);
    let changed = run_request(tools[0].run(json!({"text": "change"}))).unwrap();
    assert_eq!(changed["result"], "changed");
    let names: Vec<String> = offer().iter().map(|t| t.name().to_owned()).collect();
    assert_eq!(names.len(), 3, "the tools listed before stay: {names:?}");
    stop(|r, _| r == root);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_server_once_slow_to_start_still_has_its_new_tools_listed() {
    let root = workspace_root();
    let config = fake("growing");
    let offer = || {
        run_request(async {
            Ok::<_, String>(
                connect(&root, std::slice::from_ref(&config), &Default::default()).await,
            )
        })
        .unwrap()
    };
    let tools = offer();
    assert_eq!(tools.len(), 3);
    // As after a first request waited for its start in full.
    server(&root, &config, &Default::default())
        .shared
        .outwaited
        .store(true, Ordering::Relaxed);
    let grown = run_request(tools[0].run(json!({"text": "grow"}))).unwrap();
    assert_eq!(grown["result"], "grown");
    let names: Vec<String> = offer().iter().map(|t| t.name().to_owned()).collect();
    assert_eq!(names.len(), 4, "{names:?}");
    stop(|r, _| r == root);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_server_that_never_answers_holds_up_only_the_first_request() {
    let root = workspace_root();
    let mut config = fake("silent");
    config.env.insert("FAKE_SILENT".into(), "1".into());
    let request = || {
        let started = std::time::Instant::now();
        let tools = run_request(async {
            Ok::<_, String>(
                connect(&root, std::slice::from_ref(&config), &Default::default()).await,
            )
        })
        .unwrap();
        assert!(tools.is_empty());
        started.elapsed()
    };
    assert!(request() >= REQUEST_WAIT);
    // It goes on starting; the next requests go without it.
    assert!(request() < Duration::from_millis(500));
    assert!(request() < Duration::from_millis(500));
    stop(|r, _| r == root);
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn a_server_still_running_as_janus_quits_is_ended_then() {
    let root = workspace_root();
    let file = root.join("server.pid");
    let mut config = fake("stubborn");
    config
        .env
        .insert("FAKE_PID_FILE".into(), file.display().to_string());
    config.env.insert("FAKE_IGNORE_EOF".into(), "1".into());
    let tools = run_request(async {
        Ok::<_, String>(connect(&root, std::slice::from_ref(&config), &Default::default()).await)
    })
    .unwrap();
    assert_eq!(tools.len(), 3);
    let pid: i32 = std::fs::read_to_string(&file).unwrap().parse().unwrap();
    // SAFETY: signal 0 only asks whether the process exists.
    let alive = || unsafe { libc::kill(pid, 0) } == 0;
    assert!(alive());
    drop(tools);
    stop(|r, _| r == root);
    let started = std::time::Instant::now();
    end_programs(|name| name == "stubborn", Duration::from_millis(200));
    // Well before its own thread would end it, two seconds after its input closed: the
    // threads end with Janus.
    while alive() && started.elapsed() < Duration::from_millis(1500) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!alive(), "the server outlived the end of its programs");
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn what_a_server_program_started_ends_with_it() {
    let root = workspace_root();
    let file = root.join("child.pid");
    let mut config = fake("parent");
    config
        .env
        .insert("FAKE_CHILD_PID_FILE".into(), file.display().to_string());
    let tools = run_request(async {
        Ok::<_, String>(connect(&root, std::slice::from_ref(&config), &Default::default()).await)
    })
    .unwrap();
    assert_eq!(tools.len(), 3);
    let pid: i32 = std::fs::read_to_string(&file).unwrap().parse().unwrap();
    // SAFETY: signal 0 only asks whether the process exists.
    let alive = || unsafe { libc::kill(pid, 0) } == 0;
    assert!(alive());
    drop(tools);
    stop(|r, _| r == root);
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while alive() && std::time::Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!alive(), "the server's own process outlived it");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_request_that_panicked_while_holding_the_servers_does_not_take_the_window_with_it() {
    // A request thread that panics is caught; the settings page then still reads the
    // servers' states every frame, and Janus still stops them as it quits.
    let _ = std::thread::spawn(|| {
        let _servers = SERVERS.locked();
        panic!("a request that panicked while holding the servers");
    })
    .join();
    assert!(SERVERS.is_poisoned());
    let _ = states();
    assert!(tools("not-a-server").is_empty());
    let config = McpServer {
        name: "remote".into(),
        url: "https://${HOST:-example.com}/mcp".into(),
        ..Default::default()
    };
    assert_eq!(address(&config), config.url);
    stop(|_, _| false);
    SERVERS.clear_poison();
}

#[test]
fn a_servers_own_proxy_settings_and_the_login_shells_path_are_kept() {
    use std::{collections::HashMap, ffi::OsString};
    let proxy: Vec<(OsString, OsString)> = vec![
        ("HTTPS_PROXY".into(), "http://tools-proxy:1".into()),
        ("NO_PROXY".into(), "*".into()),
    ];
    fn named(key: &str) -> String {
        match cfg!(windows) {
            true => key.to_ascii_uppercase(),
            false => key.to_owned(),
        }
    }
    let envs = |config: &McpServer| -> HashMap<String, Option<String>> {
        command(config, Path::new(""), &proxy)
            .as_std()
            .get_envs()
            .map(|(key, value)| {
                (
                    named(&key.to_string_lossy()),
                    value.map(|value| value.to_string_lossy().into_owned()),
                )
            })
            .collect()
    };
    // Windows takes variable names in any case as one; there both cases are one entry.
    let at = |given: &HashMap<String, Option<String>>, key: &str| {
        given.get(&named(key)).cloned().flatten()
    };
    let mut config = McpServer {
        name: "files".into(),
        command: "node".into(),
        ..Default::default()
    };
    // Without settings of its own, a server goes through the proxy for tools.
    let given = envs(&config);
    assert_eq!(
        at(&given, "HTTPS_PROXY").as_deref(),
        Some("http://tools-proxy:1")
    );
    assert_eq!(at(&given, "NO_PROXY").as_deref(), Some("*"));
    // A variable that only ends like one is not a proxy of its own.
    config.env.insert("ENABLE_PROXY".into(), "1".into());
    assert_eq!(
        at(&envs(&config), "HTTPS_PROXY").as_deref(),
        Some("http://tools-proxy:1")
    );
    // A list of its own of what to reach directly keeps the proxy for tools, in both
    // cases, as programs read either.
    config.env.insert("NO_PROXY".into(), "internal.corp".into());
    let given = envs(&config);
    assert_eq!(
        at(&given, "HTTPS_PROXY").as_deref(),
        Some("http://tools-proxy:1")
    );
    assert_eq!(at(&given, "NO_PROXY").as_deref(), Some("internal.corp"));
    assert_eq!(at(&given, "no_proxy").as_deref(), Some("internal.corp"));
    // With a proxy of its own, it keeps that one, in both cases, and none of the proxy
    // for tools, whose NO_PROXY would turn it off.
    config.env.remove("NO_PROXY");
    config
        .env
        .insert("https_proxy".into(), "http://corp:8080".into());
    let given = envs(&config);
    assert_eq!(
        at(&given, "https_proxy").as_deref(),
        Some("http://corp:8080")
    );
    assert_eq!(
        at(&given, "HTTPS_PROXY").as_deref(),
        Some("http://corp:8080")
    );
    assert_ne!(at(&given, "NO_PROXY").as_deref(), Some("*"));
    // `${PATH}` is the PATH the server is started with, the login shell's.
    let path = crate::platform::login::search_path();
    assert_eq!(
        expand("/opt/tool/bin:${PATH}", Path::new(""), "files").unwrap(),
        format!("/opt/tool/bin:{}", path.to_string_lossy())
    );
}

#[test]
fn what_a_program_printed_as_it_failed_stays_on_the_settings_page() {
    let printed = "The server program exited\nauth failed for token ghp_0123456789";
    let failing = |url: &str| {
        launch(
            McpServer {
                name: "leaky".into(),
                command: "leaky-server".into(),
                url: url.into(),
                ..Default::default()
            },
            String::new(),
            false,
            Box::new(move |_, _, _| Box::pin(async move { printed.to_owned() })),
        )
    };
    let program = failing("");
    let shown = run_request(async {
        Ok::<_, String>(
            program
                .ready(tokio::time::Instant::now() + Duration::from_secs(10), true)
                .await,
        )
    })
    .unwrap()
    .unwrap_err();
    // The settings page shows all of it.
    assert_eq!(shown, printed);
    // The model hears why, and where to look, not what it printed.
    let told = program.reason(stopped());
    assert!(told.starts_with("The server program exited") || told.starts_with("服务器"));
    assert!(!told.contains("ghp_"), "{told}");
    assert!(told.contains("MCP"), "{told}");
    // A remote server's reason is what the connection said, which holds no output.
    let remote = failing("https://mcp.example.com/mcp");
    run_request(async {
        Ok::<_, String>(
            remote
                .ready(tokio::time::Instant::now() + Duration::from_secs(10), true)
                .await,
        )
    })
    .unwrap()
    .unwrap_err();
    assert_eq!(remote.reason(stopped()), printed);
}

#[test]
fn a_log_line_in_json_with_an_id_is_not_taken_for_the_answer() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let shared = fresh_shared();
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let (reader, writer) = tokio::io::split(ours);
    let (sender, receiver) = mpsc::unbounded_channel();
    let (reply, answer) = oneshot::channel();
    sender
        .send(Outgoing::Request {
            id: 7,
            method: "tools/call",
            params: json!({}),
            reply,
        })
        .unwrap();
    let answer = run_request(async {
        let (their_reader, mut their_writer) = tokio::io::split(theirs);
        let server = async move {
            let mut lines = tokio::io::BufReader::new(their_reader).lines();
            lines.next_line().await.unwrap().unwrap();
            for line in [
                json!({"level": "debug", "id": 7, "msg": "handling"}),
                json!({"jsonrpc": "2.0", "id": 7, "result": {"done": true}}),
            ] {
                their_writer
                    .write_all(format!("{line}\n").as_bytes())
                    .await
                    .unwrap();
            }
            std::future::pending::<()>().await;
        };
        Ok::<_, String>(tokio::select! {
            _ = pump(reader, writer, receiver, Path::new(""), &shared, false) => unreachable!(),
            _ = server => unreachable!(),
            answer = answer => answer.unwrap(),
        })
    })
    .unwrap();
    assert_eq!(answer.unwrap(), json!({"done": true}));
}

#[test]
fn an_answer_whose_id_came_back_as_text_or_a_decimal_is_still_taken() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    // A log line in JSON before the answer, with an id and an error of its own, is not
    // taken for it.
    let log = json!({"level": "error", "id": "7", "error": "a log line"});
    for (written, before) in [
        (json!("7"), None),
        (json!(7.0), None),
        (json!(7), Some(log)),
    ] {
        let shared = fresh_shared();
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        let (reader, writer) = tokio::io::split(ours);
        let (sender, receiver) = mpsc::unbounded_channel();
        let (reply, answer) = oneshot::channel();
        sender
            .send(Outgoing::Request {
                id: 7,
                method: "tools/call",
                params: json!({}),
                reply,
            })
            .unwrap();
        let line = json!({"jsonrpc": "2.0", "id": written, "result": {"done": true}});
        let answer = run_request(async {
            let (their_reader, mut their_writer) = tokio::io::split(theirs);
            let server = async move {
                let mut lines = tokio::io::BufReader::new(their_reader).lines();
                lines.next_line().await.unwrap().unwrap();
                let before = before.map(|log| format!("{log}\n")).unwrap_or_default();
                their_writer
                    .write_all(format!("{before}{line}\n").as_bytes())
                    .await
                    .unwrap();
                std::future::pending::<()>().await;
            };
            Ok::<_, String>(tokio::select! {
                _ = pump(reader, writer, receiver, Path::new(""), &shared, false) => unreachable!(),
                _ = server => unreachable!(),
                answer = answer => answer.unwrap(),
                _ = tokio::time::sleep(Duration::from_secs(5)) => Err("no answer taken".into()),
            })
        })
        .unwrap();
        assert_eq!(answer, Ok(json!({"done": true})), "{written}");
    }
    assert_eq!(request_number(&json!("x")), None);
    assert_eq!(request_number(&json!(7.5)), None);
    assert_eq!(request_number(&json!(-1)), None);
}

#[test]
fn a_chat_still_holding_a_crashed_server_takes_the_one_started_in_its_place() {
    let root = workspace_root();
    let config = fake("handed");
    let held = || {
        run_request(async {
            Ok::<_, String>(
                connect(&root, std::slice::from_ref(&config), &Default::default()).await,
            )
        })
        .unwrap()
    };
    let (first_chat, second_chat, third_chat) = (held(), held(), held());
    let first = first_chat[0].live();
    let crash = |server: &Arc<Server>| {
        server
            .outgoing
            .send(Outgoing::Notification {
                method: "exit",
                params: json!({}),
            })
            .unwrap();
        let mut state = server.shared.state.subscribe();
        run_request(async move {
            state
                .wait_for(|state| matches!(state, State::Failed(_)))
                .await
                .map(drop)
                .map_err(|e| e.to_string())
        })
        .unwrap();
    };
    crash(&first);
    // One chat's next call starts it again; the one it replaces is closed.
    run_request(first_chat[0].run(json!({"text": "a"}))).unwrap();
    let second = first_chat[0].live();
    assert!(!Arc::ptr_eq(&second, &first) && first.shared.closed());
    // Another chat takes that one rather than a third.
    run_request(third_chat[0].run(json!({"text": "c"}))).unwrap();
    assert!(Arc::ptr_eq(&third_chat[0].live(), &second));
    // When that one crashes as well, a chat still holding the first starts it again
    // rather than failing with the second for the rest of its request.
    crash(&second);
    run_request(second_chat[0].run(json!({"text": "b"}))).unwrap();
    let third = second_chat[0].live();
    assert!(!Arc::ptr_eq(&third, &second) && second.shared.closed());
    // Once the server leaves the settings, a chat still holding a crashed one starts
    // nothing.
    retain_for(&root, &[]);
    assert!(run_request(first_chat[0].run(json!({"text": "a"}))).is_err());
    assert!(SERVERS.locked().keys().all(|(r, _)| r != &root));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_server_s_many_words_do_not_cost_janus_s_own_tools_theirs() {
    use crate::{
        agent::tools::catalog,
        domain::{
            Message, Role,
            model::{ContextSource, ModelContext},
        },
        inference::tests::support::{scripted_service, set_protocol},
        workspace::Workspace,
    };
    let root = workspace_root();
    let answer = json!({"choices":[{"message":{"content":"done"},"finish_reason":"stop"}]});
    let answer = answer.to_string();
    let (mut settings, service) = scripted_service(vec![("200 OK", "application/json", &answer)]);
    set_protocol(&mut settings, crate::inference::Api::Chat);
    settings.model = "fixture".into();
    let window = ModelContext::new(32_768, None, ContextSource::ModelsDev).unwrap();
    settings.model_contexts.insert("fixture".into(), window);
    let mut server = fake("wordy");
    server.env.insert("FAKE_WORDY".into(), "1".into());
    settings.mcp_servers = vec![server];
    let messages = [Message::text(Role::User, "Go on")];
    let workspace = Workspace::open(&root).unwrap();
    let request = crate::agent::run(&settings, &messages, &workspace, |_| {}, |_| {});
    run_request(request).unwrap();
    stop(|r, _| r == root);

    let request = service.join().unwrap().remove(0);
    let body: Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
    let offered = body["tools"].as_array().unwrap().iter();
    let offered: Vec<&Value> = offered.map(|tool| &tool["function"]).collect();
    let told = |name: &str| {
        let tool = offered.iter().find(|tool| tool["name"] == name);
        tool.map(|tool| tool["description"].as_str().unwrap())
    };
    for own in catalog::definitions() {
        let name = own["name"].as_str().unwrap();
        // Not offered to a model that takes no pictures.
        if name != "view_image" {
            assert_eq!(told(name).unwrap(), own["description"], "{name}");
        }
    }
    let wordy = told("mcp__wordy__wordy_3").unwrap();
    assert!(wordy.starts_with("Says 3. It goes on"), "{wordy}");
    assert!(
        wordy.ends_with("(Tool of the MCP server `wordy`.)"),
        "{wordy}"
    );
    assert!(wordy.len() < 500, "{wordy}");
    let _ = std::fs::remove_dir_all(&root);
}
