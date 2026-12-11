use super::JanusApp;
use crate::{domain::question::QuestionReply, ui::components::question::QuestionForm};
use tokio::sync::oneshot;

pub(super) struct PendingQuestion {
    pub request: u64,
    pub form: QuestionForm,
    pub reply: oneshot::Sender<QuestionReply>,
}

impl JanusApp {
    pub(super) fn answer_question(&mut self, chat: u64, skip: bool) {
        let Some(pending) = self.questions.get(&chat) else {
            return;
        };
        if self
            .active
            .get(&chat)
            .is_none_or(|active| active.request != pending.request)
        {
            self.questions.remove(&chat);
            return;
        }
        let answer = if skip {
            QuestionReply {
                skipped: true,
                ..Default::default()
            }
        } else {
            pending.form.reply()
        };
        if let Err(error) = pending.form.prompt.validate_reply(&answer) {
            self.show_toast(error, true);
            return;
        }
        let pending = self.questions.remove(&chat).unwrap();
        if pending.reply.send(answer).is_err() {
            self.show_toast(
                t!("这个提问已经结束", "This question has already ended"),
                true,
            );
        }
        if self.state.selected == Some(chat) {
            self.focus_current_input();
        }
    }
}
