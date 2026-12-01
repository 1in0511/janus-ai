use crate::workspace::Workspace;
use std::{fs, path::Path};

impl Workspace {
    pub(crate) fn project_instructions(&self, path: &str) -> Result<String, String> {
        let target = self.resolve(path, true)?;
        let directory = if target.is_dir() {
            target.as_path()
        } else {
            target.parent().ok_or("路径无效")?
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
    let path = ["AGENTS.override.md", "AGENTS.md"]
        .into_iter()
        .map(|name| directory.join(name))
        .find(|p| p.is_file());
    let Some(path) = path else {
        return Ok(());
    };
    let canonical = path.canonicalize().map_err(|_| "无法解析 AGENTS.md")?;
    let parent = directory.canonicalize().map_err(|_| "指令目录不存在")?;
    if !canonical.starts_with(&parent) {
        return Err("AGENTS.md 符号链接越过其作用域".into());
    }
    let size = fs::metadata(&canonical)
        .map_err(|_| "无法读取 AGENTS.md")?
        .len();
    if size > 65_536 || text.len() as u64 + size > 131_072 {
        return Err("项目指令超过 128 KiB 总预算或 64 KiB 单文件限制".into());
    }
    let content = fs::read_to_string(&canonical).map_err(|_| "AGENTS.md 不是有效 UTF-8")?;
    text.push_str(&format!(
        "\nInstructions from {} (scope: {} and its descendants):\n{}\n",
        path.display(),
        directory.display(),
        content
    ));
    Ok(())
}
