use crate::domain::question::{Answer, MAX_ANSWER_CHARS, QuestionPrompt, QuestionReply};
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
        let title = if prompt.approval {
            t!("需要你的确认", "Approval needed")
        } else {
            t!("需要你的回答", "Question for you")
        };
        ui.label(egui::RichText::new(title).strong());
        ui.add_space(16.);
        let header_height = ui.cursor().top() - start;
        let footer_height = if !prompt.approval && filled(answers) {
            let note = ui.fonts(|fonts| {
                fonts.layout(
                    left_out(),
                    egui::TextStyle::Small.resolve(ui.style()),
                    egui::Color32::PLACEHOLDER,
                    ui.available_width(),
                )
            });
            52. + note.size().y + ui.spacing().item_spacing.y
        } else {
            52.
        };
        scroll::show(
            ui,
            "questions",
            ScrollArea::vertical()
                .max_height((max_height - header_height - footer_height).max(0.))
                .auto_shrink([false, true]),
            |ui| {
                if prompt.approval {
                    call(ui, prompt)
                } else {
                    fields(ui, prompt, answers)
                }
            },
        );
        ui.add_space(16.);
        if prompt.approval {
            decision(ui, prompt, answers)
        } else {
            footer(ui, prompt, answers)
        }
    })
}

/// The call waiting for approval: what it is, then its arguments as sent.
fn call(ui: &mut egui::Ui, prompt: &QuestionPrompt) {
    let Some(question) = prompt.questions.first() else {
        return;
    };
    let (label, detail) = question
        .question
        .split_once("\n\n")
        .unwrap_or((&question.question, ""));
    ui.spacing_mut().item_spacing.y = 8.;
    ui.add(egui::Label::new(label).wrap());
    if !detail.is_empty() {
        Frame::NONE
            .fill(theme::palette(ui.ctx()).input)
            .corner_radius(8)
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(egui::RichText::new(detail).monospace()).wrap());
            });
    }
}

/// Allow, allow for the rest of the request, or decline: one click each.
fn decision(ui: &mut egui::Ui, prompt: &QuestionPrompt, answers: &mut [Answer]) -> Action {
    let mut action = Action::None;
    let (Some(question), Some(answer)) = (prompt.questions.first(), answers.first_mut()) else {
        return action;
    };
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let colors = theme::palette(ui.ctx());
        for (index, option) in question.options.iter().enumerate() {
            let button = if index == 0 {
                egui::Button::new(egui::RichText::new(option).color(colors.on_accent()))
                    .fill(colors.accent)
            } else {
                egui::Button::new(option.as_str())
            }
            .min_size(egui::vec2(0., 36.));
            if ui.add(button).clicked() {
                answer.selected = vec![option.clone()];
                action = Action::Submit;
            }
        }
    });
    action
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
                            .char_limit(MAX_ANSWER_CHARS)
                            .desired_rows(2)
                            .desired_width(f32::INFINITY),
                    );
                });
        });
    }
}

fn left_out() -> String {
    tf!(
        "回答最多 {MAX_ANSWER_CHARS} 个字符，超出的部分没有放进来。",
        "Answers hold up to {MAX_ANSWER_CHARS} characters; the rest was left out."
    )
}

/// Whether an answer holds all the field keeps.
fn filled(answers: &[Answer]) -> bool {
    answers
        .iter()
        .any(|answer| answer.text.chars().count() >= MAX_ANSWER_CHARS)
}

fn footer(ui: &mut egui::Ui, prompt: &QuestionPrompt, answers: &[Answer]) -> Action {
    let mut action = Action::None;
    let valid = prompt
        .validate_reply(&QuestionReply {
            answers: answers.to_vec(),
            skipped: false,
        })
        .is_ok();
    // The field keeps no more, and what was pasted past it is left out: said here,
    // where it shows however long the answer is.
    if filled(answers) {
        ui.add(
            egui::Label::new(
                egui::RichText::new(left_out())
                    .small()
                    .color(theme::palette(ui.ctx()).muted),
            )
            .wrap(),
        );
    }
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
