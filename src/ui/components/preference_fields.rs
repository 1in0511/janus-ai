use crate::ui::{
    atoms::{Dropdown, DropdownItem},
    layout::{control_row, scroll},
    theme,
};
use eframe::egui::{self, Frame, Margin, RichText, TextEdit};

pub(crate) fn section(ui: &mut egui::Ui, title: &str, hint: &str) {
    ui.label(RichText::new(title).strong());
    if !hint.is_empty() {
        ui.label(RichText::new(hint).weak());
    }
    ui.add_space(12.);
}

pub(crate) fn choice<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut T,
    options: &[(T, &str)],
) -> bool {
    choice_with(ui, label, value, options, |_, _, label| label)
}

pub(crate) fn choice_with<'a, T: Copy + PartialEq, I: DropdownItem>(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut T,
    options: &[(T, &'a str)],
    item: impl Fn(&egui::Ui, T, &'a str) -> I,
) -> bool {
    let before = *value;
    control_row(ui, |ui, _| {
        ui.label(label);
        let selected = options.iter().position(|(candidate, _)| candidate == value);
        let trigger = item(
            ui,
            *value,
            selected.map(|index| options[index].1).unwrap_or_default(),
        );
        let action = Dropdown::new(label).show(ui, &trigger, selected, |ui| {
            options
                .iter()
                .map(|(value, label)| item(ui, *value, label))
                .collect()
        });
        if let Some(index) = action.selected {
            *value = options[index].0;
        }
    });
    before != *value
}

pub(crate) fn multiline(ui: &mut egui::Ui, text: &mut String, hint: &str) -> bool {
    let frame = Frame::NONE
        .fill(theme::palette(ui.ctx()).input)
        .corner_radius(8)
        .inner_margin(Margin::symmetric(12, 10));
    frame
        .show(ui, |ui| {
            let area = egui::ScrollArea::vertical().max_height(200.);
            scroll::show(ui, ui.next_auto_id(), area, |ui| {
                let editor = TextEdit::multiline(text)
                    .hint_text(hint)
                    .frame(false)
                    .desired_rows(4)
                    .desired_width(f32::INFINITY);
                ui.add(editor).changed()
            })
            .inner
        })
        .inner
}

/// A monospace editor for configuration text such as JSON.
pub(crate) fn code(ui: &mut egui::Ui, text: &mut String, hint: &str) -> bool {
    let frame = Frame::NONE
        .fill(theme::palette(ui.ctx()).input)
        .corner_radius(8)
        .inner_margin(Margin::symmetric(12, 10));
    frame
        .show(ui, |ui| {
            let area = egui::ScrollArea::vertical().max_height(260.);
            scroll::show(ui, ui.next_auto_id(), area, |ui| {
                let editor = TextEdit::multiline(text)
                    .hint_text(hint)
                    .code_editor()
                    .frame(false)
                    .desired_rows(6)
                    .desired_width(f32::INFINITY);
                ui.add(editor).changed()
            })
            .inner
        })
        .inner
}

pub(crate) fn seconds(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut u64,
    range: std::ops::RangeInclusive<u64>,
) -> bool {
    number(
        ui,
        label,
        egui::DragValue::new(value)
            .range(range)
            .suffix(t!(" 秒", " s")),
    )
}

pub(crate) fn number(ui: &mut egui::Ui, label: &str, value: egui::DragValue<'_>) -> bool {
    control_row(ui, |ui, _| {
        let label = ui.label(label);
        ui.add(value).labelled_by(label.id).changed()
    })
    .inner
}
