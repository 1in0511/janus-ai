#[cfg(unix)]
mod guard;
#[cfg(target_os = "macos")]
mod marked;
mod outcome;
pub(crate) mod outputs;
mod process;
mod sandbox;
pub(crate) use sandbox::shell_name;
#[cfg(all(test, unix))]
pub(in crate::workspace) use sandbox::{MANAGERS, MIRROR_VARIABLES};

mod sessions;

#[cfg(unix)]
pub(crate) use guard::run_mode as run_process_guard;
pub(crate) use sessions::TerminalManager;

use super::{Workspace, tools::MAX_OUTPUT_BYTES};
use outputs::Kept;
use process::prepare;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;

fn decode_output(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    match utf16_order(bytes) {
        Some((mark, big_endian)) => utf16_text(&bytes[mark..], big_endian).into(),
        None => String::from_utf8_lossy(bytes),
    }
}

/// What a terminal would show of `source`: escape sequences, as for colours and links,
/// taken out, and a line written over after a carriage return, as a progress bar is,
/// only as it was last written. The model is given this too: a download's progress
/// would otherwise reach it as thousands of lines, and push out of a terminal's kept
/// output what was printed before them.
pub(crate) fn terminal_text(source: &str) -> String {
    let mut screen = Screen::default();
    let mut text = screen.print(source);
    text.push_str(&screen.line);
    text
}

/// A terminal as far as `terminal_text` needs one, for output that comes in parts.
#[derive(Default)]
struct Screen {
    escape: Escape,
    /// The line being written, which may still be written over.
    line: String,
    replace_line: bool,
}

/// The escape sequence a terminal is in the middle of.
#[derive(Default)]
enum Escape {
    #[default]
    None,
    Start,
    /// `ESC ( B` and the like: characters from space to `/`, then one more.
    Intermediate,
    Csi,
    /// A string, as a link or a title is: up to BEL or `ESC \`.
    Osc,
    OscEnd,
}

impl Escape {
    /// What an escape character followed by `ch` begins.
    fn begun_by(ch: char) -> Self {
        match ch {
            '[' => Self::Csi,
            ']' | 'P' | 'X' | '^' | '_' => Self::Osc,
            ' '..='/' => Self::Intermediate,
            _ => Self::None,
        }
    }
}

impl Screen {
    /// The lines that `source` ends.
    fn print(&mut self, source: &str) -> String {
        let mut ended = String::new();
        for ch in source.chars() {
            if self.takes(ch) {
                continue;
            }
            match ch {
                '\u{1b}' => self.escape = Escape::Start,
                '\r' => self.replace_line = true,
                '\n' => {
                    ended.push_str(&self.line);
                    ended.push('\n');
                    self.line.clear();
                    self.replace_line = false;
                }
                '\u{8}' => {
                    self.line.pop();
                }
                _ if !ch.is_control() || ch == '\t' => {
                    if self.replace_line {
                        self.line.clear();
                        self.replace_line = false;
                    }
                    self.line.push(ch);
                }
                _ => {}
            }
        }
        ended
    }

    /// Whether `ch` belongs to an escape sequence.
    fn takes(&mut self, ch: char) -> bool {
        match self.escape {
            Escape::None => false,
            // One cut short, as where output was cut to its start and end, ends at the
            // next line or escape: what follows is still shown.
            Escape::Start | Escape::Intermediate | Escape::Csi | Escape::OscEnd
                if ch == '\n' || ch == '\u{1b}' =>
            {
                self.escape = Escape::None;
                false
            }
            Escape::Osc if ch == '\n' => {
                self.escape = Escape::None;
                false
            }
            Escape::Start => {
                self.escape = Escape::begun_by(ch);
                true
            }
            Escape::Intermediate => {
                if !(' '..='/').contains(&ch) {
                    self.escape = Escape::None;
                }
                true
            }
            Escape::Csi => match ch {
                '\u{40}'..='\u{7e}' => {
                    self.escape = Escape::None;
                    true
                }
                ' '..='?' => true,
                _ => {
                    self.escape = Escape::None;
                    false
                }
            },
            Escape::Osc => {
                match ch {
                    '\u{7}' => self.escape = Escape::None,
                    '\u{1b}' => self.escape = Escape::OscEnd,
                    _ => {}
                }
                true
            }
            Escape::OscEnd => {
                // An escape that is not the string's end begins the next sequence.
                self.escape = match ch {
                    '\\' => Escape::None,
                    _ => Escape::begun_by(ch),
                };
                true
            }
        }
    }
}

