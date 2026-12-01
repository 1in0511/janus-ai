use crate::domain::{
    execution::timestamp,
    terminal::{TerminalSnapshot, TerminalStatus},
};
use std::collections::VecDeque;

struct Chunk {
    sequence: u64,
    stderr: bool,
    bytes: Vec<u8>,
}

pub(super) struct State {
    pub view: TerminalSnapshot,
    pub stop_requested: bool,
    chunks: VecDeque<Chunk>,
    bytes: usize,
    dropped_before: u64,
}

impl State {
    pub(super) fn new(id: String, command: String, directory: String) -> Self {
        Self {
            view: TerminalSnapshot {
                session_id: id,
                command,
                working_directory: directory,
                status: TerminalStatus::Starting,
                stdout: String::new(),
                stderr: String::new(),
                cursor: 0,
                truncated: false,
                exit_code: None,
                error: None,
                started_at: timestamp(),
                finished_at: None,
            },
            chunks: VecDeque::new(),
            bytes: 0,
            dropped_before: 0,
            stop_requested: false,
        }
    }

    pub(super) fn append(&mut self, bytes: &[u8], stderr: bool) {
        if bytes.is_empty() {
            return;
        }
        self.view.cursor += 1;
        self.bytes += bytes.len();
        self.chunks.push_back(Chunk {
            sequence: self.view.cursor,
            stderr,
            bytes: bytes.to_vec(),
        });
        while self.bytes > 65_536 {
            if let Some(chunk) = self.chunks.pop_front() {
                self.bytes -= chunk.bytes.len();
                self.dropped_before = chunk.sequence;
            }
        }
    }

    pub(super) fn snapshot(&self, after: u64) -> TerminalSnapshot {
        let mut view = self.view.clone();
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        for chunk in self.chunks.iter().filter(|c| c.sequence > after) {
            if chunk.stderr {
                stderr.extend_from_slice(&chunk.bytes);
            } else {
                stdout.extend_from_slice(&chunk.bytes);
            }
        }
        view.stdout = super::super::decode_output(&stdout).into_owned();
        view.stderr = super::super::decode_output(&stderr).into_owned();
        view.truncated = self.dropped_before > after;
        view
    }

    pub(super) fn finish(
        &mut self,
        status: TerminalStatus,
        code: Option<i32>,
        error: Option<String>,
    ) {
        self.view.status = status;
        self.view.exit_code = code;
        self.view.error = error;
        self.view.finished_at = Some(timestamp());
    }
}
