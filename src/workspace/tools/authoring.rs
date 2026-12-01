use super::string;
use crate::{
    domain::changes::FileChange,
    workspace::{Workspace, knowledge::Skill},
};
use serde_json::{Value, json};
use std::{fs, io::Write};

pub(super) fn skill(
    workspace: &Workspace,
    args: &Value,
    changes: &mut Vec<FileChange>,
) -> Result<Value, String> {
    let name = string(args, "name")?;
    let content = skill_document(name, args)?;
    let directory = format!(".janus/skills/{name}");
    let path = workspace.resolve(&directory, true)?;
    if path != workspace.root.join(&directory) {
        return Err("技能目录不能经由符号链接".into());
    }
    fs::create_dir_all(&path).map_err(|e| e.to_string())?;
    let mut staged = tempfile::NamedTempFile::new_in(&path).map_err(|e| e.to_string())?;
    staged
        .write_all(content.as_bytes())
        .map_err(|e| e.to_string())?;
    let relative = format!("{directory}/SKILL.md");
    staged
        .persist_noclobber(path.join("SKILL.md"))
        .map_err(|e| format!("无法新建 Skill {name}：{}", e.error))?;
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
        return Err("请提供非空的技能指令，完整文件最多 64 KiB".into());
    }
    Ok(content)
}
