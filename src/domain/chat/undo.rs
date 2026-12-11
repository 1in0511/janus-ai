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
pub(super) const UNDO_STEP: &str = "undo:";

impl Chat {
    /// The file changes the reply at `position` made, oldest first.
    pub(crate) fn file_changes(&self, position: usize) -> Vec<FileChange> {
        self.traces
            .iter()
            .filter(|trace| trace.message == position)
            .flat_map(|trace| &trace.steps)
            .filter(|step| !step.id.starts_with(UNDO_STEP))
            .flat_map(|step| step.change.iter().chain(&step.changes))
            .cloned()
            .collect()
    }

    /// The files put back by undoing the reply at `position`, once it has been undone.
    pub(crate) fn undone_files(&self, position: usize) -> Option<Vec<&str>> {
        let step = self
            .traces
            .iter()
            .filter(|trace| trace.message == position)
            .flat_map(|trace| &trace.steps)
            .find(|step| step.id.starts_with(UNDO_STEP))?;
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
        self.undone_files(position).is_none() && !self.file_changes(position).is_empty()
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
            tf!("还原 {} 个文件", "{} files restored", restored.len())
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
