use crate::{
    domain::settings::SavedPrompt,
    ui::{atoms, components::preference_fields as controls},
};
use eframe::egui::{self, RichText};

/// Prompts kept for reuse: a name to pick it by after `/`, and its text.
pub(super) fn show(ui: &mut egui::Ui, prompts: &mut Vec<SavedPrompt>) -> bool {
    let mut changed = false;
    controls::section(
        ui,
        t!("快捷指令", "Saved prompts"),
        t!(
            "在输入框中输入 / 加名称即可选用。模板里的 {{input}} 会换成你输入的内容；没有它时，你的内容接在模板之后。",
            "Type / and a name in the message field to use one. {{input}} in a prompt stands for what you type; without it, what you type follows the prompt."
        ),
    );
    let mut removed = None;
    // Fields go by place in the list; after a removal they take new ids, so the undo
    // history of the prompt removed does not pass to the one that moves up.
    let generation_id = egui::Id::new("saved-prompt-generation");
    let generation = ui.data(|data| data.get_temp::<u64>(generation_id).unwrap_or(0));
    for (index, prompt) in prompts.iter_mut().enumerate() {
        ui.push_id(("saved-prompt", generation, index), |ui| {
            ui.horizontal(|ui| {
                let remove = t!("删除", "Remove");
                let width = ui.available_width() - 72.;
                ui.allocate_ui(egui::vec2(width, 0.), |ui| {
                    ui.set_width(width);
                    changed |= atoms::text_input(
                        ui,
                        &mut prompt.name,
                        t!("名称，例如：翻译", "Name, e.g. translate"),
                        false,
                    );
                });
                if ui.button(remove).clicked() {
                    removed = Some(index);
                }
            });
            ui.add_space(4.);
            changed |= controls::multiline(
                ui,
                &mut prompt.prompt,
                t!(
                    "例如：把下面的内容翻译成英文：{{input}}",
                    "E.g. Translate this into French: {{input}}"
                ),
            );
            ui.add_space(12.);
        });
    }
    if let Some(index) = removed {
        prompts.remove(index);
        ui.data_mut(|data| data.insert_temp(generation_id, generation + 1));
        changed = true;
    }
    if ui.button(t!("添加快捷指令", "Add a prompt")).clicked() {
        prompts.push(SavedPrompt::default());
        changed = true;
    }
    let names: Vec<_> = prompts
        .iter()
        .map(|prompt| prompt.name.trim().to_lowercase())
        .filter(|name| !name.is_empty())
        .collect();
    if names
        .iter()
        .enumerate()
        .any(|(index, name)| names[..index].contains(name))
    {
        ui.label(
            RichText::new(t!(
                "有重名的快捷指令，输入 / 时它们都会列出。",
                "Some prompts share a name; typing / lists them all."
            ))
            .weak(),
        );
    }
    changed
}
