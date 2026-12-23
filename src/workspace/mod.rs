mod command;
pub(crate) mod git_guard;
pub(crate) mod instructions;
pub(crate) mod knowledge;
mod paths;
pub(crate) mod snapshots;
pub(crate) mod tools;

#[cfg(unix)]
pub(crate) use command::run_process_guard;
pub(crate) use command::{TerminalManager, outputs, shell_name, terminal_text};
pub(crate) use paths::{Workspace, open_any_to_read, open_to_read};
pub(crate) use tools::{Stop, ToolResult};

#[cfg(test)]
pub use tests::fixture;
#[cfg(test)]
mod tests;
