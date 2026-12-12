use super::{BUBBLEWRAP_OPTIONS, DISABLE_USERNS, Environment};
use crate::workspace::Workspace;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    },
};

pub(crate) struct Runtime {
    _lease: Lease,
    directory: tempfile::TempDir,
    workspace: PathBuf,
    executable: PathBuf,
    kept: Option<[PathBuf; 2]>,
    offline: bool,
}

impl Runtime {
    pub(crate) fn new(workspace: &Workspace) -> Result<Self, String> {
        windows_path(&workspace.root)?;
        let system = std::env::var_os("SystemRoot").ok_or(t!(
            "无法定位 Windows 系统目录",
            "Could not locate the Windows system directory"
        ))?;
        let executable = PathBuf::from(system).join("System32/wsl.exe");
        if !executable.is_file() {
            return Err(t!(
                "Windows 终端需要 WSL2 和其中安装的 Bubblewrap（bwrap）：在管理员 PowerShell 中运行 wsl --install，重启后在 WSL 终端里运行 sudo apt install bubblewrap",
                "The Windows terminal needs WSL2 with Bubblewrap (bwrap) installed in it: run wsl --install in an administrator PowerShell, restart, then run sudo apt install bubblewrap in the WSL terminal"
            )
            .into());
        }
        let directory = tempfile::Builder::new()
            .prefix("janus-command-")
            .tempdir()
            .map_err(|_| {
                t!(
                    "无法创建私有命令目录",
                    "Could not create the private command directory"
                )
            })?;
        if directory
            .path()
            .canonicalize()
            .is_ok_and(|path| path.starts_with(&workspace.root))
        {
            return Err(t!(
                "请选择不包含 Windows 临时目录的工作区",
                "Choose a workspace that does not contain the Windows temporary directory"
            )
            .into());
        }
        for child in ["guest", "guest/home", "guest/tmp", "guest/cache"] {
            fs::create_dir(directory.path().join(child)).map_err(|_| {
                t!(
                    "无法初始化命令环境",
                    "Could not set up the command environment"
                )
            })?;
        }
        let kept = super::kept_directories(workspace)?;
        if let Some(kept) = &kept {
            for path in kept {
                windows_path(path)?;
            }
        }
        let lease = Lease::new(directory.path().join("lease"))?;
        Ok(Self {
            _lease: lease,
            directory,
            workspace: workspace.root.clone(),
            executable,
            kept,
            offline: workspace.network.offline_commands,
        })
    }

    pub(crate) fn command(
        &self,
        source: &str,
        cwd: &Path,
        env: &Environment,
    ) -> Result<tokio::process::Command, String> {
        let directory = self.directory.path();
        let relative = cwd.strip_prefix(&self.workspace).map_err(|_| {
            t!(
                "命令目录不在工作区内",
                "The command directory is outside the workspace"
            )
        })?;
        let guest_cwd = format!(
            "/workspace/{}",
            relative
                .to_str()
                .ok_or(t!(
                    "工作区路径无法转换为 UTF-8",
                    "The workspace path cannot be converted to UTF-8"
                ))?
                .replace('\\', "/")
        );
        let workspace = windows_path(&self.workspace)?;
        // Git metadata, as lines of a Bubblewrap mount and a workspace path; wsl.sh adds
        // the mounts right after the workspace's own.
        let guards = super::git_mounts(&self.workspace)
            .into_iter()
            .map(|(mount, path)| -> Result<String, String> {
                let path = path.to_str().ok_or(t!(
                    "工作区的 git 路径无法转换为 UTF-8",
                    "The workspace's git path cannot be converted to UTF-8"
                ))?;
                Ok(format!("{mount} {}", path.replace('\\', "/")))
            })
            .collect::<Result<Vec<_>, _>>()?;
        // All user arguments are shell-quoted in the wrapper. The requested
        // command is stored separately and is only read inside Bubblewrap.
        let [home, cache] = match &self.kept {
            Some([home, cache]) => [windows_path(home)?, windows_path(cache)?],
            None => ["", ""],
        };
        let mut runner = format!(
            "workspace_windows={}\nworkdir={}\nguards={}\nhome_windows={}\ncache_windows={}\n",
            quote(workspace),
            quote(&guest_cwd),
            quote(&guards.join("\n")),
            quote(home),
            quote(cache)
        );
        runner.push_str(&format!(
            "set -- {BUBBLEWRAP_OPTIONS}{}\ndisable_userns={DISABLE_USERNS}\n",
            if self.offline { " --unshare-net" } else { "" }
        ));
        for (key, value) in env {
            let key = key.to_str().ok_or(t!(
                "环境变量名不是 UTF-8",
                "An environment variable name is not UTF-8"
            ))?;
            let value = value.to_str().ok_or(t!(
                "环境变量值不是 UTF-8",
                "An environment variable value is not UTF-8"
            ))?;
            runner.push_str(&format!(
                "set -- \"$@\" --setenv {} {}\n",
                quote(key),
                quote(value)
            ));
        }
        runner.push_str(include_str!("wsl.sh"));
        fs::write(directory.join("runner.sh"), runner)
            .map_err(|_| t!("无法准备 WSL2 沙箱", "Could not prepare the WSL2 sandbox"))?;
        fs::write(directory.join("command.sh"), source).map_err(|_| {
            t!(
                "无法准备工作区命令",
                "Could not prepare the workspace command"
            )
        })?;

        let directory = directory.canonicalize().map_err(|_| {
            t!(
                "无法解析私有命令目录",
                "Could not resolve the private command directory"
            )
        })?;
        let mut command = tokio::process::Command::new(&self.executable);
        command
            .env_remove("WSLENV")
            .env("WSL_UTF8", "1")
            .creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        if let Some(distro) = std::env::var_os("JANUS_WSL_DISTRO").filter(|d| !d.is_empty()) {
            command.arg("--distribution").arg(distro);
        }
        command.args([
            "--cd",
            windows_path(&directory)?,
            "--exec",
            "/bin/sh",
            "./runner.sh",
        ]);
        Ok(command)
    }
}

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn windows_path(path: &Path) -> Result<&str, String> {
    let path = path.to_str().ok_or(t!(
        "WSL2 需要有效的 Unicode 路径",
        "WSL2 needs a valid Unicode path"
    ))?;
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let bytes = path.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\' {
        Ok(path)
    } else {
        Err(t!(
            "WSL2 终端需要位于本地 Windows 盘符下的工作区",
            "The WSL2 terminal needs a workspace on a local Windows drive"
        )
        .into())
    }
}

