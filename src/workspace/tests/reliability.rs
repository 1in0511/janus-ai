//! Workspace boundaries under hostile layouts, and process and output edge cases that
//! the tool record depends on.
use super::*;
use crate::agent::run_request;
use serde_json::Value;
use std::{
    os::unix::fs::symlink,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

fn output(workspace: &Workspace, name: &str, args: Value) -> Value {
    serde_json::from_str(&workspace.execute(name, &args.to_string()).output).unwrap()
}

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
fn reads_and_listings_through_any_path_form_stay_inside_the_workspace() {
    let root = fixture();
    let outside = fixture();
    fs::write(outside.join("secret.txt"), "outside-secret").unwrap();
    fs::create_dir(root.join("a")).unwrap();
    fs::write(root.join("a/inside.txt"), "inside").unwrap();
    symlink(&outside, root.join("escape")).unwrap();
    symlink(outside.join("secret.txt"), root.join("secret-link.txt")).unwrap();
    // A link that stays inside the workspace is an ordinary path.
    symlink(root.join("a"), root.join("alias")).unwrap();
    let workspace = Workspace::open(&root).unwrap();
    let absolute = outside.join("secret.txt").display().to_string();
    for path in [
        "../secret.txt",
        "a/../../secret.txt",
        "a/../inside.txt",
        absolute.as_str(),
        "escape/secret.txt",
        "secret-link.txt",
    ] {
        let read = output(&workspace, "read_file", json!({ "path": path }));
        assert!(read["error"].is_string(), "{path}: {read}");
        assert!(!read.to_string().contains("outside-secret"), "{path}");
    }
    for path in ["escape", "..", absolute.trim_end_matches("/secret.txt")] {
        let listed = output(&workspace, "list_directory", json!({ "path": path }));
        assert!(listed["error"].is_string(), "{path}: {listed}");
        assert!(!listed.to_string().contains("secret.txt"), "{path}");
    }
    let alias = output(&workspace, "read_file", json!({"path":"alias/inside.txt"}));
    assert!(
        alias["content"].as_str().unwrap().contains("inside"),
        "{alias}"
    );
    // Writes and moves through the same forms are refused and change nothing outside.
    for (name, args) in [
        ("write_file", json!({"path":"escape/new.txt","content":"x"})),
        (
            "write_file",
            json!({"path":"secret-link.txt","content":"x"}),
        ),
        (
            "move_path",
            json!({"source":"a/inside.txt","destination":"escape/moved.txt"}),
        ),
        (
            "copy_file",
            json!({"source":"secret-link.txt","destination":"copied.txt"}),
        ),
    ] {
        let result = output(&workspace, name, args.clone());
        assert!(result["error"].is_string(), "{name} {args}: {result}");
    }
    assert_eq!(
        fs::read_to_string(outside.join("secret.txt")).unwrap(),
        "outside-secret"
    );
    assert!(!outside.join("new.txt").exists() && !outside.join("moved.txt").exists());
    assert!(!root.join("copied.txt").exists());
    assert!(root.join("a/inside.txt").exists());
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(outside).unwrap();
}

/// Atomically exchange two directory entries (a real directory and a symlink).
fn swap(a: &Path, b: &Path) {
    use std::os::unix::ffi::OsStrExt;
    let a = std::ffi::CString::new(a.as_os_str().as_bytes()).unwrap();
    let b = std::ffi::CString::new(b.as_os_str().as_bytes()).unwrap();
    // SAFETY: NUL-terminated paths owned by this test.
    #[cfg(target_os = "macos")]
    let status = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) };
    #[cfg(target_os = "linux")]
    let status = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    assert_eq!(status, 0, "{}", std::io::Error::last_os_error());
}

/// `sub` is a real directory holding `file.txt`; `spare` is a symlink to `outside`,
/// which holds its own `file.txt`.
fn swap_fixture() -> (PathBuf, PathBuf) {
    let root = fixture();
    let outside = fixture();
    fs::create_dir(root.join("sub")).unwrap();
    fs::write(root.join("sub/file.txt"), "inside").unwrap();
    fs::write(outside.join("file.txt"), "outside-secret").unwrap();
    symlink(&outside, root.join("spare")).unwrap();
    (root, outside)
}

#[test]
fn a_checked_path_cannot_be_redirected_outside_by_a_later_swap() {
    // Deterministic form of the race: the path is located, the swap happens, then the
    // located path is used exactly as the file tools use it, through the workspace
    // handle.
    let (root, outside) = swap_fixture();
    let workspace = Workspace::open(&root).unwrap();
    let dir = workspace.dir().unwrap();
    let checked = workspace.locate(&dir, "sub/file.txt", false).unwrap();
    swap(&root.join("sub"), &root.join("spare"));
    let used = dir.read_to_string(&checked);
    fs::remove_dir_all(&root).unwrap();
    fs::remove_dir_all(&outside).unwrap();
    assert!(used.is_err(), "the checked path now reads {used:?}");
}

