use super::*;
use crate::domain::execution::StepKind;
use crate::inference::Api;

/// One model turn calling `calls` in order, as Chat Completions or Responses.
pub(super) fn tool_turn(responses: bool, calls: &[(&str, Value)]) -> String {
    if responses {
        let output: Vec<Value> = calls
            .iter()
            .enumerate()
            .map(|(i, (name, args))| json!({"type":"function_call","call_id":format!("call-{i}-{name}"),"name":name,"arguments":args.to_string()}))
            .collect();
        json!({"status":"completed","output":output}).to_string()
    } else {
        let calls: Vec<Value> = calls
            .iter()
            .enumerate()
            .map(|(i, (name, args))| json!({"id":format!("call-{i}-{name}"),"type":"function","function":{"name":name,"arguments":args.to_string()}}))
            .collect();
        json!({"choices":[{"message":{"tool_calls":calls},"finish_reason":"tool_calls"}]})
            .to_string()
    }
}

/// A final text reply with no tool call.
pub(super) fn text_turn(responses: bool, text: &str) -> String {
    if responses {
        json!({"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":text}]}]}).to_string()
    } else {
        json!({"choices":[{"message":{"content":text},"finish_reason":"stop"}]}).to_string()
    }
}

#[test]
#[cfg_attr(
    not(target_os = "macos"),
    ignore = "requires macOS command sandbox and clang++"
)]
fn file_changes_and_build_run_in_order() {
    for responses in [false, true] {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("obsolete.txt"), "old").unwrap();
        fs::write(
            root.path().join("source.cpp"),
            "#include <cstdio>\nint main(){std::puts(\"verified\");}",
        )
        .unwrap();
        let work = tool_turn(
            responses,
            &[
                ("delete_file", json!({"path":"obsolete.txt"})),
                (
                    "move_path",
                    json!({"source":"source.cpp","destination":"main.cpp"}),
                ),
                (
                    "run_command",
                    json!({"command":"clang++ main.cpp -o program && ./program","timeout_ms":30000}),
                ),
            ],
        );
        let done = text_turn(responses, "verified");
        let (mut settings, server) = scripted_service(vec![
            ("200 OK", "application/json", &work),
            ("200 OK", "application/json", &done),
        ]);
        set_protocol(
            &mut settings,
            if responses { Api::Responses } else { Api::Chat },
        );
        settings.model = "build-fixture".into();
        let mut answer = String::new();
        run_request(crate::agent::run(
            &settings,
            &[Message::text(Role::User, "Build the program")],
            &crate::workspace::Workspace::open(root.path()).unwrap(),
            |s| answer.push_str(&s),
            |_| {},
        ))
        .unwrap();
        assert!(!root.path().join("obsolete.txt").exists());
        assert!(!root.path().join("source.cpp").exists());
        assert!(root.path().join("program").is_file());
        assert!(answer.contains("verified"));
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 2);
        // The build's real output reached the model, in order after the move.
        assert!(requests[1].contains("verified"), "{}", requests[1]);
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires macOS command sandbox")]
fn stopping_an_agent_command_terminates_its_background_process() {
    let root = crate::workspace::fixture();
    let run = tool_turn(
        false,
        &[(
            "run_command",
            json!({"command":"(sleep 0.5; printf escaped > stopped-marker) & printf started; wait"}),
        )],
    );
    let (mut settings, server) = scripted_service(vec![("200 OK", "application/json", &run)]);
    settings.model = "chat-stop-command".into();
    let (sender, receiver) = mpsc::channel();
    let cancel = spawn_chat(
        settings,
        vec![Message {
            replay: None,
            attachments: Vec::new(),
            reasoning_content: None,
            role: Role::User,
            content: "Run command".into(),
        }],
        Some(crate::workspace::Workspace::open(&root).unwrap()),
        1,
        1,
        Arc::new(move |event| {
            let _ = sender.send(event);
        }),
    );
    loop {
        match receiver.recv_timeout(Duration::from_secs(5)).unwrap() {
            Event::Step {
                step: crate::domain::execution::StepUpdate::Snapshot(step),
                ..
            } if step.kind == StepKind::Tool && step.output.contains("started") => {
                break;
            }
            Event::Finished { error, .. } => panic!("finished before stop: {error:?}"),
            _ => {}
        }
    }
    cancel.send(()).unwrap();
    loop {
        if let Event::Finished { error, .. } =
            receiver.recv_timeout(Duration::from_secs(5)).unwrap()
        {
            assert!(error.is_none(), "{error:?}");
            break;
        }
    }
    server.join().unwrap();
    thread::sleep(Duration::from_millis(650));
    assert!(!root.join("stopped-marker").exists());
    fs::remove_dir_all(root).unwrap();
}
