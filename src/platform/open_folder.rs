//! `janus <folder>` opens a workspace chat in that folder: in this launch, or, where
//! Janus already runs on the same data directory, in the running one, which a launch
//! asks through a file in that directory, beside the lock that told it Janus runs.
use std::{
    collections::HashSet,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

/// How long a request waits to be read: a window shown again within it opens the
/// folder; an older request was left by a Janus that closed before it read it, and is
/// not opened at the next start.
const FRESH: Duration = Duration::from_secs(600);
const SUFFIX: &str = ".request";

/// The folder named on the command line, as a full path: the first argument that is
/// not an option or an option's value, or the folder of a file named instead. Whether
/// it can be a workspace is told when it opens.
pub(crate) fn requested(args: impl IntoIterator<Item = OsString>) -> Option<PathBuf> {
    let mut args = args.into_iter();
    let arg = loop {
        let arg = args.next()?;
        let bytes = arg.as_encoded_bytes();
        // Janus' own options, and the process serial number macOS once passed a launch
        // from the Finder, take no value.
        if arg.is_empty() || bytes.starts_with(b"--") || bytes.starts_with(b"-psn_") {
            continue;
        }
        // A setting given for one launch, as macOS takes them, such as
        // `-AppleLanguages '(en)'`: its value is no folder.
        if bytes.starts_with(b"-") {
            args.next();
            continue;
        }
        break arg;
    };
    let path = std::path::absolute(arg).ok()?;
    if path.is_file() {
        return path.parent().map(Path::to_path_buf);
    }
    Some(path)
}

fn inbox(data: &Path) -> PathBuf {
    data.join("open")
}

/// Asks the Janus running on `data` to open `folder`, and returns the request, which
/// is gone once that Janus has read it.
pub(crate) fn send(data: &Path, folder: &Path) -> std::io::Result<PathBuf> {
    let directory = inbox(data);
    fs::create_dir_all(&directory)?;
    let since = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let name = format!("{since:032}-{}", std::process::id());
    let partial = directory.join(format!("{name}.partial"));
    fs::write(&partial, encode(folder))?;
    // Whole or not at all: the running Janus reads only finished requests.
    let request = directory.join(format!("{name}{SUFFIX}"));
    fs::rename(&partial, &request)?;
    Ok(request)
}

/// Whether the running Janus read `request` within `wait`. A window that is not drawn,
/// as a minimized one on Windows, reads it only once it is shown again; a Janus from
/// before requests were read never does.
pub(crate) fn taken(request: &Path, wait: Duration) -> bool {
    let until = Instant::now() + wait;
    while request.exists() {
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

/// The folders asked for since the last call, oldest first. Each request is opened
/// once: one that cannot be cleared away is not opened at all, as it would be again.
fn take(data: &Path) -> Vec<PathBuf> {
    let directory = inbox(data);
    let Ok(entries) = fs::read_dir(&directory) else {
        return Vec::new();
    };
    let mut requests: Vec<_> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(SUFFIX) || name.ends_with(".partial"))
        })
        .collect();
    requests.sort();
    let mut folders = Vec::new();
    for path in requests {
        let fresh = fs::metadata(&path)
            .and_then(|metadata| metadata.modified())
            .is_ok_and(|modified| modified.elapsed().unwrap_or_default() < FRESH);
        if path
            .extension()
            .is_some_and(|extension| extension == "partial")
        {
            // One a launch is still writing is left to it, and one it never finished
            // is cleared away.
            if !fresh {
                let _ = fs::remove_file(&path);
            }
            continue;
        }
        let read = fs::read(&path);
        if fs::remove_file(&path).is_err() {
            continue;
        }
        if let Ok(bytes) = read
            && fresh
            && !bytes.is_empty()
        {
            folders.push(decode(bytes));
        }
    }
    folders
}

/// The names of the finished requests waiting.
fn pending(data: &Path) -> Vec<OsString> {
    let Ok(entries) = fs::read_dir(inbox(data)) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.file_name())
        .filter(|name| name.to_str().is_some_and(|name| name.ends_with(SUFFIX)))
        .collect()
}

#[cfg(unix)]
fn encode(folder: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    folder.as_os_str().as_bytes().to_vec()
}

#[cfg(unix)]
fn decode(bytes: Vec<u8>) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    OsString::from_vec(bytes).into()
}

#[cfg(not(unix))]
fn encode(folder: &Path) -> Vec<u8> {
    folder.to_string_lossy().into_owned().into_bytes()
}

#[cfg(not(unix))]
fn decode(bytes: Vec<u8>) -> PathBuf {
    String::from_utf8_lossy(&bytes).into_owned().into()
}

/// Where the running Janus hears of folders later launches ask it to open.
pub(crate) struct Inbox {
    data: PathBuf,
    ready: Arc<AtomicBool>,
}

