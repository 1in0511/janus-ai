//! Earlier replies to a message, kept when the reply is written again, so a reply the
//! user liked better is never lost to a regeneration.
use super::{Chat, Role};
use crate::domain::execution::{Step, Trace};
use serde::{Deserialize, Serialize};

/// Replies kept at most for one message, the one shown included.
const MAX_VERSIONS: usize = 10;

/// One reply to a message: its text, thinking and steps.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct ReplyVersion {
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Step>,
}

/// The replies a message has had besides the one shown, in the order they were
/// written; the one shown sits at `shown` among them.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct ReplyVersions {
    pub others: Vec<ReplyVersion>,
    pub shown: usize,
}

impl ReplyVersions {
    /// How many replies there are, the one shown included.
    pub(crate) fn count(&self) -> usize {
        self.others.len() + 1
    }
}

impl Chat {
    /// The replies to keep for the message at `position` when it is sent again as
    /// `content`, with the new reply to come last. Only the last exchange of a chat
    /// without a workspace keeps them: an edited message asks something else, and a
    /// workspace reply's file changes cannot be swapped back.
    pub(super) fn keep_replies(&mut self, position: usize, content: &str) -> Option<ReplyVersions> {
        let reply_at = position + 1;
        let unchanged = self
            .messages
            .get(position)
            .is_some_and(|message| message.content.trim() == content);
        if self.workspace.is_some() || !unchanged || reply_at + 1 < self.messages.len() {
            return None;
        }
        let mut versions = self.versions.remove(&position).unwrap_or_default();
        // A reply that failed before saying anything is not worth going back to.
        let reply = self
            .messages
            .get(reply_at)
            .filter(|reply| reply.role == Role::Assistant && !reply.content.trim().is_empty());
        let mut kept = None;
        if reply.is_some() {
            let shown = versions.shown.min(versions.others.len());
            versions.others.insert(shown, self.reply_version(reply_at));
            kept = Some(shown);
        }
        // The oldest goes, unless it is the reply shown until now, which the user went
        // back to: the next oldest goes instead.
        while versions.others.len() >= MAX_VERSIONS {
            let oldest = usize::from(kept == Some(0));
            versions.others.remove(oldest);
            if let Some(at) = kept.as_mut()
                && *at > oldest
            {
                *at -= 1;
            }
        }
        versions.shown = versions.others.len();
        (!versions.others.is_empty()).then_some(versions)
    }

    /// How many replies to the message at `position` sending it again as `content`
    /// would drop, the one shown included, when earlier ones were kept for it and would
    /// not be any longer, as when the message was edited; otherwise none.
    pub(crate) fn replies_dropped(&self, position: usize, content: &str) -> usize {
        let Some(versions) = self.versions.get(&position) else {
            return 0;
        };
        let unchanged = self
            .messages
            .get(position)
            .is_some_and(|message| message.content.trim() == content.trim());
        let later = position + 2 < self.messages.len();
        if self.workspace.is_none() && unchanged && !later {
            0
        } else {
            versions.count()
        }
    }

    fn reply_version(&self, reply_at: usize) -> ReplyVersion {
        let reply = &self.messages[reply_at];
        ReplyVersion {
            content: reply.content.clone(),
            reasoning: reply.reasoning_content.clone(),
            steps: self
                .traces
                .iter()
                .filter(|trace| trace.message == reply_at)
                .flat_map(|trace| trace.steps.iter().cloned())
                .collect(),
        }
    }

    /// Shows reply `index`, counted in the order they were written, to the message at
    /// `position`; the reply shown until now joins the others. Returns whether it
    /// changed anything.
    pub(crate) fn show_reply(&mut self, position: usize, index: usize) -> bool {
        let reply_at = position + 1;
        let shown = match self.versions.get(&position) {
            Some(versions) if index != versions.shown && index < versions.count() => versions.shown,
            _ => return false,
        };
        if self
            .messages
            .get(reply_at)
            .is_none_or(|reply| reply.role != Role::Assistant)
        {
            return false;
        }
        let current = self.reply_version(reply_at);
        let versions = self.versions.get_mut(&position).expect("checked above");
        let mut all = std::mem::take(&mut versions.others);
        all.insert(shown.min(all.len()), current);
        let chosen = all.remove(index);
        versions.others = all;
        versions.shown = index;
        let reply = &mut self.messages[reply_at];
        reply.content = chosen.content;
        reply.reasoning_content = chosen.reasoning;
        // Every trace from the reply's on may change its place in the list.
        let first = self
            .traces
            .iter()
            .position(|trace| trace.message == reply_at)
            .unwrap_or(self.traces.len());
        match self
            .traces
            .iter()
            .position(|trace| trace.message == reply_at)
        {
            // Steps of the request that wrote the reply shown until now, arriving late,
            // must not land in the one swapped in: the trace no longer answers to it.
            Some(trace) => {
                self.traces[trace].steps = chosen.steps;
                self.traces[trace].request = 0;
            }
            None if !chosen.steps.is_empty() => self.traces.push(Trace {
                message: reply_at,
                request: 0,
                steps: chosen.steps,
            }),
            None => {}
        }
        self.traces
            .retain(|trace| trace.message != reply_at || !trace.steps.is_empty());
        self.revisions.message(position);
        self.revisions.message(reply_at);
        self.traces_changed_from(first);
        // What went wrong with the newest reply, and its Continue, are not about
        // the one now shown.
        self.error = None;
        self.touch();
        true
    }

    /// Puts back the reply a regeneration replaced when the new one, at `reply_at`, ended
    /// before it said or did anything; dropping it would leave the earlier replies out
    /// of reach once the chat goes on. Returns whether it did.
    pub(super) fn restore_kept_reply(&mut self, reply_at: usize) -> bool {
        let Some(position) = reply_at.checked_sub(1) else {
            return false;
        };
        let newest = match self.versions.get(&position) {
            Some(versions)
                if !versions.others.is_empty() && versions.shown == versions.others.len() =>
            {
                versions.others.len() - 1
            }
            _ => return false,
        };
        if !self.show_reply(position, newest) {
            return false;
        }
        // The empty reply joined the others, last; it is not worth going back to.
        if let Some(versions) = self.versions.get_mut(&position) {
            versions.others.pop();
            versions.shown = versions.others.len();
            if versions.others.is_empty() {
                self.versions.remove(&position);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests;
