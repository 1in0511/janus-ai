use super::*;
use crate::domain::Chat;
use serde_json::json;
use std::{fs, path::PathBuf};

#[cfg(unix)]
mod command;
mod file_operations;
#[cfg(unix)]
mod reliability;
mod search;
#[cfg(unix)]
mod terminal;
#[cfg(windows)]
mod windows;

pub fn fixture() -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);
    let directory = std::env::temp_dir().join(format!(
        "agent-workspace-{}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
        NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&directory).unwrap();
    directory.canonicalize().unwrap()
}

#[test]
fn writes_capture_real_versions_and_failed_actions_have_no_change() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    let created = workspace.execute(
        "write_file",
        r#"{"path":"page.html","content":"<h1>旧版</h1>\n"}"#,
    );
    let created = created.change.unwrap();
    assert!(created.before.is_none());
    assert_eq!(created.after, "<h1>旧版</h1>\n");
    let edited = workspace.execute(
        "write_file",
        r#"{"path":"page.html","content":"<h1>新版</h1>\n"}"#,
    );
    let edited = edited.change.unwrap();
    assert_eq!(edited.path, "page.html");
    assert_eq!(edited.before.as_deref(), Some(created.after.as_str()));
    assert_eq!(
        fs::read_to_string(root.join("page.html")).unwrap(),
        edited.after
    );
    let failed = workspace.execute("write_file", r#"{"path":"../escape.html","content":"no"}"#);
    assert!(failed.output.contains("error") && failed.change.is_none());
    fs::write(root.join("binary"), [0xff, 0xfe]).unwrap();
    let binary = workspace.execute("write_file", r#"{"path":"binary","content":"text"}"#);
    assert!(binary.output.contains("written_bytes") && binary.change.is_none());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn tools_read_and_write_inside_the_workspace_and_reject_escapes() {
    let root = fixture();
    let outside = fixture();
    fs::write(outside.join("private.txt"), "outside").unwrap();
    let workspace = Workspace::open(&root).unwrap();
    assert!(
        workspace
            .execute(
                "write_file",
                r#"{"path":"hello.txt","content":"你好\nworld"}"#
            )
            .output
            .contains("written_bytes")
    );
    assert!(
        workspace
            .execute("read_file", r#"{"path":"hello.txt","start_line":2}"#)
            .output
            .contains("2: world")
    );
    assert!(
        workspace
            .execute("list_directory", r#"{"path":"."}"#)
            .output
            .contains("hello.txt")
    );
    assert!(
        workspace
            .execute(
                "read_file",
                &json!({"path":outside.join("private.txt")}).to_string()
            )
            .output
            .contains("error")
    );
    let relative = format!(
        "../{}/private.txt",
        outside.file_name().unwrap().to_string_lossy()
    );
    assert!(
        workspace
            .execute(
                "write_file",
                &json!({"path":relative,"content":"overwritten"}).to_string()
            )
            .output
            .contains("error")
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, root.join("escape")).unwrap();
        std::os::unix::fs::symlink(outside.join("missing.txt"), root.join("broken")).unwrap();
        for path in ["escape/private.txt", "escape/new.txt", "broken"] {
            assert!(
                workspace
                    .execute(
                        "write_file",
                        &json!({"path":path,"content":"overwritten"}).to_string()
                    )
                    .output
                    .contains("error")
            );
        }
        assert!(!outside.join("new.txt").exists());
        assert!(!outside.join("missing.txt").exists());
    }
    assert_eq!(
        fs::read_to_string(outside.join("private.txt")).unwrap(),
        "outside"
    );
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(outside).unwrap();
}

#[test]
fn tools_depend_on_the_saved_workspace() {
    let root = fixture();
    let mut chat = Chat::new(1);
    assert!(chat.workspace.is_none());
    assert!(
        Workspace::restore(chat.workspace.as_deref())
            .unwrap()
            .is_none()
    );
    chat.set_workspace(Some(Workspace::open(&root).unwrap().root));
    assert_eq!(
        Workspace::restore(chat.workspace.as_deref())
            .unwrap()
            .unwrap()
            .root,
        root
    );
    let saved = serde_json::to_value(&chat).unwrap();
    let mut restored: Chat = serde_json::from_value(saved).unwrap();
    assert_eq!(restored.workspace.as_deref(), Some(root.as_path()));
    assert_eq!(
        Workspace::restore(restored.workspace.as_deref())
            .unwrap()
            .unwrap()
            .root,
        root
    );
    let other = Chat::new(2);
    assert!(other.workspace.is_none());
    assert!(
        Workspace::restore(other.workspace.as_deref())
            .unwrap()
            .is_none()
    );
    fs::remove_dir_all(&root).unwrap();
    assert!(Workspace::restore(restored.workspace.as_deref()).is_err());
    restored.set_workspace(None);
    assert!(restored.workspace.is_none());
    assert!(
        Workspace::restore(restored.workspace.as_deref())
            .unwrap()
            .is_none()
    );
}

#[test]
fn the_home_folder_and_folders_holding_it_are_not_workspaces() {
    let home = janus::paths::home_directory().unwrap();
    let top = home.ancestors().last().unwrap().to_owned();
    for folder in [home.clone(), home.parent().unwrap().to_owned(), top] {
        let error = Workspace::open(&folder).err().unwrap_or_default();
        assert!(error.contains("主文件夹"), "{}: {error}", folder.display());
    }
    let root = fixture();
    assert!(Workspace::open(&root).is_ok());
    fs::remove_dir_all(root).unwrap();
}
