use super::{files, string};
use crate::{
    domain::changes::FileChange,
    workspace::{Workspace, paths::writable},
};
use serde_json::{Value, json};
use std::path::PathBuf;

pub(super) fn execute(
    workspace: &Workspace,
    args: &Value,
    changes: &mut Vec<FileChange>,
) -> Result<Value, String> {
    let edits = args
        .get("edits")
        .and_then(Value::as_array)
        .filter(|e| !e.is_empty() && e.len() <= 64)
        .ok_or(t!(
            "edits 必须包含 1 到 64 项文本修改",
            "edits must contain 1 to 64 text edits"
        ))?;
    let dir = workspace.dir()?;
    let mut plan: Vec<(PathBuf, FileChange)> = Vec::new();
    for edit in edits {
        let relative = string(edit, "path")?;
        let path = workspace.locate(&dir, relative, false)?;
        writable(&path)?;
        if let Some((_, change)) = plan.iter_mut().find(|(p, _)| *p == path) {
            change.after = files::edited(&change.after, edit)?;
        } else {
            let before = files::read_text(&dir, &path)?;
            let after = files::edited(&before, edit)?;
            plan.push((
                path,
                FileChange {
                    path: relative.into(),
                    before: Some(before),
                    after,
                },
            ));
        }
    }
    for (path, change) in &plan {
        if files::read_text(&dir, path)?.as_str() != change.before.as_deref().unwrap_or("") {
            return Err(t!(
                "文件在准备补丁时发生变化，请重新读取",
                "The file changed while the patch was being prepared; read it again"
            )
            .into());
        }
    }
    for (path, change) in plan {
        files::replace(&dir, &path, &change.after)?;
        changes.push(change);
    }
    Ok(json!({"patched_files":changes.len(),"edits":edits.len()}))
}
