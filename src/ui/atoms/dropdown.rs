use super::TooltipExt;
use crate::ui::{layout::scroll, theme};
use eframe::egui::{self, Align2, Color32, RichText, ScrollArea, Stroke, Vec2};
use std::{hash::Hash, ops::RangeInclusive};

pub(crate) const MENU_GAP: f32 = 6.;
pub(crate) const MENU_HEIGHT: f32 = 150.;
pub(crate) const TRIGGER_HEIGHT: f32 = 32.;
const ROW_HEIGHT: f32 = 28.;
/// Longer lists get a field that narrows them as you type.
const SEARCH_AFTER: usize = 8;
const SEARCH_HEIGHT: f32 = 30.;

/// A leading slot lets model options supply their existing icon or spinner
/// without coupling the shared control to model discovery.
pub(crate) trait DropdownItem {
    fn label(&self) -> &str;
    fn leading_width(&self) -> f32 {
        0.
    }
    fn paint_leading(&self, _ui: &egui::Ui, _rect: egui::Rect) {}
}

impl DropdownItem for &str {
    fn label(&self) -> &str {
        self
    }
}

#[derive(Default)]
pub(crate) struct DropdownAction {
    pub selected: Option<usize>,
    pub opened: bool,
}

pub(crate) struct Dropdown<'a> {
    id: egui::Id,
    width: RangeInclusive<f32>,
    direction: egui::AboveOrBelow,
    force_open: bool,
    empty: &'a str,
    error: Option<&'a str>,
    search: Option<&'a str>,
    compact: bool,
    tooltip: Option<&'a str>,
}

impl<'a> Dropdown<'a> {
    pub(crate) fn new(id: impl Hash) -> Self {
        Self {
            id: egui::Id::new(id),
            width: 112. ..=220.,
            direction: egui::AboveOrBelow::Below,
            force_open: false,
            empty: t!("暂无选项", "No options"),
            error: None,
            search: None,
            compact: false,
            tooltip: None,
        }
    }

    /// A trigger in small, muted text, to sit beside icon buttons.
    pub(crate) fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    /// Hover text for the trigger, in place of its label.
    pub(crate) fn tooltip(mut self, text: &'a str) -> Self {
        self.tooltip = Some(text);
        self
    }

    /// Past a handful of options, a field with this hint at the top of the menu narrows
    /// them to the ones whose label holds what is typed; Enter picks the first.
    pub(crate) fn searchable(mut self, hint: &'a str) -> Self {
        self.search = Some(hint);
        self
    }

    pub(crate) fn width(mut self, width: RangeInclusive<f32>) -> Self {
        self.width = width;
        self
    }

    pub(crate) fn direction(mut self, direction: egui::AboveOrBelow) -> Self {
        self.direction = direction;
        self
    }

    pub(crate) fn force_open(mut self, open: bool) -> Self {
        self.force_open = open;
        self
    }

    pub(crate) fn empty_message(mut self, text: &'a str, error: Option<&'a str>) -> Self {
        self.empty = text;
        self.error = error;
        self
    }

    /// Options are built only while open, so hidden model menus do not start
    /// loading icons for the entire model list.
    pub(crate) fn show<I: DropdownItem>(
        self,
        ui: &mut egui::Ui,
        trigger: &I,
        selected: Option<usize>,
        options: impl FnOnce(&egui::Ui) -> Vec<I>,
    ) -> DropdownAction {
        self.show_with_footer(ui, trigger, selected, options, 0., |_| {})
    }

    pub(crate) fn show_with_footer<I: DropdownItem>(
        self,
        ui: &mut egui::Ui,
        trigger: &I,
        selected: Option<usize>,
        options: impl FnOnce(&egui::Ui) -> Vec<I>,
        footer_height: f32,
        footer: impl FnOnce(&mut egui::Ui),
    ) -> DropdownAction {
        ui.push_id(self.id, |ui| {
            self.show_inner(ui, trigger, selected, options, footer_height, footer)
        })
        .inner
    }