/// How output in UTF-16, as Windows programs may write it, is laid out: the length of
/// its byte order mark and whether it is big-endian. `None` for anything else.
fn utf16_order(bytes: &[u8]) -> Option<(usize, bool)> {
    if bytes.starts_with(&[0xff, 0xfe]) {
        Some((2, false))
    } else if bytes.starts_with(&[0xfe, 0xff]) {
        Some((2, true))
    } else if cfg!(windows)
        && bytes.len() >= 8
        && bytes
            .as_chunks::<2>()
            .0
            .iter()
            .filter(|pair| pair[0] != 0 && pair[1] == 0)
            .count()
            >= bytes.len().div_ceil(6)
    {
        Some((0, false))
    } else {
        None
    }
}

fn utf16_text(data: &[u8], big_endian: bool) -> String {
    let units = data.as_chunks::<2>().0.iter().map(|&pair| {
        if big_endian {
            u16::from_be_bytes(pair)
        } else {
            u16::from_le_bytes(pair)
        }
    });
    char::decode_utf16(units)
        .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// How much of `bytes` is whole UTF-8 characters at its end: a character cut short at
/// the end is left out, whatever comes before it.
fn whole_characters(bytes: &[u8]) -> usize {
    let end = bytes.len();
    for back in 1..=end.min(4) {
        let byte = bytes[end - back];
        if byte & 0xc0 != 0x80 {
            let length = match byte {
                0xf0.. => 4,
                0xe0.. => 3,
                0xc0.. => 2,
                _ => 1,
            };
            return if length > back { end - back } else { end };
        }
    }
    end
}

pub(super) async fn run(
    workspace: &Workspace,
    args: &Value,
    mut progress: impl FnMut(&str),
) -> Result<Value, String> {
    let timeout = args
        .get("timeout_ms")
        .map(|x| {
            crate::workspace::tools::whole_number(x)
                .filter(|x| (100..=600_000).contains(x))
                .ok_or(t!(
                    "timeout_ms 必须在 100 到 600000 之间",
                    "timeout_ms must be between 100 and 600000"
                ))
        })
        .transpose()?
        .unwrap_or(120_000);
    let mut prepared = prepare(workspace, args, false)?;
    let (mut child, group) = prepared.spawn()?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or(t!("无法捕获标准输出", "Could not capture standard output"))?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or(t!("无法捕获标准错误", "Could not capture standard error"))?;
    let mut out = Captured::new(workspace);
    let mut err = Captured::new(workspace);
    let mut out_open = true;
    let mut err_open = true;
    let mut status = None;
    let mut timed_out = false;
    let mut ob = [0u8; 4096];
    let mut eb = [0u8; 4096];
    let deadline = tokio::time::sleep(Duration::from_millis(timeout));
    tokio::pin!(deadline);
    let started = Instant::now();
    let mut dirty = false;
    let mut updates = tokio::time::interval(Duration::from_millis(80));
    updates.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // A background process the command left behind (`server &`) may hold its output open
    // long after it ended; what it prints within a moment of the end is still read.
    let drain = tokio::time::sleep(Duration::from_millis(timeout));
    tokio::pin!(drain);
    let mut left_open = false;
    // A command that ran too long is asked to end first, and ended after a while.
    let grace = tokio::time::sleep(Duration::from_millis(timeout));
    tokio::pin!(grace);
    while out_open || err_open || status.is_none() {
        tokio::select! {
            // Once the command has ended, only the drain is waited for: a command that
            // ended in time did not run too long.
            _=&mut deadline,if status.is_none() && !timed_out=>{
                timed_out=true;
                if !group.interrupt() {
                    break;
                }
                grace.as_mut().reset(tokio::time::Instant::now() + process::GRACE);
            }
            _=&mut grace,if status.is_none() && timed_out=>break,
            _=&mut drain,if status.is_some()=>{left_open=true;break;}
            result=child.wait(),if status.is_none()=>{
                status=Some(result.map_err(|e|tf!("无法等待命令结束：{e}", "Could not wait for the command to end: {e}"))?);
                group.terminate();
                drain.as_mut().reset(tokio::time::Instant::now() + DRAIN);
            }
            result=stdout.read(&mut ob),if out_open=>{let n=result.map_err(|_|t!("读取命令输出失败", "Failed to read command output"))?;out_open=n>0;out.push(&ob[..n]);dirty|=n>0;}
            result=stderr.read(&mut eb),if err_open=>{let n=result.map_err(|_|t!("读取命令错误输出失败", "Failed to read command error output"))?;err_open=n>0;err.push(&eb[..n]);dirty|=n>0;}
            _=updates.tick(),if dirty=>{
                let mut shown = json!({"stdout":out.text(),"stderr":err.text(),"running":true,"truncated":out.truncated()||err.truncated()});
                name_outputs(&mut shown, &out, &err);
                progress(&shown.to_string());
                dirty=false;
            }
        }
    }
    drop(group);
    if status.is_none() {
        status = Some(
            child
                .wait()
                .await
                .map_err(|_| t!("无法回收命令进程", "Could not reap the command process"))?,
        );
    }
    let status = status.unwrap();
    out.kept.end();
    err.kept.end();
    let (stdout, stderr) = (terminal_text(&out.text()), terminal_text(&err.text()));
    let mut result = json!({"stdout":stdout,"stderr":stderr,"exit_code":status.code(),"timed_out":timed_out,"truncated":out.truncated()||err.truncated(),"elapsed_ms":started.elapsed().as_millis() as u64});
    name_outputs(&mut result, &out, &err);
    // A search that found nothing did not fail.
    let answered =
        status.code() == Some(1) && stderr.trim().is_empty() && outcome::answers(&prepared.source);
    if timed_out {
        result["error"] = json!(tf!(
            "命令执行超过 {timeout} ms，已停止进程组。需要更久就调高 timeout_ms（最多 600000），或用 start_process 在后台运行，再用 read_process_output 读取输出",
            "Command ran longer than {timeout} ms and its process group was stopped. If it needs longer, raise timeout_ms (at most 600000), or run it in the background with start_process and read it with read_process_output"
        ));
    } else if !status.success() && !answered {
        result["error"] = json!(match (status.code(), signal(&status)) {
            (Some(c), _) => tf!("命令退出码：{c}", "Command exit code: {c}"),
            (None, Some(s)) => tf!(
                "命令被信号 {s} 终止",
                "Command was terminated by signal {s}"
            ),
            (None, None) => t!("命令被信号终止", "Command was terminated by a signal").into(),
        });
    }
    let mut notes: Vec<String> = Vec::new();
    if left_open {
        notes.push(
            "The command ended but a process it started in the background still holds its output, so later output is not shown. Use start_process for servers and watchers.".into(),
        );
    }
    if !status.success() {
        let output = [stdout.as_str(), stderr.as_str()];
        if output.iter().any(|text| refused(text)) {
            notes.push(SANDBOX_REFUSED.into());
        }
        if output.iter().any(|text| text.contains("sandbox_apply")) {
            notes.push(NESTED_SANDBOX.into());
        }
        let hides = |path: &str| prepared.sandbox.hides(path);
        notes.extend(outcome::hidden(&prepared.source, &output, hides));
        #[cfg(unix)]
        if sandbox::shell() == "/bin/sh" && outcome::needs_bash(&stderr) {
            notes.push(outcome::PLAIN_SHELL.into());
        }
    }
    if !notes.is_empty() {
        result["note"] = json!(notes.join(" "));
    }
    Ok(result)
}

/// Says in a result where the whole of an output too long for it is kept.
fn name_outputs(result: &mut Value, out: &Captured, err: &Captured) {
    for (field, stream) in [("stdout_file", out), ("stderr_file", err)] {
        if let Some(name) = stream.kept.name() {
            result[field] = json!(name);
        }
    }
}

/// Told when a command was refused something the way the sandbox refuses it, so the
/// model does not spend rounds on `sudo`, `chmod` or the same command again.
const SANDBOX_REFUSED: &str = "If a path was refused (\"Operation not permitted\" or \"Read-only file system\"), that is the sandbox: commands write only in the workspace, $HOME, $TMPDIR and $XDG_CACHE_HOME, read only system folders and the user's tools, and .git/config and .git/hooks stay read-only (use git -c name=value). sudo, chmod or trying again will not get past it; work inside the workspace, or tell the user what needs doing outside it.";

/// Told when a tool could not start a sandbox of its own inside this one, as SwiftPM
/// does for its manifests and plugins.
const NESTED_SANDBOX: &str = "A tool that sandboxes what it runs cannot start its sandbox inside this one: turn its own off, as with swift build --disable-sandbox (also swift test and swift run).";

/// Whether output reads like the sandbox refused a file: Seatbelt answers EPERM, and
/// Bubblewrap's read-only mounts EROFS.
fn refused(output: &str) -> bool {
    output.contains("Operation not permitted") || output.contains("Read-only file system")
}

/// How long output is still read after a command ended.
const DRAIN: Duration = Duration::from_millis(500);

#[cfg(unix)]
fn signal(status: &std::process::ExitStatus) -> Option<i32> {
    std::os::unix::process::ExitStatusExt::signal(status)
}

#[cfg(not(unix))]
fn signal(_: &std::process::ExitStatus) -> Option<i32> {
    None
}

/// The start of a long output kept beside its end: the first error of a build is often
/// at the start, its summary at the end.
const HEAD_BYTES: usize = 16 * 1024;

/// How much of a line cut short beside left-out output is let go to cut at a line's end.
const LINE_SLACK: usize = 2048;

/// What a command printed on one stream, at most `MAX_OUTPUT_BYTES` of it: all of it
/// while it fits, otherwise its start and its end.
#[derive(Default)]
struct Captured {
    head: Vec<u8>,
    tail: Vec<u8>,
    left_out: usize,
    /// All of it, once a part of it is left out here.
    kept: Kept,
}

impl Captured {
    fn new(workspace: &Workspace) -> Self {
        Self {
            kept: Kept::new(workspace),
            ..Self::default()
        }
    }

    fn push(&mut self, mut bytes: &[u8]) {
        if self.head.len() + self.tail.len() + bytes.len() > MAX_OUTPUT_BYTES {
            let held = || [self.head.as_slice(), &self.tail].concat();
            self.kept.begin(held);
        }
        self.kept.push(bytes);
        if self.tail.is_empty() {
            let taken = bytes.len().min(HEAD_BYTES - self.head.len());
            self.head.extend_from_slice(&bytes[..taken]);
            bytes = &bytes[taken..];
        }
        let room = MAX_OUTPUT_BYTES - HEAD_BYTES;
        let excess = (self.tail.len() + bytes.len()).saturating_sub(room);
        self.left_out += excess;
        self.tail.drain(..excess.min(self.tail.len()));
        self.tail
            .extend_from_slice(&bytes[bytes.len().saturating_sub(room)..]);
    }

    fn truncated(&self) -> bool {
        self.left_out > 0
    }

    fn text(&self) -> String {
        if !self.truncated() {
            let mut all = self.head.clone();
            all.extend_from_slice(&self.tail);
            return decode_output(&all).into_owned();
        }
        // Cut at whole characters on both sides of what was left out.
        let order = utf16_order(&self.head);
        let (head, tail) = match order {
            Some((mark, _)) => {
                let head = &self.head[mark..];
                // The tail starts on a whole code unit, counted from the mark.
                let skip = (head.len() + self.left_out) % 2;
                let tail = self.tail.get(skip..).unwrap_or_default();
                (&head[..head.len() & !1], &tail[..tail.len() & !1])
            }
            None => {
                let continuing = self
                    .tail
                    .iter()
                    .take(3)
                    .take_while(|byte| **byte & 0xc0 == 0x80)
                    .count();
                let head = &self.head[..whole_characters(&self.head)];
                let tail = &self.tail[continuing..];
                // At whole lines, where one ends near the cut: half a path reads as
                // another one.
                let head = match head.iter().rposition(|&byte| byte == b'\n') {
                    Some(end) if head.len() - end <= LINE_SLACK => &head[..end],
                    _ => head,
                };
                let tail = match tail.iter().take(LINE_SLACK).position(|&byte| byte == b'\n') {
                    Some(end) => &tail[end + 1..],
                    None => tail,
                };
                (head, tail)
            }
        };
        let text = |bytes: &[u8]| match order {
            Some((_, big_endian)) => utf16_text(bytes, big_endian),
            None => String::from_utf8_lossy(bytes).into_owned(),
        };
        let mark = order.map_or(0, |(mark, _)| mark);
        let left_out =
            self.left_out + (self.head.len() - mark - head.len()) + (self.tail.len() - tail.len());
        let omission = self.kept.omission(left_out);
        format!("{}{omission}{}", text(head), text(tail))
    }
}

#[cfg(test)]
mod captured_tests {
    use super::*;

    fn captured(bytes: &[u8], chunk: usize) -> String {
        let mut captured = Captured::default();
        for piece in bytes.chunks(chunk) {
            captured.push(piece);
        }
        assert!(captured.truncated());
        captured.text()
    }

    #[test]
    fn long_output_is_cut_at_whole_lines() {
        let lines: String = (1..=40_000).map(|n| format!("{n}\n")).collect();
        for chunk in [1, 4096, 1 << 20] {
            let text = captured(lines.as_bytes(), chunk);
            let (head, tail) = text.split_once("\n[… ").unwrap();
            let tail = tail.split_once(" …]\n").unwrap().1;
            let head: Vec<u64> = head.lines().map(|line| line.parse().unwrap()).collect();
            let tail: Vec<u64> = tail.lines().map(|line| line.parse().unwrap()).collect();
            // Every line on each side is whole: they count on one at a time to the end.
            assert_eq!(head[0], 1, "chunk {chunk}");
            assert_eq!(*head.last().unwrap(), head.len() as u64, "chunk {chunk}");
            assert_eq!(*tail.last().unwrap(), 40_000, "chunk {chunk}");
            assert_eq!(tail[0] + tail.len() as u64 - 1, 40_000, "chunk {chunk}");
        }
    }

    #[test]
    fn long_output_is_cut_at_whole_characters() {
        // Two bad bytes first, so the head's cut falls inside a character; the cut
        // still leaves no broken character of its own.
        let mut bytes = vec![0xff, 0xff];
        bytes.extend("文".repeat(60_000).as_bytes());
        for chunk in [1, 7, 4096, 100_000] {
            let text = captured(&bytes, chunk);
            assert_eq!(text.matches('\u{fffd}').count(), 2, "chunk {chunk}");
        }
        // UTF-16 with a byte order mark, as Windows programs write it.
        let mut wide = vec![0xff, 0xfe];
        for unit in "文字abc".repeat(20_000).encode_utf16() {
            wide.extend(unit.to_le_bytes());
        }
        for chunk in [1, 7, 4095, 100_000] {
            let text = captured(&wide, chunk);
            assert!(!text.contains('\u{fffd}'), "chunk {chunk}");
            assert!(text.ends_with("文字abc") && text.starts_with("文字abc"));
        }
    }
}
