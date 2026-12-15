use super::{Icon, icon::draw_icon_sized};
use crate::ui::theme::{self, trace_body_font_size};
use eframe::egui::{self, Color32, FontId, Response, Stroke};

pub(crate) struct ToolRow<'a> {
    pub icon: Icon,
    pub label: &'a str,
    pub chip: &'a str,
    pub mono: bool,
    pub open: bool,
    pub running: bool,
    pub failed: bool,
    /// Stopped before it finished: its icon is the stop mark.
    pub stopped: bool,
}

fn chevron(ui: &egui::Ui, center: egui::Pos2, openness: f32, color: Color32) {
    let rotate = egui::emath::Rot2::from_angle((openness - 1.) * std::f32::consts::FRAC_PI_2);
    ui.painter().add(egui::Shape::line(
        [
            egui::vec2(-3., -1.5),
            egui::vec2(0., 1.5),
            egui::vec2(3., -1.5),
        ]
        .map(|point| center + rotate * point)
        .to_vec(),
        Stroke::new(1.3_f32, color),
    ));
}

fn text(ui: &egui::Ui, label: &str, font: FontId, color: Color32, rect: egui::Rect) {
    let mut job = egui::text::LayoutJob::simple_singleline(label.into(), font, color);
    job.wrap.max_width = rect.width().max(0.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.fonts(|fonts| fonts.layout_job(job));
    ui.painter().galley(
        rect.left_center() - egui::vec2(0., galley.size().y / 2.),
        galley,
        color,
    );
}

pub(crate) fn tool_group_header(
    ui: &mut egui::Ui,
    label: &str,
    open: bool,
    openness: f32,
) -> Response {
    let color = theme::palette(ui.ctx()).neutral(110);
    let font = FontId::proportional(trace_body_font_size(ui.ctx()));
    let width = (ui
        .painter()
        .layout_no_wrap(label.into(), font.clone(), color)
        .size()
        .x
        + 24.)
        .min(ui.available_width());
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 26.), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::CollapsingHeader,
            ui.is_enabled(),
            open,
            label,
        )
    });
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(
            rect.expand2(egui::vec2(4., 0.)),
            theme::palette(ui.ctx()).radius,
            ui.visuals().widgets.hovered.weak_bg_fill,
        );
    }
    chevron(ui, rect.left_center() + egui::vec2(6., 0.), openness, color);
    text(
        ui,
        label,
        font,
        color,
        rect.shrink2(egui::vec2(0., 1.))
            .translate(egui::vec2(18., 0.))
            .intersect(rect),
    );
    response
}

pub(crate) fn tool_row(ui: &mut egui::Ui, props: ToolRow<'_>) -> Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::CollapsingHeader,
            ui.is_enabled(),
            props.open,
            format!("{} {}", props.label, props.chip),
        )
    });
    let hovered = response.hovered() || response.has_focus();
    if hovered {
        ui.painter().rect_filled(
            rect.expand2(egui::vec2(3., 0.)),
            theme::palette(ui.ctx()).radius,
            ui.visuals().widgets.hovered.weak_bg_fill,
        );
    }
    let color = if props.failed {
        theme::palette(ui.ctx()).error_text()
    } else {
        ui.visuals().text_color()
    };
    let muted = if props.failed {
        theme::palette(ui.ctx()).error_text()
    } else {
        theme::palette(ui.ctx()).neutral(155)
    };
    let center = rect.left_center() + egui::vec2(8., 0.);
    let reveal =
        ui.ctx()
            .animate_bool_with_time(response.id.with("chevron"), hovered || props.open, 0.1);
    let rotation = ui
        .ctx()
        .animate_bool_with_time(response.id.with("rotation"), props.open, 0.15);
    if reveal < 1. {
        if props.running {
            let time = ui.input(|input| input.time) as f32;
            let points = (0..14)
                .map(|index| {
                    let angle = time * 6. + index as f32 / 14. * std::f32::consts::TAU * 0.75;
                    center + egui::vec2(angle.cos(), angle.sin()) * 5.
                })
                .collect();
            ui.painter().add(egui::Shape::line(
                points,
                Stroke::new(1.2_f32, muted.gamma_multiply(1. - reveal)),
            ));
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(16));
        } else {
            draw_icon_sized(
                ui,
                if props.stopped {
                    Icon::Stop
                } else {
                    props.icon
                },
                center,
                muted.gamma_multiply(1. - reveal),
                13.,
            );
        }
    }
    if reveal > 0. {
        chevron(ui, center, rotation, muted.gamma_multiply(reveal));
    }
    let font = FontId::proportional(trace_body_font_size(ui.ctx()));
    let label_width = ui
        .painter()
        .layout_no_wrap(props.label.into(), font.clone(), color)
        .size()
        .x
        .min((rect.width() * 0.4).min(180.));
    let label_rect =
        egui::Rect::from_min_size(rect.min + egui::vec2(24., 0.), egui::vec2(label_width, 28.));
    text(ui, props.label, font, color, label_rect);
    let chip_rect = egui::Rect::from_min_max(
        egui::pos2((label_rect.right() + 8.).min(rect.right()), rect.top() + 3.),
        rect.right_bottom() - egui::vec2(0., 3.),
    );
    if chip_rect.width() > 12. {
        let font = if props.mono {
            FontId::monospace(trace_body_font_size(ui.ctx()) - 1.)
        } else {
            FontId::proportional(trace_body_font_size(ui.ctx()) - 1.)
        };
        text(
            ui,
            props.chip,
            font,
            theme::palette(ui.ctx()).neutral(110),
            chip_rect,
        );
    }
    response
}
