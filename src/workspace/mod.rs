mod command;
pub(crate) mod git_guard;
pub(crate) mod instructions;
pub(crate) mod knowledge;
mod paths;
pub(crate) mod snapshots;
pub(crate) mod tools;

pub(crate) use command::TerminalManager;
#[cfg(unix)]
pub(crate) use command::run_process_guard;
pub(crate) use paths::Workspace;
pub(crate) use tools::ToolResult;

#[cfg(test)]
pub use tests::fixture;
#[cfg(test)]
mod tests;
