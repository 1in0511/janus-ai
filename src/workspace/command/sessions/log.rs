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
    /// The start of a multibyte character whose rest has not been read yet, per stream
    /// (stdout, stderr). Held back so no chunk begins or ends inside a character: a
    /// cursor or a dropped chunk then never splits one.
    partial: [Vec<u8>; 2],
}

/// Where an unfinished UTF-8 sequence at the end of `bytes` begins, or `bytes.len()`.
fn complete_prefix(bytes: &[u8]) -> usize {
    let len = bytes.len();
    for back in 1..=len.min(3) {
        let byte = bytes[len - back];
        if byte & 0xc0 == 0x80 {
            continue;
        }
        let width = match byte {
            0xc0..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf7 => 4,
            _ => return len,
        };
        return if back < width { len - back } else { len };
    }
    len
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
            partial: Default::default(),
        }
    }

    pub(super) fn append(&mut self, bytes: &[u8], stderr: bool) {
        let mut data = std::mem::take(&mut self.partial[usize::from(stderr)]);
        data.extend_from_slice(bytes);
        let complete = complete_prefix(&data);
        self.partial[usize::from(stderr)] = data.split_off(complete);
        self.push(data, stderr);
    }

    fn push(&mut self, bytes: Vec<u8>, stderr: bool) {
        if bytes.is_empty() {
            return;
        }
        self.view.cursor += 1;
        self.bytes += bytes.len();
        self.chunks.push_back(Chunk {
            sequence: self.view.cursor,
            stderr,
            bytes,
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
        // Output ended: whatever was held back is all there will be.
        for stderr in [false, true] {
            let rest = std::mem::take(&mut self.partial[usize::from(stderr)]);
            self.push(rest, stderr);
        }
        self.view.status = status;
        self.view.exit_code = code;
        self.view.error = error;
        self.view.finished_at = Some(timestamp());
    }
}

#[cfg(test)]
mod tests {
    //! Persistent terminals keep raw read chunks; a multibyte character can straddle two
    //! of them. These check what a reader of the log sees at those seams.
    use super::State;

    fn state() -> State {
        State::new("t".into(), "cmd".into(), ".".into())
    }

    #[test]
    fn a_character_split_across_two_reads_is_whole_in_a_full_snapshot() {
        let text = "你好世界".as_bytes();
        let mut log = state();
        log.append(&text[..4], false);
        log.append(&text[4..], false);
        assert_eq!(log.snapshot(0).stdout, "你好世界");
    }

    #[test]
    fn reading_with_a_cursor_never_splits_a_character() {
        let text = "你好世界".as_bytes();
        let mut log = state();
        log.append(&text[..4], false);
        let first = log.snapshot(0);
        log.append(&text[4..], false);
        let next = log.snapshot(first.cursor);
        let joined = first.stdout + &next.stdout;
        assert!(!joined.contains('\u{fffd}'), "{joined:?}");
        assert_eq!(joined, "你好世界");
    }

    #[test]
    fn dropping_old_output_never_leaves_half_a_character() {
        let mut log = state();
        // 3-byte characters in 1000-byte chunks: chunk edges fall inside characters.
        let text = "终端输出".repeat(10_000);
        for chunk in text.as_bytes().chunks(1000) {
            log.append(chunk, false);
        }
        let snapshot = log.snapshot(0);
        assert!(snapshot.truncated);
        assert!(snapshot.stdout.len() <= 65_536);
        assert!(
            !snapshot.stdout.contains('\u{fffd}'),
            "{:?}",
            snapshot.stdout.chars().take(4).collect::<String>()
        );
        assert!(text.ends_with(&snapshot.stdout));
    }

    #[test]
    fn output_that_ends_inside_a_character_is_kept_when_the_process_ends() {
        let mut log = state();
        log.append(&"好".as_bytes()[..2], false);
        log.append(b"\xff", true);
        log.finish(
            crate::domain::terminal::TerminalStatus::Exited,
            Some(0),
            None,
        );
        let snapshot = log.snapshot(0);
        assert_eq!(snapshot.stdout, "\u{fffd}");
        assert_eq!(snapshot.stderr, "\u{fffd}");
    }
}
