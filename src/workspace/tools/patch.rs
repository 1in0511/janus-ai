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
        // The same file named twice, perhaps in another case on a file system that
        // ignores it, is edited once, each edit on what the earlier ones left.
        if let Some((_, change)) = plan.iter_mut().find(|(p, _)| same_file(&dir, p, &path)) {
            change.after = files::edited_by(&change.after, edit, false)?;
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
    // A write that fails puts back the files already written, so the batch is all or none.
    for (index, (path, change)) in plan.iter().enumerate() {
        if let Err(error) = files::replace(&dir, path, &change.after) {
            for (path, change) in &plan[..index] {
                let _ = files::replace(&dir, path, change.before.as_deref().unwrap_or(""));
            }
            return Err(error);
        }
    }
    let patched = plan.len();
    changes.extend(plan.into_iter().map(|(_, change)| change));
    Ok(json!({"patched_files":patched,"edits":edits.len()}))
}

/// Whether `a` and `b` are one file: the same path, or, on a file system that ignores
/// case, paths that differ only in case and lead to one file.
fn same_file(dir: &cap_std::fs::Dir, a: &std::path::Path, b: &std::path::Path) -> bool {
    if a == b {
        return true;
    }
    if a.to_string_lossy().to_lowercase() != b.to_string_lossy().to_lowercase() {
        return false;
    }
    match (dir.metadata(a), dir.metadata(b)) {
        (Ok(a), Ok(b)) => super::transfer::same_entry(&a, &b),
        _ => false,
    }
}
