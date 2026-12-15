use crate::workspace::Workspace;
use cap_std::{ambient_authority, fs::Dir};
use std::{io::Read, path::Path};

impl Workspace {
    pub(crate) fn project_instructions(&self, path: &str) -> Result<String, String> {
        let target = self.resolve(path, true)?;
        let directory = if target.is_dir() {
            target.as_path()
        } else {
            target.parent().ok_or(t!("路径无效", "Invalid path"))?
        };
        let root = self
            .root
            .ancestors()
            .find(|p| p.join(".git").exists())
            .unwrap_or(&self.root);
        let mut directories: Vec<_> = directory
            .ancestors()
            .take_while(|p| p.starts_with(root))
            .collect();
        directories.reverse();
        let mut text = String::new();
        // The user's own rules in `~/.janus` may be a link to anywhere, as to the
        // AGENTS.md another agent reads; a project's stay within their folder.
        if let Some(home) = janus::paths::home_directory() {
            append(&home.join(".janus"), &mut text, true)?;
        }
        for directory in directories {
            append(directory, &mut text, false)?;
        }
        Ok(text)
    }
}
fn append(directory: &Path, text: &mut String, anywhere: bool) -> Result<(), String> {
    // Open the files through the directory so a link swapped in after a check
    // cannot lead outside it: cap-std refuses any path that escapes the directory.
    let Ok(dir) = Dir::open_ambient_dir(directory, ambient_authority()) else {
        return Ok(());
    };
    // A project kept for Claude Code has its rules in CLAUDE.md, read where there is no
    // AGENTS.md, as Codex and opencode do.
    let names = ["AGENTS.override.md", "AGENTS.md", "CLAUDE.md"];
    for name in names
        .into_iter()
        .filter(|name| !anywhere || name.starts_with("AGENTS"))
    {
        // Rules that cannot be read stop the request rather than be left out, so
        // the user is told which file it is.
        let shown = directory.join(name).display().to_string();
        let unreadable = || -> String { tf!("无法读取 {}", "Cannot read {}", shown) };
        let opened = if anywhere {
            crate::workspace::open_any_to_read(&directory.join(name))
                .map(cap_std::fs::File::from_std)
        } else {
            super::open_inside(&dir, directory, Path::new(name))
        };
        let file = match opened {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) if !anywhere && super::escapes(&dir, Path::new(name), &error) => {
                return Err(tf!(
                    "{} 是指向 {} 以外的符号链接，不会读取；请把规则复制到这里，或放进 ~/.janus/AGENTS.md",
                    "{} is a symbolic link out of {}, which is not read; copy the rules here, or put them in ~/.janus/AGENTS.md",
                    shown,
                    directory.display()
                ));
            }
            Err(_) => return Err(unreadable()),
        };
        let metadata = file.metadata().map_err(|_| unreadable())?;
        if !metadata.is_file() {
            continue;
        }
        if metadata.len() > LIMIT || text.len() as u64 + metadata.len() > BUDGET {
            return Err(too_large(&shown));
        }
        let mut bytes = Vec::new();
        file.take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| unreadable())?;
        // Windows PowerShell 5 writes `>` as UTF-16, and Set-Content in the system's
        // code page, GBK on Chinese Windows.
        let content = match String::from_utf8(bytes) {
            Ok(content) => content,
            Err(error) => crate::platform::encoding::decode(error.as_bytes())
                .map(|(content, _)| content)
                .ok_or_else(|| {
                    tf!(
                        "{} 不是可读的文本，请另存为 UTF-8",
                        "{} is not readable text; save it as UTF-8",
                        shown
                    )
                })?,
        };
        let content = content.trim_start_matches('\u{feff}');
        if content.len() as u64 > LIMIT || (text.len() + content.len()) as u64 > BUDGET {
            return Err(too_large(&shown));
        }
        text.push_str(&format!(
            "\nInstructions from {} (scope: {} and its descendants):\n{}\n",
            shown,
            directory.display(),
            content
        ));
        return Ok(());
    }
    Ok(())
}

const LIMIT: u64 = 65_536;
const BUDGET: u64 = 131_072;

fn too_large(shown: &str) -> String {
    tf!(
        "项目指令超过 128 KiB 总预算或 64 KiB 单文件限制：{}",
        "The project instructions exceed the 128 KiB total budget or the 64 KiB per-file limit: {}",
        shown
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_saved_by_windows_tools_are_read_and_an_unreadable_file_is_named() {
        let root = crate::workspace::fixture();
        // `"…" > AGENTS.md` in Windows PowerShell 5 writes UTF-16 with its mark.
        let mut utf16 = vec![0xff, 0xfe];
        utf16.extend("Use tabs.".encode_utf16().flat_map(u16::to_le_bytes));
        std::fs::write(root.join("AGENTS.md"), utf16).unwrap();
        let workspace = Workspace::open(&root).unwrap();
        let rules = workspace.project_instructions(".").unwrap();
        assert!(rules.contains("Use tabs."), "{rules}");
        std::fs::write(root.join("AGENTS.md"), [0x80, 0x00, 0x81, 0xff, 0x00]).unwrap();
        let error = workspace.project_instructions(".").unwrap_err();
        assert!(
            error.contains(&root.join("AGENTS.md").display().to_string()),
            "{error}"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_user_s_own_rules_may_link_anywhere() {
        let home = crate::workspace::fixture();
        let elsewhere = crate::workspace::fixture();
        std::fs::write(elsewhere.join("AGENTS.md"), "Shared rule").unwrap();
        std::os::unix::fs::symlink(elsewhere.join("AGENTS.md"), home.join("AGENTS.md")).unwrap();
        let mut text = String::new();
        append(&home, &mut text, true).unwrap();
        assert!(text.contains("Shared rule"), "{text}");
        // A project's link out of its folder is still refused, and named.
        let mut text = String::new();
        let error = append(&home, &mut text, false).unwrap_err();
        assert!(
            error.contains(&home.join("AGENTS.md").display().to_string()),
            "{error}"
        );
        std::fs::remove_dir_all(home).unwrap();
        std::fs::remove_dir_all(elsewhere).unwrap();
    }
}
