//! The environment the user's login shell sets up. An app opened from the Finder or a
//! desktop launcher does not get it, so the programs Homebrew, nvm, pyenv or Cargo put
//! on the PATH, and a proxy exported in a shell profile, are missing from its own.

use std::{
    collections::HashMap,
    ffi::OsString,
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

static ENVIRONMENT: OnceLock<HashMap<String, String>> = OnceLock::new();

/// The login shell's environment, read once. Empty while it cannot be read, which is
/// tried again a minute later in the background: a slow profile or a busy computer at
/// start-up should not leave the whole session without the user's tools, nor keep a
/// command waiting on the profile each time.
pub(crate) fn environment() -> &'static HashMap<String, String> {
    static FAILED: Mutex<Option<Instant>> = Mutex::new(None);
    static EMPTY: OnceLock<HashMap<String, String>> = OnceLock::new();
    if let Some(environment) = ENVIRONMENT.get() {
        return environment;
    }
    // Windows programs get the user's environment however they are opened.
    if cfg!(not(unix)) {
        return EMPTY.get_or_init(HashMap::new);
    }
    let mut failed = FAILED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(environment) = ENVIRONMENT.get() {
        return environment;
    }
    match *failed {
        // The first reading is waited for.
        None => match read() {
            Some(environment) => return ENVIRONMENT.get_or_init(|| environment),
            None => *failed = Some(Instant::now()),
        },
        Some(at) if at.elapsed() > Duration::from_secs(60) => {
            *failed = Some(Instant::now());
            let _ = std::thread::Builder::new()
                .name("login-environment".into())
                .spawn(|| {
                    if let Some(environment) = read() {
                        let _ = ENVIRONMENT.set(environment);
                    }
                });
        }
        Some(_) => {}
    }
    EMPTY.get_or_init(HashMap::new)
}

/// The login shell's environment if it has been read, without waiting for it.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn environment_if_read() -> Option<&'static HashMap<String, String>> {
    ENVIRONMENT.get()
}

/// The variables of the login shell that this process lacks, as when it was opened from
/// the Finder or a desktop launcher, for programs it starts as the user's own, such as
/// MCP servers; not those that only describe the shell itself.
pub(crate) fn missing_variables() -> impl Iterator<Item = (&'static String, &'static String)> {
    environment().iter().filter(|(name, _)| {
        !matches!(name.as_str(), "PWD" | "OLDPWD" | "SHLVL" | "_" | "PATH")
            && std::env::var_os(name).is_none()
    })
}

/// Reads the login shell's environment in the background, so that the first command or
/// MCP server does not wait for the user's shell profile.
pub(crate) fn warm() {
    let _ = std::thread::Builder::new()
        .name("login-environment".into())
        .spawn(|| {
            environment();
        });
}

/// The login shell's PATH entries, then Janus's own, then the usual places tools are
/// installed in, each once.
pub(crate) fn path_entries() -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut add = |path: PathBuf| {
        if !path.as_os_str().is_empty() && !paths.contains(&path) {
            paths.push(path);
        }
    };
    if let Some(path) = environment().get("PATH") {
        std::env::split_paths(path).for_each(&mut add);
    }
    if let Some(path) = std::env::var_os("PATH") {
        std::env::split_paths(&path).for_each(&mut add);
    }
    if let Some(home) = janus::paths::home_directory() {
        add(home.join(".cargo/bin"));
        add(home.join(".local/bin"));
    }
    if cfg!(unix) {
        for path in [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/usr/bin",
            "/bin",
            "/usr/sbin",
            "/sbin",
        ] {
            add(PathBuf::from(path));
        }
    }
    paths
}

/// The PATH programs Janus starts itself are found in: the folders of `path_entries`
/// that exist. Kept once the login shell has been read; until then it is worked out
/// again each time, so a reading that comes later still adds the user's tools.
pub(crate) fn search_path() -> OsString {
    static PATH: OnceLock<OsString> = OnceLock::new();
    if let Some(path) = PATH.get() {
        return path.clone();
    }
    let paths = path_entries().into_iter().filter(|path| path.is_dir());
    let path = std::env::join_paths(paths).unwrap_or_default();
    match ENVIRONMENT.get().is_some() || cfg!(not(unix)) {
        true => PATH.get_or_init(|| path).clone(),
        false => path,
    }
}

/// The login shell's environment; with a shell that cannot be read, as one that takes
/// other options or prints no PATH, the system's own login profile.
#[cfg(unix)]
fn read() -> Option<HashMap<String, String>> {
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|shell| !shell.is_empty())
        .unwrap_or_else(|| "/bin/sh".into());
    read_from(&shell).or_else(|| (shell != "/bin/sh").then(|| read_from("/bin/sh")).flatten())
}

