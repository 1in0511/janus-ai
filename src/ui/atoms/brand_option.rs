use super::{DropdownItem, ModelIcon};
use crate::domain::settings::Provider;
use eframe::egui;

const ICON_SIZE: f32 = 16.;
const ICON_SPACE: f32 = ICON_SIZE + 8.;

pub(crate) struct BrandOption<'a> {
    label: &'a str,
    icon: ModelIcon,
}

impl<'a> BrandOption<'a> {
    pub(crate) fn model(context: &egui::Context, label: &'a str, model: &str) -> Self {
        Self {
            label,
            icon: ModelIcon::load(context, model, ICON_SIZE),
        }
    }

    pub(crate) fn provider(context: &egui::Context, label: &'a str, provider: Provider) -> Self {
        Self {
            label,
            icon: ModelIcon::load_provider(context, provider, ICON_SIZE),
        }
    }
}

impl DropdownItem for BrandOption<'_> {
    fn label(&self) -> &str {
        self.label
    }

    fn leading_width(&self) -> f32 {
        if self.icon.is_visible() {
            ICON_SPACE
        } else {
            0.
        }
    }

    fn paint_leading(&self, ui: &egui::Ui, rect: egui::Rect) {
        self.icon.paint(
            ui,
            egui::Rect::from_center_size(
                rect.left_center() + egui::vec2(ICON_SIZE / 2., 0.),
                egui::Vec2::splat(ICON_SIZE),
            ),
        );
    }
}
