//! What a command prints beyond the room its result has, kept whole in a file: the first
//! error of a long build log is often in the part the result leaves out. Each chat has a
//! folder for them, private to the user and out of reach of sandboxed commands.
use super::{HEAD_BYTES, Screen, utf16_order, utf16_text, whole_characters};
use crate::workspace::{
    Workspace,
    tools::kept::{private_file, private_folder},
};
use janus_context::byte_floor;
use serde_json::Value;
use std::{
    collections::VecDeque,
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime},
};

/// The most kept of one stream of a command.
const MAX_STREAM: u64 = 64 << 20;
/// How long outputs stay.
const KEPT_FOR: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// The most all outputs take together: past it, the oldest go first.
const MAX_TOTAL: u64 = 1 << 30;
/// Room left free on the disk beside what a stream may take, for saving chats.
const ROOM_LEFT: u64 = 128 << 20;
/// How much of a line without an end is held back in case it is written over, as a
/// progress bar is, before it goes to the file.
const LINE_HELD: usize = 64 * 1024;

/// One stream of a command's output, written to a file once a part of it would be lost.
#[derive(Default)]
pub(super) struct Kept {
    /// The chat's folder, until the stream has a file or could not have one.
    folder: Option<PathBuf>,
    name: Option<String>,
    writer: Option<Writer>,
    /// Whether more was printed than the file may hold.
    full: bool,
}

impl Kept {
    pub(super) fn new(workspace: &Workspace) -> Self {
        // In the workspace commands could read it, and change it.
        let inside = |folder: &PathBuf| {
            let real = folder.ancestors().find_map(|part| part.canonicalize().ok());
            folder.starts_with(&workspace.root)
                || real.is_none_or(|real| real.starts_with(&workspace.root))
        };
        let mut kept = Self::default();
        kept.folder = workspace.outputs.clone().filter(|folder| !inside(folder));
        kept
    }

    /// Opens the file with what is `held` of the stream, the first time a part of it is
    /// about to be dropped.
    pub(super) fn begin(&mut self, held: impl FnOnce() -> Vec<u8>) {
        let Some(folder) = self.folder.take() else {
            return;
        };
        if let Ok((name, writer)) = create(&folder) {
            self.name = Some(name);
            self.writer = Some(writer);
            let held = held();
            let order = utf16_order(&held[..held.len().min(HEAD_BYTES)]);
            if let (Some(writer), Some((mark, big_endian))) = (&mut self.writer, order) {
                writer.wide = Some(big_endian);
                return self.push(&held[mark..]);
            }
            self.push(&held);
        }
    }

    /// Adds what was printed next, once the stream has a file.
    pub(super) fn push(&mut self, bytes: &[u8]) {
        if let Some(writer) = &mut self.writer {
            let written = writer.push(bytes);
            self.settle(written);
        }
    }

    /// Writes the last line, when no more will come.
    pub(super) fn end(&mut self) {
        if let Some(writer) = &mut self.writer {
            let written = writer.end();
            self.settle(written.map(|()| false));
        }
        self.folder = None;
    }

    /// Goes on after a write that says whether more is to come: a full disk or any other
    /// failure leaves the result as it is without a file.
    fn settle(&mut self, more: io::Result<bool>) {
        match more {
            Ok(true) => {}
            Ok(false) => {
                self.full = self.writer.take().is_some_and(|writer| writer.full);
            }
            Err(_) => {
                self.name = None;
                if let Some(Writer { path, file, .. }) = self.writer.take() {
                    drop(file);
                    let _ = std::fs::remove_file(path);
                }
            }
        }
    }

    /// What the result calls the file.
    pub(super) fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// What a result shows where `bytes` of the stream are left out.
    pub(super) fn omission(&self, bytes: usize) -> String {
        let rest = match (&self.name, self.full) {
            (None, _) => String::new(),
            (Some(_), false) => "; recall can read and search the whole output".into(),
            (Some(_), true) => format!(
                "; recall can read and search the first {} MiB of the output",
                MAX_STREAM >> 20
            ),
        };
        format!("\n[… {bytes} bytes left out{rest} …]\n")
    }
}

