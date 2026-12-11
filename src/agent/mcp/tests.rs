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
    // Logs on standard output are not JSON-RPC and must be skipped.
    write(json!("fake server starting"));
    eprintln!("fake server log line");
    let mut roots = Value::Null;
    for line in stdin.lock().lines() {
        let Ok(message) = serde_json::from_str::<Value>(&line.unwrap()) else {
            continue;
        };
        let id = message["id"].clone();
        let reply = |result: Value| json!({"jsonrpc":"2.0","id":id,"result":result});
        match message["method"].as_str() {
            Some("initialize") => write(reply(json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {"tools": {"listChanged": true}},
                "serverInfo": {"name": "fake", "version": "1"},
            }))),
            Some("notifications/initialized") => {
                write(json!({"jsonrpc":"2.0","id":"roots-1","method":"roots/list"}))
            }
            Some("tools/list") if message["params"]["cursor"].is_null() => write(reply(json!({
                "tools": [{
                    "name": "echo",
                    "description": "Repeats the text.",
                    "inputSchema": {"$schema": "http://json-schema.org/draft-07/schema#", "type": "object", "properties": {"text": {"type": "string"}}},
                }],
                "nextCursor": "2",
            }))),
            Some("tools/list") => write(reply(json!({"tools": [
                {"name": "fail", "inputSchema": {"type": "object"}},
                {"name": "where.am/i"},
            ]}))),
            Some("tools/call") => {
                let arguments = &message["params"]["arguments"];
                let result = match message["params"]["name"].as_str() {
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
            Some("exit") => std::process::exit(3),
            _ => {}
        }
    }
}

fn fake(name: &str) -> McpServer {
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
        disabled: false,
    }
}

fn workspace_root() -> PathBuf {
    let root = crate::workspace::fixture();
    root.canonicalize().unwrap()
}

#[test]
fn a_server_program_lists_its_tools_page_by_page_and_runs_them() {
    let root = workspace_root();
    let tools =
        run_request(async { Ok::<_, String>(connect(&root, &[fake("fake")]).await) }).unwrap();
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

    let echoed = run_request(tools[0].call(json!({"text": "hi"}))).unwrap();
    assert_eq!(echoed["result"], "hi:t0k\n[image image/png: not shown]");
    assert_eq!(run_request(tools[1].call(json!({}))).unwrap_err(), "broken");
    let place = run_request(tools[2].call(json!({}))).unwrap();
    assert_eq!(
        PathBuf::from(place["result"]["cwd"].as_str().unwrap())
            .canonicalize()
            .unwrap(),
        root
    );
    assert_eq!(place["result"]["roots"][0]["uri"], file_uri(&root));

    // A second workspace chat reuses the running server.
    let again =
        run_request(async { Ok::<_, String>(connect(&root, &[fake("fake")]).await) }).unwrap();
    assert!(Arc::ptr_eq(&again[0].server, &tools[0].server));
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
    let tools =
        run_request(async { Ok::<_, String>(connect(&root, &[missing, quits, disabled]).await) })
            .unwrap();
    assert!(tools.is_empty());
    let states = states();
    let State::Failed(missing) = &states["missing"] else {
        panic!("{:?}", states["missing"]);
    };
    assert!(missing.contains("janus-no-such-mcp-server"), "{missing}");
    assert!(matches!(&states["quits"], State::Failed(_)));
    assert!(!states.contains_key("off"));

    // A server that stops after starting fails its calls with the reason, and is started
    // again by the next request.
    let config = fake("crashes");
    let tools =
        run_request(async { Ok::<_, String>(connect(&root, std::slice::from_ref(&config)).await) })
            .unwrap();
    let first = tools[0].server.clone();
    first
        .outgoing
        .send(Outgoing::Notification {
            method: "exit",
            params: json!({}),
        })
        .unwrap();
    let error = run_request(tools[0].call(json!({"text": "x"}))).unwrap_err();
    assert!(!error.is_empty());
    let again =
        run_request(async { Ok::<_, String>(connect(&root, std::slice::from_ref(&config)).await) })
            .unwrap();
    assert!(!Arc::ptr_eq(&again[0].server, &first));
    assert_eq!(
        run_request(again[0].call(json!({"text": "back"}))).unwrap()["result"],
        "back:t0k\n[image image/png: not shown]"
    );

    // Leaving the settings stops it.
    retain_for(&root, &[]);
    assert!(SERVERS.lock().unwrap().keys().all(|(r, _)| r != &root));
    let _ = std::fs::remove_dir_all(&root);
}

/// `retain`, kept to one workspace so parallel tests keep their servers.
fn retain_for(root: &Path, configs: &[McpServer]) {
    stop(|r, config| r == root && (config.disabled || !configs.contains(config)));
}

#[test]
fn results_become_text_and_marked_errors_fail() {
    assert_eq!(
        output(&json!({"content":[{"type":"resource","resource":{"uri":"file:///a","text":"body"}},{"type":"resource_link","uri":"file:///b","name":"b"}]})).unwrap()["result"],
        "body\n[resource b file:///b]"
    );
    assert_eq!(
        output(&json!({"content":[],"structuredContent":{"n":1}})).unwrap()["result"]["n"],
        1
    );
    assert!(output(&json!({"isError":true})).is_err());
    assert_eq!(exposed_name("a", &"x".repeat(80)).len(), 64);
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
