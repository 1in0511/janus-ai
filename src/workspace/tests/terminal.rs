use super::*;
use crate::{
    agent::run_request,
    domain::terminal::{TerminalSnapshot, TerminalStatus},
};
use serde_json::Value;
use std::{sync::Arc, time::Duration};

fn call(manager: &TerminalManager, name: &str, args: Value) -> Value {
    run_request(manager.execute(name, &args, Arc::new(|| {}))).unwrap()
}

fn finished(manager: &TerminalManager, id: &str) -> TerminalSnapshot {
    for _ in 0..200 {
        let snapshot = manager
            .snapshots()
            .into_iter()
            .find(|s| s.session_id == id)
            .unwrap();
        if !snapshot.status.active() {
            return snapshot;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("terminal did not finish");
}

#[test]
fn sessions_survive_request_runtimes_accept_input_and_use_output_cursors() {
    let root = fixture();
    let manager = TerminalManager::new(Workspace::open(&root).unwrap());
    let started = call(
        &manager,
        "start_process",
        json!({"command":"printf 'ready\\n'; while IFS= read -r line; do printf 'reply:%s\\n' \"$line\"; printf 'error:%s\\n' \"$line\" >&2; done"}),
    );
    let id = started["session_id"].as_str().unwrap();
    let first = call(
        &manager,
        "read_process_output",
        json!({"session_id":id,"wait_ms":2000}),
    );
    assert_eq!(first["stdout"], "ready\n", "{first}");
    assert_eq!(first["status"], "running");
    let input = call(
        &manager,
        "send_process_input",
        json!({"session_id":id,"input":"你好\n","close_stdin":true}),
    );
    assert!(input["sent_bytes"].as_u64().unwrap() > 0);
    let ended = finished(&manager, id);
    assert_eq!(ended.status, TerminalStatus::Exited, "{ended:?}");
    let next = call(
        &manager,
        "read_process_output",
        json!({"session_id":id,"cursor":first["cursor"]}),
    );
    assert_eq!(next["stdout"], "reply:你好\n");
    assert_eq!(next["stderr"], "error:你好\n");
    let empty = call(
        &manager,
        "read_process_output",
        json!({"session_id":id,"cursor":next["cursor"]}),
    );
    assert_eq!(empty["stdout"], "");
    let listed = call(&manager, "list_processes", json!({}));
    assert_eq!(listed["sessions"].as_array().unwrap().len(), 1);
    let other = TerminalManager::new(Workspace::open(&root).unwrap());
    assert!(
        run_request(other.execute(
            "read_process_output",
            &json!({"session_id":id}),
            Arc::new(|| {})
        ))
        .is_err()
    );
    drop(manager);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn persistent_dev_server_can_listen_on_loopback_and_is_stoppable() {
    let root = fixture();
    fs::write(root.join("index.html"), "terminal-server-fixture").unwrap();
    let manager = TerminalManager::new(Workspace::open(&root).unwrap());
    let started = call(
        &manager,
        "start_process",
        json!({"command":"/usr/bin/python3 -u -c 'import http.server; s=http.server.HTTPServer((\"127.0.0.1\",0),http.server.SimpleHTTPRequestHandler); print(s.server_port,flush=True); s.serve_forever()'"}),
    );
    let id = started["session_id"].as_str().unwrap();
    let mut output = call(
        &manager,
        "read_process_output",
        json!({"session_id":id,"wait_ms":10000}),
    );
    for _ in 0..4 {
        if !output["stdout"].as_str().unwrap().trim().is_empty() || output["status"] != "running" {
            break;
        }
        output = call(
            &manager,
            "read_process_output",
            json!({"session_id":id,"cursor":output["cursor"],"wait_ms":10000}),
        );
    }
    let port: u16 = output["stdout"]
        .as_str()
        .unwrap()
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("server did not start: {output}"));
    let body = run_request(async {
        reqwest::get(format!("http://127.0.0.1:{port}/"))
            .await
            .map_err(|e| e.to_string())?
            .text()
            .await
            .map_err(|e| e.to_string())
    })
    .unwrap();
    assert_eq!(body, "terminal-server-fixture");
    let stopped = call(&manager, "stop_process", json!({"session_id":id}));
    assert_eq!(stopped["status"], "stopped", "{stopped}");
    assert!(std::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).is_err());
    drop(manager);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn persistent_sessions_keep_sandbox_boundaries_and_bounded_output() {
    let root = fixture();
    let outside = fixture();
    fs::write(outside.join("secret"), "fixture-secret").unwrap();
    std::os::unix::fs::symlink(&outside, root.join("escape")).unwrap();
    let manager = TerminalManager::new(Workspace::open(&root).unwrap());
    let started = call(
        &manager,
        "start_process",
        json!({"command":"cat escape/secret"}),
    );
    let denied = finished(&manager, started["session_id"].as_str().unwrap());
    assert_eq!(denied.status, TerminalStatus::Failed);
    assert!(!denied.stdout.contains("fixture-secret"));
    let started = call(
        &manager,
        "start_process",
        json!({"command":"head -c 200000 /dev/zero | tr '\\000' x; printf finish"}),
    );
    let output = finished(&manager, started["session_id"].as_str().unwrap());
    assert_eq!(output.status, TerminalStatus::Exited);
    assert!(output.truncated);
    assert!(output.stdout.contains(" bytes left out …]"));
    assert!(output.stdout.len() <= 65536 + 64 && output.stdout.ends_with("finish"));
    assert!(
        run_request(manager.execute(
            "start_process",
            &json!({"command":"true","working_directory":".."}),
            Arc::new(|| {})
        ))
        .is_err()
    );
    manager.shutdown();
    assert!(
        run_request(manager.execute("start_process", &json!({"command":"true"}), Arc::new(|| {})))
            .is_err()
    );
    drop(manager);
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(outside).unwrap();
}

#[test]
fn dropping_terminal_manager_kills_descendants_and_removes_private_home() {
    let root = fixture();
    let manager = TerminalManager::new(Workspace::open(&root).unwrap());
    let started = call(
        &manager,
        "start_process",
        json!({"command":"printf '%s\\n' \"$HOME\"; (sleep 0.4; printf escaped > marker) & wait"}),
    );
    let output = call(
        &manager,
        "read_process_output",
        json!({"session_id":started["session_id"],"wait_ms":2000}),
    );
    let home = PathBuf::from(output["stdout"].as_str().unwrap().trim());
    #[cfg(target_os = "macos")]
    assert!(home.is_dir(), "{output}");
    #[cfg(target_os = "linux")]
    assert_eq!(home, PathBuf::from("/janus-tmp/home"), "{output}");
    drop(manager);
    assert!(!home.exists());
    std::thread::sleep(Duration::from_millis(450));
    assert!(!root.join("marker").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn input_a_process_stops_reading_says_how_much_it_got_and_sessions_list_oldest_first() {
    let root = fixture();
    let manager = TerminalManager::new(Workspace::open(&root).unwrap());
    let mut ids = Vec::new();
    for _ in 0..3 {
        let started = call(&manager, "start_process", json!({"command":"sleep 30"}));
        ids.push(started["session_id"].as_str().unwrap().to_owned());
    }
    // Input a process never reads fills its pipe; the send that no longer fits whole
    // is cut short, since 10,000 bytes never fill a pipe exactly.
    let input = "x".repeat(10_000);
    let error = (0..40)
        .find_map(|_| {
            run_request(manager.execute(
                "send_process_input",
                &json!({"session_id":ids[0],"input":input}),
                Arc::new(|| {}),
            ))
            .err()
        })
        .expect("the pipe never filled");
    assert!(error.contains("只送出了前"), "{error}");
    let sent: usize = error
        .split("前 ")
        .nth(1)
        .and_then(|rest| rest.split(' ').next())
        .and_then(|number| number.parse().ok())
        .unwrap();
    assert!(sent > 0 && sent < 10_000, "{error}");
    let listed: Vec<String> = manager
        .snapshots()
        .into_iter()
        .map(|snapshot| snapshot.session_id)
        .collect();
    assert_eq!(listed, ids);
    drop(manager);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn stopping_a_process_gives_what_was_not_read_and_lets_it_end_on_its_own() {
    let root = fixture();
    let manager = TerminalManager::new(Workspace::open(&root).unwrap());
    let mut output = call(
        &manager,
        "start_process",
        json!({"command":"trap 'echo bye; exit 0' TERM; printf '\\033[32mready\\033[0m\\n'; while :; do sleep 0.05; done"}),
    );
    let id = output["session_id"].as_str().unwrap().to_owned();
    for _ in 0..10 {
        if output["stdout"].as_str().unwrap().contains("ready") {
            break;
        }
        output = call(
            &manager,
            "read_process_output",
            json!({"session_id":id,"cursor":output["cursor"],"wait_ms":2000}),
        );
    }
    // As a terminal shows it, without its colour.
    assert_eq!(output["stdout"], "ready\n", "{output}");
    let stopped = call(&manager, "stop_process", json!({"session_id":id}));
    assert_eq!(stopped["status"], "stopped", "{stopped}");
    // What was read already is not given again.
    assert!(
        !stopped["stdout"].as_str().unwrap().contains("ready"),
        "{stopped}"
    );
    // Under Bubblewrap only Bubblewrap hears the request to end, and ends the rest.
    #[cfg(target_os = "macos")]
    assert_eq!(stopped["stdout"], "bye\n", "{stopped}");
    drop(manager);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_session_or_a_cursor_that_is_not_there_is_answered_with_those_that_are() {
    crate::i18n::english_on_this_thread(true);
    let root = fixture();
    let manager = TerminalManager::new(Workspace::open(&root).unwrap());
    let refused = |name: &str, args: Value| {
        run_request(manager.execute(name, &args, Arc::new(|| {}))).unwrap_err()
    };
    let read = |id: &str| refused("read_process_output", json!({"session_id":id}));
    assert_eq!(
        read("term-0"),
        "This chat has no terminal session term-0, nor any other: none was started, or Janus was restarted since, which ends them. Start one with start_process"
    );
    let start = |script: &str| {
        let started = call(&manager, "start_process", json!({"command":script}));
        started["session_id"].as_str().unwrap().to_owned()
    };
    let ended = start("echo done");
    finished(&manager, &ended);
    assert_eq!(
        read("term-0"),
        format!(
            "This chat has no terminal session term-0, and none is running. Ended, with output that can still be read: {ended}"
        )
    );
    let (first, second) = (start("sleep 30"), start("sleep 30"));
    let error = refused("stop_process", json!({"session_id":"1"}));
    assert_eq!(
        error,
        format!("This chat has no terminal session 1. Running: {first}, {second}")
    );
    let output = call(&manager, "read_process_output", json!({"session_id":ended}));
    let cursor = output["cursor"].as_u64().unwrap();
    let error = refused(
        "read_process_output",
        json!({"session_id":ended,"cursor":cursor + 7}),
    );
    assert!(
        error.starts_with(&format!(
            "cursor {} is beyond the current output, which is at {cursor}:",
            cursor + 7
        )),
        "{error}"
    );
    drop(manager);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_background_process_keeps_all_it_prints() {
    let root = fixture();
    let base = fixture();
    let mut workspace = Workspace::open(&root).unwrap();
    workspace.outputs = Some(base.join("1"));
    let manager = TerminalManager::new(workspace.clone());
    let script = "i=0; while [ $i -lt 20000 ]; do echo \"line $i\"; i=$((i+1)); if [ $i = 10000 ]; then echo 'the marker'; echo warned >&2; fi; done; printf end";
    let started = call(&manager, "start_process", json!({"command":script}));
    let id = started["session_id"].as_str().unwrap();
    let ended = finished(&manager, id);
    assert_eq!(ended.status, TerminalStatus::Exited, "{ended:?}");
    assert!(ended.truncated && !ended.stdout.contains("the marker"));
    let note = " bytes left out; recall can read and search the whole output …]\n";
    assert!(ended.stdout.contains(note));
    let read = call(&manager, "read_process_output", json!({"session_id":id}));
    let named = |field: &str| read[field].as_str().unwrap().to_owned();
    let (out, err) = (named("stdout_file"), named("stderr_file"));
    assert_eq!(Some(&out), ended.stdout_file.as_ref());
    let open = |name: &str| {
        crate::workspace::outputs::Output::open(workspace.outputs.as_deref(), name).unwrap()
    };
    // The two share the room of the log: what one printed pushes out the other's too.
    assert_eq!(ended.stderr, "");
    assert_eq!(open(&err).read(0, 100).unwrap().1, "warned\n");
    let mut output = open(&out);
    let mut expected: String = (0..20_000).map(|n| format!("line {n}\n")).collect();
    let middle = expected.find("line 10000\n").unwrap();
    expected.insert_str(middle, "the marker\n");
    expected.push_str("end");
    assert!(output.read(0, 1 << 20).unwrap().1 == expected);
    let found = output.search(|line| line.find("marker"), 0, 5, 0).unwrap();
    assert_eq!(found.lines[0].at, middle as u64);
    // What is all in the log needs no file.
    let started = call(&manager, "start_process", json!({"command":"echo short"}));
    let short = finished(&manager, started["session_id"].as_str().unwrap());
    assert_eq!(short.stdout, "short\n");
    assert_eq!((short.stdout_file, short.stderr_file), (None, None));
    drop(manager);
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(base).unwrap();
}