impl Drop for Kept {
    /// A command that is stopped keeps what it printed until then.
    fn drop(&mut self) {
        self.end();
    }
}

/// A new file in `folder`, under a name no other output has.
fn create(folder: &Path) -> io::Result<(String, Writer)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    private_folder(folder, true)?;
    if let Some(base) = folder.parent() {
        make_room(base, MAX_TOTAL - MAX_STREAM);
    }
    if crate::platform::disk::available(folder).is_some_and(|room| room < MAX_STREAM + ROOM_LEFT) {
        return Err(io::ErrorKind::StorageFull.into());
    }
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    let name = format!(
        "{:x}-{}-{}",
        now.as_millis(),
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let path = place(folder, &name);
    let writer = Writer {
        file: private_file(&path)?,
        path,
        room: MAX_STREAM,
        full: false,
        wide: None,
        rest: Vec::new(),
        screen: Screen::default(),
    };
    Ok((name, writer))
}

fn place(folder: &Path, name: &str) -> PathBuf {
    folder.join(format!("{name}.log"))
}

/// The file of a stream. It holds text as a result does: without a terminal's escapes,
/// and in UTF-8 whatever the command wrote, so that any part of it can be read alone.
struct Writer {
    file: File,
    path: PathBuf,
    /// How much more the file may hold.
    room: u64,
    full: bool,
    /// For output in UTF-16, whether it is big-endian.
    wide: Option<bool>,
    /// The start of a character whose end has not come yet.
    rest: Vec<u8>,
    screen: Screen,
}

impl Writer {
    /// Whether there is room for more.
    fn push(&mut self, bytes: &[u8]) -> io::Result<bool> {
        self.rest.extend_from_slice(bytes);
        let whole = match self.wide {
            Some(big_endian) => whole_units(&self.rest, big_endian),
            None => whole_characters(&self.rest),
        };
        let text = self.decode(whole);
        let mut lines = self.screen.print(&text);
        if self.screen.line.len() > LINE_HELD {
            lines.push_str(&std::mem::take(&mut self.screen.line));
        }
        self.write(&lines)?;
        Ok(!self.full)
    }

    fn end(&mut self) -> io::Result<()> {
        let text = self.decode(self.rest.len());
        let mut lines = self.screen.print(&text);
        lines.push_str(&std::mem::take(&mut self.screen.line));
        self.write(&lines)
    }

    /// Takes the text of the first `whole` bytes held back.
    fn decode(&mut self, whole: usize) -> String {
        let bytes: Vec<u8> = self.rest.drain(..whole).collect();
        match self.wide {
            Some(big_endian) => utf16_text(&bytes, big_endian),
            None => String::from_utf8_lossy(&bytes).into_owned(),
        }
    }

    fn write(&mut self, text: &str) -> io::Result<()> {
        let room = usize::try_from(self.room).unwrap_or(usize::MAX);
        let fits = byte_floor(text, text.len().min(room));
        self.full |= fits < text.len();
        self.room -= fits as u64;
        self.file.write_all(&text.as_bytes()[..fits])
    }
}

/// How much of UTF-16 `bytes` is whole characters: half a code unit at the end is left
/// out, and the first half of a pair.
fn whole_units(bytes: &[u8], big_endian: bool) -> usize {
    let end = bytes.len() & !1;
    let high = |pair: &[u8]| pair[usize::from(!big_endian)] & 0xfc == 0xd8;
    match end.checked_sub(2) {
        Some(last) if high(&bytes[last..end]) => last,
        _ => end,
    }
}

/// The outputs that `result`, what a command's or a process's tool answered, says are
/// kept whole: which stream, and the name to open it by. A command that was stopped
/// names them in its last progress.
// This and `Output` are for `recall`; only the tests call them so far.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn named(result: &str) -> Vec<(&'static str, String)> {
    let Ok(mut result) = serde_json::from_str::<Value>(result) else {
        return Vec::new();
    };
    if let Some(progress) = result["last_progress"].as_str() {
        result = serde_json::from_str(progress).unwrap_or(Value::Null);
    }
    [("stdout", "stdout_file"), ("stderr", "stderr_file")]
        .into_iter()
        .filter_map(|(stream, field)| Some((stream, result[field].as_str()?.to_owned())))
        .collect()
}

