use crate::{
    domain::changes::{Diff, LineKind},
    ui::theme::{self, code_font_size},
};
use eframe::egui;
use std::sync::Arc;

#[cfg(test)]
pub(in crate::ui::content) use crate::ui::theme::{
    DIFF_ADDED_BACKGROUND as ADDED_BACKGROUND, DIFF_ADDED_TEXT as ADDED_TEXT,
    DIFF_REMOVED_BACKGROUND as REMOVED_BACKGROUND, DIFF_REMOVED_TEXT as REMOVED_TEXT,
};
#[derive(Default)]
pub(super) struct DiffComputer;

impl egui::cache::ComputerMut<(&str, &str), Arc<Diff>> for DiffComputer {
    fn compute(&mut self, (before, after): (&str, &str)) -> Arc<Diff> {
        Arc::new(Diff::between(before, after))
    }
}

pub(super) fn diff_layout(ui: &egui::Ui, diff: &Diff) -> egui::text::LayoutJob {
    let colors = theme::palette(ui.ctx());
    let mut job = egui::text::LayoutJob::default();
    for line in &diff.lines {
        let color = match line.kind {
            LineKind::Added => colors.diff_added_text(),
            LineKind::Removed => colors.diff_removed_text(),
            LineKind::Context => ui.visuals().text_color(),
        };
        job.append(
            &diff.source[line.range.clone()],
            0.,
            egui::TextFormat::simple(egui::FontId::monospace(code_font_size(ui.ctx())), color),
        );
    }
    job
}
