use super::{Environment, Hidden, shell};
use crate::workspace::Workspace;
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

/// The system services a command may not look up.
const SHUT_SERVICES: [&str; 3] = [
    "com.apple.pasteboard.1",
    "com.apple.coreservices.appleevents",
    "com.apple.coreservices.launchservicesd",
];

pub struct Runtime {
    directory: PathBuf,
    home: PathBuf,
    cache: PathBuf,
    profile: String,
    path: OsString,
    rustup: Option<PathBuf>,
    developer: Option<PathBuf>,
    variables: Vec<(OsString, OsString)>,
}
impl Runtime {
    pub fn new(workspace: &Workspace) -> Result<Self, String> {
        if !Path::new("/usr/bin/sandbox-exec").is_file() {
            return Err(t!(
                "系统缺少 sandbox-exec，未启动未隔离的命令",
                "sandbox-exec is missing, so the command was not run unsandboxed"
            )
            .into());
        }
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            "janus-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let create = |base: &Path| {
            use std::os::unix::fs::DirBuilderExt;
            let directory = base.join(&name);
            // Made new and private, so nothing another user put there first is used.
            fs::DirBuilder::new()
                .mode(0o700)
                .create(&directory)
                .map(|()| directory)
        };
        // A short TMPDIR keeps Unix socket paths, as Python's multiprocessing makes them,
        // under macOS's 104-byte limit; the per-user temporary folder alone takes 50.
        let directory = match create(Path::new("/private/tmp")) {
            Ok(directory) => directory,
            Err(_) => {
                let base = std::env::temp_dir()
                    .canonicalize()
                    .map_err(|_| t!("临时目录不可用", "The temporary directory is unavailable"))?;
                create(&base).map_err(|_| {
                    t!(
                        "无法创建私有命令目录",
                        "Could not create the private command directory"
                    )
                })?
            }
        };
        let kept = super::kept_directories(workspace)?;
        let [home, cache] = kept
            .clone()
            .unwrap_or_else(|| [directory.join("home"), directory.join("cache")]);
        let mut runtime = Self {
            directory,
            home,
            cache,
            profile: String::new(),
            path: OsString::new(),
            rustup: None,
            developer: None,
            variables: Vec::new(),
        };
        for child in ["home", "tmp", "cache"] {
            fs::create_dir(runtime.directory.join(child)).map_err(|_| {
                t!(
                    "无法初始化命令环境",
                    "Could not set up the command environment"
                )
            })?;
        }
        let mut read = vec![
            PathBuf::from("/usr"),
            PathBuf::from("/bin"),
            PathBuf::from("/sbin"),
            PathBuf::from("/System"),
            PathBuf::from("/Library/Developer"),
            PathBuf::from("/Library/Apple"),
            PathBuf::from("/Library/Frameworks"),
            PathBuf::from("/Applications/Xcode.app/Contents/Developer"),
            PathBuf::from("/private/etc"),
            PathBuf::from("/private/var/db/dyld"),
            // `/etc/localtime` links here; without it commands run in UTC.
            PathBuf::from("/private/var/db/timezone"),
            PathBuf::from("/private/var/db/xcode_select_link"),
            PathBuf::from("/opt/homebrew"),
            PathBuf::from("/Library/Java"),
            PathBuf::from("/Library/TeX"),
        ];
        if let Some(active) = active_developer_directory() {
            // xcrun invokes tools that load frameworks next to Contents/Developer.
            read.push(developer_read_root(&active).to_owned());
            runtime.developer = Some(active);
        }
        let user = janus::paths::home_directory();
        if let Some(home) = &user {
            for part in [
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
                "Library/Python",
            ] {
                if let Ok(path) = home.join(part).canonicalize() {
                    read.push(path);
                }
            }
            runtime.rustup = home.join(".rustup").canonicalize().ok();
        }
        // What the command installs comes first, then the user's own tools.
        let tools = super::user::tools(
            user.as_deref(),
            &crate::platform::login::path_entries(),
            &read,
            &[
                workspace.root.clone(),
                runtime.directory.clone(),
                runtime.home.clone(),
                runtime.cache.clone(),
            ],
        );
        let mut paths = vec![
            runtime.home.join(".cargo/bin"),
            runtime.home.join(".local/bin"),
        ];
        paths.extend(tools.path);
        runtime.path = std::env::join_paths(paths)
            .map_err(|_| t!("PATH 包含无效路径", "PATH contains an invalid path"))?;
        read.extend(tools.read);
        runtime.variables = tools.variables;
        super::user::furnish(&runtime.home, user.as_deref());
        super::user::furnish_cargo(&runtime.home, user.as_deref());
        runtime.variables.extend(super::user::mirrors(
            &super::user::login_variable,
            user.as_deref(),
        ));
        if let Some(file) = super::user::certificates(&workspace.network, &runtime.directory) {
            runtime
                .variables
                .extend(super::user::certificate_variables(&file));
        }
        let mut write = vec![workspace.root.clone(), runtime.directory.clone()];
        write.extend(kept.into_iter().flatten());
        read.extend(write.iter().cloned());
        let subpaths = |paths: &[PathBuf]| {
            paths
                .iter()
                .map(|p| format!("(subpath {})", quote(p)))
                .collect::<Vec<_>>()
                .join(" ")
        };
        // Commands stop their own children (test timeouts, worker pools) and share
        // semaphores and memory with them; signals reach nothing outside this sandbox.
        runtime.profile = format!(
            "(version 1) (deny default) (allow process*) (allow signal (target same-sandbox)) (allow ipc-posix-sem) (allow ipc-posix-shm) (allow sysctl-read) (allow mach-lookup) (allow file-read-metadata) (allow file-read* (literal \"/\") (literal \"/dev/null\") (literal \"/dev/zero\") (literal \"/dev/random\") (literal \"/dev/urandom\") (subpath \"/dev/fd\") {}) (allow file-read* file-write* {}) (allow file-write* (literal \"/dev/null\") (literal \"/dev/dtracehelper\"))",
            subpaths(&read),
            subpaths(&write)
        );
        #[cfg(target_arch = "aarch64")]
        allow_metal(&mut runtime.profile);
        // A root the command may write in stays where it is: removed and made a link in
        // its place, the next command's sandbox would follow it anywhere.
        runtime.profile.push_str(&format!(
            " (deny file-write-unlink {})",
            write
                .iter()
                .map(|p| format!("(literal {})", quote(p)))
                .collect::<Vec<_>>()
                .join(" ")
        ));
        if runtime.developer.is_some() {
            runtime.profile.push_str(
                " (allow file-read* (literal \"/Library/Preferences/com.apple.dt.Xcode.plist\"))",
            );
        }
        runtime
            .profile
            .push_str(" (allow network-bind network-inbound (local ip \"localhost:*\"))");
        // Unix sockets the command makes itself, as test servers, language servers and
        // Python's multiprocessing do, and those of a database running here.
        runtime.profile.push_str(&format!(
            " (allow network-bind network-outbound {}) (allow network-outbound (regex #\"^/private/tmp/(\\.s\\.PGSQL\\.[0-9]+|mysqlx?\\.sock)$\"))",
            subpaths(&[workspace.root.clone(), runtime.directory.clone()])
        ));
        if workspace.network.offline_commands {
            // Servers the command starts itself stay reachable; nothing else is. A proxy
            // running here is reachable too: Seatbelt does not reliably deny single
            // ports after allowing them all.
            runtime
                .profile
                .push_str(" (allow network-outbound (remote ip \"localhost:*\"))");
        } else {
            runtime
                .profile
                .push_str(" (allow network-outbound (remote tcp) (remote udp))");
            // macOS resolves hostnames through this Unix socket, not outbound UDP alone.
            runtime
                .profile
                .push_str(" (allow network-outbound (literal \"/private/var/run/mDNSResponder\"))");
        }
        // Services that reach past the sandbox, as `(allow mach-lookup)` would let any
        // command: the clipboard, and other apps, by Apple events or by LaunchServices,
        // which `open` uses to start a program or script outside the sandbox. (The
        // login keychain is out of reach already: it is not on the sandbox home's list.)
        runtime.profile.push_str(&format!(
            " (deny mach-lookup {})",
            SHUT_SERVICES
                .iter()
                .map(|name| format!("(global-name \"{name}\")"))
                .collect::<Vec<_>>()
                .join(" ")
        ));
        // Homebrew's services keep their data under `var`: databases, Redis dumps, logs.
        // Its own records there stay readable for `brew`.
        for prefix in ["/opt/homebrew", "/usr/local"] {
            let data = Path::new(prefix).join("var");
            if !workspace.root.starts_with(&data) {
                runtime.profile.push_str(&format!(
                    " (deny file-read-data (subpath {})) (allow file-read-data (subpath {}))",
                    quote(&data),
                    quote(&data.join("homebrew"))
                ));
            }
        }
        // Git metadata stays read-only. A later rule wins and the rules name paths, not
        // files, so a `.git` renamed away and written anew is denied all the same.
        let guards: Vec<_> = super::git_guards(&workspace.root)
            .into_iter()
            .map(|(guard, path)| {
                let path = quote(&workspace.root.join(path));
                match guard {
                    super::Guard::Tree => format!("(subpath {path})"),
                    super::Guard::Pinned | super::Guard::File => format!("(literal {path})"),
                }
            })
            .collect();
        if !guards.is_empty() {
            runtime
                .profile
                .push_str(&format!(" (deny file-write* {})", guards.join(" ")));
        }
        Ok(runtime)
    }
    pub fn directory(&self) -> &Path {
        &self.directory
    }
    pub fn command(
        &self,
        source: &str,
        cwd: &Path,
        env: &Environment,
    ) -> Result<tokio::process::Command, String> {
        let mut command = tokio::process::Command::new("/usr/bin/sandbox-exec");
        command
            .args(["-p", &self.profile, shell(), "-c", source])
            .current_dir(cwd)
            .env_clear()
            .envs(self.environment())
            .envs(env);
        Ok(command)
    }

    /// How the sandbox keeps `path` from a command, if it does. What is outside of what
    /// commands may read is refused here, not missing.
    pub fn hides(&self, path: &str) -> Option<Hidden> {
        let within = |folder: &Path| Path::new(path).starts_with(folder);
        if within(&self.home) {
            Some(Hidden::Home)
        } else if within(&self.directory.join("tmp")) {
            Some(Hidden::Temporary)
        } else {
            super::hides_written(path)
        }
    }

    fn environment(&self) -> Vec<(OsString, OsString)> {
        let mut vars = vec![
            ("PATH".into(), self.path.clone()),
            ("HOME".into(), self.home.clone().into_os_string()),
            ("TMPDIR".into(), self.directory.join("tmp").into_os_string()),
            ("XDG_CACHE_HOME".into(), self.cache.clone().into_os_string()),
            ("LANG".into(), "en_US.UTF-8".into()),
            ("LC_ALL".into(), "en_US.UTF-8".into()),
            ("TERM".into(), "dumb".into()),
            ("PYTHONUNBUFFERED".into(), "1".into()),
            ("GIT_TERMINAL_PROMPT".into(), "0".into()),
            (
                "CARGO_HOME".into(),
                self.home.join(".cargo").into_os_string(),
            ),
            // Clang's own default is in a per-user cache commands cannot write, so
            // Swift and Objective-C with modules would not build.
            (
                "CLANG_MODULE_CACHE_PATH".into(),
                self.cache.join("clang/ModuleCache").into_os_string(),
            ),
        ];
        if let Some(rustup) = &self.rustup {
            vars.push(("RUSTUP_HOME".into(), rustup.clone().into_os_string()));
        }
        vars.extend(self.variables.iter().cloned());
        if let Some(developer) = &self.developer {
            vars.push(("DEVELOPER_DIR".into(), developer.clone().into_os_string()));
            vars.push((
                "xcrun_db".into(),
                self.cache.join("xcrun_db").into_os_string(),
            ));
        }
        vars
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

/// Metal needs the user client of the GPU even to enumerate the device: that of Apple's
/// chips, or the one a virtual Mac has in its place. MPSGraph also creates an empty
/// directory per process under Darwin's user temp directory, ignoring TMPDIR. Only allow
/// mkdir there, never file access or removal.
#[cfg(target_arch = "aarch64")]
fn allow_metal(profile: &mut String) {
    profile.push_str(
        r#" (allow iokit-open (iokit-user-client-class "AGXDeviceUserClient" "AppleParavirtDeviceUserClient"))"#,
    );
    let mut buf = [0u8; libc::PATH_MAX as usize];
    // SAFETY: confstr writes at most buf.len() bytes including the terminating NUL.
    let len = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_TEMP_DIR,
            buf.as_mut_ptr().cast(),
            buf.len(),
        )
    };
    if len <= 1 || len > buf.len() {
        return;
    }
    let Ok(path) = std::str::from_utf8(&buf[..len - 1]) else {
        return;
    };
    let Ok(temp) = Path::new(path).canonicalize() else {
        return;
    };
    let graph = temp.join("com.apple.MetalPerformanceShadersGraph");
    if graph.is_symlink() {
        return;
    }
    let graph = quote(&graph);
    profile.push_str(&format!(
        r##" (allow file-write-create
            (require-all (vnode-type DIRECTORY)
                (require-any (literal {graph})
                    (require-all (subpath {graph})
                        (regex #"/com[.]apple[.]MetalPerformanceShadersGraph/mpsgraph-[0-9]+-[0-9]+-[0-9]+-[0-9]+_[0-9]+_[0-9]+_[0-9]+-[0-9]+$")))))"##
    ));
}

fn active_developer_directory() -> Option<PathBuf> {
    use std::sync::OnceLock;
    static ACTIVE: OnceLock<Option<PathBuf>> = OnceLock::new();
    ACTIVE
        .get_or_init(|| {
            let mut command = std::process::Command::new("/usr/bin/xcode-select");
            command.arg("-p").env_clear();
            if let Some(directory) = std::env::var_os("DEVELOPER_DIR") {
                command.env("DEVELOPER_DIR", directory);
            }
            let output = command.output().ok()?;
            if !output.status.success() {
                return None;
            }
            let path = PathBuf::from(std::str::from_utf8(&output.stdout).ok()?.trim())
                .canonicalize()
                .ok()?;
            let trusted =
                path.starts_with("/Applications") || path.starts_with("/Library/Developer");
            (trusted && path.join("usr/bin").is_dir()).then_some(path)
        })
        .clone()
}

fn developer_read_root(developer: &Path) -> &Path {
    developer
        .ancestors()
        .nth(2)
        .filter(|bundle| {
            developer.starts_with("/Applications")
                && developer.ends_with("Contents/Developer")
                && bundle
                    .extension()
                    .is_some_and(|extension| extension == "app")
        })
        .unwrap_or(developer)
}

fn quote(path: &Path) -> String {
    serde_json::to_string(&path.to_string_lossy()).unwrap()
}
