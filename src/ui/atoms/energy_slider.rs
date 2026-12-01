use crate::ui::theme;
use eframe::egui::{self, Color32, Response, Stroke};

/// Discrete slider with a filled energy rail; retains egui's keyboard and
/// accessibility handling, while sharing no demo timers or synthetic state.
pub(crate) fn energy_slider(ui: &mut egui::Ui, value: &mut f32, steps: usize) -> Response {
    let width = ui.available_width();
    let response = ui
        .scope(|ui| {
            let style = ui.style_mut();
            style.spacing.slider_width = width;
            style.visuals.selection.bg_fill = Color32::TRANSPARENT;
            for visuals in [
                &mut style.visuals.widgets.inactive,
                &mut style.visuals.widgets.hovered,
                &mut style.visuals.widgets.active,
                &mut style.visuals.widgets.noninteractive,
            ] {
                visuals.bg_fill = Color32::TRANSPARENT;
                visuals.weak_bg_fill = Color32::TRANSPARENT;
                visuals.bg_stroke = Stroke::NONE;
                visuals.fg_stroke = Stroke::NONE;
            }
            ui.add(
                egui::Slider::new(value, 0. ..=steps.saturating_sub(1) as f32)
                    .step_by(1.)
                    .show_value(false),
            )
        })
        .inner;
    let ratio = if steps > 1 {
        *value / (steps - 1) as f32
    } else {
        1.
    };
    let ratio = ui
        .ctx()
        .animate_value_with_time(response.id.with("energy"), ratio, 0.14)
        .clamp(0., 1.);
    let rail = egui::Rect::from_center_size(
        response.rect.center(),
        egui::vec2(response.rect.width() - 4., 8.),
    );
    let colors = theme::palette(ui.ctx());
    ui.painter().rect_filled(rail, 4., colors.neutral(229));
    let color = colors.energy(ratio);
    let filled = egui::Rect::from_min_size(
        rail.min,
        egui::vec2(egui::lerp(8. ..=rail.width(), ratio), rail.height()),
    );
    ui.painter().rect_filled(filled, 4., color);
    // A slim rectangular marker keeps the track readable without a round knob.
    let marker = egui::Rect::from_center_size(
        egui::pos2(filled.right() - 2., rail.center().y),
        egui::vec2(3., 14.),
    );
    ui.painter().rect_filled(marker, 1., color);
    response
}
