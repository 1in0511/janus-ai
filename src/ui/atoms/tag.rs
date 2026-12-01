use super::TooltipExt;
use crate::ui::theme;
use eframe::egui;

pub(crate) fn tag(ui: &mut egui::Ui, title: &str, open: bool) -> egui::Response {
    let color = ui.visuals().text_color();
    let font = egui::TextStyle::Button.resolve(ui.style());
    let natural = ui
        .painter()
        .layout_no_wrap(title.into(), font, color)
        .size()
        .x
        + 30.;
    let width = natural.min((ui.available_width() * 0.5).clamp(80., 280.));
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 24.), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), title)
    });
    let shade = if open || response.hovered() || response.has_focus() {
        240
    } else {
        247
    };
    ui.painter()
        .rect_filled(rect, 5., theme::palette(ui.ctx()).neutral(shade));
    let galley = egui::WidgetText::from(title).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        (width - 30.).max(0.),
        egui::TextStyle::Button,
    );
    let position = rect.left_center() + egui::vec2(6., -galley.size().y / 2.);
    ui.painter().galley(position, galley, color);
    let center = rect.right_center() - egui::vec2(10., 0.);
    let direction = if open { -1. } else { 1. };
    ui.painter().add(egui::Shape::line(
        vec![
            center + egui::vec2(-3., -1.5 * direction),
            center + egui::vec2(0., 1.5 * direction),
            center + egui::vec2(3., -1.5 * direction),
        ],
        egui::Stroke::new(1.0_f32, ui.visuals().weak_text_color()),
    ));
    response.tooltip(title)
}
