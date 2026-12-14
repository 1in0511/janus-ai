//! File names in a reply's inline code, as in `src/main.rs:42`, made links while the
//! reply is shown in a chat with a folder that holds such a file. A click is passed to
//! the app, which opens the file in a code editor, at the line where one is given.
use eframe::egui;
use std::{
    collections::HashMap,
    path::{Component, Path},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// What a file link's address starts with; never handed to the system.
const SCHEME: &str = "janus-file:";
/// How long a file found, or not, is taken as so before it is looked for again.
const FRESH: Duration = Duration::from_secs(3);
/// Names looked up at most before all are looked for again.
const MAX_REMEMBERED: usize = 4096;

fn folder_id() -> egui::Id {
    egui::Id::new("reply-file-folder")
}

fn opened_id() -> egui::Id {
    egui::Id::new("reply-file-opened")
}

/// The folder whose files replies drawn from now on link to; none for no links.
pub(crate) fn set_folder(context: &egui::Context, folder: Option<&Path>) {
    let folder: Option<Arc<Path>> = folder.map(Arc::from);
    context.data_mut(|data| match folder {
        Some(folder) => data.insert_temp(folder_id(), folder),
        None => data.remove::<Arc<Path>>(folder_id()),
    });
}

/// The file a click on a link asked to open, as the reply named it, once.
pub(crate) fn take_opened(context: &egui::Context) -> Option<String> {
    context.data_mut(|data| {
        let opened = data.get_temp::<String>(opened_id());
        data.remove::<String>(opened_id());
        opened
    })
}

/// The address `code` links to, when it names a file in the folder replies link to:
/// a path relative to it, with a line and a column after it or not.
pub(super) fn link(context: &egui::Context, code: &str) -> Option<String> {
    let folder = context.data(|data| data.get_temp::<Arc<Path>>(folder_id()))?;
    let relative = relative_path(code)?;
    let found = context.data_mut(|data| {
        data.get_temp_mut_or_default::<Arc<Mutex<Found>>>(egui::Id::new("reply-file-found"))
            .clone()
    });
    let mut found = found.lock().unwrap_or_else(|error| error.into_inner());
    let key = (folder.clone(), relative.to_owned());
    let now = Instant::now();
    let is_file = match found.0.get(&key) {
        Some((is_file, at)) if now.duration_since(*at) < FRESH => *is_file,
        _ => {
            if found.0.len() >= MAX_REMEMBERED {
                found.0.clear();
            }
            let is_file = folder.join(relative).is_file();
            found.0.insert(key, (is_file, now));
            is_file
        }
    };
    is_file.then(|| format!("{SCHEME}{code}"))
}

#[derive(Default)]
struct Found(HashMap<(Arc<Path>, String), (bool, Instant)>);

/// Passes a click on a file link to the app; false for any other address.
pub(super) fn open(context: &egui::Context, url: &str) -> bool {
    let Some(named) = url.strip_prefix(SCHEME) else {
        return false;
    };
    context.data_mut(|data| data.insert_temp(opened_id(), named.to_owned()));
    // The app takes it at the start of a frame: the next one, straight away.
    context.request_repaint();
    true
}

/// What a link's tooltip shows: the file a file link names, any other address whole.
pub(super) fn shown(url: &str) -> &str {
    url.strip_prefix(SCHEME).unwrap_or(url)
}

/// The path in `code` without a line and column after it, where it can name a file
/// inside a folder: relative, never going up, without spaces or a scheme.
fn relative_path(code: &str) -> Option<&str> {
    if code.is_empty()
        || code.len() > 300
        || code.contains("://")
        || code.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    let path = split_line(code).0;
    let parts = Path::new(path).components();
    let mut named = false;
    for part in parts {
        match part {
            Component::Normal(_) => named = true,
            Component::CurDir => {}
            _ => return None,
        }
    }
    (named && !path.ends_with('/')).then_some(path)
}

/// `code` as a path and the line and column after it, as in `src/main.rs:42:7`.
pub(crate) fn split_line(code: &str) -> (&str, Option<u32>, Option<u32>) {
    let number = |text: &str| {
        (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse::<u32>().ok())
            .flatten()
            .filter(|n| *n > 0)
    };
    if let Some((rest, last)) = code.rsplit_once(':')
        && let Some(last) = number(last)
    {
        if let Some((path, line)) = rest.rsplit_once(':')
            && let Some(line) = number(line)
        {
            return (path, Some(line), Some(last));
        }
        return (rest, Some(last), None);
    }
    (code, None, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_with_a_line_and_column_is_split_from_them() {
        assert_eq!(split_line("src/main.rs"), ("src/main.rs", None, None));
        assert_eq!(
            split_line("src/main.rs:42"),
            ("src/main.rs", Some(42), None)
        );
        assert_eq!(
            split_line("src/main.rs:42:7"),
            ("src/main.rs", Some(42), Some(7))
        );
        assert_eq!(split_line("a.rs:0"), ("a.rs:0", None, None));
        assert_eq!(split_line("a.rs:x"), ("a.rs:x", None, None));
        assert_eq!(split_line("std::fs"), ("std::fs", None, None));
    }

    #[test]
    fn only_names_that_stay_inside_a_folder_are_looked_for() {
        for kept in ["src/main.rs", "./Cargo.toml:3", "LICENSE", "a/b/c.txt:1:2"] {
            assert!(relative_path(kept).is_some(), "{kept}");
        }
        for refused in [
            "",
            "../secret.txt",
            "src/../../x",
            "/etc/passwd",
            "https://example.com/a.rs",
            "cargo test",
            "src/",
            ".",
            "a\u{7}b",
        ] {
            assert_eq!(relative_path(refused), None, "{refused}");
        }
    }
}
