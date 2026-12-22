use super::{
    edit::{Places, edited, edited_by, with_mark},
    files,
    seen::Held,
    string,
};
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
    let mut plan: Vec<(PathBuf, FileChange, Places)> = Vec::new();
    for (index, edit) in edits.iter().enumerate() {
        // Which edit failed, among many in several files, is said with why.
        let which = |error: String| {
            let path = edit["path"].as_str().unwrap_or_default();
            tf!(
                "edits[{}]（{}）：{}",
                "edits[{}] ({}): {}",
                index,
                path,
                error
            )
        };
        let relative = string(edit, "path").map_err(which)?;
        let path = workspace.locate(&dir, relative, false).map_err(which)?;
        writable(&path).map_err(which)?;
        // The same file named twice, perhaps in another case on a file system that
        // ignores it, is edited once, each edit on what the earlier ones left.
        if let Some((_, change, places)) = plan.iter_mut().find(|(p, ..)| same_file(&dir, p, &path))
        {
            let edited =
                with_mark(&change.after, |body| edited_by(body, edit, false)).map_err(which)?;
            places.add(&edited);
            change.after = edited.text;
        } else {
            let before = files::read_text(&dir, &path).map_err(which)?;
            let edited = with_mark(&before, |body| edited(body, edit)).map_err(which)?;
            let mut places = Places::default();
            places.add(&edited);
            plan.push((
                path,
                FileChange {
                    path: relative.into(),
                    before: Some(before),
                    after: edited.text,
                },
                places,
            ));
        }
    }
    for (path, change, _) in &plan {
        if files::read_text(&dir, path)?.as_str() != change.before.as_deref().unwrap_or("") {
            return Err(t!(
                "文件在准备补丁时发生变化，请重新读取",
                "The file changed while the patch was being prepared; read it again"
            )
            .into());
        }
    }
    // A write that fails puts back the files already written, so the batch is all or none.
    for (index, (path, change, _)) in plan.iter().enumerate() {
        if let Err(error) = files::replace(&dir, path, &change.after) {
            for (path, change, _) in &plan[..index] {
                let _ = files::replace(&dir, path, change.before.as_deref().unwrap_or(""));
            }
            return Err(error);
        }
    }
    let files: Vec<Value> = plan
        .iter()
        .map(|(path, change, places)| {
            let before = change.before.as_deref().unwrap_or("");
            // Edits say nothing of what else the file holds.
            if workspace.seen.held(path, before.as_bytes()) == Held::AsSeen {
                workspace.seen.saw(path, change.after.as_bytes());
            }
            let mut file = json!({"path":change.path});
            places.tell(before, &change.after, &mut file);
            file
        })
        .collect();
    changes.extend(plan.into_iter().map(|(_, change, _)| change));
    Ok(json!({"patched_files":files.len(),"edits":edits.len(),"files":files}))
}

/// Whether `a` and `b` are one file: the same path, or paths that lead to one file, as
/// two that differ only in case do on a file system that ignores it, and the two
/// Unicode spellings of a name such as `café` do on macOS.
fn same_file(dir: &cap_std::fs::Dir, a: &std::path::Path, b: &std::path::Path) -> bool {
    if a == b {
        return true;
    }
    let alike = a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase();
    match (dir.metadata(a), dir.metadata(b)) {
        // A file with more than one name of its own, a hard link, is written apart under
        // each, as before.
        (Ok(a), Ok(b)) => super::transfer::same_entry(&a, &b) && (alike || one_name(&a)),
        _ => false,
    }
}

/// Whether a file has only one name: then another path that leads to it is another
/// spelling of that name.
#[cfg(unix)]
fn one_name(metadata: &cap_std::fs::Metadata) -> bool {
    use cap_std::fs::MetadataExt;
    metadata.nlink() == 1
}

/// Windows names apart only by case here, which `same_entry` takes on trust.
#[cfg(not(unix))]
fn one_name(_: &cap_std::fs::Metadata) -> bool {
    false
}
