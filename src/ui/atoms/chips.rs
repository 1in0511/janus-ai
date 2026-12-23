//! Rounded buttons in centred rows: things to start with, below an empty message field.
use super::{Icon, ModelIcon, TooltipExt};
use crate::{domain::settings::Provider, ui::theme};
use eframe::egui::{self, Align2, Rect, Vec2};

const GAP: f32 = 8.;
const PADDING: f32 = 14.;
const ICON: f32 = 16.;

pub(crate) struct Chip<'a> {
    label: &'a str,
    hint: &'a str,
    mark: Option<Mark>,
}

enum Mark {
    Icon(Icon),
    Provider(Provider),
}

impl<'a> Chip<'a> {
    pub(crate) fn new(label: &'a str) -> Self {
        Self {
            label,
            hint: label,
            mark: None,
        }
    }

    /// What pointing at it says, in place of its label.
    pub(crate) fn hint(mut self, hint: &'a str) -> Self {
        self.hint = hint;
        self
    }

    pub(crate) fn icon(mut self, icon: Icon) -> Self {
        self.mark = Some(Mark::Icon(icon));
        self
    }

    pub(crate) fn provider(mut self, provider: Provider) -> Self {
        self.mark = Some(Mark::Provider(provider));
        self
    }
}

/// Shows `chips` in as many centred rows as they need and gives the place of the one
/// clicked.
pub(crate) fn chips(ui: &mut egui::Ui, chips: &[Chip<'_>]) -> Option<usize> {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let height = (font.size * 1.3 + 14.).round();
    let most = ui.available_width();
    let mut clicked = None;
    let widths: Vec<f32> = chips
        .iter()
        .map(|chip| {
            let text = ui.fonts(|fonts| {
                let text = chip.label.to_owned();
                fonts.layout_no_wrap(text, font.clone(), egui::Color32::PLACEHOLDER)
            });
            let mark = if chip.mark.is_some() { ICON + 7. } else { 0. };
            (text.size().x + mark + 2. * PADDING).ceil().min(most)
        })
        .collect();
    let mut from = 0;
    while from < chips.len() {
        // As many as fit beside each other, and at least one.
        let mut width = widths[from];
        let mut to = from + 1;
        while to < chips.len() && width + GAP + widths[to] <= most {
            width += GAP + widths[to];
            to += 1;
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            ui.add_space(((most - width) / 2.).max(0.).floor());
            for at in from..to {
                if at > from {
                    ui.add_space(GAP);
                }
                if chip(ui, &chips[at], egui::vec2(widths[at], height)).clicked() {
                    clicked = Some(at);
                }
            }
        });
        from = to;
    }
    clicked
}

fn chip(ui: &mut egui::Ui, chip: &Chip<'_>, size: Vec2) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), chip.label)
    });
    let colors = theme::palette(ui.ctx());
    let highlighted = ui.is_enabled() && (response.hovered() || response.has_focus());
    let fill = if response.is_pointer_button_down_on() {
        colors.pressed
    } else if highlighted {
        colors.hover
    } else {
        egui::Color32::TRANSPARENT
    };
    let line = if response.has_focus() {
        colors.muted
    } else {
        colors.border
    };
    ui.painter().rect(
        rect.shrink(0.5),
        size.y / 2.,
        fill,
        egui::Stroke::new(1.0_f32, line),
        egui::StrokeKind::Inside,
    );
    let mut left = rect.left() + PADDING;
    let mark = Rect::from_center_size(
        egui::pos2(left + ICON / 2., rect.center().y),
        Vec2::splat(ICON),
    );
    match chip.mark {
        Some(Mark::Icon(icon)) => {
            super::icon::draw_icon_sized(ui, icon, mark.center(), colors.muted, ICON);
        }
        Some(Mark::Provider(provider)) => {
            ModelIcon::load_provider(ui.ctx(), provider, ICON).paint(ui, mark);
        }
        None => {}
    }
    if chip.mark.is_some() {
        left += ICON + 7.;
    }
    let text = egui::WidgetText::from(chip.label).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        rect.right() - PADDING - left + 1.,
        egui::TextStyle::Button,
    );
    let place = Align2::LEFT_CENTER.anchor_size(egui::pos2(left, rect.center().y), text.size());
    ui.painter()
        .galley(place.min, text, ui.visuals().text_color());
    if chip.hint == chip.label {
        response
    } else {
        response.tooltip(chip.hint)
    }
}
