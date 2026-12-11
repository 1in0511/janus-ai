use super::{Icon, action_button};
use eframe::egui;
use std::time::{Duration, Instant};

pub(crate) fn copy_action(ui: &mut egui::Ui, text: &str) {
    copy_button(ui, text, t!("复制回复", "Copy reply"));
}

pub(crate) fn copy_button(ui: &mut egui::Ui, text: &str, label: &str) {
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
        ui.ctx().copy_text(text.to_owned());
        ui.data_mut(|data| data.insert_temp(id, Instant::now() + Duration::from_secs(2)));
        ui.ctx().request_repaint();
    } else if copied {
        ui.ctx().request_repaint_after(remaining);
    }
}