/// An output kept whole, to be read and searched. Its text is what a result would show
/// had it room for all of it; places in it are bytes from its start.
pub(crate) struct Output {
    file: File,
    /// How long it was when it was opened: a process still running adds to it.
    pub bytes: u64,
}

/// A line of an output that a search found, or one beside it.
#[derive(Debug, PartialEq)]
pub(crate) struct Line {
    /// Where `text` starts in the output.
    pub at: u64,
    pub text: String,
    /// Where in `text` the first match starts; none for a line beside one that matches.
    pub found: Option<usize>,
}

/// What a search of an output found.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Found {
    /// How many lines match in all.
    pub total: usize,
    pub lines: Vec<Line>,
}

/// The longest line searched and given in one piece. A longer one, as a program that
/// prints data without line breaks writes, is taken in pieces of this size.
const PIECE: usize = 64 * 1024;
/// How much of such a piece the next one repeats, so that what lies across the cut
/// between them is found too.
const OVERLAP: usize = 1024;

#[cfg_attr(not(test), allow(dead_code))]
impl Output {
    /// Opens the output a result calls `name` in the chat's folder, `Workspace::outputs`.
    pub(crate) fn open(folder: Option<&Path>, name: &str) -> Result<Self, String> {
        // Names come from results, which could say anything.
        let plain = |c: u8| c.is_ascii_alphanumeric() || c == b'-';
        let file = folder
            .filter(|_| !name.is_empty() && name.bytes().all(plain))
            .and_then(|folder| File::open(place(folder, name)).ok())
            .ok_or(
                "The whole output is no longer kept: outputs go after 30 days, or sooner when \
                 there are many long ones. The result still has the start and the end; run the \
                 command again for the rest.",
            )?;
        let bytes = file.metadata().map_or(0, |metadata| metadata.len());
        Ok(Self { file, bytes })
    }

    /// The text from byte `from` on, at most `most` bytes of whole characters, and where
    /// it starts: at the start of the character that `from` is in.
    pub(crate) fn read(&mut self, from: u64, most: usize) -> io::Result<(u64, String)> {
        let from = from.min(self.bytes);
        let before = from.min(3);
        self.file.seek(SeekFrom::Start(from - before))?;
        let mut bytes = Vec::new();
        let room = before + most as u64;
        Read::by_ref(&mut self.file)
            .take(room)
            .read_to_end(&mut bytes)?;
        let start = character_start(&bytes, before as usize);
        let end = whole_characters(&bytes).max(start);
        let text = String::from_utf8_lossy(&bytes[start..end]).into_owned();
        Ok((from - before + start as u64, text))
    }

    /// The lines in which `matches` finds something, which says where in the line. All
    /// are counted; those after the first `skip` are given, at most `limit`, each with
    /// up to `around` lines before and after it. However long the output is, only the
    /// lines given are held.
    pub(crate) fn search(
        &mut self,
        matches: impl Fn(&str) -> Option<usize>,
        skip: usize,
        limit: usize,
        around: usize,
    ) -> io::Result<Found> {
        let mut found = Found::default();
        let mut given = 0;
        // Lines that come before the next match, should it be the next line.
        let mut before: VecDeque<Line> = VecDeque::new();
        // How many lines after the last match are still to come.
        let mut after = 0;
        let mut matched = false;
        self.file.seek(SeekFrom::Start(0))?;
        lines(&mut self.file, |at, text, repeated| {
            // What the piece before this one had is not found once more.
            let hit = match matched && repeated > 0 {
                true => text
                    .get(repeated..)
                    .and_then(&matches)
                    .map(|place| repeated + place),
                false => matches(text),
            };
            matched = hit.is_some();
            let line = |found| Line {
                at,
                text: text.to_owned(),
                found,
            };
            if hit.is_some() {
                found.total += 1;
                after = 0;
                if found.total > skip && given < limit {
                    given += 1;
                    after = around;
                    found.lines.extend(before.drain(..));
                    found.lines.push(line(hit));
                    return;
                }
            }
            if after > 0 {
                after -= 1;
                found.lines.push(line(None));
            } else if around > 0 && given < limit {
                if before.len() == around {
                    before.pop_front();
                }
                before.push_back(line(None));
            }
        })?;
        Ok(found)
    }
}

