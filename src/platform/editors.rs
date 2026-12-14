//! Code editors installed here, to open a chat's folder, or a file a reply changed, in.
//! Only the editor is started, with the paths as its arguments: nothing is opened with
//! whatever the system would run it with.
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Editor {
    pub name: &'static str,
    program: PathBuf,
    /// Opens a file in the window of the folder named before it, and goes to a line
    /// only after `--goto`, as VS Code does.
    takes_folder: bool,
}

struct Known {
    name: &'static str,
    /// The macOS app, and its command line tool inside it.
    app: &'static str,
    tool: &'static str,
    /// What the command line tool is called on PATH.
    commands: &'static [&'static str],
    takes_folder: bool,
}

const KNOWN: [Known; 5] = [
    Known {
        name: "VS Code",
        app: "Visual Studio Code.app",
        tool: "Contents/Resources/app/bin/code",
        commands: &["code"],
        takes_folder: true,
    },
    Known {
        name: "Cursor",
        app: "Cursor.app",
        tool: "Contents/Resources/app/bin/cursor",
        commands: &["cursor"],
        takes_folder: true,
    },
    Known {
        name: "Windsurf",
        app: "Windsurf.app",
        tool: "Contents/Resources/app/bin/windsurf",
        commands: &["windsurf"],
        takes_folder: true,
    },
    Known {
        name: "Zed",
        app: "Zed.app",
        tool: "Contents/MacOS/cli",
        commands: &["zed", "zeditor"],
        takes_folder: false,
    },
    Known {
        name: "Sublime Text",
        app: "Sublime Text.app",
        tool: "Contents/SharedSupport/bin/subl",
        commands: &["subl"],
        takes_folder: false,
    },
];

#[cfg(not(test))]
static FOUND: std::sync::OnceLock<Vec<Editor>> = std::sync::OnceLock::new();

/// Looks for the editors once, on a thread of its own: their commands are found on the
/// login shell's PATH, which can take seconds to read as Janus starts.
pub(crate) fn warm() {
    #[cfg(not(test))]
    let _ = std::thread::Builder::new()
        .name("editors".into())
        .spawn(|| {
            FOUND.get_or_init(|| find(&applications(), &super::login::path_entries()));
        });
}

/// The editors found here; none until `warm` has looked, so a frame never waits.
pub(crate) fn installed() -> &'static [Editor] {
    #[cfg(test)]
    {
        INSTALLED.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        FOUND.get().map(Vec::as_slice).unwrap_or_default()
    }
}

/// Where macOS apps are installed.
#[cfg(not(test))]
fn applications() -> Vec<PathBuf> {
    if !cfg!(target_os = "macos") {
        return Vec::new();
    }
    let mut folders = vec![PathBuf::from("/Applications")];
    if let Some(home) = janus::paths::home_directory() {
        folders.push(home.join("Applications"));
    }
    folders
}

/// Each known editor once, from an app in `applications` or a command in `path`.
fn find(applications: &[PathBuf], path: &[PathBuf]) -> Vec<Editor> {
    let suffixes: &[&str] = if cfg!(windows) {
        &[".cmd", ".exe"]
    } else {
        &[""]
    };
    KNOWN
        .iter()
        .filter_map(|known| {
            let in_app = applications
                .iter()
                .map(|folder| folder.join(known.app).join(known.tool))
                .find(|tool| tool.is_file());
            let program = in_app.or_else(|| {
                path.iter().find_map(|folder| {
                    known.commands.iter().find_map(|command| {
                        suffixes
                            .iter()
                            .map(|suffix| folder.join(format!("{command}{suffix}")))
                            .find(|program| program.is_file())
                    })
                })
            })?;
            Some(Editor {
                name: known.name,
                program,
                takes_folder: known.takes_folder,
            })
        })
        .collect()
}

/// A file to open, and the line and column to show where they are known.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Place<'a> {
    pub file: &'a Path,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

impl<'a> Place<'a> {
    pub(crate) fn file(file: &'a Path) -> Self {
        Self {
            file,
            line: None,
            column: None,
        }
    }
}

/// What `editor` is started with to open `folder`, or a place in a file in it. Each
/// editor takes a line after the file's name, as `main.rs:42:7`; VS Code and the
/// editors made from it only after `--goto`.
fn arguments(editor: &Editor, folder: &Path, place: Option<Place<'_>>) -> Vec<PathBuf> {
    let mut arguments = Vec::new();
    if place.is_none() || editor.takes_folder {
        arguments.push(janus::paths::plain(folder));
    }
    if let Some(place) = place {
        let mut file = janus::paths::plain(place.file).into_os_string();
        if let Some(line) = place.line {
            file.push(format!(":{line}"));
            if let Some(column) = place.column {
                file.push(format!(":{column}"));
            }
            if editor.takes_folder {
                arguments.push(PathBuf::from("--goto"));
            }
        }
        arguments.push(PathBuf::from(file));
    }
    arguments
}

