//! Stop and failure in the middle of a request, through the production path
//! (`spawn_request` → `Session::run`), against hand-rolled local servers that hold a
//! request open, ask for a long retry wait, or cut a body short.
use super::*;
use crate::{
    agent::{SessionTools, spawn_chat_with_tools},
    domain::execution::{StepKind, StepStatus},
};
use agent_tools::{text_turn, tool_turn};
use std::sync::atomic::{AtomicUsize, Ordering};

/// A server that answers each connection with the next scripted reply; `None` holds
/// the connection open without answering until the test ends. Counts requests.
fn holding_server(
    replies: Vec<Option<String>>,
) -> (Settings, Arc<AtomicUsize>, mpsc::Receiver<usize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let (served, seen) = mpsc::channel();
    let counter = count.clone();
    thread::spawn(move || {
        let mut held = Vec::new();
        for reply in replies {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            read_request(&mut stream);
            let n = counter.fetch_add(1, Ordering::SeqCst) + 1;
            match reply {
                Some(reply) => {
                    let _ = stream.write_all(reply.as_bytes());
                    drop(stream);
                }
                None => held.push(stream),
            }
            let _ = served.send(n);
        }
        // Keep held connections open; the listener stays open for late retries.
        loop {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    read_request(&mut stream);
                    counter.fetch_add(1, Ordering::SeqCst);
                    held.push(stream);
                }
                Err(_) => return,
            }
        }
    });
    let settings = Settings {
        connection: crate::domain::settings::ModelService {
            base_url: format!("http://{address}/v1"),
            api_key: "test-credential".into(),
            model: "interruption-fixture".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    (settings, count, seen)
}

fn json_reply(status: &str, extra: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn user(text: &str) -> Vec<Message> {
    vec![Message::text(Role::User, text)]
}

fn events() -> (Emit, mpsc::Receiver<Event>) {
    let (sender, receiver) = mpsc::channel();
    (
        Arc::new(move |event| {
            let _ = sender.send(event);
        }),
        receiver,
    )
}

/// Wait for `Finished` and return its error and how long it took.
fn finished(receiver: &mpsc::Receiver<Event>, within: Duration) -> (Option<String>, Duration) {
    let started = Instant::now();
    loop {
        let remaining = within.saturating_sub(started.elapsed());
        match receiver.recv_timeout(remaining) {
            Ok(Event::Finished { error, .. }) => return (error, started.elapsed()),
            Ok(_) => {}
            Err(_) => panic!("the request did not finish within {within:?}"),
        }
    }
}

#[test]
fn a_retry_after_wait_is_honoured_and_stop_interrupts_it_at_once() {
    let (settings, count, served) = holding_server(vec![
        Some(json_reply(
            "503 Service Unavailable",
            "Retry-After: 30\r\n",
            r#"{"error":{"message":"busy"}}"#,
        )),
        Some(json_reply("200 OK", "", &text_turn(false, "too late"))),
    ]);
    let (emit, receiver) = events();
    let cancel = spawn_chat_with_tools(settings, user("hello"), None, 1, 1, emit, None);
    served.recv_timeout(Duration::from_secs(10)).unwrap();
    // The server asked for 30 s: no retry may arrive early.
    thread::sleep(Duration::from_millis(500));
    assert_eq!(count.load(Ordering::SeqCst), 1);
    cancel.send(()).unwrap();
    let (error, took) = finished(&receiver, Duration::from_secs(5));
    assert!(error.is_none(), "{error:?}");
    assert!(took < Duration::from_secs(1), "stop waited {took:?}");
    thread::sleep(Duration::from_millis(200));
    assert_eq!(
        count.load(Ordering::SeqCst),
        1,
        "a retry was sent after stop"
    );
}

#[test]
fn stop_while_the_model_has_not_answered_ends_the_request_at_once() {
    let (settings, count, served) = holding_server(vec![None]);
    let (emit, receiver) = events();
    let cancel = spawn_chat_with_tools(settings, user("hello"), None, 1, 1, emit, None);
    served.recv_timeout(Duration::from_secs(10)).unwrap();
    cancel.send(()).unwrap();
    let (error, took) = finished(&receiver, Duration::from_secs(5));
    assert!(error.is_none(), "{error:?}");
    assert!(took < Duration::from_secs(1), "stop waited {took:?}");
    assert_eq!(count.load(Ordering::SeqCst), 1);
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires macOS command sandbox")]
fn stop_ends_the_persistent_terminals_the_request_started() {
    let root = crate::workspace::fixture();
    let workspace = crate::workspace::Workspace::open(&root).unwrap();
    let tools = SessionTools::new(workspace.clone());
    let start = tool_turn(
        false,
        &[(
            "start_process",
            json!({"command":"while true; do printf x >> ticks; sleep 0.05; done"}),
        )],
    );
    // The model starts a terminal, then never answers the next round.
    let (settings, _count, served) =
        holding_server(vec![Some(json_reply("200 OK", "", &start)), None]);
    let (emit, receiver) = events();
    let cancel = spawn_chat_with_tools(
        settings,
        user("start the watcher"),
        Some(workspace),
        1,
        1,
        emit,
        Some(tools.clone()),
    );
    served.recv_timeout(Duration::from_secs(10)).unwrap();
    served.recv_timeout(Duration::from_secs(20)).unwrap();
    assert!(
        tools
            .terminals()
            .snapshots()
            .iter()
            .any(|s| s.status.active()),
        "the terminal did not start"
    );
    cancel.send(()).unwrap();
    let (error, _) = finished(&receiver, Duration::from_secs(10));
    assert!(error.is_none(), "{error:?}");
    for _ in 0..100 {
        if tools
            .terminals()
            .snapshots()
            .iter()
            .all(|s| !s.status.active())
        {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        tools
            .terminals()
            .snapshots()
            .iter()
            .all(|s| !s.status.active()),
        "a terminal kept running after stop"
    );
    let size = |path: &std::path::Path| fs::metadata(path).map_or(0, |m| m.len());
    let before = size(&root.join("ticks"));
    thread::sleep(Duration::from_millis(400));
    assert_eq!(
        size(&root.join("ticks")),
        before,
        "the process still writes"
    );
    tools.shutdown();
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires macOS command sandbox")]
fn stop_leaves_the_processes_of_earlier_requests_running() {
    let root = crate::workspace::fixture();
    let workspace = crate::workspace::Workspace::open(&root).unwrap();
    let tools = SessionTools::new(workspace.clone());
    let start = |file: &str| {
        tool_turn(
            false,
            &[(
                "start_process",
                json!({"command": format!("while true; do printf x >> {file}; sleep 0.05; done")}),
            )],
        )
    };
    // The first request starts a server and finishes.
    let (settings, _count, served) = holding_server(vec![
        Some(json_reply("200 OK", "", &start("server"))),
        Some(json_reply(
            "200 OK",
            "",
            &super::agent_tools::text_turn(false, "running"),
        )),
    ]);
    let (emit, receiver) = events();
    let _first = spawn_chat_with_tools(
        settings,
        user("start the server"),
        Some(workspace.clone()),
        1,
        1,
        emit,
        Some(tools.clone()),
    );
    served.recv_timeout(Duration::from_secs(10)).unwrap();
    let (error, _) = finished(&receiver, Duration::from_secs(20));
    assert!(error.is_none(), "{error:?}");
    // The next one starts a watcher and is stopped.
    let (settings, _count, served) = holding_server(vec![
        Some(json_reply("200 OK", "", &start("watcher"))),
        None,
    ]);
    let (emit, receiver) = events();
    let cancel = spawn_chat_with_tools(
        settings,
        user("start a watcher"),
        Some(workspace),
        1,
        2,
        emit,
        Some(tools.clone()),
    );
    served.recv_timeout(Duration::from_secs(10)).unwrap();
    served.recv_timeout(Duration::from_secs(20)).unwrap();
    cancel.send(()).unwrap();
    let (error, _) = finished(&receiver, Duration::from_secs(10));
    assert!(error.is_none(), "{error:?}");
    let active = || {
        tools
            .terminals()
            .snapshots()
            .iter()
            .filter(|s| s.status.active())
            .count()
    };
    for _ in 0..100 {
        if active() == 1 {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(active(), 1, "only the stopped request's process ends");
    let size = |path: &std::path::Path| fs::metadata(path).map_or(0, |m| m.len());
    let (server, watcher) = (size(&root.join("server")), size(&root.join("watcher")));
    thread::sleep(Duration::from_millis(400));
    assert!(size(&root.join("server")) > server, "the server stopped");
    assert_eq!(
        size(&root.join("watcher")),
        watcher,
        "the watcher still runs"
    );
    tools.shutdown();
    fs::remove_dir_all(root).unwrap();
}

/// Collect step snapshots until `Finished`.
fn steps_until_finished(
    receiver: &mpsc::Receiver<Event>,
) -> (Vec<crate::domain::execution::Step>, Option<String>) {
    let mut steps = Vec::new();
    loop {
        match receiver.recv_timeout(Duration::from_secs(60)).unwrap() {
            Event::Step { step, .. } => step.record(&mut steps),
            Event::Finished { error, .. } => return (steps, error),
            _ => {}
        }
    }
}

#[test]
fn a_body_cut_off_mid_transfer_runs_no_tool_and_the_round_runs_it_once() {
    let root = crate::workspace::fixture();
    let workspace = crate::workspace::Workspace::open(&root).unwrap();
    // The first reply promises 100 000 bytes, sends a complete-looking tool call in an
    // SSE frame, then the connection drops: the transport reports a body error.
    let partial = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 100000\r\nConnection: close\r\n\r\ndata: {}\n\n",
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-0","type":"function","function":{"name":"write_file","arguments":"{\"path\":\"once.txt\",\"content\":\"partial\"}"}}]}}]})
    );
    let full = tool_turn(
        false,
        &[("write_file", json!({"path":"once.txt","content":"final"}))],
    );
    let (settings, count, _served) = holding_server(vec![
        Some(partial),
        Some(json_reply("200 OK", "", &full)),
        Some(json_reply("200 OK", "", &text_turn(false, "written"))),
    ]);
    let (emit, receiver) = events();
    let _cancel = spawn_chat_with_tools(
        settings,
        user("write once.txt"),
        Some(workspace),
        1,
        1,
        emit,
        None,
    );
    let (snapshots, error) = steps_until_finished(&receiver);
    assert!(error.is_none(), "{error:?}");
    assert_eq!(count.load(Ordering::SeqCst), 3);
    // The latest snapshot of each step.
    let mut steps: Vec<crate::domain::execution::Step> = Vec::new();
    for snapshot in snapshots {
        steps.retain(|s| s.id != snapshot.id);
        steps.push(snapshot);
    }
    assert_eq!(fs::read_to_string(root.join("once.txt")).unwrap(), "final");
    let ran: Vec<_> = steps
        .iter()
        .filter(|s| s.kind == StepKind::Tool && s.result_confirmed)
        .collect();
    assert_eq!(ran.len(), 1, "{steps:#?}");
    // The cut-off preview, if shown, is closed as not executed.
    for step in steps
        .iter()
        .filter(|s| s.kind == StepKind::Tool && !s.result_confirmed)
    {
        assert_ne!(step.status, StepStatus::Running, "{steps:#?}");
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_truncated_json_reply_runs_no_tool_however_often_it_is_retried() {
    let root = crate::workspace::fixture();
    let workspace = crate::workspace::Workspace::open(&root).unwrap();
    // A non-streamed reply cut off mid-object (Content-Length matches what was sent,
    // so only the JSON itself shows the truncation). The tool call before the cut is
    // complete.
    let whole = json!({"choices":[{"message":{"tool_calls":[{"id":"call-0","type":"function",
        "function":{"name":"write_file","arguments":"{\"path\":\"never.txt\",\"content\":\"x\"}"}}]},
        "finish_reason":"tool_calls"}]})
    .to_string();
    let cut = &whole[..whole.find("\"finish_reason\"").unwrap()];
    let (settings, count, _served) = holding_server(vec![Some(json_reply("200 OK", "", cut)); 12]);
    let (emit, receiver) = events();
    let _cancel = spawn_chat_with_tools(
        settings,
        user("write never.txt"),
        Some(workspace),
        1,
        1,
        emit,
        None,
    );
    let (_steps, error) = steps_until_finished(&receiver);
    assert!(error.is_some(), "a truncated reply cannot succeed");
    assert!(!root.join("never.txt").exists());
    assert!(count.load(Ordering::SeqCst) >= 1);
    fs::remove_dir_all(root).unwrap();
}
