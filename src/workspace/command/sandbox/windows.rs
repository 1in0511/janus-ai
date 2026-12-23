use super::{BUBBLEWRAP_OPTIONS, DISABLE_USERNS, Environment, Hidden};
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

/// Where a workspace command runs on Windows: in WSL2 behind Bubblewrap, or, when the
/// user chose it, directly in Windows PowerShell.
pub(crate) enum Runtime {
    Wsl(Wsl),
    Native(Native),
}

impl Runtime {
    pub(crate) fn new(workspace: &Workspace) -> Result<Self, String> {
        if workspace.network.native_commands() {
            Native::new(workspace).map(Self::Native)
        } else {
            Wsl::new(workspace).map(Self::Wsl)
        }
    }

    pub(crate) fn command(
        &self,
        source: &str,
        cwd: &Path,
        env: &Environment,
        interactive: bool,
    ) -> Result<tokio::process::Command, String> {
        match self {
            Self::Wsl(wsl) => wsl.command(source, cwd, env),
            Self::Native(native) => native.command(source, cwd, env, interactive),
        }
    }

    /// How the sandbox keeps `path` from a command, if it does.
    pub(crate) fn hides(&self, path: &str) -> Option<Hidden> {
        match self {
            // The tools of the distribution's user are not known from here.
            Self::Wsl(_) if path.contains("/.rustup/") || path.contains("/.cargo/bin") => None,
            Self::Wsl(_) => super::hides(path, [Path::new("/workspace")]),
            Self::Native(_) => None,
        }
    }
}

/// Runs a command as a Windows PowerShell 5.1 script, which every Windows 10 and 11
/// has, in the workspace folder with the user's own environment. There is no sandbox:
/// the command can reach whatever the user can, which is why each one asks first, and
/// keeping commands off the network is not possible here.
pub(crate) struct Native {
    directory: tempfile::TempDir,
    executable: PathBuf,
}

/// What PowerShell is started with, before it reads the command: output and input in
/// UTF-8, which Janus reads, rather than the console's code page (Python is asked for
/// UTF-8 too); no progress bars, which only slow a command nobody watches; no git
/// prompts for a password, which would wait on a console nobody sees.
///
/// The command is turned into a script block rather than run as a script file, so that
/// an error in it is reported in UTF-8 with its own line numbers, and `param` and
/// `using` work at its top. Passed as an encoded command, the launcher is no script
/// file either, so a policy that allows only signed scripts does not stop it; a process
/// that reads input starts it from a file instead.
const LAUNCHER: &str = concat!(
    "$janusUtf8 = New-Object System.Text.UTF8Encoding $false\r\n",
    "try { [Console]::OutputEncoding = $janusUtf8 } catch {}\r\n",
    "try { [Console]::InputEncoding = $janusUtf8 } catch {}\r\n",
    "$OutputEncoding = $janusUtf8\r\n",
    "$ProgressPreference = 'SilentlyContinue'\r\n",
    "$env:PYTHONUTF8 = '1'\r\n",
    "$env:GIT_TERMINAL_PROMPT = '0'\r\n",
    "try { $janusBlock = [ScriptBlock]::Create([IO.File]::ReadAllText('{script}', $janusUtf8)) }\r\n",
    "catch { [Console]::Error.WriteLine($_.Exception.GetBaseException().Message); exit 1 }\r\n",
    "try { & $janusBlock } catch { [Console]::Error.WriteLine(($_ | Out-String).Trim()); exit 1 }\r\n",
    "exit 0\r\n",
);
/// Put after a command, which ends with the exit code of its last statement: the last
/// program's own code, 1 for a failed cmdlet, and 0 when the only complaint is a program
/// writing to a redirected stderr (`2>&1`), which Windows PowerShell counts as a failure
/// even when the program succeeded.
const TRAILER: &str = concat!(
    "\r\n\r\n$janusSucceeded = $?\r\n",
    "$janusCode = Get-Variable LASTEXITCODE -Scope Global -ValueOnly -ErrorAction Ignore\r\n",
    "if (-not $janusSucceeded) {\r\n",
    "    if ($janusCode) { exit $janusCode }\r\n",
    "    if ($Error.Count -gt 0 -and \"$($Error[0].FullyQualifiedErrorId)\" -like 'NativeCommandError*') { exit 0 }\r\n",
    "    exit 1\r\n",
    "}\r\n",
    "exit 0\r\n",
);