    fn show_inner<I: DropdownItem>(
        self,
        ui: &mut egui::Ui,
        trigger: &I,
        selected: Option<usize>,
        options: impl FnOnce(&egui::Ui) -> Vec<I>,
        footer_height: f32,
        footer: impl FnOnce(&mut egui::Ui),
    ) -> DropdownAction {
        let mut action = DropdownAction::default();
        let font = egui::FontId::proportional(theme::font_size(ui.ctx()));
        let (trigger_font, padding, trigger_height) = if self.compact {
            (egui::TextStyle::Small.resolve(ui.style()), 6., 24.)
        } else {
            (font.clone(), 10., TRIGGER_HEIGHT)
        };
        // What the arrow at the end takes, with a point to spare for rounding.
        let arrow = if self.compact { 14. } else { 20. };
        let width = (ui
            .painter()
            .layout_no_wrap(
                trigger.label().into(),
                trigger_font,
                ui.visuals().text_color(),
            )
            .size()
            .x
            + 2. * padding
            + arrow
            + 1.
            + trigger.leading_width())
        .clamp(*self.width.start(), *self.width.end())
        .min(ui.available_width().max(1.));
        let response = ui.add_sized([width, trigger_height], egui::Button::new("").frame(false));
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, ui.is_enabled(), trigger.label())
        });
        let popup_id = response.id.with("dropdown-menu");
        let was_open = ui.memory(|memory| memory.is_popup_open(popup_id));
        if response.clicked() {
            ui.memory_mut(|memory| memory.toggle_popup(popup_id));
        }
        if self.force_open && response.enabled() {
            ui.memory_mut(|memory| memory.open_popup(popup_id));
        }
        let open = ui.memory(|memory| memory.is_popup_open(popup_id));
        action.opened = open && !was_open;
        if open || response.hovered() || response.has_focus() {
            let fill = if response.is_pointer_button_down_on() {
                ui.visuals().widgets.active.weak_bg_fill
            } else {
                ui.visuals().widgets.hovered.weak_bg_fill
            };
            ui.painter()
                .rect_filled(response.rect, theme::palette(ui.ctx()).radius, fill);
        }
        paint_label(
            ui,
            trigger,
            response.rect.shrink2(Vec2::new(padding, 0.)),
            arrow,
            self.compact,
        );
        let center = response.rect.right_center() - egui::vec2(padding + 2., 0.);
        let chevron_y = match self.direction {
            egui::AboveOrBelow::Above => 1.5,
            egui::AboveOrBelow::Below => -1.5,
        };
        ui.painter().add(egui::Shape::line(
            vec![
                center + egui::vec2(-3., chevron_y),
                center + egui::vec2(0., -chevron_y),
                center + egui::vec2(3., chevron_y),
            ],
            Stroke::new(1.4_f32, ui.visuals().weak_text_color()),
        ));
        let response = response.tooltip(self.tooltip.unwrap_or(trigger.label()));
        if !open {
            return action;
        }

        let options = options(ui);
        let query_id = popup_id.with("query");
        let searching = self.search.filter(|_| options.len() > SEARCH_AFTER);
        if action.opened {
            ui.data_mut(|data| data.remove::<String>(query_id));
        }
        let search_height = if searching.is_some() {
            SEARCH_HEIGHT + 6.
        } else {
            0.
        };
        let menu_width = options
            .iter()
            .map(|item| {
                ui.painter()
                    .layout_no_wrap(item.label().into(), font.clone(), ui.visuals().text_color())
                    .size()
                    .x
                    + 48.
                    + item.leading_width()
            })
            .fold(width, f32::max)
            .clamp(144., 236.)
            .min((ui.ctx().screen_rect().width() - 16.).max(1.));
        let frame_margin = egui::Frame::popup(ui.style()).total_margin().sum();
        let screen = ui.ctx().screen_rect().shrink(8.);
        let below = screen.bottom() - response.rect.bottom() - MENU_GAP;
        let above = response.rect.top() - screen.top() - MENU_GAP;
        let desired_height = (options.len().max(1) as f32 * (ROW_HEIGHT + 2.) - 2.)
            .min(MENU_HEIGHT)
            + frame_margin.y
            + footer_height
            + search_height;
        let expand_above = match self.direction {
            egui::AboveOrBelow::Above => above >= desired_height || above >= below,
            egui::AboveOrBelow::Below => below < desired_height && below < above,
        };
        let (direction, available_height, gap) = if expand_above {
            (egui::AboveOrBelow::Above, above, -MENU_GAP)
        } else {
            (egui::AboveOrBelow::Below, below, MENU_GAP)
        };
        let list_height = (available_height - frame_margin.y - footer_height - search_height)
            .clamp(ROW_HEIGHT, MENU_HEIGHT);
        let mut anchor = response;
        anchor.rect.min.x = anchor.rect.right() - menu_width;
        anchor.rect.min.y += gap;
        anchor.rect.max.y += gap;
        egui::popup::popup_above_or_below_widget(
            ui,
            popup_id,
            &anchor,
            direction,
            egui::popup::PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
                ui.set_width((menu_width - frame_margin.x).max(1.));
                ui.spacing_mut().item_spacing.y = 2.;
                let mut picked_first = false;
                let mut query = String::new();
                if let Some(hint) = searching {
                    query = ui.data(|data| data.get_temp(query_id)).unwrap_or_default();
                    let field = egui::Frame::NONE
                        .fill(theme::palette(ui.ctx()).input)
                        .corner_radius(theme::palette(ui.ctx()).radius)
                        .inner_margin(egui::Margin::symmetric(8, 0))
                        .show(ui, |ui| {
                            ui.add_sized(
                                [ui.available_width(), SEARCH_HEIGHT],
                                egui::TextEdit::singleline(&mut query)
                                    .hint_text(hint)
                                    .frame(false)
                                    .vertical_align(egui::Align::Center),
                            )
                        })
                        .inner;
                    if action.opened {
                        field.request_focus();
                    }
                    picked_first =
                        field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    ui.data_mut(|data| data.insert_temp(query_id, query.clone()));
                    ui.add_space(4.);
                }
                let needle = query.trim().to_lowercase();
                let shown: Vec<usize> = (0..options.len())
                    .filter(|&index| {
                        needle.is_empty() || options[index].label().to_lowercase().contains(&needle)
                    })
                    .collect();
                if picked_first {
                    // Enter takes the first match; with nothing typed, it keeps what was
                    // chosen rather than the list's first entry.
                    action.selected = if needle.is_empty() {
                        selected
                    } else {
                        shown.first().copied()
                    };
                }
                scroll::show(
                    ui,
                    "dropdown-options",
                    ScrollArea::vertical()
                        .max_height(list_height)
                        .min_scrolled_height(ROW_HEIGHT)
                        .auto_shrink([false, true]),
                    |ui| {
                        for &index in &shown {
                            let response = row(ui, &options[index], selected == Some(index));
                            if action.opened && selected == Some(index) {
                                // A long list opens on the current choice.
                                response.scroll_to_me(Some(egui::Align::Center));
                            }
                            if response.clicked() {
                                action.selected = Some(index);
                            }
                        }
                        if shown.is_empty() {
                            let empty = if options.is_empty() {
                                self.empty
                            } else {
                                t!("没有匹配项", "No matches")
                            };
                            let response = ui
                                .allocate_ui_with_layout(
                                    egui::vec2(ui.available_width(), ROW_HEIGHT),
                                    egui::Layout::centered_and_justified(egui::Direction::TopDown),
                                    |ui| ui.label(RichText::new(empty).weak()),
                                )
                                .inner;
                            if let Some(error) = self.error.filter(|_| options.is_empty()) {
                                response.tooltip(error);
                            }
                        }
                    },
                );
                footer(ui);
            },
        );
        if action.selected.is_some() {
            ui.memory_mut(|memory| memory.close_popup());
        }
        action
    }
}