impl Inbox {
    /// Looks for requests a few times a second, and wakes the window when a new one
    /// comes; it stops once the inbox is dropped. Requests already waiting, from a
    /// launch that started beside this one, are read at the first frame.
    pub(crate) fn listen(data: PathBuf, context: eframe::egui::Context) -> Self {
        let ready = Arc::new(AtomicBool::new(true));
        let (folder, flag) = (data.clone(), Arc::downgrade(&ready));
        let _ = std::thread::Builder::new()
            .name("janus-open-folder".into())
            .spawn(move || {
                // Each request wakes the window once, so one that cannot be cleared
                // away does not keep waking it.
                let mut woken = HashSet::new();
                loop {
                    std::thread::sleep(Duration::from_millis(400));
                    let Some(flag) = flag.upgrade() else {
                        return;
                    };
                    if flag.load(Ordering::Acquire) {
                        continue;
                    }
                    let mut new = false;
                    for name in pending(&folder) {
                        new |= woken.insert(name);
                    }
                    if new {
                        flag.store(true, Ordering::Release);
                        context.request_repaint();
                    }
                }
            });
        Self { data, ready }
    }

    /// The folders asked for since the last frame that found any.
    pub(crate) fn take(&self) -> Vec<PathBuf> {
        if self.ready.swap(false, Ordering::AcqRel) {
            take(&self.data)
        } else {
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_is_the_first_argument_that_is_not_an_option() {
        let directory = tempfile::tempdir().unwrap();
        let folder = directory.path().join("project");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("main.rs"), "").unwrap();
        let args = |list: &[&str]| requested(list.iter().map(OsString::from));
        let named = folder.to_str().unwrap();
        let file = folder.join("main.rs");
        // macOS once passed Finder launches a process serial number.
        assert_eq!(
            args(&["--smoke-ui", "-psn_0_12345", named]),
            Some(folder.clone())
        );
        // A setting given for one launch on macOS is no folder, nor is its value.
        assert_eq!(
            args(&["-AppleLanguages", "(en)", named]),
            Some(folder.clone())
        );
        assert_eq!(args(&["-NSDocumentRevisionsDebugMode", "YES"]), None);
        // A file opens the folder it is in.
        assert_eq!(args(&[file.to_str().unwrap()]), Some(folder));
        assert_eq!(args(&["--smoke-ui"]), None);
        assert_eq!(args(&[]), None);
        // A relative path is taken from where Janus was started.
        let relative = args(&["."]).unwrap();
        assert!(relative.is_absolute(), "{relative:?}");
    }

    #[test]
    fn requests_are_read_once_in_order_and_old_or_unfinished_ones_are_not_opened() {
        let data = tempfile::tempdir().unwrap();
        assert!(take(data.path()).is_empty() && pending(data.path()).is_empty());
        let first = data.path().join("first project");
        let second = data.path().join("second");
        let request = send(data.path(), &first).unwrap();
        send(data.path(), &second).unwrap();
        assert_eq!(pending(data.path()).len(), 2);
        // Not read yet: the launch that sent it is told so.
        assert!(!taken(&request, Duration::from_millis(100)));
        // One a launch is still writing is neither read nor taken as waiting.
        let partial = inbox(data.path()).join("9-1.partial");
        fs::write(&partial, "elsewhere").unwrap();
        assert_eq!(take(data.path()), [first, second]);
        assert!(taken(&request, Duration::ZERO));
        assert!(take(data.path()).is_empty() && pending(data.path()).is_empty());
        assert!(partial.exists());
        // One left by a Janus that closed before reading it is cleared away unopened.
        send(data.path(), Path::new("/stale")).unwrap();
        let old = SystemTime::now() - FRESH - Duration::from_secs(5);
        for entry in fs::read_dir(inbox(data.path())).unwrap().flatten() {
            fs::File::options()
                .write(true)
                .open(entry.path())
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        assert!(take(data.path()).is_empty());
        assert_eq!(fs::read_dir(inbox(data.path())).unwrap().count(), 0);
    }

    #[test]
    #[cfg(unix)]
    fn a_request_that_cannot_be_cleared_away_is_not_opened_again_and_again() {
        use std::os::unix::fs::PermissionsExt;
        let data = tempfile::tempdir().unwrap();
        send(data.path(), Path::new("/project")).unwrap();
        let directory = inbox(data.path());
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o555)).unwrap();
        // As root the folder can still be written in, so nothing is stuck.
        let stuck = fs::write(directory.join("probe"), "").is_err();
        let opened = take(data.path());
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
        // Run as root, the request is cleared away and opened as usual.
        if stuck {
            assert!(opened.is_empty(), "{opened:?}");
            assert_eq!(pending(data.path()).len(), 1);
        }
    }

    #[test]
    fn the_inbox_wakes_the_window_once_per_request_and_stops_when_dropped() {
        let data = tempfile::tempdir().unwrap();
        let context = eframe::egui::Context::default();
        let inbox = Inbox::listen(data.path().to_path_buf(), context);
        // Requests waiting at the start are read at the first frame.
        assert!(inbox.take().is_empty());
        let folder = data.path().join("project");
        let request = send(data.path(), &folder).unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        let mut opened = Vec::new();
        while opened.is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
            opened = inbox.take();
        }
        assert_eq!(opened, [folder]);
        assert!(taken(&request, Duration::ZERO));
        let flag = Arc::downgrade(&inbox.ready);
        drop(inbox);
        // The listener holds the flag only while it looks, and lets it go at once.
        let until = Instant::now() + Duration::from_secs(5);
        while flag.strong_count() > 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(flag.strong_count(), 0);
    }
}