impl Native {
    fn new(workspace: &Workspace) -> Result<Self, String> {
        // cmd.exe, which batch files and npm scripts run in, cannot start in a network
        // folder: it falls back to the Windows folder.
        if plain_path(&workspace.root)
            .to_str()
            .is_none_or(|path| path.starts_with(r"\\"))
        {
            return Err(t!(
                "不使用 WSL 时，工作区需要位于本机磁盘上，不能是网络文件夹",
                "Without WSL, the workspace must be on a local drive, not a network folder"
            )
            .into());
        }
        let system = std::env::var_os("SystemRoot").ok_or(t!(
            "无法定位 Windows 系统目录",
            "Could not locate the Windows system directory"
        ))?;
        let executable =
            PathBuf::from(system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        if !executable.is_file() {
            return Err(t!(
                "找不到 Windows PowerShell（powershell.exe）",
                "Windows PowerShell (powershell.exe) was not found"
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
        Ok(Self {
            directory,
            executable,
        })
    }

    /// The command as PowerShell starts it. One that reads input is started from a file:
    /// with an encoded command, Windows PowerShell takes piped input for itself and the
    /// command never sees it.
    fn command(
        &self,
        source: &str,
        cwd: &Path,
        env: &Environment,
        interactive: bool,
    ) -> Result<tokio::process::Command, String> {
        use base64::Engine;
        let script = plain_path(&self.directory.path().join("command.ps1"));
        fs::write(&script, format!("{source}{TRAILER}")).map_err(|_| {
            t!(
                "无法准备工作区命令",
                "Could not prepare the workspace command"
            )
        })?;
        let script = script.to_str().ok_or(t!(
            "临时目录的路径不是有效的 Unicode",
            "The temporary folder's path is not valid Unicode"
        ))?;
        let launcher = LAUNCHER.replace("{script}", &script.replace('\'', "''"));
        let mut command = tokio::process::Command::new(&self.executable);
        command.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            // For the scripts the command runs itself, such as npm's npm.ps1, which the
            // default policy on Windows would refuse.
            "-ExecutionPolicy",
            "Bypass",
        ]);
        if interactive {
            let file = plain_path(&self.directory.path().join("launcher.ps1"));
            // With its byte order mark, Windows PowerShell reads the file as UTF-8.
            fs::write(&file, format!("\u{feff}{launcher}")).map_err(|_| {
                t!(
                    "无法准备工作区命令",
                    "Could not prepare the workspace command"
                )
            })?;
            command.arg("-File").arg(file);
        } else {
            let utf16: Vec<u8> = launcher.encode_utf16().flat_map(u16::to_le_bytes).collect();
            command
                .arg("-EncodedCommand")
                .arg(base64::engine::general_purpose::STANDARD.encode(utf16));
        }
        command
            .current_dir(plain_path(cwd))
            .envs(env)
            .creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        Ok(command)
    }
}

/// `path` as Windows programs expect it: `C:\…` rather than the `\\?\C:\…` canonical
/// paths have, and `\\server\share\…` rather than `\\?\UNC\server\share\…`.
pub(crate) fn plain_path(path: &Path) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path.to_owned();
    };
    if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{share}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_owned()
    }
}

pub(crate) struct Wsl {
    _lease: Lease,
    directory: tempfile::TempDir,
    workspace: PathBuf,
    executable: PathBuf,
    kept: Option<[PathBuf; 2]>,
    offline: bool,
}

impl Wsl {
    fn new(workspace: &Workspace) -> Result<Self, String> {
        windows_path(&workspace.root)?;
        let system = std::env::var_os("SystemRoot").ok_or(t!(
            "无法定位 Windows 系统目录",
            "Could not locate the Windows system directory"
        ))?;
        let executable = PathBuf::from(system).join("System32/wsl.exe");
        if !executable.is_file() {
            return Err(t!(
                "Windows 终端需要 WSL2 和其中安装的 Bubblewrap（bwrap）：在管理员 PowerShell 中运行 wsl --install，重启后在 WSL 终端里运行 sudo apt install bubblewrap。也可以在“设置 → 工作区与工具”中改为不使用 WSL、直接在 PowerShell 中运行命令（没有沙箱，每条命令都会先询问）",
                "On Windows, commands need WSL2 with Bubblewrap (bwrap) installed in it: run wsl --install in an administrator PowerShell, restart, then run sudo apt install bubblewrap in the WSL terminal. Or, under Settings → Workspace and tools, run commands in PowerShell without WSL (no sandbox; each command asks first)"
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

    fn command(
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
        runner.push_str(include_str!("wsl_proxy.sh"));
        for (key, value) in env {
            let key = key.to_str().ok_or(t!(
                "环境变量名不是 UTF-8",
                "An environment variable name is not UTF-8"
            ))?;
            let value = value.to_str().ok_or(t!(
                "环境变量值不是 UTF-8",
                "An environment variable value is not UTF-8"
            ))?;
            let proxy = key.to_ascii_lowercase().ends_with("_proxy")
                && !key.eq_ignore_ascii_case("no_proxy");
            runner.push_str(&if proxy {
                format!(
                    "set -- \"$@\" --setenv {} \"$(proxy_for_wsl {})\"\n",
                    quote(key),
                    quote(value)
                )
            } else {
                format!("set -- \"$@\" --setenv {} {}\n", quote(key), quote(value))
            });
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
            "Commands in WSL2 need the workspace on a local Windows drive"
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
