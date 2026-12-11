use super::string;
use crate::{
    domain::changes::FileChange,
    workspace::{Workspace, knowledge::Skill},
};
use serde_json::{Value, json};
use std::path::Path;

pub(super) fn skill(
    workspace: &Workspace,
    args: &Value,
    changes: &mut Vec<FileChange>,
) -> Result<Value, String> {
    let name = string(args, "name")?;
    let content = skill_document(name, args)?;
    let directory = format!(".janus/skills/{name}");
    let dir = workspace.dir()?;
    let path = super::super::paths::checked(&directory)?;
    dir.create_dir_all(&path).map_err(|e| e.to_string())?;
    // The skill directory is never reached through a link, even one inside the workspace.
    let mut level = std::path::PathBuf::new();
    for part in path.components() {
        level.push(part);
        if dir
            .symlink_metadata(&level)
            .map_or(true, |m| super::super::paths::is_entry_link(&m))
        {
            return Err(t!(
                "技能目录不能经由符号链接",
                "The skill directory cannot go through a symbolic link"
            )
            .into());
        }
    }
    let relative = format!("{directory}/SKILL.md");
    let target = Path::new(&relative);
    let staged = super::files::stage(&dir, target, &content)?;
    super::transfer::rename_exclusive(&dir, &staged, target).map_err(|error| {
        let _ = dir.remove_file(&staged);
        tf!(
            "无法新建 Skill {name}：{error}",
            "Cannot create the skill {name}: {error}"
        )
    })?;
    changes.push(FileChange {
        path: relative.clone(),
        before: None,
        after: content,
    });
    Ok(json!({"name":name,"path":relative,"created":true}))
}

fn skill_document(name: &str, args: &Value) -> Result<String, String> {
    let description = string(args, "description")?.trim();
    let body = string(args, "instructions")?.trim();
    Skill::validate_metadata(name, description)?;
    let quoted = serde_json::to_string(description).map_err(|e| e.to_string())?;
    let content = format!("---\nname: \"{name}\"\ndescription: {quoted}\n---\n\n{body}\n");
    if body.is_empty() || content.len() > 65_536 {
        return Err(t!(
            "请提供非空的技能指令，完整文件最多 64 KiB",
            "Provide non-empty skill instructions; the complete file is at most 64 KiB"
        )
        .into());
    }
    Ok(content)
}
