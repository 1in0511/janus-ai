use super::{BUBBLEWRAP_OPTIONS, DISABLE_USERNS, Environment, Hidden, SYSTEM, shell};
use crate::workspace::Workspace;
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    sync::OnceLock,
};

const USER_TOOLS: &[&str] = &[
    ".rustup",
    ".cargo/bin",
    ".cargo/registry",
    ".cargo/git",
    ".nvm/versions",
    ".pyenv/versions",
    ".volta/tools/image",
    ".local/share/mise/installs",
    ".local/share/uv",
    ".local/share/pipx",
    ".local/pipx",
];

pub struct Runtime {
    directory: tempfile::TempDir,
    workspace: PathBuf,
    offline: bool,
    executable: PathBuf,
    disable_userns: bool,
    kept: Option<[PathBuf; 2]>,
    home: Option<PathBuf>,
    tools: super::user::Tools,
    certificates: bool,
}

/// Whether the installed Bubblewrap takes `--disable-userns`, kept once it has been seen
/// to start a sandbox. A failure is not kept, so a fix takes effect without a restart.
fn usable(executable: &Path) -> Result<bool, String> {
    static DISABLE_USERNS_SUPPORTED: OnceLock<bool> = OnceLock::new();
    if let Some(supported) = DISABLE_USERNS_SUPPORTED.get() {
        return Ok(*supported);
    }
    let supported = std::process::Command::new(executable)
        .arg("--help")
        .env_clear()
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|help| String::from_utf8_lossy(&help.stdout).contains(DISABLE_USERNS));
    let mut probe = std::process::Command::new(executable);
    probe.env_clear().arg("--unshare-user");
    if supported {
        probe.arg(DISABLE_USERNS);
    }
    let output = probe
        .args(["--ro-bind", "/", "/", "--", "/bin/sh", "-c", ":"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| {
            tf!(
                "无法启动 Bubblewrap：{error}",
                "Could not start Bubblewrap: {error}"
            )
        })?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        return Err(tf!(
            "Bubblewrap 无法创建命令沙箱：{}。Ubuntu 23.10 起系统默认限制非特权用户命名空间，\
             需要为 /usr/bin/bwrap 添加 AppArmor 配置，步骤见 README 的“工作区命令”一节",
            "Bubblewrap could not create the command sandbox: {}. Since Ubuntu 23.10 unprivileged \
             user namespaces are restricted by default; add an AppArmor profile for /usr/bin/bwrap, \
             see the \"Workspace commands\" section of the README",
            detail.trim()
        ));
    }
    Ok(*DISABLE_USERNS_SUPPORTED.get_or_init(|| supported))
}

