use super::agent_tools::{text_turn, tool_turn};
use super::*;
use crate::inference::Api;
use crate::{
    agent::{SessionTools, spawn_chat_with_tools},
    domain::{
        question::{Answer, QuestionReply},
        terminal::TerminalStatus,
    },
};

#[test]
fn a_question_waits_for_the_reply_before_the_next_call() {
    for responses in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let workspace = crate::workspace::Workspace::open(root.path()).unwrap();
        let tools = SessionTools::new(workspace.clone());
        let ask = tool_turn(
            responses,
            &[(
                "ask_user",
                json!({"questions":[{"id":"language","question":"Choose a language","options":["Rust","C"]}]}),
            )],
        );
        let write = tool_turn(
            responses,
            &[("write_file", json!({"path":"ack.txt","content":"ack"}))],
        );
        let done = text_turn(responses, "ack");
        let (mut settings, server) = scripted_service(vec![
            ("200 OK", "application/json", &ask),
            ("200 OK", "application/json", &write),
            ("200 OK", "application/json", &done),
        ]);
        set_protocol(
            &mut settings,
            if responses { Api::Responses } else { Api::Chat },
        );
        settings.model = "question-fixture".into();
        let (tx, rx) = mpsc::channel();
        let _cancel = spawn_chat_with_tools(
            settings,
            vec![Message::text(Role::User, "Ask before writing")],
            Some(workspace),
            1,
            7,
            Arc::new(move |e| {
                let _ = tx.send(e);
            }),
            Some(tools.clone()),
        );
        loop {
            match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
                Event::Question {
                    chat,
                    request,
                    session,
                    reply,
                    ..
                } => {
                    assert_eq!((chat, request, session), (1, 7, tools.id()));
                    assert!(!root.path().join("ack.txt").exists());
                    reply
                        .send(QuestionReply {
                            answers: vec![Answer {
                                id: "language".into(),
                                selected: vec!["Rust".into()],
                                text: String::new(),
                            }],
                            skipped: false,
                        })
                        .unwrap();
                }
                Event::Finished { error, .. } => {
                    assert!(error.is_none(), "{error:?}");
                    break;
                }
                _ => {}
            }
        }
        assert_eq!(
            fs::read_to_string(root.path().join("ack.txt")).unwrap(),
            "ack"
        );
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 3);
        // The answer reached the model before it decided to write.
        assert!(requests[1].contains("Rust"), "{}", requests[1]);
    }
}
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires macOS terminal sandbox")]
fn terminal_survives_model_reply_and_is_available_in_the_next_turn() {
    let root = crate::workspace::fixture();
    let workspace = crate::workspace::Workspace::open(&root).unwrap();
    let tools = SessionTools::new(workspace.clone());
    for (round, name, args) in [
        (1, "start_process", json!({"command":"printf ready; cat"})),
        (2, "list_processes", json!({})),
    ] {
        let call = tool_turn(false, &[(name, args)]);
        let done = text_turn(false, "done");
        let (mut settings, server) = scripted_service(vec![
            ("200 OK", "application/json", &call),
            ("200 OK", "application/json", &done),
        ]);
        settings.model = "chat-persistent-terminal".into();
        let (sender, receiver) = mpsc::channel();
        let _cancel = spawn_chat_with_tools(
            settings,
            vec![Message {
                replay: None,
                attachments: Vec::new(),
                reasoning_content: None,
                role: Role::User,
                content: "Manage the terminal".into(),
            }],
            Some(workspace.clone()),
            1,
            round,
            Arc::new(move |event| {
                let _ = sender.send(event);
            }),
            Some(tools.clone()),
        );
        loop {
            if let Event::Finished { error, .. } =
                receiver.recv_timeout(Duration::from_secs(5)).unwrap()
            {
                assert!(error.is_none(), "{error:?}");
                break;
            }
        }
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(
            tools.terminals().snapshots()[0].status,
            TerminalStatus::Running
        );
    }
    tools.shutdown();
    drop(tools);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn stopping_while_waiting_for_an_answer_closes_the_question_without_continuing() {
    let root = crate::workspace::fixture();
    let workspace = crate::workspace::Workspace::open(&root).unwrap();
    let tools = SessionTools::new(workspace.clone());
    let ask = tool_turn(
        false,
        &[(
            "ask_user",
            json!({"questions":[{"id":"choice","question":"Continue?"}]}),
        )],
    );
    let (mut settings, server) = scripted_service(vec![("200 OK", "application/json", &ask)]);
    settings.model = "chat-stop-question".into();
    let (sender, receiver) = mpsc::channel();
    let cancel = spawn_chat_with_tools(
        settings,
        vec![Message {
            replay: None,
            attachments: Vec::new(),
            reasoning_content: None,
            role: Role::User,
            content: "Ask me first".into(),
        }],
        Some(workspace),
        1,
        1,
        Arc::new(move |event| {
            let _ = sender.send(event);
        }),
        Some(tools),
    );
    let reply = loop {
        if let Event::Question { reply, .. } =
            receiver.recv_timeout(Duration::from_secs(5)).unwrap()
        {
            break reply;
        }
    };
    cancel.send(()).unwrap();
    loop {
        if let Event::Finished { error, .. } =
            receiver.recv_timeout(Duration::from_secs(5)).unwrap()
        {
            assert!(error.is_none());
            break;
        }
    }
    assert!(reply.is_closed());
    server.join().unwrap();
    fs::remove_dir_all(root).unwrap();
}