#[cfg(unix)]
fn read_from(shell: &str) -> Option<HashMap<String, String>> {
    let name = std::path::Path::new(shell)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let arguments: &[&str] = match name {
        // csh and tcsh take -l only alone; -c reads their rc files.
        "csh" | "tcsh" => &["-c"],
        // PowerShell takes -Login only first.
        "pwsh" | "pwsh-preview" => &["-l", "-c"],
        _ => &["-i", "-l", "-c"],
    };
    match read_with(shell, name, arguments) {
        Ended::Read(environment) => Some(environment),
        // An interactive start-up that hands over to another program, as `exec tmux` or
        // `exec fish` in .zshrc does, ends without a word; the login files alone still
        // set PATH, Homebrew's included.
        Ended::Unread if arguments[0] == "-i" => match read_with(shell, name, &["-l", "-c"]) {
            Ended::Read(environment) => Some(environment),
            _ => None,
        },
        _ => None,
    }
}

/// How reading a shell's environment ended.
#[cfg(unix)]
enum Ended {
    Read(HashMap<String, String>),
    /// The shell ended, or printed, with no environment.
    Unread,
    /// It was still starting when given up on.
    TimedOut,
}

#[cfg(unix)]
fn read_with(shell: &str, name: &str, arguments: &[&str]) -> Ended {
    use std::{io::Read, os::unix::process::CommandExt};
    let marker = "__JANUS_ENV__";
    // Nushell has an `env` of its own; `^` runs the program.
    let env = if name == "nu" { "^env" } else { "env" };
    let print = format!("printf '{marker}'; {env} -0; printf '{marker}'");
    let mut command = std::process::Command::new(shell);
    command
        .args(arguments)
        .arg(&print)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    // A session of its own, with no terminal to wait on, and whose processes all end
    // with it, agents the profile starts included.
    // SAFETY: setsid is async-signal-safe and touches no memory of this process.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let Ok(mut child) = command.spawn() else {
        return Ended::Unread;
    };
    let Some(mut stdout) = child.stdout.take() else {
        return Ended::Unread;
    };
    let (send, receive) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("login-environment-reader".into())
        .spawn(move || {
            // Up to the second marker: an agent the profile started in the background
            // may keep the output open long after.
            let mut bytes = Vec::new();
            let mut buffer = [0; 8192];
            while let Ok(count @ 1..) = stdout.read(&mut buffer) {
                bytes.extend_from_slice(&buffer[..count]);
                let text = String::from_utf8_lossy(&bytes);
                if text.matches(marker).count() >= 2 {
                    break;
                }
            }
            let _ = send.send(String::from_utf8_lossy(&bytes).into_owned());
        });
    // A shell whose start-up files wait for input, or take very long, is given up on.
    let text = receive.recv_timeout(Duration::from_secs(10)).ok();
    // SAFETY: the shell leads its own process group, so this reaches only what it started.
    unsafe {
        libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
    }
    let _ = child.wait();
    let Some(text) = text else {
        return Ended::TimedOut;
    };
    // A shell that failed before printing the environment, or printed none, is not
    // taken as one with no variables at all.
    match (text.matches(marker).count() >= 2)
        .then(|| parse(&text, marker))
        .filter(|environment| environment.contains_key("PATH"))
    {
        Some(environment) => Ended::Read(environment),
        None => Ended::Unread,
    }
}

#[cfg(not(unix))]
fn read() -> Option<HashMap<String, String>> {
    None
}

#[cfg_attr(not(unix), allow(dead_code))]
fn parse(text: &str, marker: &str) -> HashMap<String, String> {
    text.split(marker)
        .nth(1)
        .unwrap_or_default()
        .split('\0')
        .filter_map(|pair| pair.split_once('='))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    #[cfg(unix)]
    fn the_login_shell_s_environment_is_read_whole() {
        let started = std::time::Instant::now();
        let environment = super::read().expect("the login shell's environment");
        assert!(environment.contains_key("PATH"), "{environment:?}");
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn shells_that_take_other_options_are_read_too() {
        // tcsh refuses -l beside other options.
        let environment = super::read_from("/bin/tcsh").expect("tcsh's environment");
        assert!(environment.contains_key("PATH"), "{environment:?}");
        // A shell that prints nothing is not taken for an empty environment.
        assert!(super::read_from("/usr/bin/true").is_none());
    }

    #[test]
    #[cfg(unix)]
    fn a_shell_whose_interactive_start_up_hands_over_is_read_as_a_login_shell() {
        use std::os::unix::fs::PermissionsExt;
        let folder = std::env::temp_dir().join(format!("janus-test-login-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        // As a .zshrc that does `exec tmux` ends at once with no terminal.
        let shell = folder.join("handing-sh");
        std::fs::write(
            &shell,
            "#!/bin/sh\ncase \"$1\" in -i) exit 1;; esac\nexec /bin/sh \"$@\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
        let environment = super::read_from(shell.to_str().unwrap());
        std::fs::remove_dir_all(&folder).unwrap();
        let environment = environment.expect("the login files' environment");
        assert!(environment.contains_key("PATH"), "{environment:?}");
    }

    #[test]
    fn only_the_text_between_the_markers_is_read() {
        let text = "Welcome!\n__M__PATH=/a:/b\0EMPTY=\0X=1=2\0__M__tail=1";
        let parsed = super::parse(text, "__M__");
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed["PATH"], "/a:/b");
        assert_eq!(parsed["EMPTY"], "");
        assert_eq!(parsed["X"], "1=2");
        assert!(super::parse("no markers", "__M__").is_empty());
    }
}
