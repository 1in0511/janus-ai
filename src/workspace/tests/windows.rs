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

fn run_command(workspace: &Workspace, command: &str, directory: &str) -> serde_json::Value {
    let args = json!({"command": command, "working_directory": directory, "timeout_ms": 60000})
        .to_string();
    let result =
        run_request(async { Ok(workspace.execute_async("run_command", &args, |_| {}).await) })
            .unwrap();
    serde_json::from_str(&result.output).unwrap()
}

#[test]
fn without_wsl_commands_run_in_powershell_and_keep_their_exit_code() {
    let root = fixture();
    let folder = root.join("工作区 with spaces");
    fs::create_dir_all(folder.join("sub")).unwrap();
    let mut workspace = Workspace::open(&folder).unwrap();
    workspace.network.commands_without_wsl = true;
    assert!(workspace.instructions().contains("PowerShell"));

    let result = run_command(
        &workspace,
        "Write-Output '你好'; Set-Content -Path made.txt -Value native; (Get-Location).Path",
        "sub",
    );
    assert_eq!(result["exit_code"], 0, "{result}");
    let stdout = result["stdout"].as_str().unwrap();
    assert!(stdout.starts_with("你好"), "{result}");
    assert!(stdout.trim_end().ends_with("sub"), "{result}");
    assert_eq!(
        fs::read_to_string(folder.join("sub").join("made.txt"))
            .unwrap()
            .trim(),
        "native"
    );

    // The last command's exit code is the script's, and a failed cmdlet is 1.
    let result = run_command(&workspace, "Write-Output before; cmd /c exit 7", ".");
    assert_eq!(result["exit_code"], 7, "{result}");
    assert_eq!(result["stdout"].as_str().unwrap().trim(), "before");
    let result = run_command(&workspace, "Get-Item does-not-exist", ".");
    assert_eq!(result["exit_code"], 1, "{result}");
    assert!(
        result["stderr"].as_str().unwrap().contains("Get-Item"),
        "{result}"
    );
    let result = run_command(&workspace, "cmd /c exit 3; Write-Output after", ".");
    assert_eq!(result["exit_code"], 0, "{result}");

    // A program that writes to a redirected stderr and succeeds has succeeded.
    let result = run_command(&workspace, "cmd /c \"echo warned 1>&2 & exit 0\" 2>&1", ".");
    assert_eq!(result["exit_code"], 0, "{result}");
    let result = run_command(&workspace, "cmd /c \"echo warned 1>&2 & exit 4\" 2>&1", ".");
    assert_eq!(result["exit_code"], 4, "{result}");
    // A command that does not parse says why, readably, with its own line numbers.
    let result = run_command(
        &workspace,
        "Write-Output '错误'\nWrite-Output a && Write-Output b",
        ".",
    );
    assert_eq!(result["exit_code"], 1, "{result}");
    let stderr = result["stderr"].as_str().unwrap();
    // Windows PowerShell localizes the location (e.g. "line:2" or "行:2").
    assert!(
        stderr.contains("Write-Output a && Write-Output b")
            && stderr.split_whitespace().any(|word| word.ends_with(":2")),
        "{result}"
    );
    // `param` at the top works, as in a script of its own.
    let result = run_command(
        &workspace,
        "param($name = 'p')\nWrite-Output \"hello $name\"",
        ".",
    );
    assert_eq!(
        result["stdout"].as_str().unwrap().trim(),
        "hello p",
        "{result}"
    );

    // Commands cannot be kept off the network here: the choice is kept for WSL and
    // the model is not told otherwise.
    workspace.network.offline_commands = true;
    assert!(!workspace.instructions().contains("no network access"));
    let result = run_command(&workspace, "Write-Output online", ".");
    assert_eq!(
        result["stdout"].as_str().unwrap().trim(),
        "online",
        "{result}"
    );
    workspace.network.offline_commands = false;

    // A process started for the conversation reads its input as UTF-8 too.
    let manager = TerminalManager::new(workspace);
    let call = |name, args| run_request(manager.execute(name, &args, Arc::new(|| {}))).unwrap();
    let session = call(
        "start_process",
        json!({"command":"$line = [Console]::In.ReadLine(); Write-Output \"got $line\""}),
    );
    let id = session["session_id"].as_str().unwrap();
    call(
        "send_process_input",
        json!({"session_id":id,"input":"你好\n","close_stdin":true}),
    );
    // Windows PowerShell can take a while to start on a busy machine.
    let mut stdout = String::new();
    for _ in 0..6 {
        let result = call(
            "read_process_output",
            json!({"session_id":id,"wait_ms":10000}),
        );
        // Read from the start each time: the output so far, all of it.
        stdout = result["stdout"].as_str().unwrap_or_default().to_owned();
        if stdout.contains("got") {
            break;
        }
    }
    assert_eq!(stdout.trim(), "got 你好");
    manager.shutdown();
    fs::remove_dir_all(root).unwrap();
}
