use crate::ui::theme;
use eframe::egui::{self, Margin, RichText};
use std::time::{Duration, Instant};

pub(crate) struct Toast {
    pub message: String,
    pub error: bool,
    pub expires_at: Instant,
}

impl Toast {
    pub(crate) fn new(message: impl Into<String>, error: bool) -> Self {
        Self {
            message: message.into(),
            error,
            expires_at: Instant::now() + Duration::from_millis(2200),
        }
    }
}

pub(crate) fn show(context: &egui::Context, sidebar_openness: f32, toast: &Toast) -> bool {
    let remaining = toast.expires_at.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return true;
    }
    egui::Area::new(egui::Id::new("settings-toast"))
        .order(egui::Order::Tooltip)
        .anchor(
            egui::Align2::CENTER_BOTTOM,
            egui::vec2(96. * sidebar_openness, -24.),
        )
        .interactable(false)
        .show(context, |ui| {
            ui.set_max_width(360.);
            ui.multiply_opacity((remaining.as_secs_f32() / 0.18).min(1.));
            theme::floating_frame(context)
                .inner_margin(Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    let color = if toast.error {
                        theme::palette(ui.ctx()).error_text()
                    } else {
                        ui.visuals().text_color()
                    };
                    ui.add(egui::Label::new(RichText::new(&toast.message).color(color)).wrap());
                });
        });
    context.request_repaint_after(if remaining < Duration::from_millis(180) {
        Duration::from_millis(16)
    } else {
        remaining - Duration::from_millis(180)
    });

    false
}
