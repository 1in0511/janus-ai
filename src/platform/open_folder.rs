//! `janus <folder>` opens a workspace chat in that folder: in this launch, or, where
//! Janus already runs on the same data directory, in the running one, which a launch
//! asks through a file in that directory, beside the lock that told it Janus runs.
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime},
};

/// How long a request waits to be read; an older one was left by a Janus that closed
/// before it read it, and is not opened at the next start.
const FRESH: Duration = Duration::from_secs(60);
const SUFFIX: &str = ".request";

/// The folder named on the command line, as a full path: the first argument that is
/// not an option, or the folder of a file named instead. Whether it can be a workspace
/// is told when it opens.
pub(crate) fn requested(args: impl IntoIterator<Item = OsString>) -> Option<PathBuf> {
    let arg = args
        .into_iter()
        .find(|arg| !arg.is_empty() && !arg.as_encoded_bytes().starts_with(b"-"))?;
    let path = std::path::absolute(arg).ok()?;
    if path.is_file() {
        return path.parent().map(Path::to_path_buf);
    }
    Some(path)
}

fn inbox(data: &Path) -> PathBuf {
    data.join("open")
}

/// Asks the Janus running on `data` to open `folder`.
pub(crate) fn send(data: &Path, folder: &Path) -> std::io::Result<()> {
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
    fs::rename(&partial, directory.join(format!("{name}{SUFFIX}")))
}

/// The folders asked for since the last call, oldest first; each request is read once.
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
        let _ = fs::remove_file(&path);
        if let Ok(bytes) = read
            && fresh
            && !bytes.is_empty()
        {
            folders.push(decode(bytes));
        }
    }
    folders
}

fn waiting(data: &Path) -> bool {
    fs::read_dir(inbox(data)).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.ends_with(SUFFIX))
        })
    })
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
    /// Looks for requests a few times a second, and wakes the window when one comes.
    /// Requests already waiting, from a launch that started beside this one, are read
    /// at the first frame.
    pub(crate) fn listen(data: PathBuf, context: eframe::egui::Context) -> Self {
        let ready = Arc::new(AtomicBool::new(true));
        let (folder, flag) = (data.clone(), ready.clone());
        let _ = std::thread::Builder::new()
            .name("janus-open-folder".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_millis(400));
                    if !flag.load(Ordering::Acquire) && waiting(&folder) {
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
        let args = |list: &[&OsString]| requested(list.iter().map(|arg| (*arg).clone()));
        let named = folder.clone().into_os_string();
        let file = folder.join("main.rs").into_os_string();
        let option = OsString::from("--smoke-ui");
        // macOS once passed Finder launches a process serial number.
        let serial = OsString::from("-psn_0_12345");
        assert_eq!(args(&[&option, &serial, &named]), Some(folder.clone()));
        // A file opens the folder it is in.
        assert_eq!(args(&[&file]), Some(folder));
        assert_eq!(args(&[&option]), None);
        assert_eq!(args(&[]), None);
        // A relative path is taken from where Janus was started.
        let relative = requested([OsString::from(".")]).unwrap();
        assert!(relative.is_absolute(), "{relative:?}");
    }

    #[test]
    fn requests_are_read_once_in_order_and_old_or_unfinished_ones_are_not_opened() {
        let data = tempfile::tempdir().unwrap();
        assert!(take(data.path()).is_empty() && !waiting(data.path()));
        let first = data.path().join("first project");
        let second = data.path().join("second");
        send(data.path(), &first).unwrap();
        send(data.path(), &second).unwrap();
        assert!(waiting(data.path()));
        // One a launch is still writing is neither read nor taken as waiting.
        let partial = inbox(data.path()).join("9-1.partial");
        fs::write(&partial, "elsewhere").unwrap();
        assert_eq!(take(data.path()), [first, second]);
        assert!(take(data.path()).is_empty() && !waiting(data.path()));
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
}
