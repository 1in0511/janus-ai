use super::*;
use crate::agent::run_request;
use std::sync::Arc;

#[test]
#[ignore = "requires a Windows host with WSL2 and Bubblewrap"]
fn windows_wsl_supports_workspace_commands_and_terminal_input() {
    let root = fixture();
    let folder = root.join("工作区 with spaces");
    fs::create_dir(&folder).unwrap();
    fs::write(root.join("outside.txt"), "outside").unwrap();
    let workspace = Workspace::open(&folder).unwrap();
    let args = json!({
        "command": "test ! -e ../outside.txt && test -d \"$HOME\" && printf isolated > hello.txt && pwd",
        "timeout_ms": 30000
    }).to_string();
    let result =
        run_request(async { Ok(workspace.execute_async("run_command", &args, |_| {}).await) })
            .unwrap();
    let result: serde_json::Value = serde_json::from_str(&result.output).unwrap();
    assert_eq!(result["exit_code"], 0, "{result}");
    assert_eq!(result["stdout"], "/workspace\n");
    assert_eq!(
        fs::read_to_string(folder.join("hello.txt")).unwrap(),
        "isolated"
    );

    let manager = TerminalManager::new(workspace);
    let call = |name, args| run_request(manager.execute(name, &args, Arc::new(|| {}))).unwrap();
    let session = call(
        "start_process",
        json!({"command":"IFS= read -r value; printf '%s' \"$value\""}),
    );
    let id = session["session_id"].as_str().unwrap();
    call(
        "send_process_input",
        json!({"session_id":id,"input":"你好\n","close_stdin":true}),
    );
    let result = call(
        "read_process_output",
        json!({"session_id":id,"wait_ms":10000}),
    );
    assert_eq!(result["stdout"], "你好", "{result}");
    manager.shutdown();
    fs::remove_dir_all(root).unwrap();
}
