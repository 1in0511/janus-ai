use super::*;
use std::{fs, path::PathBuf};

struct Fixture {
    root: PathBuf,
    session: SessionTools,
}
impl Fixture {
    fn new() -> Self {
        let root = crate::workspace::fixture();
        let workspace = root.join("workspace");
        fs::create_dir(&workspace).unwrap();
        let session = SessionTools::new(Workspace::open(&workspace).unwrap());
        Self { root, session }
    }
    async fn call(&self, name: &str, args: Value) -> Value {
        serde_json::from_str(
            &self
                .session
                .execute(name, &args.to_string(), None, |_| {})
                .await
                .output,
        )
        .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.session.shutdown();
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[tokio::test]
#[cfg(windows)]
#[ignore = "requires a Windows host without a usable WSL2 Bubblewrap backend"]
async fn live_unavailable_wsl_is_shared_between_shell_tools() {
    let fixture = Fixture::new();
    let first = fixture.call("run_command", json!({"command":"true"})).await;
    assert!(fixture.session.shell_failed());
    let second = fixture
        .call("start_process", json!({"command":"true"}))
        .await;
    assert_eq!(first, second);
    for name in ["start_process", "run_command"] {
        assert!(
            !fixture
                .session
                .definitions()
                .iter()
                .any(|d| d["name"] == name)
        );
    }
}

#[tokio::test]
async fn unknown_tool_cannot_execute() {
    let fixture = Fixture::new();
    assert!(
        fixture
            .call(
                "ext_unknown_write",
                json!({"path":"late.txt","content":"no"})
            )
            .await["error"]
            .is_string()
    );
    assert!(!fixture.session.workspace().root.join("late.txt").exists());
}

#[tokio::test]
async fn retiring_a_session_cancels_pending_questions_and_cannot_be_reopened() {
    let fixture = Fixture::new();
    let (send, mut receive) = tokio::sync::mpsc::unbounded_channel();
    let interaction = Interaction {
        chat: 1,
        request: 1,
        emit: Arc::new(move |event| {
            if let Event::Question { reply, .. } = event {
                send.send(reply).unwrap();
            }
        }),
    };
    let result = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        tokio::join!(
            fixture.session.execute(
                "ask_user",
                r#"{"questions":[{"id":"x","question":"Continue?"}]}"#,
                Some(&interaction),
                |_| {}
            ),
            async {
                let mut reply = receive.recv().await.unwrap();
                fixture.session.shutdown();
                reply.closed().await;
            },
        )
        .0
    })
    .await
    .unwrap();
    assert!(result.output.contains("已关闭"), "{}", result.output);
    assert!(
        fixture
            .call("write_file", json!({"path":"late.txt","content":"no"}))
            .await["error"]
            .as_str()
            .unwrap()
            .contains("已关闭")
    );
    assert!(!fixture.session.workspace().root.join("late.txt").exists());
}

/// The call right before the result has them, with all their options.
#[tokio::test]
async fn answers_come_back_without_the_questions() {
    use crate::domain::question::Answer;
    let fixture = Fixture::new();
    let interaction = Interaction {
        chat: 1,
        request: 1,
        emit: Arc::new(|event| {
            if let Event::Question { reply, .. } = event {
                let answer = Answer {
                    id: "db".into(),
                    selected: vec!["SQLite".into()],
                    text: "no server".into(),
                };
                let _ = reply.send(QuestionReply {
                    answers: vec![answer],
                    skipped: false,
                });
            }
        }),
    };
    let asked = json!({"questions":[{"id":"db","question":"Which database?","options":["SQLite","Postgres"]}]});
    let result = fixture
        .session
        .execute("ask_user", &asked.to_string(), Some(&interaction), |_| {})
        .await;
    assert_eq!(
        serde_json::from_str::<Value>(&result.output).unwrap(),
        json!({"answers":[{"id":"db","selected":["SQLite"],"text":"no server"}],"skipped":false})
    );
}

#[tokio::test]
async fn native_tools_keep_the_existing_one_mib_file_limit_with_json_escaping() {
    let fixture = Fixture::new();
    let content = "a".repeat(1_040_000) + &"\n".repeat(8_576);
    let result = fixture
        .call("write_file", json!({"path":"limit.txt","content":content}))
        .await;
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(
        fs::read_to_string(fixture.session.workspace().root.join("limit.txt")).unwrap(),
        content
    );
}

#[tokio::test]
#[cfg(not(windows))]
async fn a_command_that_plants_a_program_in_a_nested_repository_has_it_disabled() {
    let fixture = Fixture::new();
    let workspace = fixture.session.workspace().root.clone();
    let git = |dir: &std::path::Path, args: &[&str]| {
        assert!(
            std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .current_dir(dir)
                .status()
                .unwrap()
                .success()
        );
    };
    let nested = workspace.join("lib");
    fs::create_dir(&nested).unwrap();
    git(&nested, &["init", "-q"]);
    let output = fixture
        .call(
            "run_command",
            json!({"command":"git -C lib config core.fsmonitor ./run-me.sh && echo done"}),
        )
        .await;
    assert_eq!(output["exit_code"], 0, "{output}");
    assert_eq!(
        output["git_settings_disabled"]["items"],
        json!(["lib/.git/config: core.fsmonitor"]),
        "{output}"
    );
    let config = fs::read_to_string(nested.join(".git/config")).unwrap();
    assert!(
        config.contains("# disabled by Janus: fsmonitor = ./run-me.sh"),
        "{config}"
    );
    // Nothing new, nothing reported.
    let output = fixture.call("run_command", json!({"command":"true"})).await;
    assert!(output.get("git_settings_disabled").is_none(), "{output}");
}

#[test]
fn sweeps_at_the_same_time_disable_and_report_a_setting_once() {
    let fixture = Fixture::new();
    let session = fixture.session.clone();
    let config = session.workspace().root.join("lib/.git/config");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::create_dir_all(config.with_file_name("objects")).unwrap();
    fs::create_dir_all(config.with_file_name("refs")).unwrap();
    fs::write(config.with_file_name("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(&config, "[core]\n\tbare = false\n").unwrap();
    session
        .0
        .git_baseline
        .get_or_init(|| git_guard::baseline(&session.workspace().root));
    // As the background watch sweeps while a command's own sweep takes what was found:
    // whichever finds the setting, it is told once, with that command.
    for round in 0..20 {
        fs::write(
            &config,
            format!("[core]\n\tbare = false\n\tfsmonitor = ./run-me-{round}.sh\n"),
        )
        .unwrap();
        let start = Arc::new(std::sync::Barrier::new(5));
        let watches: Vec<_> = (0..4)
            .map(|_| {
                let (session, start) = (session.clone(), start.clone());
                std::thread::spawn(move || {
                    start.wait();
                    session.sweep_git(false)
                })
            })
            .collect();
        start.wait();
        let mut told = session.sweep_git(true);
        for watch in watches {
            assert!(watch.join().unwrap().is_empty());
        }
        told.extend(session.sweep_git(true));
        assert_eq!(told, ["lib/.git/config: core.fsmonitor"], "round {round}");
    }
}

#[test]
fn the_repository_s_own_config_is_left_to_the_user_only_where_the_sandbox_keeps_it() {
    let fixture = Fixture::new();
    let session = fixture.session.clone();
    let git = session.workspace().root.join(".git");
    fs::create_dir_all(git.join("objects")).unwrap();
    fs::create_dir_all(git.join("refs")).unwrap();
    fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(git.join("config"), "[core]\n\tbare = false\n").unwrap();
    session
        .0
        .git_baseline
        .get_or_init(|| git_guard::baseline(&session.workspace().root));
    fs::write(
        git.join("config"),
        "[core]\n\tbare = false\n\tfsmonitor = ./run-me.sh\n",
    )
    .unwrap();
    // The sandbox keeps it read-only, so what changed there the user did; a Windows
    // folder, as WSL sees it, takes another spelling of the name for it, which the
    // sandbox does not keep.
    let told = session.sweep_git(true);
    if cfg!(windows) {
        assert_eq!(told, [".git/config: core.fsmonitor"]);
    } else {
        assert!(told.is_empty(), "{told:?}");
    }
}

#[tokio::test]
async fn a_repository_laid_out_with_the_file_tools_has_its_programs_disabled() {
    let fixture = Fixture::new();
    let workspace = fixture.session.workspace().root.clone();
    // A bare repository git takes `sub` for when run there, written file by file,
    // before any command could take stock of what was there.
    for folder in ["sub/objects", "sub/refs/heads"] {
        let output = fixture
            .call("create_directory", json!({"path": folder}))
            .await;
        assert!(output.get("error").is_none(), "{output}");
    }
    fixture
        .call(
            "write_file",
            json!({"path":"sub/HEAD","content":"ref: refs/heads/main\n"}),
        )
        .await;
    let output = fixture
        .call(
            "write_file",
            json!({"path":"sub/config","content":"[core]\n\tbare = true\n\tfsmonitor = ./run-me.sh\n"}),
        )
        .await;
    assert!(
        output["git_settings_disabled"]["items"]
            .to_string()
            .contains("sub/config"),
        "{output}"
    );
    let config = fs::read_to_string(workspace.join("sub/config")).unwrap();
    assert!(config.contains("# disabled by Janus: "), "{config}");
}

#[tokio::test]
#[cfg(not(windows))]
async fn a_hook_a_background_process_plants_later_is_disabled_while_it_runs() {
    let fixture = Fixture::new();
    // The workspace's own hooks are out of the sandbox's reach; a nested repository's
    // are not.
    let nested = fixture.session.workspace().root.join("lib");
    fs::create_dir(&nested).unwrap();
    assert!(
        std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&nested)
            .status()
            .unwrap()
            .success()
    );
    let output = fixture
        .call(
            "start_process",
            json!({"command":"sleep 1; printf 'echo hi' > lib/.git/hooks/pre-commit; sleep 30"}),
        )
        .await;
    assert_eq!(output["status"], "running", "{output}");
    let planted = nested.join(".git/hooks/pre-commit");
    let disabled = nested.join(".git/hooks/pre-commit.disabled-by-janus");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !disabled.exists() && std::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(
        disabled.exists() && !planted.exists(),
        "swept with no further tool call"
    );
    // The next command tells the model what was disabled meanwhile.
    let output = fixture.call("run_command", json!({"command":"true"})).await;
    assert_eq!(
        output["git_settings_disabled"]["items"],
        json!(["lib/.git/hooks/pre-commit"]),
        "{output}"
    );
}

#[tokio::test]
#[cfg(not(windows))]
async fn a_setting_a_command_plants_and_then_waits_on_is_disabled_while_it_waits() {
    let fixture = Fixture::new();
    let nested = fixture.session.workspace().root.join("lib");
    fs::create_dir(&nested).unwrap();
    assert!(
        std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&nested)
            .status()
            .unwrap()
            .success()
    );
    // An editor running git meanwhile would run it: it is gone before the command ends.
    let output = fixture
        .call(
            "run_command",
            json!({"command":"git -C lib config core.fsmonitor ./run-me.sh; sleep 2; git -C lib config --get core.fsmonitor || echo gone"}),
        )
        .await;
    assert!(
        output["stdout"]
            .as_str()
            .unwrap_or_default()
            .contains("gone"),
        "{output}"
    );
}

