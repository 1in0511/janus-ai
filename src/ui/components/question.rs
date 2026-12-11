use crate::domain::question::{Answer, QuestionPrompt, QuestionReply};
use crate::ui::{atoms::BottomSheet, layout::scroll, theme};
use eframe::egui::{self, Align, Frame, Layout, Margin, ScrollArea, TextEdit};

pub(crate) struct QuestionForm {
    pub prompt: QuestionPrompt,
    pub answers: Vec<Answer>,
    sheet: BottomSheet,
}
impl QuestionForm {
    pub(crate) fn new(prompt: QuestionPrompt) -> Self {
        let answers = prompt
            .questions
            .iter()
            .map(|q| Answer {
                id: q.id.clone(),
                ..Default::default()
            })
            .collect();
        Self {
            prompt,
            answers,
            sheet: BottomSheet::default(),
        }
    }
    pub(crate) fn reply(&self) -> QuestionReply {
        QuestionReply {
            answers: self.answers.clone(),
            skipped: false,
        }
    }

    pub(crate) fn prepare(&mut self, context: &egui::Context) {
        self.sheet.prepare(context);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    None,
    Submit,
    Skip,
}

pub(crate) fn show(context: &egui::Context, id: egui::Id, form: &mut QuestionForm) -> Action {
    let QuestionForm {
        prompt,
        answers,
        sheet,
    } = form;
    sheet.show(context, id, |ui, max_height| {
        ui.spacing_mut().item_spacing.y = 0.;
        let start = ui.cursor().top();
        ui.label(egui::RichText::new(t!("需要你的回答", "Your answer is needed")).strong());
        ui.add_space(16.);
        let header_height = ui.cursor().top() - start;
        scroll::show(
            ui,
            "questions",
            ScrollArea::vertical()
                .max_height((max_height - header_height - 52.).max(0.))
                .auto_shrink([false, true]),
            |ui| fields(ui, prompt, answers),
        );
        ui.add_space(16.);
        footer(ui, prompt, answers)
    })
}

fn fields(ui: &mut egui::Ui, prompt: &QuestionPrompt, answers: &mut [Answer]) {
    ui.spacing_mut().item_spacing.y = 8.;
    for (index, (question, answer)) in prompt.questions.iter().zip(answers).enumerate() {
        if index > 0 {
            ui.add_space(12.);
        }
        ui.push_id(&question.id, |ui| {
            ui.add(egui::Label::new(&question.question).wrap());
            for option in &question.options {
                let mut selected = answer.selected.contains(option);
                let response = if question.multiple {
                    ui.checkbox(&mut selected, option)
                } else {
                    ui.radio(selected, option)
                };
                if response.clicked() {
                    if question.multiple {
                        if selected {
                            answer.selected.push(option.clone());
                        } else {
                            answer.selected.retain(|s| s != option);
                        }
                    } else {
                        answer.selected = vec![option.clone()];
                    }
                }
            }
            Frame::NONE
                .fill(theme::palette(ui.ctx()).input)
                .corner_radius(8)
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.add(
                        TextEdit::multiline(&mut answer.text)
                            .id_salt("answer")
                            .hint_text(if question.options.is_empty() {
                                t!("填写回答", "Write an answer")
                            } else {
                                t!(
                                    "补充说明或填写自己的回答",
                                    "Add details or write your own answer"
                                )
                            })
                            .frame(false)
                            .char_limit(16000)
                            .desired_rows(2)
                            .desired_width(f32::INFINITY),
                    );
                });
        });
    }
}

fn footer(ui: &mut egui::Ui, prompt: &QuestionPrompt, answers: &[Answer]) -> Action {
    let mut action = Action::None;
    let valid = prompt
        .validate_reply(&QuestionReply {
            answers: answers.to_vec(),
            skipped: false,
        })
        .is_ok();
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if ui
            .add_enabled(
                valid,
                egui::Button::new(t!("提交回答", "Submit answer")).min_size(egui::vec2(0., 36.)),
            )
            .clicked()
        {
            action = Action::Submit;
        }
        if ui.button(t!("跳过问题", "Skip question")).clicked() {
            action = Action::Skip;
        }
    });
    action
}

#[cfg(test)]
#[path = "question/tests.rs"]
mod tests;
