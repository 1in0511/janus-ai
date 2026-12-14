use super::{Icon, action_button};
use eframe::egui;
use std::time::{Duration, Instant};

/// Copies a reply: as the HTML `rich` makes of it beside its Markdown, so it pastes
/// formatted where formatting is kept, or as the Markdown alone when there is none or
/// the clipboard won't take it.
pub(crate) fn copy_action(
    ui: &mut egui::Ui,
    text: &str,
    rich: impl FnOnce(&str) -> Option<String>,
) {
    copy(ui, t!("复制回复", "Copy reply"), |context| {
        let copied = rich(text).is_some_and(|html| crate::platform::copied::put_rich(&html, text));
        if !copied {
            context.copy_text(text.to_owned());
        }
    });
}

pub(crate) fn copy_button(ui: &mut egui::Ui, text: &str, label: &str) {
    copy(ui, label, |context| context.copy_text(text.to_owned()));
}

fn copy(ui: &mut egui::Ui, label: &str, put: impl FnOnce(&egui::Context)) {
    let id = ui.id().with("copy-feedback");
    let remaining = ui
        .data(|data| data.get_temp::<Instant>(id))
        .map(|until| until.saturating_duration_since(Instant::now()))
        .unwrap_or_default();
    let copied = !remaining.is_zero();
    let icon = if copied { Icon::Check } else { Icon::Copy };
    let label = if copied {
        t!("已复制", "Copied")
    } else {
        label
    };
    let response = action_button(ui, icon, label);
    if response.clicked() {
        put(ui.ctx());
        ui.data_mut(|data| data.insert_temp(id, Instant::now() + Duration::from_secs(2)));
        ui.ctx().request_repaint();
    } else if copied {
        ui.ctx().request_repaint_after(remaining);
    }
}
