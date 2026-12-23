use crate::{
    domain::{
        execution::timestamp,
        terminal::{TerminalSnapshot, TerminalStatus},
    },
    workspace::command::outputs::Kept,
};
use std::collections::VecDeque;

struct Chunk {
    sequence: u64,
    stderr: bool,
    bytes: Vec<u8>,
}

/// Output kept per terminal; past it, the oldest is dropped, except its start.
const MAX_BYTES: usize = 65_536;
/// The start of the output, kept when later output is dropped: a server prints its
/// address first, and a build its first error early.
const HEAD_BYTES: usize = 8 * 1024;

pub(super) struct State {
    pub view: TerminalSnapshot,
    pub stop_requested: bool,
    /// How far the model has read, so stopping gives it only what it has not seen.
    pub read: u64,
    chunks: VecDeque<Chunk>,
    bytes: usize,
    /// The newest chunk dropped, by sequence; chunks between the head and it are gone.
    dropped_before: u64,
    /// The first chunks, never dropped, and whether more may still join them.
    head_chunks: usize,
    head_open: bool,
    /// Bytes dropped between the head and what follows.
    left_out: usize,
    /// The start of a multibyte character whose rest has not been read yet, per stream
    /// (stdout, stderr). Held back so no chunk begins or ends inside a character: a
    /// cursor or a dropped chunk then never splits one.
    partial: [Vec<u8>; 2],
    /// All of each stream (stdout, stderr), once a chunk of it is dropped.
    pub kept: [Kept; 2],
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
                stdout_file: None,
                stderr_file: None,
                exit_code: None,
                error: None,
                started_at: timestamp(),
                finished_at: None,
            },
            chunks: VecDeque::new(),
            bytes: 0,
            dropped_before: 0,
            head_chunks: 0,
            head_open: true,
            left_out: 0,
            stop_requested: false,
            read: 0,
            partial: Default::default(),
            kept: Default::default(),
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
        self.head_open &= self.bytes <= HEAD_BYTES;
        if self.head_open {
            self.head_chunks += 1;
        }
        self.kept[usize::from(stderr)].push(&bytes);
        self.chunks.push_back(Chunk {
            sequence: self.view.cursor,
            stderr,
            bytes,
        });
        while self.bytes > MAX_BYTES && self.chunks.len() > self.head_chunks + 1 {
            let stream = self.chunks[self.head_chunks].stderr;
            self.kept[usize::from(stream)].begin(|| {
                let held = self.chunks.iter().filter(|chunk| chunk.stderr == stream);
                held.flat_map(|chunk| chunk.bytes.iter().copied()).collect()
            });
            if let Some(chunk) = self.chunks.remove(self.head_chunks) {
                self.bytes -= chunk.bytes.len();
                self.left_out += chunk.bytes.len();
                self.dropped_before = chunk.sequence;
            }
        }
    }

    pub(super) fn snapshot(&self, after: u64) -> TerminalSnapshot {
        let mut view = self.view.clone();
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        // A reader that sees the head is told where output was left out after it.
        let head_seen = self.head_chunks > 0 && self.chunks[self.head_chunks - 1].sequence > after;
        for (index, chunk) in self.chunks.iter().enumerate() {
            if index == self.head_chunks && head_seen && self.left_out > 0 {
                let named = self.kept.iter().find(|kept| kept.name().is_some());
                let omission = named.unwrap_or(&self.kept[0]).omission(self.left_out);
                stdout.extend_from_slice(omission.as_bytes());
            }
            if chunk.sequence <= after {
                continue;
            }
            if chunk.stderr {
                stderr.extend_from_slice(&chunk.bytes);
            } else {
                stdout.extend_from_slice(&chunk.bytes);
            }
        }
        view.stdout = super::super::terminal_text(&super::super::decode_output(&stdout));
        view.stderr = super::super::terminal_text(&super::super::decode_output(&stderr));
        view.truncated = self.dropped_before > after;
        [view.stdout_file, view.stderr_file] =
            [0, 1].map(|stream: usize| self.kept[stream].name().map(str::to_owned));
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
            self.kept[usize::from(stderr)].end();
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
        assert!(
            !snapshot.stdout.contains('\u{fffd}'),
            "{:?}",
            snapshot.stdout.chars().take(4).collect::<String>()
        );
        // The start is kept beside the end, with what was left out between them.
        let (head, tail) = snapshot.stdout.split_once("\n[… ").unwrap();
        let (left_out, tail) = tail.split_once(" bytes left out …]\n").unwrap();
        assert!(text.starts_with(head) && text.ends_with(tail));
        assert!(head.len() <= 8 * 1024 && head.len() + tail.len() <= 65_536);
        assert_eq!(
            head.len() + left_out.parse::<usize>().unwrap() + tail.len(),
            text.len()
        );
        // A reader part way into the start is told too; one past it only by `truncated`.
        let within = log.snapshot(log.chunks[0].sequence);
        assert!(within.stdout.contains(" bytes left out …]\n"));
        let later = log.snapshot(log.chunks[log.head_chunks - 1].sequence);
        assert!(later.truncated && !later.stdout.contains("left out"));
        assert!(text.ends_with(&later.stdout));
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
