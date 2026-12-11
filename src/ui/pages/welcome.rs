use crate::ui::theme;
use eframe::egui::{self, Align, RichText};

pub(crate) fn show(ui: &mut egui::Ui, composer: impl FnOnce(&mut egui::Ui)) {
    let font_size = theme::font_size(ui.ctx()) + 9.;
    let heading_height = font_size * 1.5;
    let gap = 24.;
    let composer_offset = ui.available_height() / 2. + 40.;
    ui.add_space((composer_offset - heading_height - gap - ui.spacing().item_spacing.y).max(20.));
    ui.add_sized(
        [ui.available_width(), heading_height],
        egui::Label::new(
            RichText::new(t!(
                "你好，今天想做些什么？",
                "Hello, what would you like to do today?"
            ))
            .size(font_size)
            .color(theme::palette(ui.ctx()).neutral(45)),
        )
        .wrap()
        .halign(Align::Center),
    );
    ui.add_space(gap);
    composer(ui);
}
