use super::TooltipExt;
use crate::ui::{layout::control_row, theme};
use eframe::egui::{self, Color32, Response, Stroke};
use std::ops::RangeInclusive;

const HANDLE_ASPECT: f32 = 0.7;
const HANDLE_CORNER: u8 = 3;

pub(super) fn slider_track(
    ui: &mut egui::Ui,
    value: &mut f32,
    range: RangeInclusive<f32>,
    step: f64,
) -> Response {
    let colors = theme::palette(ui.ctx());
    let shadow = ui.painter().add(egui::Shape::Noop);
    let slider = ui
        .scope(|ui| {
            let style = ui.style_mut();
            style.spacing.slider_rail_height = 4.;
            style.visuals.slider_trailing_fill = true;
            style.visuals.handle_shape = egui::style::HandleShape::Rect {
                aspect_ratio: HANDLE_ASPECT,
            };
            style.visuals.selection.bg_fill = colors.neutral(140);
            let widgets = &mut style.visuals.widgets;
            widgets.inactive.bg_fill = colors.neutral(236);
            widgets.inactive.fg_stroke = Stroke::new(1.0_f32, colors.neutral(205));
            widgets.hovered.bg_fill = colors.main;
            widgets.hovered.fg_stroke = Stroke::new(1.0_f32, colors.neutral(180));
            widgets.hovered.expansion = 0.5;
            widgets.active.bg_fill = colors.main;
            widgets.active.fg_stroke = Stroke::new(1.0_f32, colors.neutral(155));
            widgets.active.expansion = 0.5;
            for visuals in [
                &mut widgets.inactive,
                &mut widgets.hovered,
                &mut widgets.active,
                &mut widgets.noninteractive,
            ] {
                visuals.corner_radius = egui::CornerRadius::same(HANDLE_CORNER);
            }
            ui.add(
                egui::Slider::new(value, range.clone())
                    .clamping(egui::SliderClamping::Edits)
                    .step_by(step)
                    .show_value(false),
            )
        })
        .inner;
    if ui.is_rect_visible(slider.rect) && slider.enabled() {
        // Match egui's rectangular handle geometry, keeping the shadow
        // behind its native paint and leaving input handling unchanged.
        let radius = slider.rect.height() / 2.5;
        let half_width = radius * HANDLE_ASPECT;
        let position = egui::remap_clamp(
            *value,
            range.clone(),
            (slider.rect.left() + half_width)..=(slider.rect.right() - half_width),
        );
        let handle = egui::Rect::from_center_size(
            egui::pos2(position, slider.rect.center().y),
            egui::vec2(half_width * 2., radius * 2.),
        );
        ui.painter().set(
            shadow,
            egui::epaint::Shadow {
                offset: [0, 1],
                blur: 4,
                spread: 0,
                color: Color32::from_black_alpha(16),
            }
            .as_shape(handle, HANDLE_CORNER),
        );
    }
    slider
}

pub(crate) fn slider(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    range: RangeInclusive<f32>,
    step: f64,
) -> Response {
    ui.push_id(label, |ui| {
        let font_size = theme::font_size(ui.ctx());
        let label_width = (font_size * 8.).min(ui.available_width() * 0.4);
        let value_width = (font_size * 3.5).max(52.);
        control_row(ui, |ui, row_height| {
            let label_response = ui
                .add_sized(
                    [label_width, row_height],
                    egui::Label::new(label).truncate(),
                )
                .tooltip(label);
            let slider_width =
                (ui.available_width() - value_width - ui.spacing().item_spacing.x).clamp(1., 220.);
            ui.spacing_mut().slider_width = slider_width;
            let slider =
                slider_track(ui, value, range.clone(), step).labelled_by(label_response.id);
            let number = ui
                .add_sized(
                    [value_width, row_height],
                    egui::DragValue::new(value)
                        .speed(step)
                        .range(range)
                        .clamp_existing_to_range(false)
                        .max_decimals(if step < 1. { 2 } else { 0 }),
                )
                .labelled_by(label_response.id);
            slider.union(number)
        })
        .inner
    })
    .inner
}