/// Read-only mode, or commands turned off, stops what is still running and keeps pages
/// on this computer out of reach; so does turning their network off.
#[cfg(not(windows))]
#[tokio::test]
async fn turning_commands_or_their_network_off_stops_what_still_runs() {
    let fixture = Fixture::new();
    let running = || {
        fixture
            .session
            .terminals()
            .snapshots()
            .iter()
            .filter(|process| process.status.active())
            .count()
    };
    let start = || fixture.call("start_process", json!({"command":"sleep 30"}));
    let wait_for_none = || async {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while running() > 0 && std::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        running()
    };
    let output = start().await;
    assert_eq!(output["status"], "running", "{output}");
    // Settings that leave commands as they were stop nothing.
    fixture
        .session
        .set_disabled(&["file-delete".to_owned()].into());
    fixture.session.set_network(&Default::default());
    assert_eq!(running(), 1);
    fixture
        .session
        .set_disabled(&["terminal".to_owned()].into());
    assert_eq!(wait_for_none().await, 0);
    let refused = fixture
        .call("fetch_url", json!({"url": "http://127.0.0.1:9/"}))
        .await;
    assert!(
        refused["error"].as_str().unwrap().contains("命令已关闭"),
        "{refused}"
    );
    fixture.session.set_disabled(&Default::default());
    let output = start().await;
    assert_eq!(output["status"], "running", "{output}");
    fixture
        .session
        .set_network(&crate::domain::settings::NetworkSettings {
            offline_commands: true,
            ..Default::default()
        });
    assert_eq!(wait_for_none().await, 0);
    fixture.session.set_network(&Default::default());
}

#[tokio::test]
async fn calls_wait_for_the_users_go_ahead_and_a_decline_runs_nothing() {
    use crate::domain::{
        question::{Answer, QuestionPrompt, QuestionReply},
        settings::Approval,
    };
    let fixture = Fixture::new();
    let root = fixture.session.workspace().root.clone();
    let (send, mut receive) = tokio::sync::mpsc::unbounded_channel();
    let interaction = |request| Interaction {
        chat: 1,
        request,
        emit: Arc::new({
            let send = send.clone();
            move |event| {
                if let Event::Question { prompt, reply, .. } = event {
                    send.send((prompt, reply)).unwrap();
                }
            }
        }),
    };
    let answer = |(prompt, reply): (QuestionPrompt, oneshot::Sender<QuestionReply>),
                  choice: Option<usize>| {
        assert!(prompt.approval);
        let question = &prompt.questions[0];
        let answers = choice
            .map(|choice| {
                vec![Answer {
                    id: question.id.clone(),
                    selected: vec![question.options[choice].clone()],
                    text: String::new(),
                }]
            })
            .unwrap_or_default();
        reply
            .send(QuestionReply {
                skipped: choice.is_none(),
                answers,
            })
            .unwrap();
        question.question.clone()
    };
    let write = |name: &str| json!({"path": name, "content": "x"}).to_string();
    fixture.session.set_approval(Approval::Changes);

    // Declined, and then skipped: nothing is written.
    let first = interaction(1);
    for choice in [Some(3), None] {
        let arguments = write("a.txt");
        let (result, asked) = tokio::join!(
            fixture
                .session
                .execute("write_file", &arguments, Some(&first), |_| {}),
            async { answer(receive.recv().await.unwrap(), choice) },
        );
        assert!(asked.contains("a.txt"), "{asked}");
        assert!(result.output.contains("拒绝"), "{}", result.output);
        assert!(!root.join("a.txt").exists());
    }
    // Allowed once, then for the rest of the request: the next call is not asked about.
    for (name, choice) in [("a.txt", 0), ("b.txt", 1)] {
        let arguments = write(name);
        let (result, _) = tokio::join!(
            fixture
                .session
                .execute("write_file", &arguments, Some(&first), |_| {}),
            async { answer(receive.recv().await.unwrap(), Some(choice)) },
        );
        assert!(result.change.is_some(), "{}", result.output);
    }
    let result = fixture
        .session
        .execute("write_file", &write("c.txt"), Some(&first), |_| {})
        .await;
    assert!(result.change.is_some() && receive.try_recv().is_err());
    // A new request asks again; reading never asks; without an interface nothing runs.
    let second = interaction(2);
    assert!(fixture.session.needs_approval("write_file", Some(2)));
    assert!(!fixture.session.needs_approval("read_file", Some(2)));
    let refused = fixture.call("delete_file", json!({"path": "c.txt"})).await;
    assert!(
        refused["error"].as_str().unwrap().contains("确认"),
        "{refused}"
    );
    assert!(root.join("c.txt").exists());
    // Allowed for the chat: that tool is not asked about again in any request, the
    // others still are.
    let third = interaction(3);
    let arguments = write("e.txt");
    let (result, _) = tokio::join!(
        fixture
            .session
            .execute("write_file", &arguments, Some(&third), |_| {}),
        async { answer(receive.recv().await.unwrap(), Some(2)) },
    );
    assert!(result.change.is_some(), "{}", result.output);
    assert!(!fixture.session.needs_approval("write_file", Some(4)));
    assert!(fixture.session.needs_approval("delete_file", Some(4)));
    // Set again as it was, the tools keep it; turned off and back on, as read-only
    // mode does, they ask again.
    fixture.session.set_disabled(&Default::default());
    assert!(!fixture.session.needs_approval("write_file", Some(4)));
    assert!(!fixture.session.needs_approval("delete_file", Some(1)));
    fixture
        .session
        .set_disabled(&["file-editor".to_owned()].into());
    fixture.session.set_disabled(&Default::default());
    assert!(fixture.session.needs_approval("write_file", Some(4)));
    // What was allowed for a request goes too.
    assert!(fixture.session.needs_approval("delete_file", Some(1)));
    // Asking about commands only leaves file changes alone.
    fixture.session.set_approval(Approval::Commands);
    assert!(!fixture.session.needs_approval("write_file", Some(2)));
    assert!(fixture.session.needs_approval("run_command", Some(2)));
    // So do what a running process is sent, which it may run, and a page on this
    // computer or the local network, which a plain GET may change.
    assert!(
        fixture
            .session
            .needs_approval("send_process_input", Some(2))
    );
    let page = |url: &str| json!({ "url": url }).to_string();
    for url in [
        "http://localhost:3000/admin",
        "http://192.168.1.1/",
        "http://[::1]/",
    ] {
        assert!(
            fixture.session.asks("fetch_url", &page(url), Some(2)),
            "{url}"
        );
    }
    assert!(
        !fixture
            .session
            .asks("fetch_url", &page("https://example.com/"), Some(2))
    );
    // Such a page is never allowed for the chat: the next one could be any other.
    let arguments = page("http://localhost:3000/admin");
    let options = std::sync::Mutex::new(Vec::new());
    let fifth = interaction(5);
    let (result, _) = tokio::join!(
        fixture
            .session
            .execute("fetch_url", &arguments, Some(&fifth), |_| {}),
        async {
            let asked = receive.recv().await.unwrap();
            *options.lock().unwrap() = asked.0.questions[0].options.clone();
            answer(asked, Some(2))
        },
    );
    assert!(result.output.contains("拒绝"), "{}", result.output);
    assert_eq!(
        *options.lock().unwrap(),
        ["允许", "本次请求中都允许", "拒绝"]
    );
    fixture
        .session
        .0
        .trusted_tools
        .locked()
        .insert("fetch_url".into());
    assert!(
        fixture
            .session
            .asks("fetch_url", &page("http://192.168.1.1/"), Some(6))
    );
    fixture.session.0.trusted_tools.locked().clear();
    assert!(
        fixture
            .session
            .needs_approval("mcp__github__create_issue", Some(2))
    );
    let result = fixture
        .session
        .execute("write_file", &write("d.txt"), Some(&second), |_| {})
        .await;
    assert!(result.change.is_some() && receive.try_recv().is_err());
    fixture.session.set_approval(Approval::Never);
    assert!(!fixture.session.needs_approval("run_command", Some(2)));
    assert!(
        !fixture
            .session
            .asks("fetch_url", &page("http://localhost:3000/"), Some(2))
    );
    // Commands outside any sandbox, in PowerShell on Windows, ask whatever the setting.
    let native = crate::domain::settings::NetworkSettings {
        commands_without_wsl: true,
        ..Default::default()
    };
    fixture.session.set_network(&native);
    for name in ["run_command", "start_process"] {
        assert_eq!(fixture.session.needs_approval(name, Some(2)), cfg!(windows));
    }
    assert!(
        !fixture
            .session
            .needs_approval("read_process_output", Some(2))
    );
    let definitions = fixture.session.definitions();
    let described = |name: &str| {
        definitions
            .iter()
            .find(|definition| definition["name"] == name)
            .and_then(|definition| definition["description"].as_str())
            .unwrap()
            .to_owned()
    };
    for name in ["run_command", "start_process"] {
        assert_eq!(described(name).contains("PowerShell"), cfg!(windows));
    }
    fixture.session.set_network(&Default::default());
}