impl Runtime {
    pub fn new(workspace: &Workspace) -> Result<Self, String> {
        let executable = ["/usr/bin/bwrap", "/bin/bwrap"]
            .into_iter()
            .map(PathBuf::from)
            .find(|path| path.is_file())
            .ok_or(t!(
                "Linux 工作区命令需要安装 Bubblewrap（bwrap），即 bubblewrap 软件包：sudo apt install bubblewrap（Debian、Ubuntu），sudo dnf install bubblewrap（Fedora），sudo pacman -S bubblewrap（Arch）",
                "Linux workspace commands need Bubblewrap (bwrap), the bubblewrap package: sudo apt install bubblewrap (Debian, Ubuntu), sudo dnf install bubblewrap (Fedora) or sudo pacman -S bubblewrap (Arch)"
            ))?;
        let disable_userns = usable(&executable)?;
        let directory = tempfile::Builder::new()
            .prefix("janus-command-")
            .tempdir()
            .map_err(|_| {
                t!(
                    "无法创建私有命令目录",
                    "Could not create the private command directory"
                )
            })?;
        for child in ["guest", "guest/home", "guest/tmp", "guest/cache"] {
            fs::create_dir(directory.path().join(child)).map_err(|_| {
                t!(
                    "无法初始化命令环境",
                    "Could not set up the command environment"
                )
            })?;
        }
        let kept = super::kept_directories(workspace)?;
        // As it is on disk, which paths are compared with (`/home` may lead to `/var/home`).
        let home = janus::paths::home_directory().map(|home| home.canonicalize().unwrap_or(home));
        let guest = directory.path().join("guest");
        let mut covered: Vec<PathBuf> = SYSTEM.iter().map(PathBuf::from).collect();
        if let Some(home) = &home {
            covered.extend(USER_TOOLS.iter().filter_map(|tool| {
                home.join(tool)
                    .canonicalize()
                    .ok()
                    .filter(|path| path.starts_with(home))
            }));
        }
        let mut writable = vec![workspace.root.clone(), directory.path().to_path_buf()];
        writable.extend(kept.iter().flatten().cloned());
        let mut tools = super::user::tools(
            home.as_deref(),
            &crate::platform::login::path_entries(),
            &covered,
            &writable,
        );
        let private_home = match &kept {
            Some([home, _]) => home.clone(),
            None => guest.join("home"),
        };
        super::user::furnish(&private_home, home.as_deref());
        super::user::furnish_cargo(&private_home, home.as_deref());
        tools.variables.extend(super::user::mirrors(
            &super::user::login_variable,
            home.as_deref(),
        ));
        let certificates = super::user::certificates(&workspace.network, &guest).is_some();
        // The user by name, as `whoami`, Python's `getpass`, Node's `os.userInfo()`, ssh
        // and git look them up; the real files would show every account on the machine.
        let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
        let name = user_name();
        let accounts = [
            (
                "passwd",
                format!("{name}:x:{uid}:{gid}::/janus-tmp/home:{}\n", shell()),
            ),
            ("group", format!("{name}:x:{gid}:\n")),
        ];
        for (file, text) in accounts {
            fs::write(directory.path().join(file), text).map_err(|_| {
                t!(
                    "无法初始化命令环境",
                    "Could not set up the command environment"
                )
            })?;
        }
        Ok(Self {
            directory,
            workspace: workspace.root.clone(),
            offline: workspace.network.offline_commands,
            executable,
            disable_userns,
            kept,
            home,
            tools,
            certificates,
        })
    }

    pub fn directory(&self) -> &Path {
        self.directory.path()
    }

