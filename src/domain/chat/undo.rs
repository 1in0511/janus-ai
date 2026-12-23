//! Undoing the file changes of a reply. The undo is recorded as a step of the reply,
//! which shows what it restored and keeps it from being undone twice; later requests
//! are told which files are back as they were.
use super::Chat;
use crate::domain::{
    changes::FileChange,
    execution::{Step, StepKind, StepStatus},
    tool::{ToolDisplay, ToolIcon},
};

/// The id of an undo step starts with this, which keeps it apart from the model's own
/// tool calls.
pub(crate) const UNDO_STEP: &str = "undo:";

/// What undoing a reply cannot put back, for the question before it.
#[derive(Default, Debug, PartialEq)]
pub(crate) struct UndoReach {
    /// Some changes were found by comparing the workspace before and after a command,
    /// so they include edits made by anyone while it ran.
    pub from_command: bool,
    /// Changed files that were not recorded: binary, too large, Git-ignored, new or past
    /// the limits.
    pub left: usize,
    /// Of those deleted or written over, how many were copied to the kept-files folder.
    pub kept: usize,
    /// A command ran where its changes could not be recorded at all.
    pub unrecorded: bool,
}

impl Chat {
    /// Whether undoing may put back what `step` changed: a change of the reply's own,
    /// not an imported one, made in the workspace the chat is in now.
    fn undoable(&self, step: &Step) -> bool {
        !step.id.starts_with(UNDO_STEP)
            && !step.imported
            && step
                .workspace
                .as_ref()
                .is_none_or(|made| self.workspace.as_ref() == Some(made))
    }

    /// The file changes the reply at `position` made, oldest first.
    pub(crate) fn file_changes(&self, position: usize) -> Vec<FileChange> {
        self.traces
            .iter()
            .filter(|trace| trace.message == position)
            .flat_map(|trace| &trace.steps)
            .filter(|step| self.undoable(step))
            .flat_map(|step| step.change.iter().chain(&step.changes))
            .cloned()
            .collect()
    }

    /// What undoing the reply at `position` leaves as it is: whether some of its changes
    /// came from commands, which record whatever changed while they ran, by anyone, and
    /// how many changed files it could not record, with whether a command recorded none.
    pub(crate) fn undo_reach(&self, position: usize) -> UndoReach {
        let mut reach = UndoReach::default();
        for step in self
            .traces
            .iter()
            .filter(|trace| trace.message == position)
            .flat_map(|trace| &trace.steps)
            .filter(|step| !step.id.starts_with(UNDO_STEP))
        {
            let Ok(output) = serde_json::from_str::<serde_json::Value>(&step.output) else {
                continue;
            };
            let recorded = step.change.is_some() || !step.changes.is_empty();
            reach.from_command |= recorded && output.get("files_changed").is_some();
            reach.left += output
                .get("not_undoable")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0) as usize;
            // Copies counted only while they are still there: they go after a week.
            let kept_in = output.get("kept_in").and_then(serde_json::Value::as_str);
            if kept_in.is_some_and(|place| std::path::Path::new(place).is_dir()) {
                reach.kept += output
                    .get("kept_copies")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0) as usize;
            }
            reach.unrecorded |= output
                .get("changes_unrecorded")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
        }
        reach
    }

    /// The files put back by undoing the reply at `position`, once it has been undone.
    /// An undo that put none back, as when an editor held every file locked, does not
    /// count: it can be tried again.
    pub(crate) fn undone_files(&self, position: usize) -> Option<Vec<&str>> {
        let step = self
            .traces
            .iter()
            .filter(|trace| trace.message == position)
            .flat_map(|trace| &trace.steps)
            .find(|step| {
                step.id.starts_with(UNDO_STEP)
                    && (step.change.is_some() || !step.changes.is_empty())
            })?;
        let mut files: Vec<&str> = Vec::new();
        for change in step.change.iter().chain(&step.changes) {
            if !files.contains(&change.path.as_str()) {
                files.push(&change.path);
            }
        }
        Some(files)
    }

    /// Whether the reply at `position` changed files that undoing could put back.
    pub(crate) fn can_undo(&self, position: usize) -> bool {
        // Asked for every reply drawn, every frame: it copies none of the changes.
        self.undone_files(position).is_none()
            && self
                .traces
                .iter()
                .filter(|trace| trace.message == position)
                .flat_map(|trace| &trace.steps)
                .filter(|step| self.undoable(step))
                .any(|step| step.change.is_some() || !step.changes.is_empty())
    }

    /// The request that wrote the reply at `position`: a copy of the chat, continued
    /// in a new one, holds the same reply under the same request.
    pub(crate) fn reply_request(&self, position: usize) -> Option<u64> {
        self.traces
            .iter()
            .rfind(|trace| trace.message == position)
            .map(|trace| trace.request)
    }

    /// Records undoing the reply at `position`: `changes` are what undoing changed and
    /// `skipped` the files it left alone, with why.
    pub(crate) fn record_undo(
        &mut self,
        position: usize,
        changes: Vec<FileChange>,
        skipped: Vec<(String, String)>,
    ) {
        let Some(request) = self
            .traces
            .iter()
            .rfind(|trace| trace.message == position)
            .map(|trace| trace.request)
        else {
            return;
        };
        let mut restored: Vec<&str> = Vec::new();
        for change in &changes {
            if !restored.contains(&change.path.as_str()) {
                restored.push(&change.path);
            }
        }
        let label = t!("撤销文件改动", "Undo file changes");
        let mut step = Step::new(
            format!("{UNDO_STEP}{request}"),
            StepKind::Tool,
            label.into(),
        );
        step.arguments = "{}".into();
        step.output = serde_json::json!({
            "restored": restored,
            "skipped": skipped
                .iter()
                .map(|(path, reason)| serde_json::json!({"path": path, "reason": reason}))
                .collect::<Vec<_>>(),
        })
        .to_string();
        let chip = if skipped.is_empty() {
            let count = restored.len();
            let files = crate::i18n::count(count, "file", "files");
            tf!("还原 {count} 个文件", "{files} restored")
        } else {
            tf!(
                "还原 {} 个，跳过 {} 个",
                "{} restored, {} skipped",
                restored.len(),
                skipped.len()
            )
        };
        step.display = Some(ToolDisplay {
            icon: ToolIcon::Edit,
            label: label.into(),
            chip: chip.clone(),
            mono: false,
            note: String::new(),
        });
        step.result_confirmed = true;
        let status = if restored.is_empty() {
            StepStatus::Failed
        } else {
            StepStatus::Completed
        };
        let mut changes = changes.into_iter();
        step.change = changes.next();
        step.changes = changes.collect();
        step.finish(status, chip);
        self.apply_step(request, step.into());
        self.touch();
    }
}
