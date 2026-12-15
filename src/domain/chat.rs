use super::now;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

pub(crate) use super::command::CommandInvocation;

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug, Hash)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Role {
    System,
    User,
    Assistant,
}

#[derive(Clone, Serialize, Deserialize, Debug, Hash)]
pub(crate) struct Message {
    /// Derived from persisted execution records, never stored in the UI message.
    #[serde(skip)]
    pub replay: Option<super::transcript::Replay>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<super::attachment::Attachment>,
    pub role: Role,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_content: Option<String>,
}

impl Message {
    pub(crate) fn text(role: Role, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
            attachments: Vec::new(),
            replay: None,
            reasoning_content: None,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Chat {
    #[serde(skip)]
    pub(crate) revisions: revisions::Revisions,
    pub id: u64,
    pub title: String,
    pub messages: Vec<Message>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub commands: BTreeMap<usize, CommandInvocation>,
    pub updated_at: u64,
    #[serde(default)]
    pub draft: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub draft_attachments: Vec<super::attachment::Attachment>,
    /// A saved prompt picked for the message being written, sent with it.
    #[serde(skip)]
    pub draft_command: Option<CommandInvocation>,
    #[serde(default)]
    pub workspace: Option<PathBuf>,
    /// Kept at the top of the sidebar.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// The title is one the model suggested, which follows the first message when it
    /// is edited, unlike a title the user chose.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub title_generated: bool,
    /// What this chat asks of the model on top of the default instructions: a role to
    /// play, a style, a standing request.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub instructions: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub traces: Vec<crate::domain::execution::Trace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_usage: Option<super::context::ContextUsage>,
    /// Earlier replies to a message, by the message's position, kept when its reply
    /// was written again.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub versions: BTreeMap<usize, versions::ReplyVersions>,
    // Private execution state is local to this chat, never imported from archives.
    #[serde(skip)]
    pub error: Option<String>,
}

/// A title the model suggested, as the sidebar shows it: its first line without
/// thinking, a "Title:" label, quotes or markdown, and a closing full stop.
pub(crate) fn tidy_title(text: &str) -> Option<String> {
    let text = text
        .rfind("</think>")
        .map_or(text, |end| &text[end + "</think>".len()..]);
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let decorated = |c: char| c.is_whitespace() || "\"'`*#_“”‘’「」『』《》".contains(c);
    let mut line = line.trim_matches(decorated);
    for label in [
        "title:",
        "title：",
        "标题:",
        "标题：",
        "タイトル:",
        "タイトル：",
    ] {
        if line.len() >= label.len()
            && line.is_char_boundary(label.len())
            && line[..label.len()].eq_ignore_ascii_case(label)
        {
            line = line[label.len()..].trim_matches(decorated);
        }
    }
    let line = line
        .trim_end_matches(['.', '。', '!', '！'])
        .trim_matches(decorated);
    // At most 48 characters, ending on a whole word where there are words.
    let mut title = String::new();
    for word in line.split_whitespace() {
        let room = 48 - title.chars().count();
        let gap = usize::from(!title.is_empty());
        if word.chars().count() + gap > room {
            if title.is_empty() {
                title = word.chars().take(48).collect();
            }
            break;
        }
        if gap == 1 {
            title.push(' ');
        }
        title.push_str(word);
    }
    (!title.is_empty()).then_some(title)
}

/// What a title request quotes of a message.
fn clip(text: &str) -> String {
    text.trim().chars().take(2_000).collect()
}

/// The title a chat takes from its first message: its first 26 characters, with line
/// breaks and runs of spaces folded into single spaces.
fn title_of(content: &str) -> String {
    let mut title = String::new();
    for word in content.split_whitespace() {
        if !title.is_empty() {
            title.push(' ');
        }
        title.push_str(word);
        if title.chars().count() >= 26 {
            break;
        }
    }
    let title: String = title.chars().take(26).collect();
    title.trim_end().to_owned()
}

impl Chat {
    pub(crate) fn revision(&self) -> u64 {
        self.revisions.version
    }

    /// Whether the title, the workspace folder's name or a message holds `needle`,
    /// letter case aside.
    pub(crate) fn matches(&self, needle: &str) -> bool {
        contains_ignoring_case(&self.title, needle)
            || self
                .workspace
                .as_deref()
                .and_then(std::path::Path::file_name)
                .is_some_and(|name| contains_ignoring_case(&name.to_string_lossy(), needle))
            || self
                .messages
                .iter()
                .any(|message| contains_ignoring_case(&message.content, needle))
    }

    /// After a first exchange that went well, the question and reply to name the chat
    /// by, while it still has the title its first message gave it.
    pub(crate) fn title_request(&self) -> Option<(String, String)> {
        let [question, answer] = self.messages.as_slice() else {
            return None;
        };
        (self.error.is_none()
            && question.role == Role::User
            && answer.role == Role::Assistant
            && !question.content.trim().is_empty()
            && !answer.content.trim().is_empty()
            && !self.title_generated
            && self.title == title_of(&question.content))
        .then(|| (clip(&question.content), clip(&answer.content)))
    }

    /// Takes a title the model suggested for `question` while the chat had `expected`,
    /// unless it was renamed or its first message changed since.
    pub(crate) fn suggest_title(&mut self, expected: &str, question: &str, title: String) -> bool {
        let current = self.messages.first().map(|message| clip(&message.content));
        if self.title_generated || self.title != expected || current.as_deref() != Some(question) {
            return false;
        }
        self.title = title;
        self.title_generated = true;
        self.touch();
        true
    }

    // Metadata edits do not invalidate message or tool histories.
    pub(crate) fn touch(&mut self) {
        self.revisions.touch();
    }

    /// The model that last answered in the chat, where that was recorded.
    pub(crate) fn last_model(&self) -> Option<&str> {
        self.traces
            .iter()
            .rev()
            .flat_map(|trace| trace.steps.iter().rev())
            .find_map(|step| step.model.as_deref())
    }

    /// Whether the chat holds nothing the user put into it, so it can stay out of the
    /// list and be reused for the next new chat. One the user pinned is kept where it is.
    pub(crate) fn is_blank(&self) -> bool {
        !self.pinned
            && self.messages.is_empty()
            && self.workspace.is_none()
            && self.draft.is_empty()
            && self.draft_attachments.is_empty()
            && self.draft_command.is_none()
            && self.instructions.is_empty()
    }

    pub(crate) fn new(id: u64) -> Self {
        Self {
            revisions: revisions::Revisions::default(),
            id,
            title: t!("新对话", "New chat").into(),
            messages: vec![],
            commands: BTreeMap::new(),
            updated_at: now(),
            draft: String::new(),
            draft_attachments: Vec::new(),
            draft_command: None,
            workspace: None,
            pinned: false,
            title_generated: false,
            instructions: String::new(),
            traces: Vec::new(),
            context_usage: None,
            versions: BTreeMap::new(),
            error: None,
        }
    }

    pub(crate) fn set_workspace(&mut self, path: Option<PathBuf>) {
        self.touch();
        if self.workspace != path {
            self.context_usage = None;
            // File changes made in the folder left behind can be undone only there.
            if let Some(left) = &self.workspace {
                for (position, trace) in self.traces.iter_mut().enumerate() {
                    for (index, step) in trace.steps.iter_mut().enumerate() {
                        if step.workspace.is_none()
                            && (step.change.is_some() || !step.changes.is_empty())
                        {
                            step.workspace = Some(left.clone());
                            self.revisions.step(position, index);
                        }
                    }
                }
            }
        }
        self.workspace = path;
        self.updated_at = now();
    }

    #[cfg(test)]
    pub fn begin(&mut self, content: String) -> Vec<Message> {
        self.begin_command(content, None);
        self.context()
    }

    pub(crate) fn begin_command(&mut self, content: String, command: Option<CommandInvocation>) {
        self.touch();
        self.context_usage = None;
        // A chat named before its first message keeps the name it was given.
        if self.messages.is_empty() && untitled(&self.title) {
            self.title_generated = false;
            self.title = if content.is_empty() {
                command
                    .as_ref()
                    .map(|command| command.name.clone())
                    .or_else(|| self.draft_attachments.first().map(|a| a.name.clone()))
                    .unwrap_or_else(|| t!("新对话", "New chat").into())
            } else {
                title_of(&content)
            };
        }
        self.error = None;
        self.updated_at = now();
        if let Some(command) = command {
            self.commands.insert(self.messages.len(), command);
        }
        self.messages.push(Message {
            replay: None,
            attachments: std::mem::take(&mut self.draft_attachments),
            reasoning_content: None,
            role: Role::User,
            content,
        });
        self.revisions.message(self.messages.len() - 1);
        self.messages.push(Message {
            replay: None,
            attachments: Vec::new(),
            reasoning_content: None,
            role: Role::Assistant,
            content: String::new(),
        });
        self.revisions.message(self.messages.len() - 1);
    }

    /// Changes what a reply says, as if the model had written it that way. Its tool
    /// steps stay where they were, as close to their place in the text as it allows.
    pub(crate) fn edit_reply(&mut self, position: usize, content: &str) -> bool {
        let Some(message) = self
            .messages
            .get_mut(position)
            .filter(|message| message.role == Role::Assistant)
        else {
            return false;
        };
        let content = content.trim_end();
        if content.trim().is_empty() || message.content == content {
            return false;
        }
        message.content = content.into();
        self.revisions.message(position);
        self.touch();
        true
    }

    pub(crate) fn append_answer(&mut self, text: &str) {
        if let Some(position) = self.messages.len().checked_sub(1) {
            self.messages[position].content.push_str(text);
            self.revisions.message(position);
        }
    }

    /// Takes back the last `bytes` of the reply being written. Steps placed inside the
    /// removed text move to its new end, ahead of whatever is written next.
    pub(crate) fn retract_answer(&mut self, bytes: usize) {
        let Some(position) = self.messages.len().checked_sub(1) else {
            return;
        };
        let message = &mut self.messages[position];
        let Some(end) = message.content.len().checked_sub(bytes).filter(|&end| {
            message.role == Role::Assistant && message.content.is_char_boundary(end)
        }) else {
            return;
        };
        message.content.truncate(end);
        self.revisions.message(position);
        for (index, trace) in self.traces.iter_mut().enumerate() {
            if trace.message != position {
                continue;
            }
            for (step_index, step) in trace.steps.iter_mut().enumerate() {
                if step.text_offset.is_some_and(|offset| offset > end) {
                    step.text_offset = Some(end);
                    self.revisions.step(index, step_index);
                }
            }
        }
    }

    pub(crate) fn finish(&mut self, error: Option<String>) {
        self.touch();
        self.finish_steps(
            if error.is_some() {
                crate::domain::execution::StepStatus::Failed
            } else {
                crate::domain::execution::StepStatus::Stopped
            },
            error
                .as_deref()
                .unwrap_or(t!("执行已停止", "Execution stopped")),
        );
        if let Some(error) = &error {
            self.record_failure(error);
        }
        if self
            .messages
            .last()
            .is_some_and(|m| m.role == Role::Assistant && m.content.is_empty())
            && !self
                .traces
                .iter()
                .any(|trace| trace.message == self.messages.len() - 1 && !trace.steps.is_empty())
            && !self.restore_kept_reply(self.messages.len() - 1)
        {
            self.messages.pop();
            let count = self.messages.len();
            self.retain_traces(|trace| trace.message < count);
        }
        self.error = error;
        self.updated_at = now();
    }

    /// Records that the latest request ended with `error` where none of its steps says
    /// so: one that failed after its last model call completed (a round limit, a reply
    /// that could not be used, a request grown too large) would otherwise read as a
    /// finished answer to the next request.
    fn record_failure(&mut self, error: &str) {
        let Some(last) = self.messages.len().checked_sub(1) else {
            return;
        };
        if self.messages[last].role != Role::Assistant || self.failed(last) {
            return;
        }
        let Some(position) = self
            .traces
            .iter()
            .rposition(|trace| trace.message == last && !trace.steps.is_empty())
        else {
            return;
        };
        let mut step = crate::domain::execution::Step::new(
            "model:error".into(),
            crate::domain::execution::StepKind::Model,
            t!("请求出错", "Request failed").into(),
        );
        step.finish(crate::domain::execution::StepStatus::Failed, error);
        let trace = &mut self.traces[position];
        trace.steps.push(step);
        self.revisions.step(position, trace.steps.len() - 1);
    }

    pub(crate) fn start_trace(&mut self, request: u64) {
        self.touch();
        if let Some(message) = self.messages.len().checked_sub(1) {
            let first = self
                .traces
                .iter()
                .position(|trace| trace.message == message)
                .unwrap_or(self.traces.len());
            self.traces.retain(|trace| trace.message != message);
            self.traces.push(crate::domain::execution::Trace {
                message,
                request,
                steps: Vec::new(),
            });
            self.traces_changed_from(first);
        }
    }

    /// Keeps the traces `keep` approves. The store keeps traces by their place in the
    /// list, so those after one taken out of the middle are saved again in their new places.
    fn retain_traces(&mut self, keep: impl Fn(&crate::domain::execution::Trace) -> bool) {
        let first = self
            .traces
            .iter()
            .position(|trace| !keep(trace))
            .unwrap_or(self.traces.len());
        self.traces.retain(keep);
        self.traces_changed_from(first);
    }

    /// Marks the traces from `first` on as changed, and forgets those past the end.
    fn traces_changed_from(&mut self, first: usize) {
        self.revisions
            .truncate(self.messages.len(), self.traces.len());
        for (position, trace) in self.traces.iter().enumerate().skip(first) {
            self.revisions.trace(position, trace.steps.len());
        }
    }

    #[cfg(test)]
    pub fn update_step(&mut self, request: u64, step: crate::domain::execution::Step) {
        self.apply_step(request, step.into());
    }

    pub(crate) fn apply_step(
        &mut self,
        request: u64,
        mut update: crate::domain::execution::StepUpdate,
    ) {
        if let Some((position, trace)) = self
            .traces
            .iter_mut()
            .enumerate()
            .rev()
            .find(|(_, trace)| trace.request == request)
        {
            if let super::execution::StepUpdate::Snapshot(step) = &mut update {
                if step.kind == super::execution::StepKind::Model
                    && step.status == super::execution::StepStatus::Completed
                    && let Some(message) = self.messages.get_mut(trace.message)
                {
                    message.reasoning_content = step.reasoning_content.clone();
                    self.revisions.message(trace.message);
                }
                step.text_offset = self.messages.get(trace.message).map(|m| m.content.len());
            }
            if let Some(index) = update.apply(&mut trace.steps) {
                self.revisions.step(position, index);
            }
        }
    }

    /// Drops what a damaged or hand-edited file can hold that does not fit the
    /// messages: earlier replies kept for a message that is not a question answered by
    /// the next one, a reply shown past those kept, and steps or saved prompts of
    /// messages that are not there.
    ///
    /// What changed is marked for the next save, so the file holds the chat as mended:
    /// traces are saved by position, and those after one taken out move up.
    pub(crate) fn mend(&mut self) {
        let messages = &self.messages;
        let role = |at: usize| messages.get(at).map(|message| &message.role);
        let mut mended = Vec::new();
        self.versions.retain(|&asked, _| {
            let fits = role(asked) == Some(&Role::User)
                && role(asked.saturating_add(1)) == Some(&Role::Assistant);
            if !fits {
                mended.push(asked);
            }
            fits
        });
        for (&asked, versions) in &mut self.versions {
            let shown = versions.shown.min(versions.others.len());
            if shown != versions.shown {
                versions.shown = shown;
                mended.push(asked);
            }
        }
        let first_trace = self
            .traces
            .iter()
            .position(|trace| trace.message >= messages.len());
        self.traces.retain(|trace| trace.message < messages.len());
        let commands = self.commands.len();
        self.commands.retain(|&at, _| at < messages.len());
        let count = self.messages.len();
        for position in &mended {
            if *position < count {
                self.revisions.message(*position);
            }
        }
        if let Some(first) = first_trace {
            self.traces_changed_from(first);
        }
        if !mended.is_empty() || first_trace.is_some() || commands != self.commands.len() {
            self.revisions.touch();
        }
    }

    /// Closes what a reply left running when the app closed or crashed under it, and
    /// says so where Continue can pick the work up.
    pub(crate) fn recover_after_close(&mut self) {
        // Only the latest request can have been running; a step left open further back
        // says nothing about how the chat ended.
        let interrupted = self.traces.last().is_some_and(|trace| {
            trace
                .steps
                .iter()
                .any(|step| step.status == crate::domain::execution::StepStatus::Running)
        });
        self.finish_steps(
            crate::domain::execution::StepStatus::Stopped,
            t!(
                "上次执行因应用关闭而中断",
                "Interrupted when the app was closed"
            ),
        );
        if self
            .messages
            .last()
            .is_some_and(|m| m.role == Role::Assistant && m.content.is_empty())
            && !self
                .traces
                .iter()
                .any(|trace| trace.message == self.messages.len() - 1 && !trace.steps.is_empty())
            && !self.restore_kept_reply(self.messages.len() - 1)
        {
            self.messages.pop();
            self.touch();
        }
        if interrupted && self.error.is_none() {
            self.error = Some(
                t!(
                    "上次回复因应用关闭而中断（interrupted=closed），任务可能未完成；点“继续”可以接着做",
                    "The last reply was cut off when the app closed (interrupted=closed), and the task may not be finished; click Continue to pick up where it left off"
                )
                .into(),
            );
        }
    }

    /// Ends every step still running with `status`, and says whether there was one.
    pub(crate) fn finish_steps(
        &mut self,
        status: crate::domain::execution::StepStatus,
        detail: &str,
    ) -> bool {
        let mut changed = false;
        for (position, trace) in self.traces.iter_mut().enumerate() {
            for (index, step) in trace.steps.iter_mut().enumerate() {
                if step.status == crate::domain::execution::StepStatus::Running {
                    step.finish(status, detail);
                    self.revisions.step(position, index);
                    changed = true;
                }
            }
        }
        if changed {
            self.touch();
        }
        changed
    }

    /// A new chat `id` holding this one up to and including the message at `position`,
    /// with its tool records, so the conversation can go another way from there.
    pub(crate) fn branch(&self, id: u64, position: usize) -> Option<Chat> {
        let count = position + 1;
        if count > self.messages.len() {
            return None;
        }
        let title = &self.title;
        let mut chat = Chat::new(id);
        chat.title = tf!("{title}（分支）", "{title} (branch)");
        chat.messages = self.messages[..count].to_vec();
        chat.commands = self
            .commands
            .range(..count)
            .map(|(index, command)| (*index, command.clone()))
            .collect();
        chat.traces = self
            .traces
            .iter()
            .filter(|trace| trace.message < count)
            .cloned()
            .collect();
        // A message's earlier replies go along only when its reply does.
        chat.versions = self
            .versions
            .range(..position)
            .map(|(index, versions)| (*index, versions.clone()))
            .collect();
        chat.workspace.clone_from(&self.workspace);
        chat.instructions.clone_from(&self.instructions);
        Some(chat)
    }

    pub(crate) fn restart_from(&mut self, position: usize, content: &str) -> Option<()> {
        let message = self.messages.get(position)?;
        let content = content.trim();
        let command = self.commands.get(&position).cloned();
        if message.role != Role::User
            || (content.is_empty() && message.attachments.is_empty() && command.is_none())
        {
            return None;
        }
        // Titles made before whitespace was folded count as made from the message too.
        // A suggested title stays while the message does, and follows it once edited.
        let keep_title = position == 0
            && if self.title_generated {
                message.content.trim() == content
            } else {
                self.title != title_of(&message.content)
                    && self.title != message.content.chars().take(26).collect::<String>()
            };
        let custom_title = keep_title.then(|| (self.title.clone(), self.title_generated));
        let original_attachments = message.attachments.clone();
        let versions = self.keep_replies(position, content);
        let draft_attachments =
            std::mem::replace(&mut self.draft_attachments, original_attachments);
        self.messages.truncate(position);
        self.commands.retain(|index, _| *index < position);
        self.versions.retain(|index, _| *index < position);
        self.retain_traces(|trace| trace.message < position);
        // A title made from the first message follows it when it is written again.
        if position == 0 && !keep_title {
            self.title = t!("新对话", "New chat").into();
        }
        self.begin_command(content.to_owned(), command);
        self.draft_attachments = draft_attachments;
        if let Some(versions) = versions {
            self.versions.insert(position, versions);
        }
        if let Some((title, generated)) = custom_title {
            self.title = title;
            self.title_generated = generated;
        }
        Some(())
    }
}

/// Whether `title` is the one a chat starts with, in either language, as a chat made
/// before the language changed keeps it.
fn untitled(title: &str) -> bool {
    title.trim().is_empty() || title == "新对话" || title == "New chat"
}

#[cfg(test)]
mod command_tests;

mod context;
mod markdown;
pub(crate) mod versions;

mod replay;
mod revisions;
#[cfg(test)]
mod tests;
mod undo;
pub(crate) use undo::{UNDO_STEP, UndoReach};

/// Substring search that ignores letter case without copying the text.
pub(crate) fn contains_ignoring_case(haystack: &str, needle: &str) -> bool {
    needle.is_empty() || find_ignoring_case(haystack, needle, 0).is_some()
}

/// Where `needle` first occurs in `haystack` from byte `from` on, letter case aside:
/// the bytes of `haystack` it takes, which may be more or fewer than the needle's.
pub(crate) fn find_ignoring_case(
    haystack: &str,
    needle: &str,
    from: usize,
) -> Option<std::ops::Range<usize>> {
    let rest = haystack.get(from..)?;
    if needle.is_empty() {
        return None;
    }
    // Letters in English and characters without case, such as Chinese, are compared
    // byte by byte, which is fast enough for thousands of chats at each key typed.
    if needle
        .chars()
        .all(|c| c.is_ascii() || !(c.is_lowercase() || c.is_uppercase()))
    {
        let bytes = needle.as_bytes();
        return rest
            .as_bytes()
            .windows(bytes.len())
            .position(|window| window.eq_ignore_ascii_case(bytes))
            .map(|at| from + at..from + at + bytes.len());
    }
    // Others, as accented, Greek, Cyrillic or full-width letters, one character at
    // a time.
    let same = |a: char, b: char| a == b || a.to_lowercase().eq(b.to_lowercase());
    rest.char_indices().find_map(|(at, _)| {
        let mut taken = rest[at..].char_indices();
        let mut end = at;
        for wanted in needle.chars() {
            let (offset, found) = taken.next()?;
            if !same(found, wanted) {
                return None;
            }
            end = at + offset + found.len_utf8();
        }
        Some(from + at..from + end)
    })
}