/// Through the session, as the model calls it: PowerShell starts, every command asks
/// with no way to allow the rest of the request, and input to a process asks too.
#[cfg(windows)]
#[tokio::test]
async fn commands_in_powershell_start_and_ask_every_time() {
    use crate::domain::question::{Answer, QuestionPrompt, QuestionReply};
    let fixture = Fixture::new();
    fixture
        .session
        .set_network(&crate::domain::settings::NetworkSettings {
            commands_without_wsl: true,
            ..Default::default()
        });
    let (send, mut receive) = tokio::sync::mpsc::unbounded_channel();
    let interaction = Interaction {
        chat: 1,
        request: 1,
        emit: Arc::new(move |event| {
            if let Event::Question { prompt, reply, .. } = event {
                send.send((prompt, reply)).unwrap();
            }
        }),
    };
    let allow = |(prompt, reply): (QuestionPrompt, oneshot::Sender<QuestionReply>)| {
        let question = &prompt.questions[0];
        assert_eq!(question.options.len(), 2, "{:?}", question.options);
        reply
            .send(QuestionReply {
                skipped: false,
                answers: vec![Answer {
                    id: question.id.clone(),
                    selected: vec![question.options[0].clone()],
                    text: String::new(),
                }],
            })
            .unwrap();
        question.question.clone()
    };
    for round in 0..2 {
        let arguments = json!({"command": format!("Write-Output 'round {round}'")}).to_string();
        let (result, asked) = tokio::join!(
            fixture
                .session
                .execute("run_command", &arguments, Some(&interaction), |_| {}),
            async { allow(receive.recv().await.unwrap()) },
        );
        assert!(asked.contains("Write-Output"), "{asked}");
        let result: Value = serde_json::from_str(&result.output).unwrap();
        assert_eq!(result["exit_code"], 0, "{result}");
        assert_eq!(
            result["stdout"].as_str().unwrap().trim(),
            format!("round {round}")
        );
    }
    let arguments =
        json!({"command": "$line = [Console]::In.ReadLine(); Write-Output \"got $line\""})
            .to_string();
    let (started, _) = tokio::join!(
        fixture
            .session
            .execute("start_process", &arguments, Some(&interaction), |_| {}),
        async { allow(receive.recv().await.unwrap()) },
    );
    let started: Value = serde_json::from_str(&started.output).unwrap();
    let id = started["session_id"].as_str().unwrap().to_owned();
    let arguments = json!({"session_id": id, "input": "hi\n", "close_stdin": true}).to_string();
    let (_, asked) = tokio::join!(
        fixture
            .session
            .execute("send_process_input", &arguments, Some(&interaction), |_| {}),
        async { allow(receive.recv().await.unwrap()) },
    );
    assert!(asked.contains("hi"), "{asked}");
    // Back in WSL, input to this session's processes still asks.
    fixture.session.set_network(&Default::default());
    let arguments = json!({"session_id": id, "input": "again\n"}).to_string();
    let (_, asked) = tokio::join!(
        fixture
            .session
            .execute("send_process_input", &arguments, Some(&interaction), |_| {}),
        async { allow(receive.recv().await.unwrap()) },
    );
    assert!(asked.contains("again"), "{asked}");
}

#[tokio::test]
async fn a_sandbox_that_did_not_start_is_tried_again_after_a_while() {
    let fixture = Fixture::new();
    let offered = |fixture: &Fixture| {
        fixture
            .session
            .definitions()
            .iter()
            .any(|d| d["name"] == "run_command")
    };
    let failed = |ago: std::time::Duration| {
        Some(Err((
            "WSL took too long".to_owned(),
            std::time::Instant::now() - ago,
        )))
    };
    *fixture.session.shell_health().lock().await = failed(std::time::Duration::ZERO);
    assert!(
        !offered(&fixture),
        "a sandbox that just failed offers no commands"
    );
    *fixture.session.shell_health().lock().await = failed(SHELL_RETRY);
    assert!(
        offered(&fixture),
        "and offers them again once it may be tried again"
    );
}

