use super::{BUBBLEWRAP_OPTIONS, Environment};
use crate::workspace::Workspace;
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

const SYSTEM: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/lib",
    "/lib64",
    "/etc/alternatives",
    "/etc/ld.so.cache",
    "/etc/resolv.conf",
    "/etc/hosts",
    "/etc/nsswitch.conf",
    "/etc/ssl/certs",
    "/etc/pki",
    "/etc/os-release",
    "/etc/localtime",
];
const USER_TOOLS: &[&str] = &[
    ".rustup",
    ".cargo/bin",
    ".cargo/registry",
    ".cargo/git",
    ".nvm/versions",
    ".pyenv/versions",
    ".volta/tools/image",
    ".local/share/mise/installs",
];

pub struct Runtime {
    directory: tempfile::TempDir,
    workspace: PathBuf,
    executable: PathBuf,
    home: Option<PathBuf>,
}

impl Runtime {
    pub fn new(workspace: &Workspace) -> Result<Self, String> {
        let executable = ["/usr/bin/bwrap", "/bin/bwrap"]
            .into_iter()
            .map(PathBuf::from)
            .find(|path| path.is_file())
            .ok_or("Linux 工作区命令需要安装 Bubblewrap（bwrap）")?;
        let directory = tempfile::Builder::new()
            .prefix("janus-command-")
            .tempdir()
            .map_err(|_| "无法创建私有命令目录")?;
        for child in ["guest", "guest/home", "guest/tmp", "guest/cache"] {
            fs::create_dir(directory.path().join(child)).map_err(|_| "无法初始化命令环境")?;
        }
        Ok(Self {
            directory,
            workspace: workspace.root.clone(),
            executable,
            home: janus::paths::home_directory(),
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
        let guest = Path::new("/janus-tmp");
        let guest_cwd = Path::new("/workspace").join(
            cwd.strip_prefix(&self.workspace)
                .map_err(|_| "命令目录不在工作区内")?,
        );
        let mut path = vec![
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/bin"),
        ];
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
            path.insert(0, home.join(".cargo/bin"));
        }
        let path = std::env::join_paths(path).map_err(|_| "无法初始化工作区 PATH")?;
        variables.insert("PATH".into(), path);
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
        // The root is otherwise empty, including /home, /run and /mnt.
        command
            .arg("--bind")
            .arg(self.directory().join("guest"))
            .arg(guest)
            .arg("--bind")
            .arg(&self.workspace)
            .arg("/workspace");
        // Git metadata stays read-only; `.git` itself becomes a mount point, which cannot
        // be renamed away and replaced.
        for (mount, path) in super::git_mounts(&self.workspace) {
            command
                .arg(mount)
                .arg(self.workspace.join(&path))
                .arg(Path::new("/workspace").join(path));
        }
        command
            .arg("--chdir")
            .arg(guest_cwd)
            .args(["--", "/bin/sh", "-c", source]);
        Ok(command)
    }
}
