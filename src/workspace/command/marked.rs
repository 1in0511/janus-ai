//! Processes a command left running outside its process group. On macOS a program that
//! calls `setsid`, as daemons do (Gradle's, `adb`'s, Node's `detached` children), leaves
//! the group that ending a command kills; Linux ends them with the command's PID
//! namespace. No process leaves its sandbox, and only the command's own sandbox lets it
//! write the command's private directory, so that finds them.

use std::ffi::{CString, c_char, c_int};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// `sandbox_check` from libsystem_sandbox: whether `pid` may perform `operation`, 0 when
/// it may. Looked up at run time, so a macOS without it only leaves daemons running.
type Check = unsafe extern "C" fn(libc::pid_t, *const c_char, c_int, ...) -> c_int;

const FILTER_NONE: c_int = 0;
const FILTER_PATH: c_int = 1;
/// Asks without logging a denial for each process asked about.
const NO_REPORT: c_int = 0x4000_0000;
/// Asks about the path itself: a command could put a link to another program's folder
/// in place of its own and have that program killed.
const NO_FOLLOW: c_int = 0x1000_0000;

/// Kills every process in the sandbox of the command whose private directory is
/// `directory`, until none is left: one may start another while it is killed.
pub(super) fn terminate(directory: &Path) {
    let Some(check) = check() else {
        return;
    };
    let Some(parent) = directory.parent() else {
        return;
    };
    let (Ok(directory), Ok(parent)) = (
        CString::new(directory.as_os_str().as_bytes()),
        CString::new(parent.as_os_str().as_bytes()),
    ) else {
        return;
    };
    for _ in 0..4 {
        let found = marked(check, &directory, &parent);
        if found.is_empty() {
            return;
        }
        for pid in found {
            // SAFETY: kill only sends a signal to a process id read just above.
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
    }
}

fn check() -> Option<Check> {
    // SAFETY: the name is NUL-terminated; a non-null result is the function of that name,
    // whose signature has been the same since macOS 10.7.
    unsafe {
        let symbol = libc::dlsym(libc::RTLD_DEFAULT, c"sandbox_check".as_ptr());
        (!symbol.is_null()).then(|| std::mem::transmute::<*mut libc::c_void, Check>(symbol))
    }
}

/// The processes that are sandboxed, may write `directory` and may not write `parent`
/// beside it: those of the command's sandbox, not ones outside every sandbox or in one
/// that lets them write anywhere.
fn marked(check: Check, directory: &CString, parent: &CString) -> Vec<libc::pid_t> {
    let operation = c"file-write-data".as_ptr();
    const PATH: c_int = FILTER_PATH | NO_REPORT | NO_FOLLOW;
    let own = std::process::id() as libc::pid_t;
    pids()
        .into_iter()
        .filter(|&pid| pid > 1 && pid != own)
        // SAFETY: the strings outlive the calls, and a path filter takes one path.
        .filter(|&pid| unsafe {
            check(pid, std::ptr::null(), FILTER_NONE) == 1
                && check(pid, operation, PATH, directory.as_ptr()) == 0
                && check(pid, operation, PATH, parent.as_ptr()) == 1
        })
        .collect()
}

fn pids() -> Vec<libc::pid_t> {
    // SAFETY: a null buffer asks only for the number of processes.
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if count <= 0 {
        return Vec::new();
    }
    let mut pids = vec![0 as libc::pid_t; count as usize + 64];
    let size = (pids.len() * std::mem::size_of::<libc::pid_t>()) as c_int;
    // SAFETY: `pids` holds `size` bytes for the call to fill.
    let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), size) };
    pids.truncate(count.max(0) as usize);
    pids
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    fn sandboxed(directory: &std::path::Path) -> std::process::Child {
        let profile = format!(
            "(version 1) (deny default) (allow process*) (allow sysctl-read) (allow mach-lookup) (allow file-read*) (allow file-write* (subpath \"{}\"))",
            directory.display()
        );
        Command::new("/usr/bin/sandbox-exec")
            .args(["-p", &profile, "/bin/sleep", "30"])
            .spawn()
            .unwrap()
    }

    #[test]
    fn a_commands_processes_are_found_by_its_sandbox_and_others_are_left_alone() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let (mine, theirs) = (root.join("mine"), root.join("theirs"));
        std::fs::create_dir(&mine).unwrap();
        std::fs::create_dir(&theirs).unwrap();
        let mut marked = sandboxed(&mine);
        let mut other = sandboxed(&theirs);
        let mut outside = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        // sandbox-exec enters the sandbox a moment after it starts.
        let pid = marked.id() as libc::pid_t;
        let check = super::check().unwrap();
        let directory = std::ffi::CString::new(mine.to_str().unwrap()).unwrap();
        let parent = std::ffi::CString::new(root.to_str().unwrap()).unwrap();
        let found = (0..200).any(|_| {
            let found = super::marked(check, &directory, &parent);
            std::thread::sleep(std::time::Duration::from_millis(10));
            found == [pid]
        });
        assert!(found, "the command's process");
        super::terminate(&mine);
        assert!(!marked.wait().unwrap().success());
        assert!(
            other.try_wait().unwrap().is_none(),
            "another command's process"
        );
        assert!(
            outside.try_wait().unwrap().is_none(),
            "a process outside it"
        );
        for child in [&mut other, &mut outside] {
            child.kill().unwrap();
            child.wait().unwrap();
        }
    }
}