/// Opens `folder` in `editor`, or a place in a file from it.
pub(crate) fn open(editor: &Editor, folder: &Path, place: Option<Place<'_>>) -> Result<(), String> {
    let arguments = arguments(editor, folder, place);
    #[cfg(test)]
    {
        OPENED.with(|opened| opened.borrow_mut().push((editor.name, arguments)));
        Ok(())
    }
    #[cfg(not(test))]
    {
        let mut command = std::process::Command::new(&editor.program);
        command
            .args(arguments)
            .env("PATH", super::login::search_path())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // No console window flashing up for the editor's script.
            command.creation_flags(0x0800_0000);
        }
        let mut child = command.spawn().map_err(|error| {
            tf!(
                "无法打开 {}：{}",
                "Could not open {}: {}",
                editor.name,
                error
            )
        })?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
}

#[cfg(test)]
thread_local! {
    static INSTALLED: std::cell::Cell<&'static [Editor]> = const { std::cell::Cell::new(&[]) };
    /// What tests have opened, by editor, with the arguments it would have been given.
    pub(crate) static OPENED: std::cell::RefCell<Vec<(&'static str, Vec<PathBuf>)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Tests act as though VS Code and Zed were installed.
#[cfg(test)]
pub(crate) fn pretend_installed() {
    let editors = vec![
        Editor {
            name: "VS Code",
            program: PathBuf::from("code"),
            takes_folder: true,
        },
        Editor {
            name: "Zed",
            program: PathBuf::from("zed"),
            takes_folder: false,
        },
    ];
    INSTALLED.with(|installed| installed.set(Vec::leak(editors)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editors_are_found_in_apps_or_on_the_path_each_once() {
        let root = std::env::temp_dir().join(format!("janus-editors-{}", std::process::id()));
        let apps = root.join("Applications");
        let bin = root.join("bin");
        let other = root.join("other");
        let cursor = apps.join("Cursor.app/Contents/Resources/app/bin/cursor");
        std::fs::create_dir_all(cursor.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(&cursor, "").unwrap();
        let suffix = if cfg!(windows) { ".cmd" } else { "" };
        for command in ["cursor", "zeditor", "code"] {
            std::fs::write(bin.join(format!("{command}{suffix}")), "").unwrap();
        }
        std::fs::write(other.join(format!("code{suffix}")), "").unwrap();
        // A folder named like a command or an app's tool is no editor.
        std::fs::create_dir_all(bin.join("subl")).unwrap();
        std::fs::create_dir_all(apps.join("Zed.app/Contents/MacOS/cli")).unwrap();
        let found = find(std::slice::from_ref(&apps), &[bin.clone(), other]);
        let names: Vec<_> = found.iter().map(|editor| editor.name).collect();
        assert_eq!(names, ["VS Code", "Cursor", "Zed"]);
        assert_eq!(found[0].program, bin.join(format!("code{suffix}")));
        assert_eq!(found[1].program, cursor, "the app's own tool comes first");
        assert_eq!(found[2].program, bin.join(format!("zeditor{suffix}")));
        assert!(find(&[], &[]).is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_file_opens_in_its_folders_window_where_the_editor_takes_one() {
        let (folder, file) = (Path::new("/work/site"), Path::new("/work/site/a.rs"));
        let editor = |takes_folder| Editor {
            name: "E",
            program: PathBuf::from("e"),
            takes_folder,
        };
        let place = Some(Place::file(file));
        assert_eq!(arguments(&editor(true), folder, place), [folder, file]);
        assert_eq!(arguments(&editor(false), folder, place), [file]);
        assert_eq!(arguments(&editor(false), folder, None), [folder]);
        // At a line, and a column.
        let at = |line, column| {
            Some(Place {
                file,
                line: Some(line),
                column,
            })
        };
        assert_eq!(
            arguments(&editor(true), folder, at(42, Some(7))),
            [
                folder,
                Path::new("--goto"),
                Path::new("/work/site/a.rs:42:7")
            ]
        );
        assert_eq!(
            arguments(&editor(false), folder, at(42, None)),
            [Path::new("/work/site/a.rs:42")]
        );
    }
}