pub(crate) fn row(ui: &mut egui::Ui, item: &impl DropdownItem, selected: bool) -> egui::Response {
    let response = ui.add_sized(
        [ui.available_width(), ROW_HEIGHT],
        egui::Button::new("").frame(false),
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Button,
            ui.is_enabled(),
            selected,
            item.label(),
        )
    });
    let fill = if response.is_pointer_button_down_on() {
        ui.visuals().widgets.active.weak_bg_fill
    } else if response.hovered() || response.has_focus() {
        ui.visuals().widgets.hovered.weak_bg_fill
    } else if selected {
        theme::palette(ui.ctx()).pressed
    } else {
        Color32::TRANSPARENT
    };
    ui.painter()
        .rect_filled(response.rect, theme::palette(ui.ctx()).radius, fill);
    paint_label(
        ui,
        item,
        response.rect.shrink2(Vec2::new(10., 0.)),
        18.,
        false,
    );
    if selected {
        let center = response.rect.right_center() - egui::vec2(14., 0.);
        ui.painter().add(egui::Shape::line(
            vec![
                center + egui::vec2(-4., 0.),
                center + egui::vec2(-1., 3.),
                center + egui::vec2(5., -4.),
            ],
            Stroke::new(1.5_f32, ui.visuals().text_color()),
        ));
    }
    response.tooltip(item.label())
}

fn paint_label(
    ui: &egui::Ui,
    item: &impl DropdownItem,
    mut rect: egui::Rect,
    trailing: f32,
    muted: bool,
) {
    let leading = item.leading_width();
    if leading > 0. {
        item.paint_leading(
            ui,
            egui::Rect::from_min_size(rect.min, egui::vec2(leading, rect.height())),
        );
        rect.min.x += leading;
    }
    let galley = egui::WidgetText::from(item.label()).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        (rect.width() - trailing).max(0.),
        if muted {
            egui::TextStyle::Small
        } else {
            egui::TextStyle::Button
        },
    );
    let position = Align2::LEFT_CENTER
        .anchor_size(rect.left_center(), galley.size())
        .min;
    let color = if muted {
        ui.visuals().weak_text_color()
    } else {
        ui.visuals().text_color()
    };
    ui.painter().galley(position, galley, color);
}

#[cfg(test)]
mod tests;
