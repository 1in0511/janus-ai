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
        let message = message.into();
        Self {
            expires_at: Instant::now() + shown_for(&message),
            message,
            error,
        }
    }
}

/// How long a toast stays: long enough to read, so one that says why something failed
/// stays longer than "Saved". A Chinese character is read about as slowly as a short
/// English word, three letters or so.
fn shown_for(message: &str) -> Duration {
    let length: u64 = message
        .chars()
        .map(|c| if c.is_ascii() { 1 } else { 3 })
        .sum();
    let beyond = length.saturating_sub(30);
    Duration::from_millis((2200 + beyond * 60).min(8000))
}

/// Asks for a toast from where the app is out of reach, as content drawn in a reply is;
/// the app shows it on its next frame.
pub(crate) fn post(context: &egui::Context, message: impl Into<String>, error: bool) {
    let message = message.into();
    context.data_mut(|data| data.insert_temp(posted_id(), (message, error)));
    context.request_repaint();
}

/// The toast asked for with `post`, once.
pub(crate) fn take_posted(context: &egui::Context) -> Option<Toast> {
    context
        .data_mut(|data| data.remove_temp::<(String, bool)>(posted_id()))
        .map(|(message, error)| Toast::new(message, error))
}

fn posted_id() -> egui::Id {
    egui::Id::new("posted-toast")
}

/// Shows the toast until it expires, and where it is; none once it has.
pub(crate) fn show(
    context: &egui::Context,
    sidebar_openness: f32,
    toast: &Toast,
) -> Option<egui::Rect> {
    let remaining = toast.expires_at.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return None;
    }
    let color = if toast.error {
        theme::palette(context).error_text()
    } else {
        context.style().visuals.text_color()
    };
    let area = notice(
        context,
        "settings-toast",
        sidebar_openness,
        0.,
        remaining,
        false,
    )
    .show(context, |ui| {
        ui.set_max_width(360.);
        ui.multiply_opacity((remaining.as_secs_f32() / 0.18).min(1.));
        theme::floating_frame(context)
            .inner_margin(Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(&toast.message).color(color)).wrap());
            });
    });
    Some(area.response.rect)
}

/// Reports what can be taken back, with an Undo button, `lift` points above where a
/// toast shows so both can be read. The button is off while `enabled` is false, as
/// with a dialog open. Whether it was clicked.
pub(crate) fn undo(
    context: &egui::Context,
    sidebar_openness: f32,
    message: &str,
    remaining: Duration,
    lift: f32,
    enabled: bool,
) -> bool {
    if remaining.is_zero() {
        return false;
    }
    let mut clicked = false;
    notice(
        context,
        "undo-notice",
        sidebar_openness,
        lift,
        remaining,
        enabled,
    )
    .show(context, |ui| {
        ui.set_max_width(420.);
        ui.multiply_opacity((remaining.as_secs_f32() / 0.18).min(1.));
        theme::floating_frame(context)
            .inner_margin(Margin::symmetric(14, 8))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(message).truncate());
                    clicked = ui
                        .add_enabled(enabled, egui::Button::new(t!("撤销", "Undo")))
                        .clicked();
                });
            });
    });
    clicked
}

/// A floating area above the bottom of the conversation, gone after `remaining`.
fn notice(
    context: &egui::Context,
    id: &str,
    sidebar_openness: f32,
    lift: f32,
    remaining: Duration,
    interactable: bool,
) -> egui::Area {
    context.request_repaint_after(if remaining < Duration::from_millis(180) {
        Duration::from_millis(16)
    } else {
        remaining - Duration::from_millis(180)
    });
    egui::Area::new(egui::Id::new(id))
        .order(egui::Order::Tooltip)
        .anchor(
            egui::Align2::CENTER_BOTTOM,
            egui::vec2(96. * sidebar_openness, -24. - lift),
        )
        .interactable(interactable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_toast_posted_from_a_reply_is_taken_once() {
        let context = egui::Context::default();
        assert!(take_posted(&context).is_none());
        post(&context, "The code could not be saved", true);
        let toast = take_posted(&context).unwrap();
        assert_eq!(
            (toast.message.as_str(), toast.error),
            ("The code could not be saved", true)
        );
        assert!(take_posted(&context).is_none());
    }

    #[test]
    fn a_longer_toast_stays_long_enough_to_read() {
        assert_eq!(shown_for("已保存"), Duration::from_millis(2200));
        let reason = "这次请求没有用上 MCP 服务器 playwright：找不到命令 npx，请先安装 Node.js";
        assert!(shown_for(reason) > Duration::from_secs(4));
        assert_eq!(shown_for(&"x".repeat(2000)), Duration::from_secs(8));
    }
}
