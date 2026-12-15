use crate::{
    domain::execution::{Step, StepStatus},
    ui::{
        atoms::{self, TooltipExt},
        content, theme,
    },
};
use eframe::egui::{self, FontId, Frame, Margin, Stroke};
use std::time::Duration;

#[derive(Clone, Default)]
struct State {
    manual_expanded: Option<bool>,
    was_working: bool,
    settled_at: Option<f64>,
}

fn label(step: &Step) -> String {
    if step.thinking_active() {
        return t!("正在思考", "Thinking").into();
    }
    match step.status {
        StepStatus::Failed if !step.thought_through() => {
            t!("思考中断", "Thinking interrupted").into()
        }
        StepStatus::Stopped if !step.thought_through() => {
            t!("思考已停止", "Thinking stopped").into()
        }
        _ => {
            let elapsed = step.thinking_elapsed_ms();
            if elapsed < 1000 {
                t!("思考完成", "Thinking done").into()
            } else {
                tf!("思考了 {} 秒", "Thought for {} s", elapsed / 1000)
            }
        }
    }
}

pub(super) fn show(
    ui: &mut egui::Ui,
    step: &Step,
    text: &str,
    preview: &mut Option<content::PreviewRequest>,
) {
    let id = ui.id().with("thinking-trace");
    let now = ui.input(|input| input.time);
    let saved = ui.data(|data| data.get_temp::<State>(id));
    let first_frame = saved.is_none();
    let mut state = saved.unwrap_or_default();
    let working = step.thinking_active();
    if state.was_working && !working {
        state.settled_at = Some(now);
    } else if working {
        state.settled_at = None;
    }
    state.was_working = working;
    let expanded = state
        .manual_expanded
        .unwrap_or(match theme::preferences(ui.ctx()).thinking {
            crate::domain::settings::Expansion::Auto => working,
            crate::domain::settings::Expansion::Expanded => true,
            crate::domain::settings::Expansion::Collapsed => false,
        });
    if first_frame && working {
        atoms::openness(ui, id, false);
    }
    let openness = atoms::openness(ui, id, expanded);
    let text_opacity = state
        .settled_at
        .map(|at| ((now - at) / 0.35).clamp(0., 1.) as f32)
        .unwrap_or(1.);

    ui.scope(|ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 4.;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            let response =
                atoms::trace_header(ui, &label(step), working, expanded, openness, text_opacity)
                    .tooltip(&step.detail);
            if response.clicked() {
                state.manual_expanded = Some(!expanded);
                ui.ctx().request_repaint();
            }
            if expanded {
                atoms::copy_button(ui, text, t!("复制思考过程", "Copy thinking"));
            }
        });
        let mut thinking_preview = None;
        atoms::animated_body(ui, id, openness, expanded, |ui| {
            let response = Frame::NONE
                .inner_margin(Margin {
                    left: 24,
                    right: 0,
                    top: 4,
                    bottom: 4,
                })
                .show(ui, |ui| {
                    ui.visuals_mut().override_text_color =
                        Some(theme::palette(ui.ctx()).neutral(110));
                    ui.style_mut().override_font_id =
                        Some(FontId::proportional(theme::trace_body_font_size(ui.ctx())));
                    content::message(ui, text, &mut thinking_preview);
                });
            let rect = response.response.rect;
            let line_height = ui.ctx().animate_value_with_time(
                id.with("line-height"),
                (rect.height() - 2.).max(0.),
                0.5,
            );
            ui.painter().vline(
                rect.left() + 8.,
                (rect.top() - 4.)..=(rect.top() + line_height),
                Stroke::new(1.0_f32, theme::palette(ui.ctx()).border),
            );
        });
        if openness >= 1.
            && let Some(thinking_preview) = thinking_preview
        {
            *preview = Some(thinking_preview);
        }
    });
    ui.data_mut(|data| data.insert_temp(id, state));
    if text_opacity < 1. {
        ui.ctx().request_repaint_after(Duration::from_millis(16));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::execution::StepKind;

    #[test]
    fn thinking_over_before_the_reply_was_stopped_says_how_long_it_took() {
        let mut step = Step::new("model".into(), StepKind::Model, "Model".into());
        step.started_at -= 20_000;
        step.thinking_finished_at = Some(step.started_at + 12_000);
        step.finish(StepStatus::Stopped, "");
        assert_eq!(label(&step), "思考了 12 秒");
        step.status = StepStatus::Failed;
        assert_eq!(label(&step), "思考了 12 秒");
        // Cut off while thinking, it says so.
        let mut step = Step::new("model".into(), StepKind::Model, "Model".into());
        step.started_at -= 20_000;
        step.finish(StepStatus::Stopped, "");
        assert_eq!(label(&step), "思考已停止");
        step.status = StepStatus::Failed;
        assert_eq!(label(&step), "思考中断");
    }
}
