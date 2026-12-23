use super::{Icon, icon::draw_icon_sized};
use crate::ui::theme::{self, trace_body_font_size};
use eframe::egui::{self, Color32, FontId, Response, Stroke, text::LayoutJob};
use std::sync::Arc;

/// Where a row's text starts, after its icon.
const TEXT: f32 = 24.;
const GAP: f32 = 8.;

pub(crate) struct ToolRow<'a> {
    pub icon: Icon,
    pub label: &'a str,
    pub chip: &'a str,
    pub mono: bool,
    /// What came of it, after the chip.
    pub note: LayoutJob,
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
    let job = LayoutJob::simple_singleline(label.into(), font, color);
    let galley = line(ui, job, rect.width());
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

/// One line of `job`, cut with an ellipsis where it is wider than `width`.
fn line(ui: &egui::Ui, mut job: LayoutJob, width: f32) -> Arc<egui::Galley> {
    job.wrap.max_width = width.max(0.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    ui.fonts(|fonts| fonts.layout_job(job))
}

/// The widths of a row's three texts, `[label, chip, note]` wide by themselves, in `room`:
/// all of each where there is room, or else the label up to half of it, and the note half
/// of what is left unless the chip needs less.
fn widths([label, chip, note]: [f32; 3], room: f32) -> [f32; 3] {
    let gaps = GAP * [chip, note].iter().filter(|&&width| width > 0.).count() as f32;
    let room = (room - gaps).max(0.);
    if label + chip + note <= room {
        return [label, chip, note];
    }
    let label = match chip + note > 0. {
        true => label.min(room / 2.),
        false => room,
    };
    let rest = room - label;
    let note = note.min((rest / 2.).max(rest - chip));
    [label, chip.min(rest - note), note]
}

/// A line for one step of a reply, as wide as what it says. A click opens it.
pub(crate) fn tool_row(ui: &mut egui::Ui, props: ToolRow<'_>) -> Response {
    let colors = theme::palette(ui.ctx());
    let color = if props.failed {
        colors.error_text()
    } else {
        ui.visuals().text_color()
    };
    let size = trace_body_font_size(ui.ctx());
    let single = |text: &str, font, color| LayoutJob::simple_singleline(text.into(), font, color);
    let label = single(props.label, FontId::proportional(size), color);
    let chip_font = match props.mono {
        true => FontId::monospace(size - 1.),
        false => FontId::proportional(size - 1.),
    };
    let chip = single(props.chip, chip_font, colors.neutral(110));
    let note = props.note;
    let state = match (props.running, props.failed, props.stopped) {
        (true, ..) => t!("进行中", "running"),
        (_, true, _) => t!("失败", "failed"),
        (_, _, true) => t!("已停止", "stopped"),
        _ => "",
    };
    let name = [props.label, props.chip, note.text.trim(), state]
        .into_iter()
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let texts = [label, chip, note];
    let natural = [0, 1, 2].map(|i| line(ui, texts[i].clone(), f32::INFINITY).size().x);
    let widths = widths(natural, ui.available_width() - TEXT - 6.);
    let galleys = texts.map({
        let mut widths = widths.into_iter();
        move |job| (job, widths.next().unwrap_or_default())
    });
    let taken: f32 = widths
        .iter()
        .filter(|&&width| width > 0.)
        .map(|w| w + GAP)
        .sum();
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2((TEXT + taken).min(ui.available_width()), 28.),
        egui::Sense::click(),
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::CollapsingHeader,
            ui.is_enabled(),
            props.open,
            &name,
        )
    });
    let hovered = response.hovered() || response.has_focus();
    if hovered {
        ui.painter().rect_filled(
            rect.expand2(egui::vec2(3., 0.)),
            colors.radius,
            ui.visuals().widgets.hovered.weak_bg_fill,
        );
    }
    let muted = if props.failed {
        colors.error_text()
    } else {
        colors.neutral(155)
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
    let mut left = rect.left() + TEXT;
    for (job, width) in galleys {
        if width <= 0. {
            continue;
        }
        let galley = line(ui, job, width + 0.5);
        let at = egui::pos2(left, rect.center().y - galley.size().y / 2.);
        ui.painter().galley(at, galley, color);
        left += width + GAP;
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_texts_of_a_row_share_its_width() {
        // Room for all.
        assert_eq!(widths([60., 200., 40.], 400.), [60., 200., 40.]);
        // A long command gives way to a short note, a long error to half of what is left.
        assert_eq!(widths([60., 900., 40.], 416.), [60., 300., 40.]);
        assert_eq!(widths([60., 900., 900.], 416.), [60., 170., 170.]);
        // A short path leaves the rest to the error.
        assert_eq!(widths([60., 40., 900.], 416.), [60., 40., 300.]);
        // A label alone may take the whole line, and nothing is ever negative.
        assert_eq!(widths([900., 0., 0.], 400.), [400., 0., 0.]);
        for room in [0., 5., 30.] {
            let shared = widths([60., 90., 90.], room);
            assert!(shared.iter().all(|&width| width >= 0.), "{shared:?}");
            assert!(shared.iter().sum::<f32>() <= room, "{shared:?}");
        }
    }
}