#[test]
fn concurrent_symlink_swaps_never_let_file_tools_escape() {
    let (root, outside) = swap_fixture();
    let workspace = Workspace::open(&root).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let swapper = {
        let (stop, root) = (stop.clone(), root.clone());
        std::thread::spawn(move || {
            let mut swaps = 0u64;
            while !stop.load(Ordering::Relaxed) {
                swap(&root.join("sub"), &root.join("spare"));
                swaps += 1;
            }
            // Leave `sub` as the real directory.
            if swaps % 2 == 1 {
                swap(&root.join("sub"), &root.join("spare"));
            }
        })
    };
    let mut leaked_reads = 0;
    let mut attempts = 0;
    for i in 0..20_000 {
        attempts += 1;
        let read = output(&workspace, "read_file", json!({"path":"sub/file.txt"}));
        if read.to_string().contains("outside-secret") {
            leaked_reads += 1;
        }
        let _ = output(
            &workspace,
            "write_file",
            json!({"path": format!("sub/w{i}.txt"), "content": "x"}),
        );
        if leaked_reads > 0 && i > 200 {
            break;
        }
    }
    stop.store(true, Ordering::Relaxed);
    swapper.join().unwrap();
    let leaked_writes = fs::read_dir(&outside)
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with('w')
        })
        .count();
    fs::remove_dir_all(&root).unwrap();
    fs::remove_dir_all(&outside).unwrap();
    assert_eq!(
        (leaked_reads, leaked_writes),
        (0, 0),
        "escaped the workspace in {attempts} attempts"
    );
}

#[test]
fn command_output_truncated_inside_a_character_keeps_whole_characters() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    // 3-byte characters, 200 KB in total: the 64 KiB tail kept cannot start on a
    // character boundary by chance alone (65_536 is not a multiple of 3).
    let result = command(
        &workspace,
        json!({"command":"i=0; while [ $i -lt 6000 ]; do printf '终端输出测试字符串'; i=$((i+1)); done; printf '结束'"}),
    );
    let stdout = result["stdout"].as_str().unwrap();
    assert_eq!(result["truncated"], true, "{}", result["exit_code"]);
    assert!(stdout.len() <= 65_536 + 64);
    assert!(!stdout.contains('\u{fffd}'));
    assert!(stdout.starts_with("终端输出测试字符串") && stdout.contains(" bytes left out …]"));
    assert!(stdout.ends_with("测试字符串结束"));
    let whole = "终端输出测试字符串".repeat(6000) + "结束";
    let (head, tail) = stdout.split_once("\n[… ").unwrap();
    let (_, tail) = tail.split_once(" …]\n").unwrap();
    assert!(whole.starts_with(head) && whole.ends_with(tail));
    fs::remove_dir_all(root).unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn a_grandchild_in_its_own_session_is_still_stopped_with_its_command() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    // Fork, leave the process group with setsid, then write a marker a moment later.
    let result = command(
        &workspace,
        json!({"command":"perl -MPOSIX -e 'exit 0 if fork; POSIX::setsid(); sleep 1; open(my $f, \">\", \"escaped-marker\"); print $f \"alive\";' >/dev/null 2>&1; printf done"}),
    );
    assert_eq!(result["stdout"], "done", "{result}");
    std::thread::sleep(Duration::from_millis(1600));
    let escaped = root.join("escaped-marker").exists();
    fs::remove_dir_all(root).unwrap();
    assert!(!escaped, "the grandchild outlived its command");
}

#[test]
fn a_grandchild_in_the_same_group_is_stopped_with_its_command() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let result = command(
        &workspace,
        json!({"command":"sh -c '(sleep 1; printf alive > grandchild-marker) &' ; printf done"}),
    );
    assert_eq!(result["stdout"], "done", "{result}");
    std::thread::sleep(Duration::from_millis(1400));
    assert!(!root.join("grandchild-marker").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_named_pipe_in_the_workspace_holds_up_no_tool() {
    // A command can leave a named pipe where a file is read; opening one to read waits
    // until something writes to it, and nothing will.
    let root = fixture();
    fs::create_dir_all(root.join("src")).unwrap();
    for name in [
        "AGENTS.md",
        "src/AGENTS.md",
        "pipe.txt",
        "pipe.png",
        ".gitignore",
    ] {
        let made = std::process::Command::new("mkfifo")
            .arg(root.join(name))
            .status()
            .unwrap();
        assert!(made.success());
    }
    fs::write(root.join("src/a.txt"), "alpha\n").unwrap();
    let (done, finished) = std::sync::mpsc::channel();
    let folder = root.clone();
    std::thread::spawn(move || {
        let workspace = Workspace::open(&folder).unwrap();
        let mut said = Vec::new();
        said.push(format!("{:?}", workspace.project_instructions("src")));
        for (name, args) in [
            (
                "apply_patch",
                json!({"edits":[{"path":"pipe.txt","old_text":"a","new_text":"b"}]}),
            ),
            (
                "edit_file",
                json!({"path":"pipe.txt","old_text":"a","new_text":"b"}),
            ),
            ("view_image", json!({"path":"pipe.png"})),
            ("search_files", json!({"pattern":"alpha"})),
            ("delete_file", json!({"path":"pipe.txt"})),
            ("read_file", json!({"path":"pipe.png"})),
        ] {
            said.push(workspace.execute(name, &args.to_string()).output);
        }
        let _ = done.send(said);
    });
    let said = finished
        .recv_timeout(Duration::from_secs(20))
        .expect("a tool waited on a named pipe");
    // The rules that can be read are read; a pipe is no file to change or view.
    assert!(said[0].starts_with("Ok"), "{}", said[0]);
    for refused in &said[1..4] {
        assert!(refused.contains("error"), "{refused}");
    }
    // The search still finds what is there, and the pipe can be deleted.
    assert!(said[4].contains("src/a.txt"), "{}", said[4]);
    assert!(!root.join("pipe.txt").exists(), "{}", said[5]);
    assert!(said[6].contains("error"), "{}", said[6]);
    fs::remove_dir_all(root).unwrap();
}
