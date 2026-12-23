use super::*;
use crate::agent::run_request;
use crate::workspace::outputs;
use serde_json::Value;
use std::{path::Path, time::Duration};

fn command(workspace: &Workspace, args: Value) -> Value {
    let result = run_request(async {
        Ok(workspace
            .execute_async("run_command", &args.to_string(), |_| {})
            .await)
    })
    .unwrap();
    serde_json::from_str(&result.output).unwrap()
}

#[test]
#[ignore = "requires external HTTPS access"]
fn sandbox_can_fetch_https_with_system_dns() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let result = command(
        &workspace,
        json!({"command":"/usr/bin/curl --noproxy '*' -sS --connect-timeout 5 --max-time 10 -o /dev/null -w '%{http_code}' https://example.com","timeout_ms":15000}),
    );
    fs::remove_dir_all(root).unwrap();
    assert_eq!(result["exit_code"], 0, "{result}");
    assert_eq!(result["stdout"], "200", "{result}");
}

#[test]
fn streams_both_outputs_and_reports_exit_status() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let mut progress = Vec::new();
    let result = run_request(async {
        Ok(workspace
            .execute_async(
                "run_command",
                &json!({"command":"printf 'first'; sleep 0.15; printf 'second'; printf 'problem' >&2; exit 7"}).to_string(),
                |output| progress.push(output.to_owned()),
            )
            .await)
    })
    .unwrap();
    let result: Value = serde_json::from_str(&result.output).unwrap();
    assert_eq!(result["stdout"], "firstsecond", "{result}");
    assert_eq!(result["stderr"], "problem");
    assert_eq!(result["exit_code"], 7);
    assert!(result["error"].is_string());
    assert!(
        progress
            .iter()
            .any(|p| p.contains("first") && !p.contains("second"))
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn builds_and_runs_cpp_in_a_relative_working_directory() {
    let root = fixture();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("src/main.cpp"),
        "#include <cstdio>\nint main() { std::puts(\"compiled successfully\"); }\n",
    )
    .unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let result = command(
        &workspace,
        json!({"command":"c++ main.cpp -o program && ./program | /usr/bin/tr a-z A-Z","working_directory":"src","timeout_ms":30000}),
    );
    assert_eq!(result["exit_code"], 0, "{result}");
    assert_eq!(result["stdout"], "COMPILED SUCCESSFULLY\n");
    assert!(root.join("src/program").is_file());
    #[cfg(target_os = "macos")]
    {
        let rust = command(&workspace, json!({"command":"rustc --version"}));
        assert_eq!(rust["exit_code"], 0, "{rust}");
        fs::create_dir_all(root.join("rust/src")).unwrap();
        fs::write(
            root.join("rust/Cargo.toml"),
            "[package]\nname = \"tool_fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .unwrap();
        fs::write(
            root.join("rust/src/lib.rs"),
            "#[test] fn adds() { assert_eq!(2 + 2, 4); }\n",
        )
        .unwrap();
        let cargo = command(
            &workspace,
            json!({"command":"cargo test --offline --quiet","working_directory":"rust","timeout_ms":30000}),
        );
        assert_eq!(cargo["exit_code"], 0, "{cargo}");
        assert!(cargo["stdout"].as_str().unwrap().contains("1 passed"));
    }
    let bad = command(
        &workspace,
        json!({"command":"true","working_directory":".."}),
    );
    assert!(bad["error"].is_string());
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires macOS command sandbox")]
fn commands_can_stop_their_own_children_and_use_shared_memory() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    // Test runners time out their children; build tools stop their workers.
    let result = command(
        &workspace,
        json!({"command":"sleep 5 & kill $! && wait $!; echo stopped:$?"}),
    );
    assert!(
        result["stdout"].as_str().unwrap().contains("stopped:143"),
        "{result}"
    );
    // Process pools share semaphores and memory.
    let result = command(
        &workspace,
        json!({"command":"command -v python3 >/dev/null || exit 0; python3 -c 'import multiprocessing as m; m.Lock(); from multiprocessing import shared_memory as s; x = s.SharedMemory(create=True, size=16); x.close(); x.unlink(); print(\"shared\")'"}),
    );
    assert_eq!(result["exit_code"], 0, "{result}");
    fs::remove_dir_all(root).unwrap();
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[test]
fn commands_can_open_metal_when_the_host_has_a_device() {
    let probe = r#"import ctypes
device = ctypes.CDLL("/System/Library/Frameworks/Metal.framework/Metal").MTLCreateSystemDefaultDevice
device.restype = ctypes.c_void_p
print(bool(device()))"#;
    let host = std::process::Command::new("/usr/bin/python3")
        .args(["-I", "-B", "-c", probe])
        .output()
        .unwrap();
    assert!(host.status.success(), "{host:?}");
    if host.stdout == b"False\n" {
        return; // A virtual Mac may have no GPU.
    }
    let root = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(root.path()).unwrap();
    let result = command(
        &workspace,
        json!({"command": format!("/usr/bin/python3 -I -B -c '{probe}'")}),
    );
    assert_eq!(result["exit_code"], 0, "{result}");
    assert_eq!(result["stdout"], "True\n", "{result}");
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[test]
fn mpsgraph_can_only_create_its_temporary_directories() {
    let root = tempfile::tempdir().unwrap();
    let workspace = Workspace::open(root.path()).unwrap();
    let temp = std::process::Command::new("/usr/bin/getconf")
        .arg("DARWIN_USER_TEMP_DIR")
        .output()
        .unwrap();
    assert!(temp.status.success());
    let graph = PathBuf::from(String::from_utf8(temp.stdout).unwrap().trim())
        .join("com.apple.MetalPerformanceShadersGraph");
    let name = format!("mpsgraph-{}-2026-01-01_00_00_00-1", std::process::id());
    let directory = graph.join(&name);
    let script = format!(
        r#"/usr/bin/python3 -I -B -c '
from pathlib import Path
directory = Path({})
directory.mkdir(parents=True)
graph = directory.parent
for action in [(graph / "{name}2").touch, (graph / "{name}-other").mkdir,
               (directory / "file").touch, directory.rmdir, (graph.parent / "{name}").mkdir]:
    try:
        action()
    except PermissionError:
        continue
    raise AssertionError(action)'"#,
        json!(directory)
    );
    let result = command(&workspace, json!({"command": script}));
    assert_eq!(result["exit_code"], 0, "{result}");
    fs::remove_dir(directory).unwrap();
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[test]
#[ignore = "requires an active Python virtual environment with PyTorch and an Apple GPU"]
fn pytorch_mps_runs_forward_and_backward_in_the_sandbox() {
    let venv = PathBuf::from(std::env::var_os("VIRTUAL_ENV").expect("activate a PyTorch venv"));
    let workspace = Workspace::open(&venv).unwrap();
    let result = command(
        &workspace,
        json!({"command": r#"./bin/python -I -B -c '
import torch
assert torch.backends.mps.is_available()
x = torch.ones((4, 4), device="mps", requires_grad=True)
y = (x @ x).sum()
y.backward()
print(x.device, y.item(), x.grad.sum().item())'"#, "timeout_ms": 60000}),
    );
    assert_eq!(result["exit_code"], 0, "{result}");
    assert_eq!(result["stdout"], "mps:0 64.0 128.0\n", "{result}");
    assert!(
        !result["stderr"]
            .as_str()
            .unwrap()
            .contains("MetalPerformanceShadersGraph"),
        "{result}"
    );
}

/// The clipboard, other apps and the data Homebrew's services keep stay out of reach;
/// Homebrew's own records do not.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires macOS command sandbox")]
fn commands_reach_neither_the_clipboard_other_apps_nor_service_data() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    // The ruler pasteboard, which nothing uses, should this ever get through.
    let result = command(
        &workspace,
        json!({"command":"printf janus | pbcopy -pboard ruler && echo copied; lsappinfo front"}),
    );
    let stdout = result["stdout"].as_str().unwrap();
    assert!(!stdout.contains("copied"), "{result}");
    assert!(!stdout.contains("ASN:"), "{result}");
    for prefix in ["/opt/homebrew", "/usr/local"] {
        let data = std::path::Path::new(prefix).join("var");
        if !data.is_dir() {
            continue;
        }
        let listed = |path: &std::path::Path| {
            command(
                &workspace,
                json!({"command": format!("ls '{}' >/dev/null && echo listed", path.display())}),
            )["stdout"]
                .as_str()
                .unwrap()
                .contains("listed")
        };
        assert!(!listed(&data), "{}", data.display());
        if data.join("homebrew").is_dir() {
            assert!(listed(&data.join("homebrew")));
        }
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "requires macOS command sandbox")]
fn commands_keep_local_time_unix_sockets_and_a_module_cache() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let here = std::process::Command::new("/bin/date")
        .arg("+%z")
        .output()
        .unwrap();
    let result = command(&workspace, json!({"command":"/bin/date +%z"}));
    assert_eq!(
        result["stdout"].as_str().unwrap().trim(),
        String::from_utf8_lossy(&here.stdout).trim(),
        "{result}"
    );
    // A socket in the workspace and one in TMPDIR, as multiprocessing makes them.
    let result = command(
        &workspace,
        json!({"command":"command -v python3 >/dev/null || { echo sockets; exit 0; }; python3 -c 'import socket, multiprocessing as m\ns = socket.socket(socket.AF_UNIX); s.bind(\"here.sock\"); s.listen()\nc = socket.socket(socket.AF_UNIX); c.connect(\"here.sock\")\nwith m.Manager() as manager: manager.list([1])\nprint(\"sockets\")'","timeout_ms":60000}),
    );
    assert_eq!(result["exit_code"], 0, "{result}");
    assert_eq!(
        result["stdout"].as_str().unwrap().trim(),
        "sockets",
        "{result}"
    );
    // Objective-C with modules, as Swift builds too, writes Clang's module cache.
    let result = command(
        &workspace,
        json!({"command":"xcrun --find clang >/dev/null 2>&1 || { echo built; exit 0; }; printf '@import Darwin;\\nint main(void) { return 0; }\\n' > m.m && clang -fmodules m.m -o m && ./m && echo built","timeout_ms":120000}),
    );
    assert_eq!(result["exit_code"], 0, "{result}");
    assert!(
        result["stdout"].as_str().unwrap().contains("built"),
        "{result}"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[cfg(unix)]
fn a_tool_refused_its_own_sandbox_is_told_how_to_turn_it_off() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let result = command(
        &workspace,
        json!({"command":"echo 'sandbox-exec: sandbox_apply: Operation not permitted' >&2; exit 71"}),
    );
    let note = result["note"].as_str().unwrap_or_default();
    assert!(note.contains("--disable-sandbox"), "{result}");
    let result = command(&workspace, json!({"command":"echo sandbox_apply"}));
    assert!(result.get("note").is_none(), "{result}");
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[cfg(unix)]
fn commands_run_where_the_workspace_is_so_its_full_paths_work() {
    use std::os::unix::fs::PermissionsExt;
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    // A virtual environment's scripts name their interpreter by its full path.
    let bin = workspace.root.join(".venv/bin");
    fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink("/bin/sh", bin.join("python")).unwrap();
    let tool = bin.join("tool");
    fs::write(
        &tool,
        format!("#!{}\necho from-venv\n", bin.join("python").display()),
    )
    .unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    let result = command(&workspace, json!({"command":"pwd; .venv/bin/tool"}));
    assert_eq!(
        result["stdout"],
        format!("{}\nfrom-venv\n", workspace.root.display()),
        "{result}"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn sandbox_denies_outside_reads_writes_and_symlink_escapes() {
    let root = fixture();
    let outside = fixture();
    fs::write(outside.join("private.txt"), "fixture-private").unwrap();
    std::os::unix::fs::symlink(&outside, root.join("escape")).unwrap();
    let workspace = Workspace::open(&root).unwrap();
    for source in [
        format!("cat '{}/private.txt'", outside.display()),
        "cat escape/private.txt".into(),
        format!("printf changed > '{}/private.txt'", outside.display()),
        "printf changed > escape/created.txt".into(),
        format!(
            "cd .. && cat '{}/private.txt'",
            outside.file_name().unwrap().to_string_lossy()
        ),
    ] {
        let result = command(&workspace, json!({"command":source}));
        assert!(result["error"].is_string(), "{result}");
        assert!(
            !result["stdout"]
                .as_str()
                .unwrap()
                .contains("fixture-private")
        );
    }
    assert_eq!(
        fs::read_to_string(outside.join("private.txt")).unwrap(),
        "fixture-private"
    );
    assert!(!outside.join("created.txt").exists());
    // A system folder refused says why, so no rounds go to sudo or chmod.
    let system = command(&workspace, json!({"command":"touch /usr/janus-test"}));
    assert!(
        system["note"]
            .as_str()
            .unwrap()
            .contains("that is the sandbox"),
        "{system}"
    );
    let failed = command(&workspace, json!({"command":"exit 3"}));
    assert!(failed.get("note").is_none(), "{failed}");
    let env = command(
        &workspace,
        json!({"command":"printf '%s\\n' \"$HOME\" \"$TMPDIR\"; env | cut -d= -f1"}),
    );
    assert_eq!(env["exit_code"], 0, "{env}");
    let output = env["stdout"].as_str().unwrap();
    let mut lines = output.lines();
    let home = PathBuf::from(lines.next().unwrap());
    let temp = PathBuf::from(lines.next().unwrap());
    assert_ne!(home, PathBuf::from(std::env::var_os("HOME").unwrap()));
    assert!(
        !home.exists() && !temp.exists(),
        "private environment was not removed"
    );
    for key in lines {
        // Package mirrors and version managers the user has, which this computer may have.
        #[cfg(unix)]
        if crate::workspace::command::MIRROR_VARIABLES.contains(&key)
            || crate::workspace::command::MANAGERS
                .iter()
                .any(|(variable, _)| *variable == key)
        {
            continue;
        }
        assert!(
            [
                "PATH",
                "HOME",
                "TMPDIR",
                "XDG_CACHE_HOME",
                "LANG",
                "LC_ALL",
                "TERM",
                "PYTHONUNBUFFERED",
                "GIT_TERMINAL_PROMPT",
                "CARGO_HOME",
                "RUSTUP_HOME",
                "DEVELOPER_DIR",
                "xcrun_db",
                "CLANG_MODULE_CACHE_PATH",
                "HTTP_PROXY",
                "http_proxy",
                "HTTPS_PROXY",
                "https_proxy",
                "ALL_PROXY",
                "all_proxy",
                "NO_PROXY",
                "no_proxy",
                "PWD",
                "SHLVL",
                "_"
            ]
            .contains(&key)
                || cfg!(target_os = "linux") && ["USER", "LOGNAME"].contains(&key),
            "unexpected inherited variable: {key}"
        );
    }
    // Tools that look up the current user by id find one, and only that one.
    #[cfg(target_os = "linux")]
    {
        let user = command(
            &workspace,
            json!({"command":"id -un && echo \"$USER\" && wc -l < /etc/passwd"}),
        );
        assert_eq!(user["exit_code"], 0, "{user}");
        let lines: Vec<&str> = user["stdout"].as_str().unwrap().lines().collect();
        assert_eq!(lines.len(), 3, "{user}");
        assert_eq!(lines[0], lines[1], "{user}");
        assert_eq!(lines[2].trim(), "1", "{user}");
    }
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(outside).unwrap();
}

#[test]
fn a_workspace_that_keeps_its_home_finds_it_again_in_the_next_command() {
    let root = fixture();
    let kept = fixture();
    let mut workspace = Workspace::open(&root).unwrap();
    workspace.guest = Some(kept.join("guest"));
    let first = command(
        &workspace,
        json!({"command":"mkdir -p \"$XDG_CACHE_HOME/tool\" && printf installed > \"$HOME/.tool\" && printf cached > \"$XDG_CACHE_HOME/tool/data\""}),
    );
    assert_eq!(first["exit_code"], 0, "{first}");
    let second = command(
        &workspace,
        json!({"command":"cat \"$HOME/.tool\" \"$XDG_CACHE_HOME/tool/data\" && test \"$CARGO_HOME\" = \"$HOME/.cargo\""}),
    );
    assert_eq!(second["exit_code"], 0, "{second}");
    assert_eq!(second["stdout"], "installedcached");
    assert_eq!(
        fs::read_to_string(kept.join("guest/home/.tool")).unwrap(),
        "installed"
    );
    // A workspace without a kept home still starts every command with an empty one.
    let fresh = Workspace::open(&root).unwrap();
    let third = command(&fresh, json!({"command":"test ! -e \"$HOME/.tool\""}));
    assert_eq!(third["exit_code"], 0, "{third}");
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(kept).unwrap();
}

#[test]
#[cfg(unix)]
fn a_kept_home_cannot_be_swapped_for_a_link_to_somewhere_else() {
    let root = fixture();
    let kept = fixture();
    let outside = fixture();
    let mut workspace = Workspace::open(&root).unwrap();
    workspace.guest = Some(kept.join("guest"));
    // Neither the home nor the workspace itself can be moved or removed to leave a link
    // in its place. (GNU mv, refused the move, copies instead.)
    let swap = command(
        &workspace,
        json!({"command":"mv \"$HOME\" moved-home; rmdir \"$XDG_CACHE_HOME\"; rmdir \"$PWD\"; test -d \"$HOME\" && test -d \"$XDG_CACHE_HOME\" && test -d \"$PWD\""}),
    );
    assert_eq!(swap["exit_code"], 0, "{swap}");
    assert!(root.is_dir());
    for kept in ["guest/home", "guest/cache"].map(|folder| kept.join(folder)) {
        assert!(fs::symlink_metadata(&kept).unwrap().is_dir(), "{kept:?}");
    }
    // A link left there all the same is replaced, not followed.
    let home = kept.join("guest/home");
    fs::remove_dir_all(&home).unwrap();
    std::os::unix::fs::symlink(&outside, &home).unwrap();
    let written = command(&workspace, json!({"command":"printf x > \"$HOME/probe\""}));
    assert_eq!(written["exit_code"], 0, "{written}");
    assert!(!outside.join("probe").exists());
    assert!(fs::symlink_metadata(&home).unwrap().is_dir());
    assert!(home.join("probe").is_file());
    for folder in [root, kept, outside] {
        fs::remove_dir_all(folder).unwrap();
    }
}

#[test]
fn commands_receive_only_the_configured_proxy_environment() {
    let root = fixture();
    let mut workspace = Workspace::open(&root).unwrap();
    workspace.network = crate::domain::settings::NetworkSettings {
        mode: crate::domain::settings::ProxyMode::Custom,
        scope: crate::domain::settings::ProxyScope::Tools,
        proxy_url: "http://127.0.0.1:7890".into(),
        ..Default::default()
    };
    let result = command(
        &workspace,
        json!({"command":"printf '%s\\n' \"$http_proxy\" \"$https_proxy\" \"$NO_PROXY\""}),
    );
    assert_eq!(result["exit_code"], 0, "{result}");
    let stdout = result["stdout"].as_str().unwrap();
    assert!(stdout.starts_with("http://127.0.0.1:7890\nhttp://127.0.0.1:7890\n"));
    assert!(stdout.contains("127.0.0.1,::1"));
    workspace.network.mode = crate::domain::settings::ProxyMode::Direct;
    let result = command(
        &workspace,
        json!({"command":"printf '%s\\n' \"$http_proxy\" \"$NO_PROXY\""}),
    );
    assert_eq!(result["stdout"], "\n*\n");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn timeout_and_cancellation_kill_background_children() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let timed = command(
        &workspace,
        json!({"command":"(sleep 0.5; printf escaped > timeout-marker) & wait","timeout_ms":100}),
    );
    assert_eq!(timed["timed_out"], true, "{timed}");
    let completed = command(
        &workspace,
        json!({"command":"(sleep 0.5; printf escaped > completed-marker) & printf done","timeout_ms":1000}),
    );
    assert_eq!(completed["exit_code"], 0, "{completed}");
    assert_eq!(completed["timed_out"], false, "{completed}");
    run_request(async {
        let args = json!({"command":"(sleep 0.5; printf escaped > cancelled-marker) & printf started; wait"}).to_string();
        let result = tokio::time::timeout(Duration::from_millis(150), workspace.execute_async("run_command", &args, |_| {})).await;
        assert!(result.is_err());
        tokio::time::sleep(Duration::from_millis(600)).await;
        Ok(())
    }).unwrap();
    assert!(!root.join("timeout-marker").exists());
    assert!(!root.join("cancelled-marker").exists());
    assert!(!root.join("completed-marker").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[cfg(unix)]
fn a_command_stopped_while_it_runs_leaves_its_changes_marked_unrecorded() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let mut last = String::new();
    run_request(async {
        let args = json!({"command":"printf changed > a.txt; printf started; sleep 5"}).to_string();
        let stopped = tokio::time::timeout(
            Duration::from_millis(1500),
            workspace.execute_async("run_command", &args, |output| last = output.to_owned()),
        )
        .await;
        assert!(stopped.is_err());
        Ok(())
    })
    .unwrap();
    let value: Value = serde_json::from_str(&last).unwrap();
    assert_eq!(value["changes_unrecorded"], true, "{value}");
    assert_eq!(value["running"], true, "{value}");
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[cfg(unix)]
fn a_command_returns_when_it_ends_though_a_detached_child_holds_its_output() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    // Daemons that leave the command's process group, by `setsid` or by forking twice,
    // end with it.
    let started = std::time::Instant::now();
    let result = command(
        &workspace,
        json!({"command":"perl -e 'use POSIX; setsid(); sleep 1; open F, \">detached\"' & perl -e 'fork and exit; setsid(); fork and exit; sleep 1; open F, \">daemon\"' & sleep 0.5; printf done","timeout_ms":20000}),
    );
    assert!(started.elapsed() < Duration::from_secs(3), "{result}");
    assert_eq!(result["exit_code"], 0, "{result}");
    assert_eq!(result["timed_out"], false, "{result}");
    assert_eq!(result["stdout"], "done", "{result}");
    assert!(result.get("note").is_none(), "{result}");
    std::thread::sleep(Duration::from_millis(1500));
    assert!(!root.join("detached").exists() && !root.join("daemon").exists());
    // Bubblewrap reports its child's signal as an exit code of 128 and the signal.
    let killed = command(&workspace, json!({"command":"kill -9 $$"}));
    let expected = match cfg!(target_os = "macos") {
        true => "命令被信号 9 终止",
        false => "命令退出码：137",
    };
    assert_eq!(killed["error"], expected, "{killed}");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn captures_bounded_output_without_blocking_and_validates_arguments() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let result = command(
        &workspace,
        json!({"command":"head -c 200000 /dev/zero | tr '\\000' x; printf 'installation finished'; head -c 200000 /dev/zero | tr '\\000' y >&2; printf 'last warning' >&2"}),
    );
    assert_eq!(result["exit_code"], 0, "{result}");
    let stdout = result["stdout"].as_str().unwrap();
    let stderr = result["stderr"].as_str().unwrap();
    // The start and the end are kept, and what was left out between them is counted.
    let marker = "\n[… 134485 bytes left out …]\n";
    assert_eq!(stdout.len(), 65_536 + marker.len());
    assert!(stdout.starts_with(&"x".repeat(16 * 1024)) && stdout.contains(marker));
    assert!(stdout.ends_with("installation finished"));
    assert!(stderr.starts_with('y') && stderr.contains("[… 134476 bytes left out …]"));
    assert!(stderr.ends_with("last warning"));
    assert_eq!(result["truncated"], true);
    for args in [
        json!({"command":" "}),
        json!({"command":"true","timeout_ms":0}),
        json!({"command":"true","timeout_ms":"fast"}),
    ] {
        assert!(command(&workspace, args)["error"].is_string());
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn buffered_progress_is_published_while_a_process_is_quiet_and_still_running() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let args = json!({"command":"printf 'Resolving dependencies\\n'; sleep 0.01; printf 'Downloading package 50%%\\n' >&2; sleep 0.8; printf done > finished"});
    let mut pending_output_was_visible = false;
    let result = run_request(async {
        Ok(workspace
            .execute_async("run_command", &args.to_string(), |output| {
                let value: Value = serde_json::from_str(output).unwrap();
                if value["stderr"]
                    .as_str()
                    .unwrap()
                    .contains("Downloading package 50%")
                {
                    assert!(
                        !root.join("finished").exists(),
                        "progress must arrive before completion"
                    );
                    assert_eq!(value["running"], true);
                    pending_output_was_visible = true;
                }
            })
            .await)
    })
    .unwrap();
    assert!(pending_output_was_visible);
    assert_eq!(
        serde_json::from_str::<Value>(&result.output).unwrap()["exit_code"],
        0
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn commands_run_git_but_cannot_change_its_config_or_hooks() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let git = "git -c user.name=a -c user.email=a@b";
    // Without a repository nothing is guarded, so git can create one.
    let init = command(&workspace, json!({"command":"git init -q"}));
    assert_eq!(init["exit_code"], 0, "{init}");
    // Submodule repositories, one of them under a name with a slash.
    for module in [".git/modules/lib", ".git/modules/vendor/tool"] {
        fs::create_dir_all(root.join(module)).unwrap();
        fs::write(root.join(module).join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(root.join(module).join("config"), "[core]\n").unwrap();
    }
    let hooks = [
        ".git/hooks",
        ".git/modules/lib/hooks",
        ".git/modules/vendor/tool/hooks",
    ];
    let listing = |hooks: &str| -> Vec<_> {
        let mut names: Vec<_> = fs::read_dir(root.join(hooks))
            .map(|entries| entries.map(|entry| entry.unwrap().file_name()).collect())
            .unwrap_or_default();
        names.sort();
        names
    };
    // The first command in a repository creates the hooks directories it guards.
    let status = command(&workspace, json!({"command":"git status --short"}));
    assert_eq!(status["exit_code"], 0, "{status}");
    let before: Vec<_> = hooks.iter().map(|hooks| listing(hooks)).collect();
    let config = fs::read(root.join(".git/config")).unwrap();
    let mut denied = vec![
        "echo x >> .git/config".to_owned(),
        "echo x > .git/hooks/pre-commit".into(),
        "mv .git .g && mkdir .git && echo > .git/config".into(),
        "rm -rf .git/hooks".into(),
        "mv .git/modules/lib .git/modules/old".into(),
    ];
    for module in ["lib", "vendor/tool"] {
        denied.push(format!("echo x >> .git/modules/{module}/config"));
        denied.push(format!(
            "echo x > .git/modules/{module}/hooks/post-checkout"
        ));
    }
    // Only macOS can deny a file that does not exist yet.
    #[cfg(target_os = "macos")]
    denied.push("echo .. > .git/commondir".into());
    for source in denied {
        let result = command(&workspace, json!({"command":source}));
        assert_ne!(result["exit_code"], 0, "{source}: {result}");
    }
    assert_eq!(fs::read(root.join(".git/config")).unwrap(), config);
    for (hooks, before) in hooks.iter().zip(before) {
        assert!(root.join(hooks).is_dir(), "{hooks}");
        assert_eq!(listing(hooks), before, "{hooks}");
    }
    for module in ["lib", "vendor/tool"] {
        let config = root.join(".git/modules").join(module).join("config");
        assert_eq!(fs::read_to_string(config).unwrap(), "[core]\n");
    }
    assert!(!root.join(".g").exists() && !root.join(".git/modules/old").exists());
    assert!(!root.join(".git/commondir").exists());
    // Reading the config and the everyday git commands still work.
    let commit = command(
        &workspace,
        json!({"command":format!("cat .git/config >/dev/null && echo a > a.txt && git add a.txt && {git} commit -q -m x && {git} -c core.abbrev=12 log --oneline && git status --short")}),
    );
    assert_eq!(commit["exit_code"], 0, "{commit}");
    assert!(
        commit["stdout"].as_str().unwrap().contains(" x\n"),
        "{commit}"
    );
    fs::remove_dir_all(root).unwrap();
}

/// Answers each connection on a loopback port with a tiny HTTP reply.
fn local_server() -> u16 {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = stream.read(&mut [0; 1024]);
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
        }
    });
    port
}

#[test]
fn offline_commands_reach_only_this_computer() {
    let root = fixture();
    let mut workspace = Workspace::open(&root).unwrap();
    let port = local_server();
    let local = json!({"command": format!("/usr/bin/curl --noproxy '*' -sS --max-time 5 http://127.0.0.1:{port}/"), "timeout_ms": 15000});
    // Online, as by default: the computer's own servers answer.
    let online = command(&workspace, local.clone());
    assert_eq!(online["stdout"], "ok", "{online}");
    assert!(!workspace.instructions().contains("no network access"));

    workspace.network.offline_commands = true;
    assert!(workspace.instructions().contains("no network access"));
    // A proxy, which would listen on this computer and reach out, is not passed on.
    workspace.network.mode = crate::domain::settings::ProxyMode::Custom;
    workspace.network.scope = crate::domain::settings::ProxyScope::Both;
    workspace.network.proxy_url = "http://127.0.0.1:7890".into();
    let proxy = command(
        &workspace,
        json!({"command":"printf '%s|%s|%s' \"$http_proxy\" \"$HTTPS_PROXY\" \"$no_proxy\""}),
    );
    assert_eq!(proxy["stdout"], "||*", "{proxy}");
    // An address outside this computer is refused at once, not after a timeout.
    let outside = command(
        &workspace,
        json!({"command":"/usr/bin/curl --noproxy '*' -sS --connect-timeout 4 http://192.0.2.1/","timeout_ms":15000}),
    );
    assert_eq!(outside["exit_code"], 7, "{outside}");
    let offline = command(&workspace, local);
    #[cfg(target_os = "macos")]
    {
        // Loopback stays open, for servers a command starts and tests against.
        assert_eq!(offline["stdout"], "ok", "{offline}");
        let resolve = command(
            &workspace,
            json!({"command":"/usr/bin/curl --noproxy '*' -sS --connect-timeout 4 http://example.com/","timeout_ms":15000}),
        );
        assert_eq!(resolve["exit_code"], 6, "names do not resolve: {resolve}");
    }
    // A network namespace of its own, holding only its own loopback: even the
    // host's loopback is out of reach.
    #[cfg(target_os = "linux")]
    assert_ne!(offline["exit_code"], 0, "{offline}");
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[cfg(unix)]
fn a_proxy_on_localhost_is_reached_at_the_windows_host_from_wsl() {
    let root = fixture();
    let routes = root.join("route");
    fs::write(
        &routes,
        "Iface\tDestination\tGateway\tFlags\nloop\t0000FEA9\t00000000\t0001\neth0\t00000000\t0110A8C0\t0003\n",
    )
    .unwrap();
    let rewrite = |value: &str| {
        let output = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(format!(
                "{}\nproxy_for_wsl \"$1\"",
                include_str!("../command/sandbox/wsl_proxy.sh")
            ))
            .arg("sh")
            .arg(value)
            .env("janus_routes", &routes)
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap()
    };
    assert_eq!(rewrite("http://127.0.0.1:7890"), "http://192.168.16.1:7890");
    assert_eq!(
        rewrite("socks5://user:secret@localhost:1080/"),
        "socks5://user:secret@192.168.16.1:1080/"
    );
    for kept in [
        "http://proxy.example:8080",
        "http://127.0.0.10:1",
        "http://localhost.corp:3128",
    ] {
        assert_eq!(rewrite(kept), kept);
    }
    fs::write(&routes, "Iface\tDestination\tGateway\n").unwrap();
    assert_eq!(rewrite("http://127.0.0.1:7890"), "http://127.0.0.1:7890");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn progress_lines_and_colours_reach_the_model_as_a_terminal_shows_them() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let result = command(
        &workspace,
        json!({"command":"for i in $(seq 1 3000); do printf '\\r%d%%' $i; done; echo done; printf '\\033[31mred\\033[0m\\n' >&2"}),
    );
    assert_eq!(result["stdout"], "3000%done\n", "{result}");
    assert_eq!(result["stderr"], "red\n", "{result}");
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[cfg(unix)]
fn commands_run_in_bash_where_it_is_installed() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let name = crate::workspace::shell_name();
    let bash = ["/bin/bash", "/usr/bin/bash"];
    if !bash.iter().any(|bash| Path::new(bash).is_file()) {
        assert_eq!(name, "/bin/sh");
        return;
    }
    assert!(name.starts_with("bash"), "{name}");
    let result = command(
        &workspace,
        json!({"command":"set -o pipefail; list=(a b); [[ ${list[1]} == b* ]] && echo {1..3} && diff <(echo x) <(echo x) && source /dev/null && echo \"${BASH_VERSION%%.*}\""}),
    );
    let stdout = result["stdout"].as_str().unwrap();
    assert!(
        stdout.starts_with("1 2 3\n") && stdout.len() > 6,
        "{result}"
    );
    assert_eq!(result["exit_code"], 0, "{result}");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_search_that_finds_nothing_did_not_fail() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    fs::write(root.join("a.txt"), "one\n").unwrap();
    fs::write(root.join("b.txt"), "two\n").unwrap();
    for (script, stdout) in [
        ("grep three a.txt", ""),
        ("test -d a.txt", ""),
        ("diff a.txt b.txt", "1c1\n< one\n---\n> two\n"),
    ] {
        let result = command(&workspace, json!({"command":script}));
        assert_eq!(result["exit_code"], 1, "{script}: {result}");
        assert_eq!(result["stdout"], stdout, "{script}: {result}");
        assert!(result.get("error").is_none(), "{script}: {result}");
    }
    for script in ["grep one missing.txt", "false", "grep one a.txt && false"] {
        let result = command(&workspace, json!({"command":script}));
        assert!(result["error"].is_string(), "{script}: {result}");
    }
    fs::remove_dir_all(root).unwrap();
}

/// A file outside the sandbox reads as missing under Bubblewrap; macOS says that it may
/// not be read.
#[test]
#[cfg(target_os = "linux")]
fn a_path_the_sandbox_hides_is_explained() {
    let root = fixture();
    let outside = fixture();
    fs::write(outside.join("notes.txt"), "x").unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let hidden = Path::new("/var/lib/janus-test/notes.txt");
    for (script, told) in [
        (
            format!("cat {}", hidden.display()),
            Some("outside what the sandbox shows"),
        ),
        (
            format!("test -f {}", hidden.display()),
            Some("outside what the sandbox shows"),
        ),
        ("cat ~/.ssh/config".into(), Some("a HOME of their own")),
        (
            format!("cat {}/notes.txt", outside.display()),
            Some("empty at the start of every command"),
        ),
        // Really not there.
        ("cat missing.txt".into(), None),
        (format!("cat {}/missing.txt", root.display()), None),
        ("cat /usr/share/janus-test/missing.txt".into(), None),
        // The path is not why it failed.
        (format!("echo {}; exit 1", hidden.display()), None),
        // It did not fail.
        (format!("cat {} || true", hidden.display()), None),
    ] {
        let result = command(&workspace, json!({"command":script}));
        let note = result["note"].as_str();
        match told {
            Some(told) => assert!(
                note.is_some_and(|note| note.contains(told)),
                "{script}: {result}"
            ),
            None => assert_eq!(note, None, "{script}: {result}"),
        }
    }
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(outside).unwrap();
}

#[test]
fn a_command_that_ran_too_long_is_told_how_to_go_on() {
    crate::i18n::english_on_this_thread(true);
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let result = command(
        &workspace,
        json!({"command":"echo begun; sleep 5","timeout_ms":300}),
    );
    let error = result["error"].as_str().unwrap();
    assert!(
        error.contains("raise timeout_ms (at most 600000)") && error.contains("start_process"),
        "{result}"
    );
    assert_eq!(result["stdout"], "begun\n", "{result}");
    fs::remove_dir_all(root).unwrap();
}

/// A workspace that keeps long outputs, and the folder it keeps them in.
fn keeping() -> (Workspace, PathBuf) {
    let mut workspace = Workspace::open(&fixture()).unwrap();
    let base = fixture();
    workspace.outputs = Some(base.join("1"));
    (workspace, base)
}

fn kept(workspace: &Workspace, result: &Value, field: &str) -> outputs::Output {
    let name = result[field].as_str().unwrap_or_else(|| panic!("{result}"));
    outputs::Output::open(workspace.outputs.as_deref(), name).unwrap()
}

#[test]
fn a_long_output_can_be_read_and_searched_where_the_result_left_it_out() {
    let (workspace, base) = keeping();
    let result = command(
        &workspace,
        json!({"command":"i=0; while [ $i -lt 32000 ]; do echo \"step $i of a long build is done\"; i=$((i+1)); if [ $i = 15000 ]; then echo 'error: the marker'; echo warned >&2; fi; done"}),
    );
    assert_eq!(result["exit_code"], 0, "{}", result["error"]);
    assert_eq!(result["truncated"], true);
    assert_eq!(result["stderr"], "warned\n");
    assert!(result.get("stderr_file").is_none());
    let stdout = result["stdout"].as_str().unwrap();
    assert!(!stdout.contains("the marker"));
    assert!(stdout.contains(" bytes left out; recall can read and search the whole output …]\n"));
    let mut output = kept(&workspace, &result, "stdout_file");
    assert!(output.bytes > 1 << 20);
    let find = |line: &str| line.find("the marker");
    let found = output.search(find, 0, 5, 2).unwrap();
    assert_eq!(found.total, 1);
    let lines: Vec<&str> = found.lines.iter().map(|line| line.text.as_str()).collect();
    assert_eq!(
        lines,
        [
            "step 14998 of a long build is done",
            "step 14999 of a long build is done",
            "error: the marker",
            "step 15000 of a long build is done",
            "step 15001 of a long build is done",
        ]
    );
    let (_, start) = output.read(0, 100).unwrap();
    assert!(start.starts_with("step 0 of a long build is done\nstep 1 of"));
    let (_, end) = output.read(output.bytes - 35, 100).unwrap();
    assert_eq!(end, "step 31999 of a long build is done\n");
    // Only the user can read it, and a command cannot.
    let folder = workspace.outputs.clone().unwrap();
    let file = folder.join(format!("{}.log", result["stdout_file"].as_str().unwrap()));
    #[cfg(unix)]
    for (path, mode) in [(&folder, 0o700), (&file, 0o600)] {
        use std::os::unix::fs::PermissionsExt;
        let metadata = fs::metadata(path).unwrap();
        assert_eq!(metadata.permissions().mode() & 0o777, mode);
    }
    let read = command(
        &workspace,
        json!({"command":format!("cat '{}'", file.display())}),
    );
    assert_ne!(read["exit_code"], 0, "{read}");
    assert_eq!(read["stdout"], "", "{read}");
    fs::remove_dir_all(&workspace.root).unwrap();
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn a_short_output_leaves_nothing_on_the_disk() {
    let (workspace, base) = keeping();
    let result = command(
        &workspace,
        json!({"command":"head -c 65536 /dev/zero | tr '\\000' x"}),
    );
    assert_eq!(result["stdout"].as_str().unwrap().len(), 65_536);
    assert!(result.get("stdout_file").is_none(), "{result}");
    assert!(!base.join("1").exists());
    fs::remove_dir_all(&workspace.root).unwrap();
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn outputs_are_not_kept_where_commands_could_read_them() {
    let (mut workspace, base) = keeping();
    fs::create_dir(workspace.root.join("data")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(workspace.root.join("data"), base.join("link")).unwrap();
    for folder in [
        workspace.root.join("data/1"),
        #[cfg(unix)]
        base.join("link/1"),
    ] {
        workspace.outputs = Some(folder);
        let result = command(
            &workspace,
            json!({"command":"head -c 100000 /dev/zero | tr '\\000' x"}),
        );
        let stdout = result["stdout"].as_str().unwrap();
        assert!(stdout.contains(" bytes left out …]\n"));
        assert!(result.get("stdout_file").is_none());
        let left = fs::read_dir(workspace.root.join("data")).unwrap().count();
        assert_eq!(left, 0);
    }
    fs::remove_dir_all(&workspace.root).unwrap();
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn a_command_that_is_stopped_keeps_what_it_printed() {
    let (workspace, base) = keeping();
    let script = "i=0; while [ $i -lt 20000 ]; do echo \"line $i\"; i=$((i+1)); done; printf 'not a whole line'; sleep 30";
    let expected: String = (0..20_000).map(|n| format!("line {n}\n")).collect();
    let expected = expected + "not a whole line";
    let all = |output: &mut outputs::Output| output.read(0, 1 << 20).unwrap().1;
    // By its own time limit.
    let result = command(&workspace, json!({"command":script,"timeout_ms":3000}));
    assert_eq!(result["timed_out"], true, "{result}");
    assert!(all(&mut kept(&workspace, &result, "stdout_file")) == expected);
    // By the user, who stops the request: its last progress names the file.
    let mut last = String::new();
    let args = json!({"command":script}).to_string();
    run_request(async {
        let run = workspace.execute_async("run_command", &args, |progress| {
            last = progress.to_owned();
        });
        Ok(tokio::time::timeout(Duration::from_secs(3), run)
            .await
            .is_err())
    })
    .unwrap();
    let last: Value = serde_json::from_str(&last).unwrap();
    assert!(all(&mut kept(&workspace, &last, "stdout_file")) == expected);
    fs::remove_dir_all(&workspace.root).unwrap();
    fs::remove_dir_all(base).unwrap();
}

/// Under Bubblewrap only Bubblewrap hears the request to end, and ends the rest.
#[test]
#[cfg(target_os = "macos")]
fn a_command_that_runs_too_long_is_asked_to_end_before_it_is_ended() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let result = command(
        &workspace,
        json!({"command":"trap 'echo bye; exit 0' TERM; while :; do sleep 0.05; done","timeout_ms":300}),
    );
    assert_eq!(result["timed_out"], true, "{result}");
    assert_eq!(result["stdout"], "bye\n", "{result}");
    fs::remove_dir_all(root).unwrap();
}
