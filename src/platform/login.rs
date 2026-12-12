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

/// The login shell's environment, read once. Empty while it cannot be read, which is
/// tried again a minute later: a slow profile or a busy computer at start-up should not
/// leave the whole session without the user's tools.
pub(crate) fn environment() -> &'static HashMap<String, String> {
    static ENVIRONMENT: OnceLock<HashMap<String, String>> = OnceLock::new();
    static FAILED: Mutex<Option<Instant>> = Mutex::new(None);
    static EMPTY: OnceLock<HashMap<String, String>> = OnceLock::new();
    if let Some(environment) = ENVIRONMENT.get() {
        return environment;
    }
    let mut failed = FAILED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(environment) = ENVIRONMENT.get() {
        return environment;
    }
    if failed.is_none_or(|at| at.elapsed() > Duration::from_secs(60)) {
        match read() {
            Some(environment) => return ENVIRONMENT.get_or_init(|| environment),
            None => *failed = Some(Instant::now()),
        }
    }
    EMPTY.get_or_init(HashMap::new)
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
/// that exist.
pub(crate) fn search_path() -> OsString {
    static PATH: OnceLock<OsString> = OnceLock::new();
    PATH.get_or_init(|| {
        let paths = path_entries().into_iter().filter(|path| path.is_dir());
        std::env::join_paths(paths).unwrap_or_default()
    })
    .clone()
}

#[cfg(unix)]
fn read() -> Option<HashMap<String, String>> {
    use std::{io::Read, os::unix::process::CommandExt};
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    let marker = "__JANUS_ENV__";
    let print = format!("printf '{marker}'; env -0; printf '{marker}'");
    let mut command = std::process::Command::new(&shell);
    command
        .args(["-i", "-l", "-c", &print])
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
    let mut child = command.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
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
    let text = text?;
    (text.matches(marker).count() >= 2).then(|| parse(&text, marker))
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
