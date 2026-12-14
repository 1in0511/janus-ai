use super::sandbox;
use crate::workspace::{Workspace, tools::string};
use serde_json::Value;
use std::process::Stdio;
use tokio::process::Command;

pub(super) struct Prepared {
    pub command: Command,
    pub _sandbox: sandbox::Runtime,
    pub source: String,
    pub directory: String,
    #[cfg(unix)]
    pub _guard: super::guard::Lifetime,
}

pub(super) fn prepare(
    workspace: &Workspace,
    args: &Value,
    interactive: bool,
) -> Result<Prepared, String> {
    let source = string(args, "command")?;
    if source.trim().is_empty() || source.len() > 65_536 || source.contains('\0') {
        return Err(t!(
            "命令为空、过长或包含 NUL",
            "Command is empty, too long, or contains NUL"
        )
        .into());
    }
    let directory = args
        .get("working_directory")
        .map(|v| {
            v.as_str().ok_or(t!(
                "working_directory 必须为字符串",
                "working_directory must be a string"
            ))
        })
        .transpose()?
        .unwrap_or(".");
    let cwd = workspace.resolve(directory, false)?;
    if !cwd.is_dir() {
        return Err(t!(
            "命令工作目录必须是文件夹",
            "The command's working directory must be a folder"
        )
        .into());
    }
    let sandbox = sandbox::Runtime::new(workspace)?;
    // Offline commands still reach this computer, where a proxy would take them out.
    // Commands in Windows PowerShell cannot be kept offline, and the setting is not
    // shown for them, so one left from WSL does not take their proxy away.
    let offline = workspace.network.offline_commands && !workspace.network.native_commands();
    let environment: sandbox::Environment = match offline {
        true => ["NO_PROXY", "no_proxy"]
            .into_iter()
            .map(|name| (name.into(), "*".into()))
            .collect(),
        false => workspace.network.tool_environment()?.into_iter().collect(),
    };
    // Windows PowerShell started with an encoded command takes over piped input itself,
    // so a process that reads input is started from a file instead.
    #[cfg(target_os = "windows")]
    let mut command = sandbox.command(source, &cwd, &environment, interactive)?;
    #[cfg(not(target_os = "windows"))]
    let mut command = sandbox.command(source, &cwd, &environment)?;
    command
        .stdin(if interactive {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.as_std_mut().process_group(0);
    }
    #[cfg(unix)]
    let guard = {
        let guard = super::guard::Lifetime::new(sandbox.directory())?;
        guard.attach(&mut command);
        guard
    };
    Ok(Prepared {
        command,
        _sandbox: sandbox,
        source: source.into(),
        directory: directory.into(),
        #[cfg(unix)]
        _guard: guard,
    })
}

impl Prepared {
    pub(super) fn spawn(&mut self) -> Result<(tokio::process::Child, ProcessGroup), String> {
        #[cfg(target_os = "windows")]
        let job = sandbox::Job::new()?;
        #[allow(unused_mut)]
        let mut child = self.command.spawn().map_err(|error| {
            tf!(
                "无法启动工作区进程：{error}",
                "Could not start the workspace process: {error}"
            )
        })?;
        #[cfg(target_os = "windows")]
        if let Err(error) = job.attach(&child) {
            let _ = child.start_kill();
            return Err(error);
        }
        let group = ProcessGroup {
            #[cfg(unix)]
            pid: child.id().ok_or(t!(
                "无法读取子进程 ID",
                "Could not read the child process ID"
            ))?,
            #[cfg(target_os = "windows")]
            job,
            #[cfg(target_os = "macos")]
            directory: self._sandbox.directory().to_path_buf(),
            #[cfg(target_os = "macos")]
            swept: std::sync::atomic::AtomicBool::new(false),
        };
        Ok((child, group))
    }
}

pub(super) struct ProcessGroup {
    #[cfg(unix)]
    pub pid: u32,
    #[cfg(target_os = "windows")]
    job: sandbox::Job,
    /// The command's private directory, which only its sandbox may write, and whether
    /// the processes that left its group have been ended.
    #[cfg(target_os = "macos")]
    directory: std::path::PathBuf,
    #[cfg(target_os = "macos")]
    swept: std::sync::atomic::AtomicBool,
}
impl ProcessGroup {
    /// Asks the command's processes to end, as a terminal's Ctrl-C would, so a server
    /// can save its data and a test runner say which test hung; whether that could be
    /// asked. Windows has no such word for a whole job, and under Bubblewrap only
    /// Bubblewrap hears it, ending the rest at once.
    pub(super) fn interrupt(&self) -> bool {
        #[cfg(unix)]
        {
            interrupt(self.pid);
            true
        }
        #[cfg(not(unix))]
        false
    }

    /// Ends the command's processes, those that left its group with `setsid` included.
    pub(super) fn terminate(&self) {
        #[cfg(unix)]
        terminate(self.pid);
        #[cfg(target_os = "windows")]
        self.job.terminate();
        // Once the group is gone none is left to start another, so one sweep will do.
        #[cfg(target_os = "macos")]
        if !self.swept.swap(true, std::sync::atomic::Ordering::AcqRel) {
            super::marked::terminate(&self.directory);
        }
    }
}
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        self.terminate();
    }
}

/// How long a command asked to end is given before it is ended.
pub(super) const GRACE: std::time::Duration = std::time::Duration::from_secs(2);

#[cfg(unix)]
pub(super) fn interrupt(pid: u32) {
    if pid > 0 {
        // SAFETY: Children are spawned in their own process group. Negative pid targets that group.
        unsafe {
            libc::kill(-(pid as i32), libc::SIGTERM);
        }
    }
}

#[cfg(unix)]
pub(super) fn terminate(pid: u32) {
    if pid > 0 {
        // SAFETY: Children are spawned in their own process group. Negative pid targets that group.
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
    }
}
