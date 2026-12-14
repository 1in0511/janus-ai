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
                // A prompt with words in it takes a second click: once removed, its
                // text is gone.
                let empty = prompt.name.trim().is_empty() && prompt.prompt.trim().is_empty();
                let id = ui.id().with("remove");
                if (empty && ui.button(t!("删除", "Remove")).clicked())
                    || (!empty
                        && atoms::remove_button(
                            ui,
                            id,
                            t!("删除", "Remove"),
                            t!("确认删除", "Confirm"),
                            true,
                        ))
                {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(
        context: &egui::Context,
        prompts: &mut Vec<SavedPrompt>,
        at: Option<egui::Pos2>,
    ) -> egui::FullOutput {
        let events = at.map_or_else(Vec::new, |at| {
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            vec![egui::Event::PointerMoved(at), button(true), button(false)]
        });
        context.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| show(ui, prompts));
            },
        )
    }

    fn position(output: &egui::FullOutput, label: &str) -> egui::Pos2 {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == label => {
                    Some(text.pos + text.galley.size() / 2.)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {label}"))
    }

    #[test]
    fn a_saved_prompt_with_words_in_it_takes_a_second_click_to_remove() {
        // One click on Remove took its text away for good.
        let context = egui::Context::default();
        let mut prompts = vec![SavedPrompt {
            name: "translate".into(),
            prompt: "Translate this into French: {{input}}".into(),
        }];
        let output = frame(&context, &mut prompts, None);
        frame(&context, &mut prompts, Some(position(&output, "删除")));
        assert_eq!(prompts.len(), 1);
        let output = frame(&context, &mut prompts, None);
        frame(&context, &mut prompts, Some(position(&output, "确认删除")));
        assert!(prompts.is_empty());

        // An empty one, just added, goes at once.
        prompts.push(SavedPrompt::default());
        let output = frame(&context, &mut prompts, None);
        frame(&context, &mut prompts, Some(position(&output, "删除")));
        assert!(prompts.is_empty());
    }
}