/// Gives `each` line of `source`, with the place it starts at, without its end. One
/// longer than `PIECE` comes in pieces, with how much each repeats of the one before.
fn lines(source: impl Read, mut each: impl FnMut(u64, &str, usize)) -> io::Result<()> {
    let mut reader = BufReader::with_capacity(PIECE, source);
    let mut at = 0;
    let mut line = Vec::new();
    let mut repeated = 0;
    loop {
        let room = PIECE - line.len();
        let read = Read::by_ref(&mut reader)
            .take(room as u64)
            .read_until(b'\n', &mut line)?;
        let ended = line.ends_with(b"\n");
        let last = !ended && read < room;
        if line.len() > repeated {
            let whole = match ended || last {
                true => line.len(),
                false => whole_characters(&line),
            };
            let text = String::from_utf8_lossy(&line[..whole]);
            each(at, text.trim_end_matches(['\n', '\r']), repeated);
            let next = match ended {
                true => whole,
                false => character_start(&line, whole.saturating_sub(OVERLAP)),
            };
            repeated = whole - next;
            at += next as u64;
            line.drain(..next);
        }
        if last {
            return Ok(());
        }
    }
}

/// The start of the character that byte `at` is in.
fn character_start(bytes: &[u8], at: usize) -> usize {
    let mut start = at.min(bytes.len());
    while start > 0 && bytes.get(start).is_some_and(|byte| byte & 0xc0 == 0x80) {
        start -= 1;
    }
    start
}

/// Gives the chat whose folder is `to`, a branch of the one in `from`, the outputs its
/// results name: each chat's go when it is deleted. On a disk without hard links the
/// branch goes without them.
pub(crate) fn share(from: &Path, to: &Path) {
    let Ok(entries) = std::fs::read_dir(from) else {
        return;
    };
    if private_folder(to, true).is_ok() {
        for entry in entries.flatten() {
            let _ = std::fs::hard_link(entry.path(), to.join(entry.file_name()));
        }
    }
}

/// Removes the outputs of chats that are not among `chats` any more, those older than
/// `KEPT_FOR`, and the oldest of the rest while they take more than `MAX_TOTAL`. `base`
/// holds a folder for each chat, named by its number.
pub(crate) fn prune(base: &Path, chats: &[u64]) {
    let folders = || std::fs::read_dir(base).into_iter().flatten().flatten();
    for folder in folders() {
        let name = folder.file_name();
        let chat = name.to_str().and_then(|name| name.parse::<u64>().ok());
        if chat.is_some_and(|chat| !chats.contains(&chat)) {
            let _ = std::fs::remove_dir_all(folder.path());
        }
    }
    make_room(base, MAX_TOTAL);
    for folder in folders() {
        // Only an empty folder is removed.
        let _ = std::fs::remove_dir(folder.path());
    }
}

