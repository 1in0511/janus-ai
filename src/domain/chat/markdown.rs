//! A chat as a Markdown document, to copy or save outside Janus.
use super::{Chat, Role};

impl Chat {
    /// The title, the chat's own instructions if it has any, then each message under who
    /// wrote it; thinking and tool steps are left out.
    pub(crate) fn markdown(&self) -> String {
        let mut document = format!("# {}\n", self.title.trim());
        let instructions = self.instructions.trim();
        if !instructions.is_empty() {
            document.push_str(&format!(
                "\n> **{}**\n",
                t!("对话指令", "Chat instructions")
            ));
            for line in instructions.lines() {
                document.push_str(format!("> {line}").trim_end());
                document.push('\n');
            }
        }
        for message in &self.messages {
            let author = match message.role {
                Role::User => t!("你", "You"),
                Role::Assistant => "Janus",
                Role::System => continue,
            };
            document.push_str(&format!("\n## {author}\n\n"));
            let text = message.content.trim();
            if !text.is_empty() {
                document.push_str(text);
                document.push('\n');
            }
            if !message.attachments.is_empty() {
                if !text.is_empty() {
                    document.push('\n');
                }
                for attachment in &message.attachments {
                    document.push_str(&format!(
                        "- {}{}\n",
                        t!("附件：", "Attachment: "),
                        attachment.name
                    ));
                }
            }
        }
        document
    }

    /// A file name for the exported chat: its title without characters file systems refuse.
    pub(crate) fn markdown_file_name(&self) -> String {
        self.file_name("md")
    }

    /// The exported chat's file name, ending in `extension`.
    pub(crate) fn file_name(&self, extension: &str) -> String {
        let name: String = self
            .title
            .trim()
            .chars()
            .map(|c| {
                if c.is_control() || r#"/\:*?"<>|"#.contains(c) {
                    '-'
                } else {
                    c
                }
            })
            .take(80)
            .collect();
        let name = name.trim_matches(|c: char| c == '.' || c.is_whitespace());
        if name.is_empty() {
            format!("Janus.{extension}")
        } else {
            format!("{name}.{extension}")
        }
    }
}