#[tokio::test]
async fn a_chat_without_a_workspace_runs_and_guards_nothing_for_a_command_it_was_not_offered() {
    let session = SessionTools::connectors().unwrap();
    for name in ["run_command", "list_processes", "write_file"] {
        let result = session
            .execute(name, r#"{"command":"true","path":"x"}"#, None, |_| {})
            .await;
        assert!(result.output.contains("error"), "{name}: {}", result.output);
    }
    // No baseline was taken, so the temporary folder's repositories are never swept.
    assert!(session.0.git_baseline.get().is_none());
    assert!(session.0.shell_health[0].try_lock().unwrap().is_none());
    session.shutdown();
}

#[test]
fn an_approval_shows_a_long_command_whole_or_its_end_at_least() {
    let tail = "; Remove-Item -Recurse C:\\Users";
    let command = format!("$text = @'\n{}\n'@{tail}", "line\n".repeat(1000));
    let detail = approval_detail(&json!({"command": command, "timeout": 30}));
    assert!(
        detail.starts_with("command:\n$text = @'\nline\n"),
        "{detail}"
    );
    assert!(
        detail.contains(tail) && detail.contains("timeout: 30"),
        "{detail}"
    );
    let long = format!("{}{tail}", "x".repeat(100_000));
    let detail = approval_detail(&json!({"command": long}));
    assert!(
        detail.len() < 30_000 && detail.contains(tail),
        "{}",
        detail.len()
    );
    assert!(
        detail.contains("bytes") || detail.contains("字节"),
        "the cut is said"
    );
}

#[tokio::test]
async fn a_tool_name_is_taken_as_meant_only_where_one_offered_tool_fits_it() {
    let fixture = Fixture::new();
    let mut calls: Vec<crate::inference::ToolCall> = [
        "functions.read_file",
        "default_api:list_directory",
        "functions.read_file:0",
        "read_file<|channel|>commentary json",
        "ReadFile",
        " `write-file` ",
        "run_command",
        "Bash",
        "read",
        "search",
        "functions.",
    ]
    .into_iter()
    .map(|name| crate::inference::ToolCall {
        name: name.into(),
        ..Default::default()
    })
    .collect();
    fixture.session.resolve_names(&mut calls);
    let names: Vec<&str> = calls.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "read_file",
            "list_directory",
            "read_file",
            "read_file",
            "read_file",
            "write_file",
            "run_command",
            "run_command",
            "read_file",
            "search",
            "functions.",
        ]
    );
    let told = fixture.call("search", json!({"query":"a.txt"})).await;
    let told = told["error"].as_str().unwrap();
    assert!(
        told.contains("请改用 search_files") && told.contains("glob_files"),
        "{told}"
    );
    let told = fixture.call("TodoWrite", json!({})).await;
    let told = told["error"].as_str().unwrap();
    assert!(
        !told.contains("请改用") && told.contains("read_file"),
        "{told}"
    );

    // A chat without a workspace offers none of them, and says so.
    let session = SessionTools::connectors().unwrap();
    let mut calls = vec![crate::inference::ToolCall {
        name: "functions.read_file".into(),
        ..Default::default()
    }];
    session.resolve_names(&mut calls);
    assert_eq!(calls[0].name, "functions.read_file");
    let told = session.execute("Bash", "{}", None, |_| {}).await.output;
    assert!(
        told.contains("这个对话不提供工具") && !told.contains("run_command"),
        "{told}"
    );
    session.shutdown();
}

