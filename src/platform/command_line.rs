//! What `janus --version` and `janus --help` print, for a terminal; any other launch
//! opens the window.
use std::ffi::OsString;

/// The text to print and end with, where the command line asks for one.
pub(crate) fn answer(args: impl IntoIterator<Item = OsString>) -> Option<String> {
    let version = format!("Janus {}", env!("CARGO_PKG_VERSION"));
    for arg in args {
        match arg.to_str() {
            Some("--version" | "-V") => return Some(version),
            Some("--help" | "-h") => {
                return Some(format!(
                    "{version}\n\n{}\n\n  janus [folder]\n\n{}",
                    t!("用法：", "Usage:"),
                    t!(
                        "  folder          以这个文件夹（或这个文件所在的文件夹）开一个工作区对话；Janus 已在运行时，在运行中的窗口里打开\n  -h, --help      显示本帮助\n  -V, --version   显示版本",
                        "  folder          open a workspace chat in this folder, or in the folder of a file\n                  named instead, in the Janus already running if there is one\n  -h, --help      show this help\n  -V, --version   show the version"
                    )
                ));
            }
            _ => {}
        }
    }
    None
}

/// Prints `text` where Janus was started from. On Windows Janus has no console of its
/// own, so it writes to the one of the terminal that started it, if any.
pub(crate) fn print(text: &str) {
    #[cfg(windows)]
    // SAFETY: attaching to the parent's console takes no pointers; it fails harmlessly
    // where there is none, or where output already goes to a file or pipe.
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(
            windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
        );
    }
    // Output closed early, as by `janus --help | head -1`, is no reason to fail.
    use std::io::Write;
    let _ = writeln!(std::io::stdout(), "{text}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_and_help_are_answered_and_anything_else_opens_the_window() {
        let ask = |list: &[&str]| answer(list.iter().map(OsString::from));
        let version = format!("Janus {}", env!("CARGO_PKG_VERSION"));
        assert_eq!(ask(&["--version"]), Some(version.clone()));
        assert_eq!(ask(&["-V"]), Some(version.clone()));
        let help = ask(&["~/project", "--help"]).unwrap();
        assert!(
            help.starts_with(&version) && help.contains("janus [folder]"),
            "{help}"
        );
        assert_eq!(ask(&["-h"]), Some(help));
        assert_eq!(ask(&["~/project"]), None);
        assert_eq!(ask(&["--smoke-ui"]), None);
        assert_eq!(ask(&[]), None);
    }
}
