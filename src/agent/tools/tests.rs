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
    assert!(
        fixture
            .session
            .0
            .shell_health
            .get()
            .is_some_and(Result::is_err)
    );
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
