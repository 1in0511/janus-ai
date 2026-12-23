//! The messages of the last model call as text, for who wants to read what the model read.
use crate::{
    domain::{Message, Role},
    ui::theme,
};
use eframe::egui::{self, Id, Margin, Modal, RichText};

/// Most of one message shown; copying takes all of it.
const SHOWN_CHARS: usize = 20_000;

pub(crate) struct Sent {
    messages: Vec<Entry>,
}

struct Entry {
    title: String,
    text: String,
}

impl Sent {
    pub(crate) fn new(messages: &[Message]) -> Self {
        Self {
            messages: messages.iter().map(entry).collect(),
        }
    }

    fn all(&self) -> String {
        let entry = |entry: &Entry| format!("=== {} ===\n{}", entry.title, entry.text);
        (self.messages.iter().map(entry))
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

fn entry(message: &Message) -> Entry {
    let start = |text: &str| {
        let line = text.lines().find(|line| !line.trim().is_empty());
        let line = line.unwrap_or_default().trim();
        match line.char_indices().nth(70) {
            Some((end, _)) => format!("{}…", &line[..end]),
            None => line.to_owned(),
        }
    };
    let mut text = message.content.clone();
    let title = match (&message.role, &message.replay) {
        (Role::System, _) => t!("指令与规则", "Instructions and rules").into(),
        (_, Some(replay)) => {
            text = replay.turn.said().trim().to_owned();
            for (call, result) in replay.turn.calls.iter().zip(&replay.results) {
                if !text.is_empty() {
                    text.push_str("\n\n");
                }
                text.push_str(&format!("→ {} {}\n{result}", call.name, call.arguments));
            }
            let names: Vec<&str> = (replay.turn.calls.iter())
                .map(|call| call.name.as_str())
                .collect();
            tf!("步骤：{}", "Step: {}", names.join(", "))
        }
        (Role::User, None) => match text.strip_prefix("[Janus] ") {
            Some(note) => start(note),
            None => tf!("用户：{}", "User: {}", start(&text)),
        },
        (Role::Assistant, None) => tf!("回复：{}", "Reply: {}", start(&text)),
    };
    for file in &message.attachments {
        text.push_str(&format!("\n[{}]", file.name));
    }
    Entry { title, text }
}

/// Shows them over the window; false once it is closed, by the button, a click beside it
/// or Escape.
pub(crate) fn show(context: &egui::Context, sent: &Sent) -> bool {
    let mut open = true;
    let response = Modal::new(Id::new("sent-dialog"))
        .frame(theme::floating_frame(context).inner_margin(Margin::same(20)))
        .show(context, |ui| {
            let screen = context.screen_rect();
            ui.set_width((screen.width() - 120.).clamp(280., 760.));
            ui.label(RichText::new(t!("发给模型的内容", "What the model was sent")).strong());
            ui.label(
                RichText::new(t!(
                    "最近一次模型调用的全部消息，按发送的顺序；工具说明不在其中。只保存在内存里。",
                    "Every message of the last model call in the order it was sent, without the descriptions of the tools. Kept in memory only."
                ))
                .weak(),
            );
            ui.add_space(6.);
            egui::ScrollArea::vertical()
                .max_height((screen.height() - 240.).clamp(120., 640.))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for (i, entry) in sent.messages.iter().enumerate() {
                        egui::CollapsingHeader::new(&entry.title)
                            .id_salt(i)
                            .show(ui, |ui| body(ui, &entry.text));
                    }
                });
            ui.add_space(8.);
            ui.horizontal(|ui| {
                if ui.button(t!("复制全部", "Copy all")).clicked() {
                    ui.ctx().copy_text(sent.all());
                }
                if ui.button(t!("关闭", "Close")).clicked() {
                    open = false;
                }
            });
        });
    open && !response.should_close()
}

fn body(ui: &mut egui::Ui, text: &str) {
    let end = text.char_indices().nth(SHOWN_CHARS).map(|(end, _)| end);
    let mut shown = &text[..end.unwrap_or(text.len())];
    ui.add(
        egui::TextEdit::multiline(&mut shown)
            .font(egui::TextStyle::Monospace)
            .desired_width(f32::INFINITY)
            .desired_rows(1)
            .frame(false),
    );
    if let Some(end) = end {
        let left = text[end..].chars().count();
        ui.label(
            RichText::new(tf!(
                "后面还有 {left} 个字符，“复制全部”会包含它们。",
                "{left} more characters follow; Copy all takes them too."
            ))
            .weak(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::transcript::{RecordedCall, RecordedTurn, Replay};

    #[test]
    fn every_message_is_there_with_its_calls_and_results() {
        let step = Message {
            replay: Some(Replay {
                turn: RecordedTurn {
                    text: "I read it first.".into(),
                    calls: vec![RecordedCall {
                        index: 0,
                        id: "call".into(),
                        name: "read_file".into(),
                        arguments: r#"{"path":"a.rs"}"#.into(),
                    }],
                    origin: None,
                    output: Vec::new(),
                    reasoning: None,
                    note: None,
                },
                results: vec!["fn main() {}".into()],
            }),
            ..Message::text(Role::Assistant, "")
        };
        let sent = Sent::new(&[
            Message::text(Role::System, "You are Janus."),
            Message::text(Role::User, "[Janus] Tool calls made here:\nline"),
            Message::text(Role::User, "Fix it"),
            step,
        ]);
        let titles: Vec<&str> = sent.messages.iter().map(|m| m.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "指令与规则",
                "Tool calls made here:",
                "用户：Fix it",
                "步骤：read_file"
            ]
        );
        let all = sent.all();
        for part in ["You are Janus.", "I read it first.", "a.rs", "fn main() {}"] {
            assert!(all.contains(part), "{part}: {all}");
        }
    }
}
