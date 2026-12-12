//! The environment the user's login shell sets up. An app opened from the Finder or a
//! desktop launcher does not get it, so the programs Homebrew, nvm, pyenv or Cargo put
//! on the PATH, and a proxy exported in a shell profile, are missing from its own.

use std::{collections::HashMap, ffi::OsString, path::PathBuf, sync::OnceLock};

/// The login shell's environment, read once; empty where it cannot be read.
pub(crate) fn environment() -> &'static HashMap<String, String> {
    static ENVIRONMENT: OnceLock<HashMap<String, String>> = OnceLock::new();
    ENVIRONMENT.get_or_init(read)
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
fn read() -> HashMap<String, String> {
    use std::{
        io::Read,
        time::{Duration, Instant},
    };
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    let marker = "__JANUS_ENV__";
    let print = format!("printf '{marker}'; env -0; printf '{marker}'");
    let Ok(mut child) = std::process::Command::new(&shell)
        .args(["-i", "-l", "-c", &print])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return HashMap::new();
    };
    let Some(mut stdout) = child.stdout.take() else {
        return HashMap::new();
    };
    let (send, receive) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("login-environment-reader".into())
        .spawn(move || {
            let mut bytes = Vec::new();
            let _ = stdout.read_to_end(&mut bytes);
            let _ = send.send(String::from_utf8_lossy(&bytes).into_owned());
        });
    // A shell whose start-up files wait for input is given up on.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(Some(_)) => break,
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }
    // An agent the profile started in the background may keep the output open.
    let text = receive
        .recv_timeout(Duration::from_millis(500))
        .unwrap_or_default();
    parse(&text, marker)
}

#[cfg(not(unix))]
fn read() -> HashMap<String, String> {
    HashMap::new()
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