/// Removes outputs older than `KEPT_FOR`, and the oldest while all take more than `most`.
fn make_room(base: &Path, most: u64) {
    let mut left = Vec::new();
    for folder in std::fs::read_dir(base).into_iter().flatten().flatten() {
        for file in std::fs::read_dir(folder.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            let Ok(metadata) = file.metadata() else {
                continue;
            };
            let modified = metadata.modified().ok();
            let age = modified.and_then(|at| at.elapsed().ok());
            if age.is_some_and(|age| age > KEPT_FOR) {
                let _ = std::fs::remove_file(file.path());
            } else {
                left.push((modified, metadata.len(), file.path()));
            }
        }
    }
    left.sort();
    let mut total: u64 = left.iter().map(|(_, size, _)| size).sum();
    for (_, size, path) in left {
        if total <= most {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total -= size;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Captured;
    use super::*;
    use crate::workspace::fixture;

    /// A stream that is kept in `folder` once it is too long.
    fn captured(folder: &Path) -> Captured {
        let mut captured = Captured::default();
        captured.kept.folder = Some(folder.join("7"));
        captured
    }

    fn opened(folder: &Path, captured: &Captured) -> Output {
        Output::open(Some(&folder.join("7")), captured.kept.name().unwrap()).unwrap()
    }

    /// All of an output, read in pages of at most `page` bytes.
    fn all(output: &mut Output, page: usize) -> String {
        let mut text = String::new();
        while (text.len() as u64) < output.bytes {
            let (at, more) = output.read(text.len() as u64, page).unwrap();
            assert_eq!(at, text.len() as u64);
            assert!(!more.is_empty() && more.len() <= page);
            text.push_str(&more);
        }
        text
    }

    #[test]
    fn output_with_no_room_in_the_result_is_kept_whole_and_can_be_read_and_searched() {
        let folder = fixture();
        let mut lines: Vec<String> = (0..40_000)
            .map(|n| format!("{n} 编译 crate-{n} … ok"))
            .collect();
        lines[21_000] = "error[E0308]: mismatched types".into();
        lines[21_001] = "  --> src/编译.rs:7:5".into();
        let text = lines.join("\n");
        assert!(text.len() > 1 << 20);
        let error = regex::Regex::new(r"error\[E\d+\]").unwrap();
        for chunk in [7, 4096] {
            let mut captured = captured(&folder);
            for bytes in text.as_bytes().chunks(chunk) {
                captured.push(bytes);
            }
            captured.kept.end();
            assert!(!captured.text().contains("E0308"));
            let note = " bytes left out; recall can read and search the whole output …]\n";
            assert!(captured.text().contains(note));
            let mut output = opened(&folder, &captured);
            assert_eq!(output.bytes, text.len() as u64);
            for page in [4, 1000, 100_001] {
                if page > 4 || chunk == 7 {
                    assert!(all(&mut output, page) == text, "{chunk} {page}");
                }
            }
            let matches = |line: &str| error.find(line).map(|found| found.start());
            let found = output.search(matches, 0, 10, 1).unwrap();
            assert_eq!(found.total, 1);
            let given: Vec<_> = found
                .lines
                .iter()
                .map(|line| (line.text.as_str(), line.found))
                .collect();
            let expected = [
                (lines[20_999].as_str(), None),
                (lines[21_000].as_str(), Some(0)),
                (lines[21_001].as_str(), None),
            ];
            assert_eq!(given, expected);
            // Where a line is said to be, it is.
            let (at, there) = output.read(found.lines[1].at, 30).unwrap();
            assert_eq!((at, there.as_str()), (found.lines[1].at, &*lines[21_000]));
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_search_counts_every_line_and_gives_as_many_as_asked_for() {
        let folder = fixture();
        let mut captured = captured(&folder);
        let text: String = (0..20_000)
            .map(|n| match n % 1000 {
                1 | 2 => format!("warning {n}\r\n"),
                _ => format!("line {n}\r\n"),
            })
            .collect();
        captured.push(text.as_bytes());
        captured.kept.end();
        let mut output = opened(&folder, &captured);
        let mut search = |skip, limit, around| {
            let matches = |line: &str| line.find("warning");
            let found = output.search(matches, skip, limit, around).unwrap();
            assert_eq!(found.total, 40);
            let given = found.lines.into_iter().map(|line| {
                let mark = if line.found.is_some() { ">" } else { " " };
                format!("{mark}{}", line.text)
            });
            given.collect::<Vec<_>>()
        };
        assert_eq!(search(0, 0, 2), [""; 0]);
        assert_eq!(
            search(0, 3, 0),
            [">warning 1", ">warning 2", ">warning 1001"]
        );
        assert_eq!(search(38, 5, 0), [">warning 19001", ">warning 19002"]);
        assert_eq!(
            search(1, 2, 1),
            [
                " warning 1",
                ">warning 2",
                " line 3",
                " line 1000",
                ">warning 1001",
            ]
        );
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_line_of_any_length_is_searched_to_its_end() {
        let folder = fixture();
        let mut text = "数据".repeat(60_000);
        // One across the cut between two pieces, and one near the end of the line.
        let cut = PIECE - whole_characters(&text.as_bytes()[..PIECE]);
        text.replace_range(PIECE - cut - 3..PIECE - cut + 3, "needle");
        let near = text.len() - 30;
        text.replace_range(near..near + 6, "needle");
        let text = format!("first\n{text}\nlast needle");
        let mut captured = captured(&folder);
        captured.push(text.as_bytes());
        captured.kept.end();
        let found = opened(&folder, &captured)
            .search(|line| line.find("needle"), 0, 10, 0)
            .unwrap();
        let places: Vec<u64> = found
            .lines
            .iter()
            .map(|line| line.at + line.found.unwrap() as u64)
            .collect();
        let expected: Vec<u64> = text
            .match_indices("needle")
            .map(|(at, _)| at as u64)
            .collect();
        assert_eq!(places, expected);
        assert!(found.lines.iter().all(|line| line.text.len() <= PIECE));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_kept_output_is_the_text_a_result_would_show() {
        let folder = fixture();
        let progress: String = (0..30_000)
            .map(|n| format!("\r\u{1b}[32m{n} of 30000\u{1b}[0m"))
            .collect();
        let line = "\u{1b}[1mComp\u{1b}[0miling\r\n".repeat(4000);
        let printed = format!("{line}{progress}\nlast \u{1b}[31mline");
        let mut captured_text = captured(&folder);
        // Escapes and characters are cut anywhere between two reads.
        for bytes in printed.as_bytes().chunks(5) {
            captured_text.push(bytes);
        }
        captured_text.kept.end();
        let expected = format!("{}30000 of 30000\nlast line", "Compiling\n".repeat(4000));
        let expected = expected.replace("30000 of", "29999 of");
        assert_eq!(all(&mut opened(&folder, &captured_text), 4096), expected);
        // UTF-16, as Windows programs write it, is kept as UTF-8.
        for big_endian in [false, true] {
            let text = "日志 😀 abc\r\n".repeat(6000);
            let units = format!("\u{feff}{text}");
            let bytes: Vec<u8> = units
                .encode_utf16()
                .flat_map(|unit| match big_endian {
                    true => unit.to_be_bytes(),
                    false => unit.to_le_bytes(),
                })
                .collect();
            let mut wide = captured(&folder);
            for bytes in bytes.chunks(4095) {
                wide.push(bytes);
            }
            wide.kept.end();
            assert!(wide.text().contains("recall can read"));
            let kept = all(&mut opened(&folder, &wide), 4096);
            assert!(kept == text.replace('\r', ""), "{big_endian}");
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_stream_keeps_only_so_much_and_says_so() {
        let folder = fixture();
        let mut captured = captured(&folder);
        captured.push("文".repeat(30_000).as_bytes());
        captured.kept.writer.as_mut().unwrap().room = 100;
        captured.push("字".repeat(30).as_bytes());
        assert!(!captured.text().contains("first 64 MiB"));
        captured.push("字".repeat(30).as_bytes());
        captured.push(b"\nmore\n");
        captured.kept.end();
        let text = captured.text();
        assert!(text.contains("recall can read and search the first 64 MiB of the output …]"));
        assert!(text.ends_with("\nmore\n"));
        let mut output = opened(&folder, &captured);
        assert!(output.bytes < 90_000 + 100 && output.bytes > 90_000);
        assert!(!all(&mut output, 4096).contains('\u{fffd}'));
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// What a stream that could not be kept is like: as if there were nowhere for it.
    fn as_before(captured: &mut Captured, printed: &[u8]) {
        let mut before = Captured::default();
        before.push(printed);
        captured.kept.end();
        assert_eq!(captured.kept.name(), None);
        assert_eq!(captured.text(), before.text());
        assert!(before.text().contains(" bytes left out …]\n"));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_full_disk_leaves_the_result_as_it_was() {
        let folder = fixture();
        let printed: String = (0..50_000).map(|n| format!("{n}\n")).collect();
        let (first, second) = printed.as_bytes().split_at(100_000);
        let mut captured = captured(&folder);
        captured.push(first);
        let writer = captured.kept.writer.as_mut().unwrap();
        let path = writer.path.clone();
        assert!(path.exists());
        writer.file = File::options().write(true).open("/dev/full").unwrap();
        captured.push(second);
        assert!(!path.exists(), "what could not be finished is not left");
        as_before(&mut captured, printed.as_bytes());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_folder_that_cannot_be_made_leaves_the_result_as_it_was() {
        let folder = fixture();
        std::fs::write(folder.join("7"), "in the way").unwrap();
        let printed = "x".repeat(100_000);
        let mut captured = captured(&folder);
        captured.push(printed.as_bytes());
        as_before(&mut captured, printed.as_bytes());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_name_that_is_none_of_ours_opens_nothing() {
        let folder = fixture();
        std::fs::write(folder.join("secret.log"), "x").unwrap();
        std::fs::create_dir(folder.join("7")).unwrap();
        for name in ["", "../secret", "..", "/etc/passwd", "19b-1-1"] {
            let refused = Output::open(Some(&folder.join("7")), name).err().unwrap();
            assert!(refused.starts_with("The whole output is no longer kept"));
        }
        assert!(Output::open(None, "19b-1-1").is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_result_says_which_streams_are_kept() {
        let result = serde_json::json!({"stdout": "", "stdout_file": "a-1", "stderr_file": "a-2"});
        let both = [("stdout", "a-1".to_owned()), ("stderr", "a-2".to_owned())];
        assert_eq!(named(&result.to_string()), both);
        let stopped = crate::domain::transcript::unconfirmed(Some(&result.to_string()));
        assert_eq!(named(&stopped), both);
        assert_eq!(named(r#"{"stdout":"","stderr_file":null}"#), []);
        assert_eq!(named("plain text"), []);
    }

    /// A file of `size` bytes last written `days` ago.
    fn output(folder: &Path, name: &str, days: u64, size: u64) -> PathBuf {
        std::fs::create_dir_all(folder).unwrap();
        let path = folder.join(name);
        let file = File::create(&path).unwrap();
        file.set_len(size).unwrap();
        let ago = Duration::from_secs(days * 24 * 60 * 60 + 60);
        file.set_modified(SystemTime::now() - ago).unwrap();
        path
    }

    #[test]
    fn outputs_go_with_their_chat_with_age_and_when_they_take_too_much() {
        let base = fixture();
        let deleted = output(&base.join("3"), "a.log", 0, 10);
        let old = output(&base.join("4"), "a.log", 30, 10);
        let recent = output(&base.join("5"), "a.log", 29, 10);
        let other = output(&base.join("elsewhere"), "a.log", 0, 10);
        prune(&base, &[4, 5]);
        assert!(!deleted.exists() && !base.join("3").exists());
        assert!(!old.exists() && !base.join("4").exists());
        assert!(recent.exists() && other.exists());
        // Files with holes: only their lengths count.
        let first = output(&base.join("5"), "b.log", 9, MAX_TOTAL / 2 - 10);
        let second = output(&base.join("6"), "a.log", 8, MAX_TOTAL / 2);
        prune(&base, &[5, 6]);
        assert!(!recent.exists(), "the oldest goes first");
        assert!(first.exists() && second.exists());
        // A new output needs room of its own.
        let mut captured = captured(&base);
        captured.push(&[b'x'; 100_000]);
        assert!(!first.exists() && second.exists());
        assert!(captured.kept.name().is_some());
        drop(captured);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn a_branch_keeps_its_outputs_when_the_chat_it_came_from_is_deleted() {
        let base = fixture();
        share(&base.join("1"), &base.join("2"));
        assert!(!base.join("2").exists(), "nothing to share");
        output(&base.join("1"), "a.log", 0, 10);
        share(&base.join("1"), &base.join("2"));
        prune(&base, &[2]);
        assert!(!base.join("1").exists());
        assert_eq!(Output::open(Some(&base.join("2")), "a").unwrap().bytes, 10);
        std::fs::remove_dir_all(base).unwrap();
    }
}