// WSL processes can outlive their Windows forwarding client. The WSL
// supervisor checks this lease even after a hard termination of Janus.
struct Lease {
    stop: Option<mpsc::Sender<()>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Lease {
    fn new(path: PathBuf) -> Result<Self, String> {
        fs::write(&path, b"0").map_err(|_| {
            t!(
                "无法初始化 WSL2 进程租约",
                "Could not set up the WSL2 process lease"
            )
        })?;
        let (stop, stopped) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("janus-wsl-lease".into())
            .spawn(move || {
                let mut heartbeat = 0u64;
                while let Err(mpsc::RecvTimeoutError::Timeout) =
                    stopped.recv_timeout(Duration::from_secs(1))
                {
                    heartbeat = heartbeat.wrapping_add(1);
                    if fs::write(&path, heartbeat.to_string()).is_err() {
                        break;
                    }
                }
                let _ = fs::remove_file(path);
            })
            .map_err(|_| {
                t!(
                    "无法启动 WSL2 进程租约",
                    "Could not start the WSL2 process lease"
                )
            })?;
        Ok(Self {
            stop: Some(stop),
            worker: Some(worker),
        })
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub(crate) struct Job(std::os::windows::io::OwnedHandle);

impl Job {
    pub(crate) fn new() -> Result<Self, String> {
        use std::os::windows::io::FromRawHandle;
        // SAFETY: A null security descriptor and name request a private job.
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() {
            return Err(tf!(
                "无法创建 Windows 进程监控：{}",
                "Could not create the Windows process monitor: {}",
                std::io::Error::last_os_error()
            ));
        }
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: The buffer is the documented structure for this information class.
        let ok = unsafe {
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of_val(&info) as u32,
            )
        };
        if ok == 0 {
            let error = std::io::Error::last_os_error();
            // SAFETY: The job handle was created above and has not been transferred.
            unsafe {
                CloseHandle(handle);
            }
            return Err(tf!(
                "无法配置 Windows 进程监控：{error}",
                "Could not configure the Windows process monitor: {error}"
            ));
        }
        // SAFETY: Ownership of the live handle transfers exactly once.
        Ok(Self(unsafe {
            std::os::windows::io::OwnedHandle::from_raw_handle(handle)
        }))
    }

    pub(crate) fn attach(&self, child: &tokio::process::Child) -> Result<(), String> {
        use std::os::windows::io::AsRawHandle;
        let process = child
            .raw_handle()
            .ok_or(t!("WSL2 进程已退出", "The WSL2 process has exited"))?;
        // SAFETY: Both handles remain live for the duration of the call.
        if unsafe { AssignProcessToJobObject(self.0.as_raw_handle(), process as HANDLE) } == 0 {
            return Err(tf!(
                "无法监控 WSL2 进程：{}",
                "Could not monitor the WSL2 process: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    pub(crate) fn terminate(&self) {
        use std::os::windows::io::AsRawHandle;
        // SAFETY: The job handle is exclusively owned by this struct.
        unsafe {
            TerminateJobObject(self.0.as_raw_handle(), 1);
        }
    }
}
