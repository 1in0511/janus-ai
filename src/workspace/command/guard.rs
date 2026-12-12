use super::process::terminate;
use std::{
    fs,
    io::{self, Read, Write},
    os::fd::{AsRawFd, RawFd},
    os::unix::process::CommandExt,
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    time::{Duration, Instant},
};

const MODE: &str = "--janus-process-guard";
const DISARM: u8 = b'd';

pub(crate) fn run_mode() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new(MODE)) {
        return None;
    }
    let Some(directory) = args.next() else {
        return Some(2);
    };
    Some(
        if watch(io::stdin().lock(), Path::new(&directory)).is_ok() {
            0
        } else {
            2
        },
    )
}

pub(super) struct Lifetime {
    child: Child,
    input: Option<ChildStdin>,
}

impl Lifetime {
    pub fn new(directory: &Path) -> Result<Self, String> {
        // On Linux the running program itself: once a package update replaces the file,
        // the path the program was started from names nothing until Janus restarts.
        #[cfg(target_os = "linux")]
        let executable = std::path::PathBuf::from("/proc/self/exe");
        #[cfg(not(target_os = "linux"))]
        let executable = std::env::current_exe()
            .map_err(|_| t!("无法定位进程守护程序", "Could not locate the process guard"))?;
        let mut command = Command::new(executable);
        command
            .arg0("janus-process-guard")
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        #[cfg(not(test))]
        command.arg(MODE).arg(directory);
        #[cfg(test)]
        command
            .args([
                "--exact",
                "workspace::command::guard::tests::guard_entry",
                "--ignored",
            ])
            .env("JANUS_GUARD_FIXTURE_DIRECTORY", directory);
        let mut child = command.spawn().map_err(|e| {
            tf!(
                "无法启动进程守护：{e}",
                "Could not start the process guard: {e}"
            )
        })?;
        let input = child.stdin.take().ok_or(t!(
            "无法连接进程守护",
            "Could not connect to the process guard"
        ))?;
        Ok(Self {
            child,
            input: Some(input),
        })
    }

    pub fn attach(&self, command: &mut tokio::process::Command) {
        let fd = self.input.as_ref().unwrap().as_raw_fd();
        // This runs after setpgid and before exec. Only the parent retains the
        // pipe after exec, so even SIGKILL closes it and wakes the guard.
        unsafe {
            command.pre_exec(move || announce(fd));
        }
    }
}

impl Drop for Lifetime {
    fn drop(&mut self) {
        if let Some(mut input) = self.input.take() {
            let _ = input.write_all(&[DISARM]);
        }
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            if self.child.try_wait().ok().flatten().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn announce(fd: RawFd) -> io::Result<()> {
    // SAFETY: getpid and write are async-signal-safe; the parent keeps fd open
    // throughout spawn. The four-byte message fits within PIPE_BUF.
    let pid = unsafe { libc::getpid() }.to_ne_bytes();
    loop {
        let written = unsafe { libc::write(fd, pid.as_ptr().cast(), pid.len()) };
        if written == pid.len() as isize {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if written < 0 && error.kind() == io::ErrorKind::Interrupted {
            continue;
        }
        return Err(error);
    }
}

fn watch(mut input: impl Read, directory: &Path) -> io::Result<()> {
    let mut bytes = [0; 4];
    match input.read_exact(&mut bytes) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
            let _ = fs::remove_dir_all(directory);
            return Ok(());
        }
        Err(error) => return Err(error),
    }
    let pid = i32::from_ne_bytes(bytes);
    if pid <= 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid process group",
        ));
    }
    let mut message = [0];
    loop {
        match input.read(&mut message) {
            Ok(1) if message[0] == DISARM => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            _ => break,
        }
    }
    terminate(pid as u32);
    #[cfg(target_os = "macos")]
    super::marked::terminate(directory);
    let _ = fs::remove_dir_all(directory);
    Ok(())
}

#[cfg(test)]
mod tests;