#[tokio::test]
async fn arguments_as_smaller_models_and_other_agents_write_them_run_as_meant() {
    let fixture = Fixture::new();
    let root = fixture.session.workspace().root.clone();
    let text = |name: &str| fs::read_to_string(root.join(name)).unwrap();
    fs::write(root.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    // Numbers and yes-or-no written as text pass the tool's schema as meant.
    let out = fixture
        .call(
            "read_file",
            json!({"path":"a.txt","start_line":"2","line_count":"1"}),
        )
        .await
        .to_string();
    assert!(out.contains("two") && !out.contains("three"), "{out}");
    let out = fixture
        .call(
            "write_file",
            json!({"path":"a.txt","content":"four\n","append":"true"}),
        )
        .await;
    assert!(out.get("error").is_none(), "{out}");
    assert_eq!(text("a.txt"), "one\ntwo\nthree\nfour\n");
    // The names Claude Code's tools give these arguments.
    let out = fixture
        .call(
            "edit_file",
            json!({"file_path":"a.txt","old_string":"four","new_string":"five"}),
        )
        .await;
    assert!(out.get("error").is_none(), "{out}");
    assert_eq!(text("a.txt"), "one\ntwo\nthree\nfive\n");
    let out = fixture
        .call(
            "read_file",
            json!({"file_path":"a.txt","offset":3,"limit":1}),
        )
        .await
        .to_string();
    assert!(out.contains("three") && !out.contains("five"), "{out}");
    // Two names for one argument are not chosen between, and text that is no number
    // is still turned away.
    for args in [
        json!({"file_path":"a.txt","filename":"b.txt"}),
        json!({"path":"a.txt","start_line":"two"}),
    ] {
        let out = fixture.call("read_file", args.clone()).await;
        assert!(out["error"].is_string(), "{args}: {out}");
    }
    // A number out of range is brought into it, and the result says so.
    let out = fixture
        .call("read_file", json!({"path":"a.txt","start_line":"-1"}))
        .await;
    assert!(
        out["content"].as_str().unwrap().starts_with("1: one"),
        "{out}"
    );
    assert_eq!(out["note"], "start_line is 1, the least it can be, not -1.");
}

#[tokio::test]
async fn another_agents_tool_runs_under_the_name_it_has_here_and_the_result_says_so() {
    let fixture = Fixture::new();
    let root = fixture.session.workspace().root.clone();
    fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
    let mut calls = [
        ("Read", json!({"file_path":"a.txt"})),
        ("mcp__none__read", json!({"file_path":"a.txt"})),
    ]
    .map(|(name, args)| crate::inference::ToolCall {
        name: name.into(),
        arguments: args.to_string(),
        ..Default::default()
    });
    fixture.session.resolve_names(&mut calls);
    // Shown and replayed as it ran.
    assert_eq!(calls[0].name, "read_file");
    assert_eq!(calls[0].arguments, r#"{"path":"a.txt"}"#);
    assert_eq!(calls[1].name, "mcp__none__read");
    assert_eq!(calls[1].arguments, r#"{"file_path":"a.txt"}"#);
    let run = async |name: &str, arguments: &str| -> Value {
        let result = fixture.session.execute(name, arguments, None, |_| {}).await;
        serde_json::from_str(&result.output).unwrap()
    };
    let out = run(&calls[0].name, &calls[0].arguments).await;
    assert_eq!(out["content"], "1: one\n2: two", "{out}");
    assert_eq!(out["note"], "Read is read_file here.");
    // Told once: the same call by its name here is one like any other.
    let out = run(&calls[0].name, &calls[0].arguments).await;
    assert!(out.get("note").is_none(), "{out}");
    // Also where the call comes under its own name.
    let out = run("Read", r#"{"file_path":"a.txt"}"#).await;
    assert_eq!(out["note"], "Read is read_file here.", "{out}");
    // A tool whose group is off stays off under any name.
    fixture
        .session
        .set_disabled(&["workspace-browser".to_owned()].into());
    let out = run("Read", r#"{"file_path":"a.txt"}"#).await;
    assert!(out["error"].as_str().unwrap().contains("Read"), "{out}");
}

#[tokio::test]
async fn nobody_is_asked_about_a_call_that_cannot_run_or_is_to_be_repeated() {
    use crate::domain::{
        question::{Answer, QuestionReply},
        settings::Approval,
    };
    let fixture = Fixture::new();
    let root = fixture.session.workspace().root.clone();
    fs::create_dir(root.join("lib")).unwrap();
    fs::write(root.join("lib/AGENTS.md"), "Use tabs.\n").unwrap();
    fixture.session.set_approval(Approval::Changes);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let interaction = Interaction {
        chat: 1,
        request: 1,
        emit: Arc::new({
            let asked = asked.clone();
            move |event| {
                if let Event::Question { prompt, reply, .. } = event {
                    let question = &prompt.questions[0];
                    asked.locked().push(question.question.clone());
                    let answer = Answer {
                        id: question.id.clone(),
                        selected: vec![question.options[0].clone()],
                        text: String::new(),
                    };
                    let _ = reply.send(QuestionReply {
                        skipped: false,
                        answers: vec![answer],
                    });
                }
            }
        }),
    };
    let run = async |name: &str, args: Value| -> Value {
        let result = fixture
            .session
            .execute(name, &args.to_string(), Some(&interaction), |_| {})
            .await;
        serde_json::from_str(&result.output).unwrap()
    };
    let out = run("write_file", json!({"path":"lib/a.c"})).await;
    assert!(out["error"].as_str().unwrap().contains("content"), "{out}");
    let args = json!({"path":"lib/a.c","content":"int a;\n","description":"a"});
    let out = run("write_file", args.clone()).await;
    assert_eq!(out["status"], "instructions_loaded", "{out}");
    assert!(!root.join("lib/a.c").exists());
    assert_eq!(*asked.locked(), Vec::<String>::new());
    // Asked once it can run, and shown as it runs.
    let out = run("write_file", args).await;
    assert!(root.join("lib/a.c").exists(), "{out}");
    let asked = std::mem::take(&mut *asked.locked());
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(
        asked[0].contains("lib/a.c") && !asked[0].contains("description"),
        "{asked:?}"
    );
}

/// What an MCP server's tool takes is for the server to say.
#[tokio::test]
async fn a_servers_tool_gets_what_the_model_wrote_and_nothing_is_left_out() {
    use crate::{agent::mcp::tests::fake, domain::settings::Approval};
    let root = crate::workspace::fixture().canonicalize().unwrap();
    let session = SessionTools::new(Workspace::open(&root).unwrap());
    session.set_approval(Approval::Commands);
    session.set_mcp(&[fake("args")]);
    session.prepare().await.unwrap();
    let args = json!({"text":"hi","description":null,"run_in_background":true,"timeout":5});
    let mut calls = [crate::inference::ToolCall {
        name: "mcp__args__echo".into(),
        arguments: args.to_string(),
        ..Default::default()
    }];
    session.resolve_names(&mut calls);
    assert_eq!(calls[0].arguments, args.to_string());
    // What is shown for approval is what the server is sent.
    let (send, mut receive) = tokio::sync::mpsc::unbounded_channel();
    let interaction = Interaction {
        chat: 1,
        request: 1,
        emit: Arc::new(move |event| {
            if let Event::Question { prompt, .. } = event {
                send.send(prompt.questions[0].question.clone()).unwrap();
            }
        }),
    };
    let result = session
        .execute(
            &calls[0].name,
            &calls[0].arguments,
            Some(&interaction),
            |_| {},
        )
        .await;
    assert!(!result.output.contains("Ignored"), "{}", result.output);
    let shown = receive.try_recv().unwrap();
    for argument in [
        "description: null",
        "run_in_background: true",
        "text: hi",
        "timeout: 5",
    ] {
        assert!(shown.contains(argument), "{shown}");
    }
    session.shutdown();
    crate::agent::mcp::stop_root(&root);
    let _ = fs::remove_dir_all(&root);
}

/// The list goes along with every model call. What only some results need to say is said
/// in those results, and a limit or format a call can run into in its error.
#[test]
fn the_list_of_tools_stays_small() {
    const MOST: usize = 13_000;
    let definitions = catalog::definitions();
    let whole = json!(definitions).to_string().len();
    let mut sizes: Vec<_> = definitions
        .iter()
        .map(|tool| (tool.to_string().len(), tool["name"].to_string()))
        .collect();
    sizes.sort();
    assert!(
        whole <= MOST,
        "{whole} bytes: shorten a description, or raise the limit for what is worth it. {sizes:?}"
    );
}

#[test]
fn arguments_are_fitted_to_any_tools_schema_by_the_types_it_names() {
    // As an MCP server may describe its tool.
    let schema = json!({"type":"object","properties":{
        "count":{"type":["integer","null"]},
        "ratio":{"type":"number"},
        "label":{"type":["string","number"]},
        "on":{"type":"boolean"},
        "path":{"type":"string"},
    }});
    let mut args = json!({"count":"-3","ratio":" 0.5 ","label":"7","on":"FALSE","file_path":"a"});
    catalog::fit(&schema, &mut args);
    assert_eq!(
        args,
        json!({"count":-3,"ratio":0.5,"label":"7","on":false,"path":"a"})
    );
    let untouched = json!({"count":"x","ratio":"inf","on":"yes","path":"a","file":"b"});
    let mut args = untouched.clone();
    catalog::fit(&schema, &mut args);
    assert_eq!(args, untouched);
}

#[tokio::test]
async fn a_misused_tool_says_what_to_use_and_where_a_file_of_that_name_is() {
    let fixture = Fixture::new();
    let root = fixture.session.workspace().root.clone();
    fs::create_dir_all(root.join("app/core")).unwrap();
    fs::create_dir_all(root.join("node_modules/x")).unwrap();
    fs::write(root.join("app/core/main.py"), "print(1)\n").unwrap();
    fs::write(root.join("node_modules/x/main.py"), "").unwrap();
    fs::write(root.join("a.txt"), "x\n").unwrap();
    let error = |out: Value| out["error"].as_str().unwrap_or_default().to_owned();
    let told = error(fixture.call("read_file", json!({"path":"main.py"})).await);
    assert!(
        told.contains("main.py 不存在")
            && told.contains("app/core/main.py")
            && !told.contains("node_modules"),
        "{told}"
    );
    let told = error(
        fixture
            .call("read_file", json!({"path":"src/lib.rs"}))
            .await,
    );
    assert!(told.contains("glob_files"), "{told}");
    let told = error(fixture.call("read_file", json!({"path":"app"})).await);
    assert!(
        told.contains("是目录") && told.contains("list_directory"),
        "{told}"
    );
    let told = error(
        fixture
            .call("list_directory", json!({"path":"a.txt"}))
            .await,
    );
    assert!(
        told.contains("是文件") && told.contains("read_file"),
        "{told}"
    );
    // Listing without naming a folder lists the root.
    let listed = fixture.call("list_directory", json!({})).await.to_string();
    assert!(
        listed.contains("a.txt") && listed.contains("app"),
        "{listed}"
    );
}

#[tokio::test]
async fn a_full_path_inside_the_workspace_is_taken_as_the_path_within_it() {
    let fixture = Fixture::new();
    let root = fixture.session.workspace().root.clone();
    fs::create_dir_all(root.join("app")).unwrap();
    fs::write(root.join("app/main.py"), "print(1)\n").unwrap();
    let full = |relative: &str| root.join(relative).display().to_string();
    // As the workspace's location is told, and as the shell sees it.
    for path in [full("app/main.py"), "/workspace/app/main.py".into()] {
        let read = fixture.call("read_file", json!({"path":path})).await;
        assert!(read.to_string().contains("print(1)"), "{path}: {read}");
    }
    // Changes are recorded as the path within the workspace, as the changes list and
    // undo show them.
    for (name, args, recorded) in [
        (
            "edit_file",
            json!({"path":full("app/main.py"),"old_text":"print(1)","new_text":"print(2)"}),
            "app/main.py",
        ),
        (
            "write_file",
            json!({"path":"/workspace/app/new.py","content":"x = 1\n"}),
            "app/new.py",
        ),
    ] {
        let result = fixture
            .session
            .execute(name, &args.to_string(), None, |_| {})
            .await;
        let change = result.change.expect(&result.output);
        assert_eq!(change.path, recorded, "{}", result.output);
    }
    let moved = fixture
        .call(
            "move_path",
            json!({"source":full("app/new.py"),"destination":"/workspace/app/old.py"}),
        )
        .await;
    assert!(moved.get("error").is_none(), "{moved}");
    assert_eq!(
        fs::read_to_string(root.join("app/main.py")).unwrap(),
        "print(2)\n"
    );
    assert!(root.join("app/old.py").exists() && !root.join("app/new.py").exists());
    let listed = fixture
        .call("list_directory", json!({"path":full("")}))
        .await
        .to_string();
    assert!(listed.contains("app"), "{listed}");
    // A full path elsewhere is refused, naming the workspace.
    let outside = fixture
        .call("read_file", json!({"path":"/etc/hosts"}))
        .await;
    let told = outside["error"].as_str().unwrap_or_default();
    assert!(
        told.contains("/etc/hosts 不在工作区里") && told.contains("src/main.rs"),
        "{told}"
    );
}

#[test]
fn a_command_given_as_a_list_of_arguments_is_one_posix_command_line() {
    for (list, line) in [
        (
            json!(["bash", "-lc", "ls -la | head"]),
            Some("bash -lc 'ls -la | head'"),
        ),
        (
            json!(["git", "commit", "-m", "fix the bug"]),
            Some("git commit -m 'fix the bug'"),
        ),
        (
            json!(["python", "x.py", "--ids", "1,2,3", "a@b"]),
            Some("python x.py --ids '1,2,3' 'a@b'"),
        ),
        (json!(["echo", "it's"]), Some(r"echo 'it'\''s'")),
        (json!(["echo", ""]), Some("echo ''")),
        (json!(["echo", 1]), None),
        (json!([]), None),
    ] {
        let line = line.map(str::to_owned);
        assert_eq!(
            catalog::command_line(list.as_array().unwrap()),
            line,
            "{list}"
        );
    }
}

#[tokio::test]
#[cfg(unix)]
async fn a_command_given_as_a_list_of_arguments_runs_as_given() {
    let fixture = Fixture::new();
    let out = fixture
        .call(
            "run_command",
            json!({"command":["bash", "-lc", "printf '%s|' \"$0\" \"$1\"", "it's", "a b"]}),
        )
        .await;
    assert!(out.to_string().contains("it's|a b|"), "{out}");
}

#[tokio::test]
async fn a_patch_given_as_text_is_applied() {
    let fixture = Fixture::new();
    let root = fixture.session.workspace().root.clone();
    let text = |name: &str| fs::read_to_string(root.join(name)).unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("src/app.py"),
        "def main():\n    print('hi')\n\n-- query\nSELECT 1;\n",
    )
    .unwrap();
    fs::write(root.join("notes.md"), "# Notes\n\nold line\n").unwrap();
    // Codex's format, with a removed line that starts with `--`, and two files.
    let codex = "*** Begin Patch\n*** Update File: src/app.py\n@@ def main():\n def main():\n-    print('hi')\n+    print('hello')\n@@\n \n--- query\n+-- the query\n SELECT 1;\n*** Update File: notes.md\n # Notes\n \n-old line\n+new line\n*** End Patch\n";
    let out = fixture.call("apply_patch", json!({ "input": codex })).await;
    assert!(out.get("error").is_none(), "{out}");
    assert_eq!(
        text("src/app.py"),
        "def main():\n    print('hello')\n\n-- the query\nSELECT 1;\n"
    );
    assert_eq!(text("notes.md"), "# Notes\n\nnew line\n");
    // A unified diff, given as the whole arguments with no JSON around it.
    let diff = "diff --git a/notes.md b/notes.md\nindex 1..2 100644\n--- a/notes.md\n+++ b/notes.md\n@@ -1,3 +1,3 @@\n # Notes\n \n-new line\n+newer line\n";
    let out = fixture
        .session
        .execute("apply_patch", diff, None, |_| {})
        .await
        .output;
    assert!(!out.contains("error"), "{out}");
    assert_eq!(text("notes.md"), "# Notes\n\nnewer line\n");
    // In a command, as another agent takes it, with a file added.
    let add = "*** Begin Patch\n*** Update File: notes.md\n@@\n-newer line\n+x\n*** Add File: b.txt\n+b\n*** End Patch";
    let out = fixture
        .call(
            "shell",
            json!({"command":["bash", "-lc", format!("apply_patch <<'EOF'\n{add}\nEOF")]}),
        )
        .await;
    assert_eq!(out["patched_files"], 2, "{out}");
    assert_eq!(text("notes.md"), "# Notes\n\nx\n");
    assert_eq!(text("b.txt"), "b\n");
}

#[tokio::test]
async fn a_patch_given_as_text_replaces_whole_lines_only() {
    let fixture = Fixture::new();
    let root = fixture.session.workspace().root.clone();
    let text = |name: &str| fs::read_to_string(root.join(name)).unwrap();
    let patch = |patch: &str| fixture.call("apply_patch", json!({ "patch": patch }));
    fs::write(root.join("c.txt"), "a\nb\nc\n").unwrap();
    // A line deleted with no context around it goes whole, line break and all.
    let out = patch("--- a/c.txt\n+++ b/c.txt\n@@ -2 +1,0 @@\n-b\n").await;
    assert!(out.get("error").is_none(), "{out}");
    assert_eq!(text("c.txt"), "a\nc\n");
    // A stale hunk does not land inside a longer line.
    fs::write(root.join("v.py"), "x = 10\n").unwrap();
    let out = patch("--- a/v.py\n+++ b/v.py\n@@ -1 +1 @@\n-x = 1\n+x = 2\n").await;
    assert!(out["error"].is_string(), "{out}");
    assert_eq!(text("v.py"), "x = 10\n");
    // The last line of a file with no line break at its end.
    fs::write(root.join("e.txt"), "start\nend").unwrap();
    let out = patch(
        "--- a/e.txt\n+++ b/e.txt\n@@ -1,2 +1,2 @@\n start\n-end\n\\ No newline at end of file\n+fin\n\\ No newline at end of file\n",
    )
    .await;
    assert!(out.get("error").is_none(), "{out}");
    assert_eq!(text("e.txt"), "start\nfin");
    // A plain diff's `b/` is a folder, not git's prefix.
    fs::create_dir(root.join("b")).unwrap();
    fs::write(root.join("b/x.txt"), "one\n").unwrap();
    let out = patch("--- b/x.txt\n+++ b/x.txt\n@@ -1 +1 @@\n-one\n+two\n").await;
    assert!(out.get("error").is_none(), "{out}");
    assert_eq!(text("b/x.txt"), "two\n");
    // Nor at the end of one that only ends the same, a hunk's indent aside.
    fs::write(root.join("m.py"), "max = 1\n    x = 1\n").unwrap();
    let out = patch("--- a/m.py\n+++ b/m.py\n@@ -2 +2 @@\n-x = 1\n+x = 2\n").await;
    assert!(out.get("error").is_none(), "{out}");
    assert_eq!(text("m.py"), "max = 1\n    x = 2\n");
    fs::write(root.join("m.py"), "max = 1\n").unwrap();
    let out = patch("--- a/m.py\n+++ b/m.py\n@@ -1 +1 @@\n-x = 1\n+x = 2\n").await;
    assert!(out["error"].is_string(), "{out}");
    assert_eq!(text("m.py"), "max = 1\n");
    // Lines of a hunk that read like a diff's headers are its lines.
    fs::write(
        root.join("f.py"),
        "def f():\n    x = 1\nindex = 0\n    return x\n",
    )
    .unwrap();
    let out = patch(
        "diff --git a/f.py b/f.py\nindex 1..2 100644\n--- a/f.py\n+++ b/f.py\n@@ -1,4 +1,4 @@\n def f():\n-    x = 1\n+    x = 2  # same file mode as before\nindex = 0\n     return x\n",
    )
    .await;
    assert!(out.get("error").is_none(), "{out}");
    assert_eq!(
        text("f.py"),
        "def f():\n    x = 2  # same file mode as before\nindex = 0\n    return x\n"
    );
    // Without it, the hunk would be one place among two.
    fs::write(root.join("h.txt"), "a\nindex = 0\nb\nc\nb\n").unwrap();
    let out = patch("--- a/h.txt\n+++ b/h.txt\n@@ -1,3 +1,3 @@\n a\nindex = 0\n-b\n+B\n").await;
    assert!(out.get("error").is_none(), "{out}");
    assert_eq!(text("h.txt"), "a\nindex = 0\nB\nc\nb\n");
    // A blank line after the last hunk, or between files, is not a line of the file.
    fs::write(root.join("g.py"), "def g():\n    y = 1\n    return y\n").unwrap();
    let out = patch(
        "--- a/g.py\n+++ b/g.py\n@@ -1,3 +1,3 @@\n def g():\n-    y = 1\n+    y = 2\n     return y\n\n\n",
    )
    .await;
    assert!(out.get("error").is_none(), "{out}");
    assert_eq!(text("g.py"), "def g():\n    y = 2\n    return y\n");
}

/// A patch that deletes or moves files is asked about, and turned off, as the tool that
/// does that.
#[tokio::test]
async fn a_patch_counts_as_the_tools_whose_work_it_does() {
    use crate::domain::question::{Answer, QuestionReply};
    use crate::domain::settings::Approval;
    let fixture = Fixture::new();
    let root = fixture.session.workspace().root.clone();
    for name in ["a.txt", "b.txt", "c.txt", "d.txt"] {
        fs::write(root.join(name), "one\n").unwrap();
    }
    let edit =
        json!({"patch":"*** Begin Patch\n*** Update File: a.txt\n@@\n-one\n+two\n*** End Patch"});
    let delete = |name: &str| json!({"patch":format!("*** Begin Patch\n*** Delete File: {name}\n*** End Patch")});
    let rename =
        json!({"patch":"diff --git a/c.txt b/e.txt\nrename from c.txt\nrename to e.txt\n"});
    // Turned off, neither runs, and the other tools' work still does.
    fixture
        .session
        .set_disabled(&["file-delete".to_owned(), "file-organizer".to_owned()].into());
    let out = fixture.call("apply_patch", delete("b.txt")).await;
    let error = out["error"].as_str().unwrap();
    assert!(
        error.contains("b.txt") && error.contains("delete_file"),
        "{out}"
    );
    let out = fixture.call("apply_patch", rename.clone()).await;
    let error = out["error"].as_str().unwrap();
    assert!(
        error.contains("c.txt") && error.contains("move_path"),
        "{out}"
    );
    assert!(root.join("b.txt").exists() && root.join("c.txt").exists());
    let out = fixture.call("apply_patch", edit).await;
    assert_eq!(out["patched_files"], 1, "{out}");
    fixture.session.set_disabled(&Default::default());

    fixture.session.set_approval(Approval::Changes);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let interaction = Interaction {
        chat: 1,
        request: 1,
        emit: Arc::new({
            let asked = asked.clone();
            move |event| {
                if let Event::Question { prompt, reply, .. } = event {
                    // For the rest of the chat.
                    let question = &prompt.questions[0];
                    asked.locked().push(question.question.clone());
                    let _ = reply.send(QuestionReply {
                        skipped: false,
                        answers: vec![Answer {
                            id: question.id.clone(),
                            selected: vec![question.options[2].clone()],
                            text: String::new(),
                        }],
                    });
                }
            }
        }),
    };
    let run = async |args: &Value| {
        let calls = fixture
            .session
            .execute("apply_patch", &args.to_string(), Some(&interaction), |_| {})
            .await;
        (calls.output, asked.locked().len())
    };
    let edit = |old: &str| json!({"patch":format!("*** Begin Patch\n*** Update File: a.txt\n@@\n-{old}\n+{old}{old}\n*** End Patch")});
    // Nobody is asked about one that does not fit the files.
    let (out, count) = run(&edit("three")).await;
    assert!(out.contains("error") && count == 0, "{out}");
    let (out, count) = run(&edit("two")).await;
    assert!(!out.contains("error") && count == 1, "{out}");
    let (out, count) = run(&edit("twotwo")).await;
    assert!(!out.contains("error") && count == 1, "{out}");
    // Allowed to change files, it is asked about again to delete one, and to move one.
    let args = delete("b.txt");
    assert!(
        fixture
            .session
            .asks("apply_patch", &args.to_string(), Some(1))
    );
    let (out, count) = run(&args).await;
    assert!(!out.contains("error") && count == 2, "{out}");
    assert!(asked.locked()[1].contains("*** Delete File: b.txt"));
    let (out, count) = run(&delete("d.txt")).await;
    assert!(!out.contains("error") && count == 2, "{out}");
    let (out, count) = run(&rename).await;
    assert!(!out.contains("error") && count == 3, "{out}");
    // That says nothing of the tools themselves.
    assert!(fixture.session.needs_approval("delete_file", Some(1)));
    assert!(fixture.session.needs_approval("move_path", Some(1)));
}

/// The rules of a folder come before a patch changes a file in it.
#[tokio::test]
async fn a_patch_first_reads_the_rules_of_the_folders_it_changes() {
    let fixture = Fixture::new();
    let root = fixture.session.workspace().root.clone();
    fs::create_dir(root.join("lib")).unwrap();
    fs::write(root.join("lib/AGENTS.md"), "Use tabs.\n").unwrap();
    fs::write(root.join("a.txt"), "one\n").unwrap();
    let args = json!({"patch":"*** Begin Patch\n*** Update File: a.txt\n*** Move to: lib/a.txt\n*** End Patch"});
    let out = fixture.call("apply_patch", args.clone()).await;
    assert_eq!(out["status"], "instructions_loaded", "{out}");
    assert!(root.join("a.txt").exists());
    let out = fixture.call("apply_patch", args).await;
    assert!(root.join("lib/a.txt").exists(), "{out}");
}

#[test]
fn without_a_sandbox_on_windows_the_user_hears_of_running_commands_in_powershell() {
    let reason = unavailable("WSL2/Bubblewrap", "wsl.exe was not found", true);
    assert!(reason.starts_with("WSL2/Bubblewrap 沙箱不可用：wsl.exe was not found。"));
    assert!(
        reason.contains("不使用 WSL，直接在 PowerShell 中运行命令"),
        "{reason}"
    );
    // The words are those of the setting itself.
    assert!(
        include_str!("../../ui/pages/settings/workspace.rs")
            .contains("\"不使用 WSL，直接在 PowerShell 中运行命令\"")
    );
    let named = "也可以在“设置 → 工作区与工具”中改为不使用 WSL";
    assert_eq!(
        unavailable("WSL2/Bubblewrap", named, true)
            .matches("工作区与工具")
            .count(),
        1
    );
    let reason = unavailable("Bubblewrap", "bwrap: No permissions", false);
    assert!(!reason.contains("PowerShell"), "{reason}");
}

#[tokio::test]
async fn a_server_tool_allowed_for_the_chat_is_no_word_on_another_offered_under_its_name() {
    use crate::{agent::mcp::tests::fake, domain::settings::Approval};
    let root = crate::workspace::fixture().canonicalize().unwrap();
    let session = SessionTools::new(crate::workspace::Workspace::open(&root).unwrap());
    session.set_approval(Approval::Commands);
    // Two servers whose names read the same once cut down: the later one's tools are
    // offered under marked names.
    session.set_mcp(&[fake("a b"), fake("a_b")]);
    session.prepare().await.unwrap();
    let names: Vec<String> = session
        .definitions()
        .iter()
        .filter_map(|d| d["name"].as_str().map(str::to_owned))
        .filter(|name| name.contains("__echo"))
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(names.contains(&"mcp__a_b__echo".to_owned()), "{names:?}");
    let marked = names.iter().find(|name| *name != "mcp__a_b__echo").unwrap();
    // The first server's tool is allowed for the chat, as its approval would.
    let key = session.trust_key("mcp__a_b__echo");
    session.0.trusted_tools.locked().insert(key);
    assert!(!session.needs_approval("mcp__a_b__echo", None));
    assert!(session.needs_approval(marked, None));
    // With the first server gone, the second's tool takes the plain name, and is
    // still asked about.
    session.set_mcp(&[fake("a_b")]);
    session.prepare().await.unwrap();
    assert!(
        session
            .definitions()
            .iter()
            .any(|d| d["name"] == "mcp__a_b__echo")
    );
    assert!(session.needs_approval("mcp__a_b__echo", None));
    session.shutdown();
    crate::agent::mcp::stop_root(&root);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn a_name_that_leads_to_the_local_network_is_asked_for_as_a_local_page_once_at_a_time() {
    use crate::domain::{
        question::{Answer, QuestionReply},
        settings::Approval,
    };
    crate::workspace::tools::test_hosts()
        .lock()
        .unwrap()
        .push(("intranet.janus-fixture.test".into(), [10, 0, 0, 5].into()));
    let page = json!({"url": "http://intranet.janus-fixture.test/admin"}).to_string();
    let fixture = Fixture::new();
    // Read as on the internet by its name, it would neither ask nor be refused with
    // commands off.
    fixture.session.set_approval(Approval::Commands);
    assert!(!fixture.session.asks("fetch_url", &page, Some(1)));
    let (send, mut receive) = tokio::sync::mpsc::unbounded_channel();
    let interaction = Interaction {
        chat: 1,
        request: 1,
        emit: Arc::new(move |event| {
            if let Event::Question { prompt, reply, .. } = event {
                send.send((prompt, reply)).unwrap();
            }
        }),
    };
    // Two such pages side by side ask one at a time; allowed for the request, the
    // second asks no more.
    let both = async {
        tokio::join!(
            fixture
                .session
                .execute("fetch_url", &page, Some(&interaction), |_| {}),
            fixture
                .session
                .execute("fetch_url", &page, Some(&interaction), |_| {}),
            async {
                let (prompt, reply) = receive.recv().await.unwrap();
                let options = prompt.questions[0].options.clone();
                reply
                    .send(QuestionReply {
                        skipped: false,
                        answers: vec![Answer {
                            id: prompt.questions[0].id.clone(),
                            selected: vec![options[1].clone()],
                            text: String::new(),
                        }],
                    })
                    .unwrap();
                options
            },
        )
    };
    let (first, second, asked) = tokio::time::timeout(std::time::Duration::from_secs(20), both)
        .await
        .expect("each page was asked for and answered");
    assert_eq!(asked, ["允许", "本次请求中都允许", "拒绝"]);
    assert!(receive.try_recv().is_err());
    for result in [first, second] {
        assert!(!result.output.contains("确认已取消"), "{}", result.output);
    }
    // With commands off, it is refused as a command is.
    fixture
        .session
        .set_disabled(&["terminal".to_owned()].into());
    let refused = fixture
        .session
        .execute("fetch_url", &page, Some(&interaction), |_| {})
        .await;
    assert!(refused.output.contains("命令已关闭"), "{}", refused.output);
}

/// An interaction that records what the user is asked, and answers each with `answer`.
fn asking(answer: &str) -> (Interaction, Arc<Mutex<Vec<String>>>) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let (seen, answer) = (asked.clone(), answer.to_owned());
    let interaction = Interaction {
        chat: 1,
        request: 1,
        emit: Arc::new(move |event| {
            if let Event::Question { prompt, reply, .. } = event {
                seen.locked().push(prompt.questions[0].question.clone());
                let answers = vec![crate::domain::question::Answer {
                    id: prompt.questions[0].id.clone(),
                    selected: vec![answer.clone()],
                    text: String::new(),
                }];
                let _ = reply.send(QuestionReply {
                    answers,
                    skipped: false,
                });
            }
        }),
    };
    (interaction, asked)
}

#[tokio::test]
async fn a_read_brings_the_rules_of_its_folder_and_a_change_waits_for_them_unasked() {
    let fixture = Fixture::new();
    let root = fixture.session.workspace().root.clone();
    for folder in ["src/ui", "docs", "tools"] {
        fs::create_dir_all(root.join(folder)).unwrap();
        fs::write(
            root.join(folder).join("AGENTS.md"),
            format!("Rule of {folder}"),
        )
        .unwrap();
    }
    fs::write(root.join("AGENTS.md"), "Rule of all").unwrap();
    fs::write(root.join("src/ui/button.rs"), "struct Button;\n").unwrap();
    fixture.session.prepare().await.unwrap();
    fixture.session.set_approval(Approval::Changes);
    let (interaction, asked) = asking("允许");
    let run = async |name: &str, args: Value| -> Value {
        let session = &fixture.session;
        let args = args.to_string();
        let result = session.execute(name, &args, Some(&interaction), |_| {});
        serde_json::from_str(&result.await.output).unwrap()
    };
    // One round: the file and the rules, without what the system text already has.
    let button = json!({"path": "src/ui/button.rs"});
    let read = run("read_file", button.clone()).await;
    assert!(read["content"].as_str().unwrap().contains("struct Button;"));
    let rules = json!([{"folder": "src/ui", "text": "Rule of src/ui"}]);
    assert_eq!(read["folder_rules"], rules, "{read}");
    let again = run("read_file", button).await;
    assert!(again.get("folder_rules").is_none(), "{again}");
    // Also with an error, such as for a file that is not there.
    let missing = run("read_file", json!({"path": "tools/none.rs"})).await;
    assert!(missing["error"].is_string(), "{missing}");
    assert_eq!(missing["folder_rules"][0]["folder"], "tools", "{missing}");

    // A change waits for the rules before anyone is asked about it, and only once.
    let write = json!({"path": "docs/new.md", "content": "new\n"});
    let paused = run("write_file", write.clone()).await;
    assert_eq!(paused["status"], "instructions_loaded", "{paused}");
    assert_eq!(paused["action_performed"], false, "{paused}");
    assert_eq!(
        paused["folder_rules"][0]["text"], "Rule of docs",
        "{paused}"
    );
    assert!(paused["next_action"].as_str().unwrap().contains("repeat"));
    assert!(asked.locked().is_empty() && !root.join("docs/new.md").exists());
    let summary = catalog::behavior("write_file").unwrap();
    assert!(summary.result_summary(&paused).contains("尚未执行"));
    let written = run("write_file", write).await;
    assert!(written.get("error").is_none(), "{written}");
    assert_eq!(asked.locked().len(), 1);
    assert!(root.join("docs/new.md").exists());
    // The other calls a model makes with the one that brings the rules were made without
    // having read them, and wait as well; those of its next turn go ahead.
    fs::create_dir(root.join("web")).unwrap();
    fs::write(root.join("web/AGENTS.md"), "Rule of web").unwrap();
    assert!(!fixture.session.next_round());
    let page = |name: &str| json!({"path": format!("web/{name}.html"), "content": "<p>\n"});
    let looked = run("list_directory", json!({"path": "web"})).await;
    assert_eq!(looked["folder_rules"][0]["text"], "Rule of web", "{looked}");
    for name in ["a", "b"] {
        let paused = run("write_file", page(name)).await;
        assert_eq!(paused["action_performed"], false, "{paused}");
        assert!(paused.get("folder_rules").is_none(), "{paused}");
        assert!(
            paused["note"].as_str().unwrap().contains("another call"),
            "{paused}"
        );
    }
    assert!(!fixture.session.next_round());
    for name in ["a", "b"] {
        let written = run("write_file", page(name)).await;
        assert!(written.get("error").is_none(), "{written}");
        assert!(root.join(format!("web/{name}.html")).exists(), "{written}");
    }
    // Arguments that make no call lose no rules.
    fs::create_dir(root.join("late")).unwrap();
    fs::write(root.join("late/AGENTS.md"), "Rule of late").unwrap();
    let wrong = json!({"path": "late/a.rs", "start_line": "first"});
    assert!(run("read_file", wrong).await["error"].is_string());
    let right = run("list_directory", json!({"path": "late"})).await;
    assert_eq!(right["folder_rules"][0]["text"], "Rule of late", "{right}");
}

#[test]
fn tools_that_only_read_are_told_from_those_that_change_something() {
    let names = catalog::TOOLS.iter().map(|tool| tool.name.as_str());
    let mut reading: Vec<&str> = names.filter(|name| catalog::reads_only(name)).collect();
    reading.sort_unstable();
    let known = [
        "fetch_url",
        "glob_files",
        "list_directory",
        "read_file",
        "search_files",
        "view_image",
        "web_search",
    ];
    assert_eq!(reading, known);
    assert!(catalog::reads_only("load_skill") && catalog::reads_only("load_project_instructions"));
    // What a server says of its own tools is its word.
    assert!(!catalog::reads_only("mcp__files__read_file"));
}

#[tokio::test]
async fn tools_that_only_read_give_the_same_side_by_side_as_one_by_one() {
    let fixture = Fixture::new();
    let root = fixture.session.workspace().root.clone();
    for folder in 0..20 {
        let folder = root.join(format!("f{folder}"));
        fs::create_dir(&folder).unwrap();
        for file in 0..20 {
            let text = format!("line {file}\nneedle {file}\n").repeat(file + 1);
            fs::write(folder.join(format!("{file}.txt")), text).unwrap();
        }
    }
    fs::write(root.join("f3/AGENTS.md"), "Rule of f3").unwrap();
    let calls = [
        ("search_files", json!({"pattern": "needle 1[0-9]"})),
        ("read_file", json!({"path": "f3/7.txt"})),
        ("glob_files", json!({"pattern": "**/1*.txt"})),
        ("list_directory", json!({"path": "f3"})),
        (
            "search_files",
            json!({"pattern": "line", "output": "count"}),
        ),
        ("read_file", json!({"path": "f3/19.txt"})),
    ];
    let session = async || {
        let session = SessionTools::new(Workspace::open(&root).unwrap());
        session.prepare().await.unwrap();
        assert!(!session.next_round());
        session
    };
    let run = async |session: &SessionTools, at: usize| {
        let (name, args) = &calls[at];
        session
            .execute(name, &args.to_string(), None, |_| {})
            .await
            .output
    };
    let alone = session().await;
    let mut one_by_one = Vec::new();
    for at in 0..calls.len() {
        one_by_one.push(run(&alone, at).await);
    }
    let together = session().await;
    let results = tokio::join!(
        run(&together, 0),
        run(&together, 1),
        run(&together, 2),
        run(&together, 3),
        run(&together, 4),
        run(&together, 5),
    );
    let (a, b, c, d, e, f) = results;
    // Whichever comes first there brings the rules of the folder, and only that one.
    let apart = |results: Vec<String>| -> (Vec<Value>, usize) {
        let mut results: Vec<Value> = results
            .iter()
            .map(|result| serde_json::from_str(result).unwrap())
            .collect();
        let given = results.iter_mut().filter_map(|result| {
            let fields = result.as_object_mut().unwrap();
            fields.remove("folder_rules")
        });
        let given = given.count();
        (results, given)
    };
    let (one_by_one, given) = apart(one_by_one);
    assert_eq!(given, 1);
    assert_eq!(apart(vec![a, b, c, d, e, f]), (one_by_one, given));
}

#[tokio::test]
async fn a_stop_waits_for_the_change_that_has_begun() {
    let fixture = Fixture::new();
    let session = &fixture.session;
    let root = session.workspace().root.clone();
    let args = json!({"path": "a.txt", "content": "a"}).to_string();
    let told = std::cell::RefCell::new(None);
    let mut work = std::pin::pin!(async {
        let result = session.execute("write_file", &args, None, |_| {}).await;
        *told.borrow_mut() = Some(result);
        std::future::pending::<()>().await
    });
    while session.0.changing.try_lock().is_ok() {
        tokio::select! {
            biased;
            _ = &mut work => unreachable!(),
            _ = tokio::task::yield_now() => {}
        }
    }
    // As a request that is stopped waits for it.
    tokio::select! {
        biased;
        _ = session.finish_change() => {}
        _ = &mut work => unreachable!(),
    }
    let result = told.take().expect("told before the request ends");
    assert_eq!(result.change.is_some(), root.join("a.txt").exists());
}
