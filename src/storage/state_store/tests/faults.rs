//! Fault injection for the state database: a process killed in the middle of a save,
//! a write that fails because the file may not grow, and a database file the app may
//! not modify. Each case checks that the next load is consistent and that the
//! previously saved state survives.
//!
//! Faults that affect the whole process (a file size limit, a fatal signal) run in a
//! child copy of this test binary, started through `fault_child`, so the other tests
//! of this run are unaffected.
#![cfg(unix)]

use super::*;
use std::{path::Path, process::Command};

const MODE: &str = "JANUS_STORAGE_FAULT_MODE";
const DATABASE: &str = "JANUS_STORAGE_FAULT_DATABASE";

/// The large reply a faulty save tries to append: big enough that the database
/// file has to grow by far more than the size limit allows.
fn appended_reply() -> String {
    "追加的长回复 with emoji 🧪 and text. ".repeat(40_000)
}

/// Run `fault_child` in a fresh copy of this test binary.
fn run_child(mode: &str, database: &Path) -> std::process::Output {
    let test = format!(
        "{}::fault_child",
        module_path!()
            .split_once("::")
            .map_or(module_path!(), |(_, path)| path)
    );
    let mut child = Command::new(std::env::current_exe().unwrap());
    child
        .args([
            "--exact",
            &test,
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(MODE, mode)
        .env(DATABASE, database);
    use std::os::unix::process::CommandExt;
    // SAFETY: the closure makes one plain system call.
    unsafe { child.pre_exec(|| mask_size_signal(libc::SIG_BLOCK)) };
    child.output().unwrap()
}

/// macOS gives a signal for the process to its first thread that does not block it, and
/// lets the thread that wrote too much go on meanwhile. So all threads of the child start
/// with it blocked, and only the one that saves takes it.
fn mask_size_signal(how: libc::c_int) -> std::io::Result<()> {
    // SAFETY: an empty set is made before it is used; no old one is asked for.
    let result = unsafe {
        let mut set = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGXFSZ);
        libc::pthread_sigmask(how, &set, std::ptr::null_mut())
    };
    match result {
        0 => Ok(()),
        error => Err(std::io::Error::from_raw_os_error(error)),
    }
}

fn limit_file_size(bytes: u64) {
    let limit = libc::rlimit {
        rlim_cur: bytes as libc::rlim_t,
        rlim_max: libc::RLIM_INFINITY,
    };
    // SAFETY: plain syscall on this child process only.
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_FSIZE, &limit) }, 0);
}

/// Entry point of the child process; does nothing in a normal test run.
#[test]
#[ignore = "helper: runs only as a child process of the storage fault tests"]
fn fault_child() {
    let (Ok(mode), Ok(database)) = (std::env::var(MODE), std::env::var(DATABASE)) else {
        return;
    };
    let store = Store::new(PathBuf::from(database));
    let mut state = store.load().unwrap();
    state.chats[0].begin("第二个问题".into());
    state.chats[0].append_answer(&appended_reply());
    state.settings.model = "changed-by-the-failed-save".into();
    let size = fs::metadata(&store.path).unwrap().len();
    match mode.as_str() {
        // The kernel kills the process with SIGXFSZ on the first write past the limit:
        // a crash in the middle of the real save path, after it has begun writing.
        "kill" => {
            // An ignored signal stays ignored across exec, so a test run started from a
            // process that ignores SIGXFSZ would see the write fail instead of the kill.
            // SAFETY: changes this child's own signal disposition only.
            unsafe { libc::signal(libc::SIGXFSZ, libc::SIG_DFL) };
            mask_size_signal(libc::SIG_UNBLOCK).unwrap();
            limit_file_size(size + 16 * 1024);
            let _ = store.save(&state);
            println!("JANUS-FAULT: save returned without being killed");
            std::process::exit(3);
        }
        // With SIGXFSZ ignored the same write fails with EFBIG instead: a disk that
        // refuses to grow the file. The save must report it and keep the old state.
        "full" => {
            // SAFETY: changes this child's own signal disposition only.
            unsafe { libc::signal(libc::SIGXFSZ, libc::SIG_IGN) };
            limit_file_size(size + 16 * 1024);
            let synchronous = store.save(&state);
            println!("JANUS-FAULT: synchronous={synchronous:?}");
            assert!(store.save_background(&state));
            let background = store.wait();
            println!("JANUS-FAULT: background={background:?}");
            assert!(synchronous.is_err() && background.is_err());
            println!("JANUS-FAULT: ok");
        }
        other => panic!("unknown fault mode {other}"),
    }
}

/// Save the fixture as the state every fault must preserve.
fn saved_fixture() -> (Store, SavedState) {
    let store = store();
    let state = fixture();
    store.save(&state).unwrap();
    (store, state)
}

/// The rows of the last commit, read through a read-write connection, which rolls a
/// leftover journal back the way any writer would.
fn committed_rows(path: &Path) -> (i64, String) {
    let connection = Connection::open(path).unwrap();
    let integrity: String = connection
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .unwrap();
    let count = connection
        .query_row("SELECT count(*) FROM messages", [], |row| row.get(0))
        .unwrap();
    (count, integrity)
}

fn run_full_disk_child(store: &Store) -> String {
    let output = run_child("full", &store.path);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success() && stdout.contains("JANUS-FAULT: ok"),
        "child failed: {stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    stdout
}

