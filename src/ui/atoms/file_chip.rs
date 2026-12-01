use crate::ui::theme::{self, trace_body_font_size};
use eframe::egui::{self, Color32, FontId, Response, Stroke};

pub(crate) fn file_chip(
    ui: &mut egui::Ui,
    id: egui::Id,
    file: &str,
    added: usize,
    removed: usize,
    selected: bool,
) -> Response {
    let colors = theme::palette(ui.ctx());
    let font = FontId::monospace(trace_body_font_size(ui.ctx()) - 1.);
    let color = ui.visuals().text_color();
    let plus =
        ui.painter()
            .layout_no_wrap(format!("+{added}"), font.clone(), colors.diff_added_text());
    let minus = (removed > 0).then(|| {
        ui.painter().layout_no_wrap(
            format!("−{removed}"),
            font.clone(),
            colors.diff_removed_text(),
        )
    });
    let counts_width = plus.size().x
        + minus
            .as_ref()
            .map(|galley| galley.size().x + 8.)
            .unwrap_or_default();
    let name_width = ui
        .painter()
        .layout_no_wrap(file.into(), font.clone(), color)
        .size()
        .x;
    let width = (name_width + counts_width + 24.).min(ui.max_rect().width());
    let (_, rect) = ui.allocate_space(egui::vec2(width, 28.));
    let response = ui.interact(rect, id, egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Button,
            ui.is_enabled(),
            selected,
            format!("{file} +{added} −{removed}"),
        )
    });
    ui.painter().rect_filled(
        rect.translate(egui::vec2(0., 1.)),
        colors.radius,
        Color32::from_black_alpha(5),
    );
    ui.painter().rect_filled(
        rect,
        colors.radius,
        if response.hovered() || response.has_focus() || selected {
            colors.neutral(248)
        } else {
            colors.main
        },
    );
    ui.painter().rect_stroke(
        rect,
        colors.radius,
        Stroke::new(ui.ctx().pixels_per_point().recip(), colors.neutral(233)),
        egui::StrokeKind::Inside,
    );
    let mut job = egui::text::LayoutJob::simple_singleline(file.into(), font, color);
    job.wrap.max_width = (width - counts_width - 24.).max(0.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let name = ui.fonts(|fonts| fonts.layout_job(job));
    let center = rect.left_center();
    ui.painter()
        .galley(center + egui::vec2(8., -name.size().y / 2.), name, color);
    let x = rect.right() - 8. - counts_width;
    ui.painter().galley(
        egui::pos2(x, center.y - plus.size().y / 2.),
        plus.clone(),
        colors.diff_added_text(),
    );
    if let Some(minus) = minus {
        ui.painter().galley(
            egui::pos2(x + plus.size().x + 8., center.y - minus.size().y / 2.),
            minus,
            colors.diff_removed_text(),
        );
    }
    response
}