    pub fn command(
        &self,
        source: &str,
        cwd: &Path,
        env: &Environment,
    ) -> Result<tokio::process::Command, String> {
        let mut command = tokio::process::Command::new(&self.executable);
        command
            .env_clear()
            .current_dir("/")
            .args(BUBBLEWRAP_OPTIONS.split_ascii_whitespace());
        if self.disable_userns {
            command.arg(DISABLE_USERNS);
        }
        if self.offline {
            // A network namespace of its own, holding only loopback.
            command.arg("--unshare-net");
        }
        let guest = Path::new("/janus-tmp");
        if !cwd.starts_with(&self.workspace) {
            return Err(t!(
                "命令目录不在工作区内",
                "The command directory is outside the workspace"
            )
            .into());
        }
        // What the command installs comes first, then the user's own tools.
        let mut path = vec![guest.join("home/.cargo/bin"), guest.join("home/.local/bin")];
        path.extend(self.tools.path.iter().cloned());
        let mut variables: Environment = [
            ("HOME", guest.join("home")),
            ("TMPDIR", guest.join("tmp")),
            ("XDG_CACHE_HOME", guest.join("cache")),
            ("CARGO_HOME", guest.join("home/.cargo")),
        ]
        .into_iter()
        .map(|(key, value)| (key.into(), value.into_os_string()))
        .collect();
        for system in SYSTEM {
            let system = Path::new(system);
            if system.exists() {
                command.arg("--ro-bind").arg(system).arg(system);
            }
        }
        // A JDK's `jvm.cfg` and `conf` link into /etc/java-21-openjdk and the like.
        for entry in fs::read_dir("/etc").into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with("java") && entry.path().is_dir() {
                command.arg("--ro-bind").arg(entry.path()).arg(entry.path());
            }
        }
        for file in ["passwd", "group"] {
            command
                .arg("--ro-bind")
                .arg(self.directory().join(file))
                .arg(Path::new("/etc").join(file));
        }
        // Allow a short list of user toolchain directories, never the user's home.
        if let Some(home) = &self.home {
            for tool in USER_TOOLS {
                let directory = home.join(tool);
                if directory.is_dir()
                    && directory
                        .canonicalize()
                        .is_ok_and(|path| path.starts_with(home))
                {
                    command.arg("--ro-bind").arg(&directory).arg(&directory);
                }
            }
            if home.join(".rustup").is_dir() {
                variables.insert("RUSTUP_HOME".into(), home.join(".rustup").into_os_string());
            }
        }
        for directory in &self.tools.read {
            command.arg("--ro-bind").arg(directory).arg(directory);
        }
        variables.extend(self.tools.variables.iter().cloned());
        if self.certificates {
            variables.extend(super::user::certificate_variables(
                &guest.join("certificates.pem"),
            ));
        }
        let path = std::env::join_paths(path).map_err(|_| {
            t!(
                "无法初始化工作区 PATH",
                "Could not set up the workspace PATH"
            )
        })?;
        variables.insert("PATH".into(), path);
        let name = user_name();
        variables.insert("USER".into(), name.clone().into());
        variables.insert("LOGNAME".into(), name.into());
        variables.extend(
            [
                ("LANG", "C.UTF-8"),
                ("TERM", "dumb"),
                ("PYTHONUNBUFFERED", "1"),
                ("GIT_TERMINAL_PROMPT", "0"),
            ]
            .map(|(key, value)| (OsString::from(key), OsString::from(value))),
        );
        variables.extend(env.clone());
        for (key, value) in variables {
            command.arg("--setenv").arg(key).arg(value);
        }
        // The root is otherwise empty, including /home, /run and /mnt. The workspace is
        // where it is on disk, so a virtual environment's scripts, which name their
        // interpreter by its full path, and build caches work both here and outside.
        command
            .arg("--bind")
            .arg(self.directory().join("guest"))
            .arg(guest)
            .arg("--bind")
            .arg(&self.workspace)
            .arg(&self.workspace);
        if let Some([home, cache]) = &self.kept {
            command
                .arg("--bind")
                .arg(home)
                .arg(guest.join("home"))
                .arg("--bind")
                .arg(cache)
                .arg(guest.join("cache"));
        }
        // Git metadata stays read-only; `.git` itself becomes a mount point, which cannot
        // be renamed away and replaced.
        for (mount, path) in super::git_mounts(&self.workspace) {
            command
                .arg(mount)
                .arg(self.workspace.join(&path))
                .arg(self.workspace.join(path));
        }
        command
            .arg("--chdir")
            .arg(cwd)
            .args(["--", shell(), "-c", source]);
        Ok(command)
    }

    /// How the sandbox keeps `path` from a command, if it does.
    pub fn hides(&self, path: &str) -> Option<Hidden> {
        let home = self.home.iter();
        let tools = home.flat_map(|home| USER_TOOLS.iter().map(|tool| home.join(tool)));
        let shown: Vec<PathBuf> = tools
            .chain(self.tools.read.iter().cloned())
            .chain([self.workspace.clone()])
            .collect();
        super::hides(path, shown.iter().map(PathBuf::as_path))
    }
}

/// The user's name for commands: the one Janus runs as, or `user` where it is not known
/// or would not fit in a passwd line.
fn user_name() -> String {
    ["USER", "LOGNAME"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|name| {
            !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        })
        .unwrap_or_else(|| "user".into())
}
