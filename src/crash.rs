//! A panic leaves a report in the data folder, so a window that closed by itself still
//! leaves something to send; the next start says so, once.
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// Reports kept; older ones are removed as new ones arrive.
const KEEP: usize = 20;
/// Holds the time of the newest report already pointed out.
const SEEN: &str = "seen";

pub(crate) fn directory() -> PathBuf {
    janus::paths::data_directory().join("crash-reports")
}

/// Writes a report for every panic, after the usual message on standard error.
pub(crate) fn install() {
    let directory = directory();
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        let thread = std::thread::current();
        let report = report(
            thread.name().unwrap_or("unnamed"),
            &info.to_string(),
            &std::backtrace::Backtrace::force_capture().to_string(),
        );
        if let Ok(path) = write(&directory, &report, now()) {
            eprintln!("Janus saved a crash report to {}", path.display());
        }
    }));
}

/// Runs `work`, or gives `fallback()` if it panics, as a bug reading a damaged file may:
/// the hook saves a report all the same, and the thread that ran it still says it is
/// done, so nothing waits for it forever.
pub(crate) fn guarded<T>(work: impl FnOnce() -> T, fallback: impl FnOnce() -> T) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).unwrap_or_else(|_| fallback())
}

/// What a guarded piece of work that panicked says.
pub(crate) fn internal_error() -> String {
    t!(
        "Janus 内部出错，没有完成；崩溃报告已保存在数据目录的 crash-reports 中",
        "Janus ran into an internal error and did not finish; a crash report was saved in crash-reports in the data folder"
    )
    .to_owned()
}

/// Saves why the window could not open: that is no panic, and an app opened from the
/// Finder or a launcher has nowhere to print it.
pub(crate) fn startup_failed(error: &str) -> io::Result<PathBuf> {
    let report = report("main", &format!("Janus could not start: {error}"), "(none)");
    write(&directory(), &report, now())
}

fn now() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_millis())
}

fn report(thread: &str, panic: &str, backtrace: &str) -> String {
    format!(
        "Janus {} ({} {})\nThread: {thread}\n\n{panic}\n\nBacktrace:\n{backtrace}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
}

/// Saves `report` as `crash-<milliseconds>.txt` and drops the oldest beyond [`KEEP`].
/// A second panic in the same millisecond (often caused by the first) takes the next
/// free number rather than replacing the report that has the cause.
fn write(directory: &Path, report: &str, time: u128) -> io::Result<PathBuf> {
    use std::io::Write as _;
    fs::create_dir_all(directory)?;
    let mut later = 0;
    let (path, mut file) = loop {
        let path = directory.join(format!("crash-{}.txt", time + later));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => break (path, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && later < 1000 => {
                later += 1;
            }
            Err(error) => return Err(error),
        }
    };
    file.write_all(report.as_bytes())?;
    let mut reports = reports(directory);
    if reports.len() > KEEP {
        reports.sort_unstable();
        for (_, old) in &reports[..reports.len() - KEEP] {
            let _ = fs::remove_file(old);
        }
    }
    Ok(path)
}

fn reports(directory: &Path) -> Vec<(u128, PathBuf)> {
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let time = name
                .to_str()?
                .strip_prefix("crash-")?
                .strip_suffix(".txt")?
                .parse()
                .ok()?;
            Some((time, entry.path()))
        })
        .collect()
}

/// How many reports arrived since the last start, remembering that they were seen.
pub(crate) fn take_unseen(directory: &Path) -> usize {
    let seen: u128 = fs::read_to_string(directory.join(SEEN))
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(0);
    let reports = reports(directory);
    let unseen = reports.iter().filter(|(time, _)| *time > seen).count();
    if let Some(newest) = reports.iter().map(|(time, _)| *time).max()
        && newest > seen
    {
        let _ = fs::write(directory.join(SEEN), newest.to_string());
    }
    unseen
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_are_kept_counted_once_and_pruned() {
        let directory =
            std::env::temp_dir().join(format!("janus-crash-test-{}-{}", std::process::id(), now()));
        assert_eq!(take_unseen(&directory), 0, "no folder yet");
        let text = report(
            "main",
            "panicked at src/app.rs:1:1:\nboom",
            "0: janus::main",
        );
        assert!(text.starts_with(&format!("Janus {}", env!("CARGO_PKG_VERSION"))));
        assert!(
            text.contains("Thread: main")
                && text.contains("boom")
                && text.contains("0: janus::main")
        );
        let first = write(&directory, &text, 100).unwrap();
        assert_eq!(fs::read_to_string(&first).unwrap(), text);
        write(&directory, &text, 200).unwrap();
        assert_eq!(take_unseen(&directory), 2);
        assert_eq!(
            take_unseen(&directory),
            0,
            "each report is pointed out once"
        );
        write(&directory, &text, 300).unwrap();
        assert_eq!(take_unseen(&directory), 1);
        // A second panic in the same millisecond keeps the first report.
        let cause = write(&directory, "cause", 400).unwrap();
        let effect = write(&directory, "effect", 400).unwrap();
        assert_ne!(cause, effect);
        assert_eq!(fs::read_to_string(&cause).unwrap(), "cause");
        assert_eq!(fs::read_to_string(&effect).unwrap(), "effect");
        assert_eq!(take_unseen(&directory), 2);
        for time in 1000..1030 {
            write(&directory, &text, time).unwrap();
        }
        let mut kept = reports(&directory);
        kept.sort_unstable();
        assert_eq!(kept.len(), KEEP);
        assert_eq!(kept[0].0, 1010, "the oldest go first");
        assert_eq!(take_unseen(&directory), KEEP);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn guarded_work_that_panics_gives_its_fallback() {
        assert_eq!(
            guarded(|| Ok::<_, String>(2), || Err(internal_error())),
            Ok(2)
        );
        let lost: Result<u8, String> =
            guarded(|| panic!("a reader's bug"), || Err(internal_error()));
        assert!(lost.unwrap_err().contains("crash-reports"));
    }
}
