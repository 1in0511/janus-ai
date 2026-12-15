mod command;
pub(crate) mod tool;
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) mod attachment;
pub(crate) mod changes;
mod chat;
pub(crate) mod context;
pub(crate) mod date;
pub(crate) mod execution;
pub(crate) mod model;
pub(crate) mod question;
mod session;
pub(crate) mod settings;
pub(crate) mod terminal;
pub(crate) mod transcript;

#[cfg(test)]
pub(crate) use chat::versions::ReplyVersion;
pub(crate) use chat::{
    Chat, CommandInvocation, Message, Role, UNDO_STEP, UndoReach, find_ignoring_case, tidy_title,
    versions::ReplyVersions,
};
pub(crate) use session::SavedState;
pub(crate) use settings::Settings;

pub(crate) const SYSTEM: &str = "You are a helpful interactive assistant. Answer in the user's language. Retain conversation context. No external action tools are connected: do not claim to have run commands, visited websites, or changed files.";
/// The part of `SYSTEM` a chat whose MCP servers offer tools says otherwise.
pub(crate) const NO_TOOLS: &str = "No external action tools are connected: do not claim to have run commands, visited websites, or changed files.";
pub(crate) const WITH_TOOLS: &str = "Tools from the user's MCP servers are offered with this request: use them when they help, and do not claim to have done anything they did not do.";

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