#[test]
fn a_save_that_cannot_grow_the_file_reports_an_error_and_keeps_the_committed_rows() {
    let (store, original) = saved_fixture();
    let stdout = run_full_disk_child(&store);
    // The failed writes are reported, never silently dropped.
    assert!(stdout.contains("synchronous=Err("), "{stdout}");
    assert!(stdout.contains("background=Err("), "{stdout}");
    // Nothing of the failed save is visible; the committed state is intact.
    assert_eq!(committed_rows(&store.path), (2, "ok".into()));
    assert_state(&Store::new(store.path.clone()).load().unwrap(), &original);
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn after_a_failed_save_the_next_load_returns_the_previous_state() {
    let (store, original) = saved_fixture();
    run_full_disk_child(&store);
    let loaded = Store::new(store.path.clone())
        .load()
        .unwrap_or_else(|error| panic!("load after a failed save: {error}"));
    assert_state(&loaded, &original);
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn a_process_killed_in_the_middle_of_a_save_leaves_the_previous_state_loadable() {
    let (store, original) = saved_fixture();
    let output = run_child("kill", &store.path);
    use std::os::unix::process::ExitStatusExt;
    assert_eq!(
        output.status.signal(),
        Some(libc::SIGXFSZ),
        "the child was not killed mid-save ({}): {}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let journal = store.path.with_extension("sqlite3-journal");
    assert!(
        journal.exists(),
        "the crash left no rollback journal behind"
    );
    // A fresh process (here: a fresh store) must see exactly the last committed state,
    // with no partial chat.
    let loaded = Store::new(store.path.clone()).load();
    let loaded = loaded.unwrap_or_else(|error| {
        panic!("the state saved before the crash cannot be loaded: {error}")
    });
    assert_state(&loaded, &original);
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn after_a_crash_the_previous_state_is_intact_once_the_journal_is_rolled_back() {
    // Separates the two halves of the crash case above: the bytes on disk are
    // recoverable (a read-write connection rolls the journal back to the last commit);
    // what fails is only the read-only open used by `load`.
    let (store, original) = saved_fixture();
    let output = run_child("kill", &store.path);
    use std::os::unix::process::ExitStatusExt;
    assert_eq!(
        output.status.signal(),
        Some(libc::SIGXFSZ),
        "the child was not killed mid-save ({}): {}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(committed_rows(&store.path), (2, "ok".into()));
    assert!(!store.path.with_extension("sqlite3-journal").exists());
    assert_state(&Store::new(store.path.clone()).load().unwrap(), &original);
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn an_unwritable_database_file_reports_the_failure_and_keeps_the_previous_state() {
    // chmod alone is not a fault here: the store owns its file and directory and
    // restores 0600/0700 on every save. The immutable flag cannot be undone that way.
    use std::os::unix::ffi::OsStrExt;
    let (store, original) = saved_fixture();
    let set_immutable = |on: bool| {
        let path = std::ffi::CString::new(store.path.as_os_str().as_bytes()).unwrap();
        let flags = if on { libc::UF_IMMUTABLE } else { 0 };
        // SAFETY: valid NUL-terminated path owned by this test.
        assert_eq!(unsafe { libc::chflags(path.as_ptr(), flags as _) }, 0);
    };
    set_immutable(true);
    let mut changed = fixture();
    changed.chats[0].begin("不会被保存的问题".into());
    let synchronous = store.save(&changed);
    assert!(synchronous.is_err());
    assert!(store.save_background(&changed));
    assert!(store.wait().is_err());
    assert_state(&store.load().unwrap(), &original);
    set_immutable(false);
    // Once the file is writable again the pending change is written in full.
    store.save(&changed).unwrap();
    assert_state(&store.load().unwrap(), &changed);
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn a_storage_directory_that_cannot_be_created_reports_the_failure() {
    let store = store();
    let parent = store.path.parent().unwrap().to_path_buf();
    fs::create_dir_all(parent.parent().unwrap()).unwrap();
    // A file where the data directory should be.
    fs::write(&parent, b"not a directory").unwrap();
    assert!(store.save(&fixture()).is_err());
    assert_eq!(fs::read(&parent).unwrap(), b"not a directory");
    fs::remove_file(parent).unwrap();
}

#[cfg(unix)]
#[test]
fn a_workspace_path_that_is_not_utf8_does_not_stop_saving() {
    use std::os::unix::ffi::OsStrExt;
    let store = store();
    let mut state = fixture();
    store.save(&state).unwrap();
    let mut other = Chat::new(8);
    other.workspace = Some(std::path::PathBuf::from(std::ffi::OsStr::from_bytes(
        b"/tmp/\xd6\xd0\xce\xc4",
    )));
    other.touch();
    state.chats.push(other);
    state.settings.api_key = "changed".into();
    store.save(&state).unwrap();
    let loaded = store.load().unwrap();
    assert_eq!(loaded.chats.len(), state.chats.len());
    assert_eq!(loaded.settings.api_key, "changed");
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[cfg(unix)]
#[test]
fn a_data_folder_janus_did_not_make_keeps_its_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let store = store();
    let folder = store.path.parent().unwrap().to_path_buf();
    fs::create_dir_all(&folder).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    store.save(&fixture()).unwrap();
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&folder), 0o755);
    assert_eq!(mode(&store.path), 0o600);
    fs::remove_dir_all(folder).unwrap();
}
