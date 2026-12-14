use crate::{
    domain::changes::{Diff, LineKind},
    ui::theme,
};
use eframe::egui::{self, Color32, FontId, Frame, Margin, RichText};

const LINE_HEIGHT: f32 = 19.;

pub(super) fn bounds(screen: egui::Rect, anchor: egui::Rect, size: egui::Vec2) -> egui::Rect {
    let safe = screen.shrink(12.);
    let size = size.min(safe.size());
    let x = anchor
        .left()
        .clamp(safe.left(), (safe.right() - size.x).max(safe.left()));
    let below = anchor.bottom() + 6.;
    let y = if below + size.y <= safe.bottom() {
        below
    } else {
        anchor.top() - 6. - size.y
    };
    egui::Rect::from_min_size(
        egui::pos2(
            x,
            y.clamp(safe.top(), (safe.bottom() - size.y).max(safe.top())),
        ),
        size,
    )
}

pub(super) fn show(ui: &egui::Ui, id: egui::Id, path: &str, anchor: egui::Rect, diff: &Diff) {
    let colors = theme::palette(ui.ctx());
    let screen = ui.ctx().screen_rect();
    let limit = (((screen.height() - 96.) / LINE_HEIGHT).floor() as usize).clamp(1, 12);
    let first_change = diff
        .lines
        .iter()
        .position(|line| line.kind != LineKind::Context)
        .unwrap_or(0);
    let start = first_change.saturating_sub(2);
    let end = (start + limit).min(diff.lines.len());
    let omitted = diff.lines.len().saturating_sub(end - start);
    let height = 38. + (end - start) as f32 * LINE_HEIGHT + if omitted > 0 { 22. } else { 0. };
    let bounds = bounds(screen, anchor, egui::vec2(288., height));
    egui::Area::new(id.with("diff-preview"))
        .order(egui::Order::Tooltip)
        .fixed_pos(bounds.min)
        .interactable(false)
        .constrain_to(screen.shrink(12.))
        .fade_in(true)
        .show(ui.ctx(), |ui| {
            let mut frame = theme::floating_frame(ui.ctx());
            frame.corner_radius = egui::CornerRadius::same(10);
            frame.inner_margin = Margin::symmetric(10, 6);
            frame.show(ui, |ui| {
                ui.set_width((bounds.width() - 20.).max(0.));
                ui.spacing_mut().item_spacing = egui::vec2(5., 0.);
                ui.style_mut().override_font_id = Some(FontId::monospace(
                    theme::trace_body_font_size(ui.ctx()) - 1.5,
                ));
                ui.horizontal(|ui| {
                    let mut counts = egui::text::LayoutJob::default();
                    counts.append(
                        &format!("+{}", diff.added),
                        0.,
                        egui::TextFormat::simple(
                            FontId::monospace(theme::trace_body_font_size(ui.ctx()) - 1.5),
                            theme::palette(ui.ctx()).diff_added_text(),
                        ),
                    );
                    if diff.removed > 0 {
                        counts.append(
                            &format!(" −{}", diff.removed),
                            0.,
                            egui::TextFormat::simple(
                                FontId::monospace(theme::trace_body_font_size(ui.ctx()) - 1.5),
                                theme::palette(ui.ctx()).diff_removed_text(),
                            ),
                        );
                    }
                    let count_width = ui.fonts(|fonts| fonts.layout_job(counts.clone())).size().x;
                    ui.add_sized(
                        [(ui.available_width() - count_width - 5.).max(0.), 20.],
                        egui::Label::new(RichText::new(path).color(colors.muted)).truncate(),
                    );
                    ui.label(counts);
                });
                ui.add_space(4.);
                ui.separator();
                ui.add_space(3.);
                for line in &diff.lines[start..end] {
                    let (fill, color) = match line.kind {
                        LineKind::Added => (
                            colors.diff_added_background(),
                            theme::palette(ui.ctx()).diff_added_text(),
                        ),
                        LineKind::Removed => (
                            colors.diff_removed_background(),
                            theme::palette(ui.ctx()).diff_removed_text(),
                        ),
                        LineKind::Context => (Color32::TRANSPARENT, colors.text),
                    };
                    Frame::NONE.fill(fill).show(ui, |ui| {
                        ui.add_sized(
                            [ui.available_width(), LINE_HEIGHT],
                            egui::Label::new(
                                RichText::new(
                                    diff.source[line.range.clone()].trim_end_matches('\n'),
                                )
                                .monospace()
                                .size(theme::trace_body_font_size(ui.ctx()) - 1.5)
                                .color(color),
                            )
                            .truncate(),
                        );
                    });
                }
                if omitted > 0 {
                    ui.add_space(3.);
                    ui.add(
                        egui::Label::new(
                            RichText::new({
                                let lines = crate::i18n::count(omitted, "more line", "more lines");
                                tf!(
                                    "另有 {omitted} 行，点击标签展开完整改动",
                                    "{lines}. Click the label to see the full change."
                                )
                            })
                            .size(theme::trace_body_font_size(ui.ctx()) - 1.5)
                            .color(colors.muted),
                        )
                        .truncate(),
                    );
                }
            });
        });
}
