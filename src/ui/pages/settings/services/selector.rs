use crate::domain::Settings;
use crate::ui::atoms::{BrandOption, Dropdown};
use eframe::egui;
use std::hash::Hash;

pub(super) fn show(
    ui: &mut egui::Ui,
    settings: &Settings,
    id: impl Hash,
    max_width: f32,
) -> Option<u64> {
    let mut services: Vec<_> = settings.services().collect();
    services.sort_by_key(|service| service.id);
    let selected = services
        .iter()
        .position(|service| service.id == settings.id);
    let label = if settings.name.trim().is_empty() {
        t!("未命名服务", "Unnamed service")
    } else {
        &settings.name
    };
    let trigger = BrandOption::provider(ui.ctx(), label, settings.provider);
    let action = Dropdown::new(id)
        .width(80. ..=max_width)
        .show(ui, &trigger, selected, |ui| {
            services
                .iter()
                .map(|service| {
                    let label = if service.name.trim().is_empty() {
                        t!("未命名服务", "Unnamed service")
                    } else {
                        service.name.as_str()
                    };
                    BrandOption::provider(ui.ctx(), label, service.provider)
                })
                .collect()
        });
    action
        .selected
        .map(|index| services[index].id)
        .filter(|id| *id != settings.id)
}
