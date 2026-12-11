use super::Workspace;

pub(crate) const INSTRUCTIONS_PATH: &str = ".janus/instructions.md";
const MAX_BYTES: usize = 65_536;

impl Workspace {
    pub(crate) fn read_instructions(&self) -> Result<String, String> {
        let dir = self.dir()?;
        let path = super::paths::checked(INSTRUCTIONS_PATH)?;
        match dir.metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(_) => Err("无法读取工作区指令".into()),
            Ok(metadata) if !metadata.is_file() || metadata.len() > MAX_BYTES as u64 => {
                Err("工作区指令必须为不超过 64 KiB 的文本文件".into())
            }
            Ok(_) => dir
                .read_to_string(&path)
                .map_err(|_| "工作区指令不是有效的 UTF-8 文本".into()),
        }
    }

    pub(crate) fn write_instructions(&self, text: &str) -> Result<(), String> {
        if text.len() > MAX_BYTES {
            return Err("工作区指令不能超过 64 KiB".into());
        }
        let dir = self.dir()?;
        let path = super::paths::checked(INSTRUCTIONS_PATH)?;
        if let Some(parent) = path.parent() {
            dir.create_dir_all(parent)
                .map_err(|_| "无法创建工作区配置目录")?;
        }
        dir.write(&path, text)
            .map_err(|_| "无法保存工作区指令".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn instructions_reject_large_files_and_links_outside_the_workspace() {
        let root = crate::workspace::fixture();
        let outside = crate::workspace::fixture();
        let workspace = Workspace::open(&root).unwrap();
        assert!(workspace.read_instructions().unwrap().is_empty());
        assert!(
            workspace
                .write_instructions(&"x".repeat(MAX_BYTES + 1))
                .is_err()
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, root.join(".janus")).unwrap();
            assert!(workspace.write_instructions("must stay inside").is_err());
            assert!(workspace.read_instructions().is_err());
            assert!(!outside.join("instructions.md").exists());
        }
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(outside).unwrap();
    }
}
