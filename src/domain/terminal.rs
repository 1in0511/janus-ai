use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TerminalStatus {
    Starting,
    Running,
    Exited,
    Stopped,
    Failed,
}

impl TerminalStatus {
    pub(crate) fn active(self) -> bool {
        matches!(self, Self::Starting | Self::Running)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct TerminalSnapshot {
    pub session_id: String,
    pub command: String,
    pub working_directory: String,
    pub status: TerminalStatus,
    pub stdout: String,
    pub stderr: String,
    pub cursor: u64,
    pub truncated: bool,
    /// What each stream is called where all of it is kept, once a part is not here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdout_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stderr_file: Option<String>,
    pub exit_code: Option<i32>,
    pub error: Option<String>,
    pub started_at: u64,
    pub finished_at: Option<u64>,
}
