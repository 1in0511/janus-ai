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
        if let Some(home) = janus::paths::home_directory() {
            append(&home.join(".janus"), &mut text)?;
        }
        for directory in directories {
            append(directory, &mut text)?;
        }
        Ok(text)
    }
}
fn append(directory: &Path, text: &mut String) -> Result<(), String> {
    // Open the files through the directory so a link swapped in after a check
    // cannot lead outside it: cap-std refuses any path that escapes the directory.
    let Ok(dir) = Dir::open_ambient_dir(directory, ambient_authority()) else {
        return Ok(());
    };
    let unreadable = || -> String { t!("无法读取 AGENTS.md", "Cannot read AGENTS.md").into() };
    for name in ["AGENTS.override.md", "AGENTS.md"] {
        let file = match super::open_inside(&dir, directory, Path::new(name)) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) if super::escapes(&dir, Path::new(name), &error) => {
                return Err(t!(
                    "AGENTS.md 符号链接越过其作用域",
                    "The AGENTS.md symbolic link escapes its scope"
                )
                .into());
            }
            Err(_) => return Err(unreadable()),
        };
        let metadata = file.metadata().map_err(|_| unreadable())?;
        if !metadata.is_file() {
            continue;
        }
        if metadata.len() > LIMIT || text.len() as u64 + metadata.len() > BUDGET {
            return Err(too_large());
        }
        let mut content = String::new();
        file.take(LIMIT + 1)
            .read_to_string(&mut content)
            .map_err(|_| t!("AGENTS.md 不是有效 UTF-8", "AGENTS.md is not valid UTF-8"))?;
        if content.len() as u64 > LIMIT || (text.len() + content.len()) as u64 > BUDGET {
            return Err(too_large());
        }
        text.push_str(&format!(
            "\nInstructions from {} (scope: {} and its descendants):\n{}\n",
            directory.join(name).display(),
            directory.display(),
            content
        ));
        return Ok(());
    }
    Ok(())
}

const LIMIT: u64 = 65_536;
const BUDGET: u64 = 131_072;

fn too_large() -> String {
    t!(
        "项目指令超过 128 KiB 总预算或 64 KiB 单文件限制",
        "The project instructions exceed the 128 KiB total budget or the 64 KiB per-file limit"
    )
    .into()
}
