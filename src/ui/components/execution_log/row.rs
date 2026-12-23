use crate::domain::tool::ToolIcon;
use crate::{
    domain::{
        changes::FileChange,
        execution::{Step, StepKind, StepStatus},
    },
    ui::{atoms::Icon, content, theme},
};
use eframe::egui::{self, FontId, TextFormat, text::LayoutJob};

pub(super) struct Row {
    pub icon: Icon,
    pub label: String,
    pub chip: String,
    pub mono: bool,
    pub note: LayoutJob,
}

/// From when on the time a step takes is told.
const LONG: u64 = 3_000;

/// Whether a step has a line of its own. What a model call did shows in what it wrote and
/// in the tools it called, so it has one only for what it thought, when it failed, and
/// while the reader waits for it: `awaited`, with nothing after it yet.
pub(crate) fn has_row(step: &Step, awaited: bool) -> bool {
    step.kind == StepKind::Tool
        || step.status == StepStatus::Failed
        || thinking(step).is_some()
        || is_awaited(step, awaited)
}

/// Whether the reader waits for the model to say or do something.
pub(super) fn is_awaited(step: &Step, awaited: bool) -> bool {
    awaited && step.kind == StepKind::Model && step.status == StepStatus::Running
}

/// What the model thought in this step.
pub(super) fn thinking(step: &Step) -> Option<&str> {
    if step.thinking.is_empty() {
        step.reasoning_content.as_deref()
    } else {
        Some(step.thinking.as_str())
    }
    .filter(|text| !text.trim().is_empty())
}

pub(super) fn describe(ui: &egui::Ui, step: &Step) -> Row {
    let note = note(ui, step);
    if step.kind == StepKind::Model {
        return Row {
            icon: Icon::Sparkle,
            label: match step.status {
                StepStatus::Running => step.detail.clone(),
                _ => t!("模型响应", "Model response").into(),
            },
            chip: String::new(),
            mono: false,
            note,
        };
    }
    if let Some(display) = &step.display {
        return Row {
            icon: match display.icon {
                ToolIcon::Document => Icon::Document,
                ToolIcon::Folder => Icon::Folder,
                ToolIcon::Edit => Icon::Edit,
                ToolIcon::Terminal => Icon::Terminal,
                ToolIcon::Sparkle => Icon::Sparkle,
            },
            label: display.label.clone(),
            chip: display.chip.clone(),
            mono: display.mono,
            note,
        };
    }
    // Historical records predate structured presentation. Keep a neutral fallback.
    let (label, target) = step.title.split_once(" · ").unwrap_or((&step.title, ""));
    Row {
        icon: Icon::Document,
        label: label.into(),
        chip: target.into(),
        mono: !target.is_empty(),
        note,
    }
}

/// What came of a step, for the end of its line: the lines it changed, or a few words of
/// its result, or why it failed; and how long it took, where that was long.
fn note(ui: &egui::Ui, step: &Step) -> LayoutJob {
    let colors = theme::palette(ui.ctx());
    let size = theme::trace_body_font_size(ui.ctx()) - 1.;
    let mut job = LayoutJob::default();
    let mut add = |text: &str, color| {
        if !text.is_empty() {
            let space = if job.is_empty() { 0. } else { 6. };
            let format = TextFormat::simple(FontId::proportional(size), color);
            job.append(text, space, format);
        }
    };
    let weak = colors.neutral(150);
    if step.status == StepStatus::Failed {
        let told = step.display.as_ref().map_or("", |display| &display.note);
        let why = if told.is_empty() { &step.detail } else { told };
        add(why.lines().next().unwrap_or_default(), colors.error_text());
    } else {
        let (added, removed) = lines_changed(ui, step);
        if added > 0 {
            add(&format!("+{added}"), colors.diff_added_text());
        }
        if removed > 0 {
            add(&format!("−{removed}"), colors.diff_removed_text());
        }
        if let (0, 0, Some(display)) = (added, removed, &step.display) {
            add(&display.note, weak);
        }
    }
    let elapsed = step.elapsed_ms();
    if elapsed >= LONG && step.started_at > 0 {
        add(&duration(elapsed), weak);
        if step.status == StepStatus::Running {
            let second = std::time::Duration::from_millis(1000 - elapsed % 1000);
            ui.ctx().request_repaint_after(second);
        }
    }
    job
}

/// How many lines a step added and removed, without those that only went to another file
/// with all of theirs.
fn lines_changed(ui: &egui::Ui, step: &Step) -> (usize, usize) {
    let changes = || step.change.iter().chain(&step.changes);
    if changes().next().is_none() {
        return (0, 0);
    }
    // Counted once: whole files are compared for it.
    let key = ui.id().with(("lines-changed", step.finished_at));
    let counted = ui.data(|data| data.get_temp::<(usize, usize)>(key));
    counted.unwrap_or_else(|| {
        let stayed = changes().filter(|change| !changes().any(|other| moved(change, other)));
        let counts = stayed.fold((0, 0), |(added, removed), change| {
            let before = change.before.as_deref().unwrap_or_default();
            let diff = content::text_diff(ui, before, &change.after);
            (added + diff.added, removed + diff.removed)
        });
        ui.data_mut(|data| data.insert_temp(key, counts));
        counts
    })
}

/// Whether two changes are the two halves of a file's move, which is recorded as a file
/// that went and one that came with the same text.
fn moved(one: &FileChange, other: &FileChange) -> bool {
    let halves = |from: &FileChange, to: &FileChange| {
        from.after.is_empty() && to.before.is_none() && from.before.as_ref() == Some(&to.after)
    };
    halves(one, other) || halves(other, one)
}

/// A time the way a clock is read: `8 s`, `2 m 5 s`, `1 h 3 m`.
pub(super) fn duration(ms: u64) -> String {
    let seconds = ms / 1000;
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, 0, seconds) => tf!("{seconds} 秒", "{seconds} s"),
        (0, minutes, seconds) => tf!("{minutes} 分 {seconds} 秒", "{minutes} m {seconds} s"),
        (hours, minutes, _) => tf!("{hours} 小时 {minutes} 分", "{hours} h {minutes} m"),
    }
}
