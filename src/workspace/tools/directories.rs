use super::{flag, string};
use crate::workspace::{
    Workspace,
    paths::{denied, is_entry_link, writable},
};
use serde_json::{Value, json};

pub(super) fn execute(workspace: &Workspace, name: &str, args: &Value) -> Result<Value, String> {
    let relative = string(args, "path")?;
    let dir = workspace.dir()?;
    if name == "delete_directory" {
        let path = workspace.locate_entry(&dir, relative, false)?;
        writable(&path)?;
        if !dir
            .symlink_metadata(&path)
            .is_ok_and(|m| m.is_dir() && !is_entry_link(&m))
        {
            return Err("只能删除普通目录".into());
        }
        if flag(args, "recursive") {
            dir.remove_dir_all(&path)
        } else {
            dir.remove_dir(&path)
        }
        .map_err(|error| format!("删除目录失败：{error}"))?;
        return Ok(json!({"path":relative,"deleted":true}));
    }
    if name == "create_directory" {
        // Every missing level is created inside the workspace.
        let path = workspace.locate_tree(&dir, relative)?;
        writable(&path)?;
        dir.create_dir_all(&path)
            .map_err(|error| denied(&error, &format!("创建目录失败：{error}")))?;
        return Ok(json!({"path":relative,"created":true}));
    }
    let mut all = Vec::new();
    let offset = args
        .get("offset")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(100_000) as usize;
    let path = workspace.locate(&dir, relative, false)?;
    for entry in dir
        .read_dir(&path)
        .map_err(|error| denied(&error, "无法读取目录"))?
    {
        if all.len() >= 100_000 {
            return Err("目录项目过多，请使用命令工具".into());
        }
        let entry = entry.map_err(|_| "无法读取目录项")?;
        let kind = entry.file_type().map_err(|_| "无法读取目录项类型")?;
        all.push(json!({"name":entry.file_name().to_string_lossy(),"type":if kind.is_symlink() {"symlink"} else if kind.is_dir() {"directory"} else {"file"}}));
    }
    all.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    let total = all.len();
    let entries: Vec<_> = all.into_iter().skip(offset).take(200).collect();
    let next = offset + entries.len();
    let mut page =
        json!({"entries":entries,"offset":offset,"total_entries":total,"truncated":next<total});
    if next < total {
        page["next_page_arguments"] = json!({"path":relative,"offset":next});
    }
    Ok(page)
}
