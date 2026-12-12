#[cfg(unix)]
mod guard;
mod process;
mod sandbox;

mod sessions;

#[cfg(unix)]
pub(crate) use guard::run_mode as run_process_guard;
pub(crate) use sessions::TerminalManager;

use super::{Workspace, tools::MAX_OUTPUT_BYTES};
use process::prepare;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;

fn decode_output(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    let (data, big_endian) = if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        (rest, false)
    } else if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        (rest, true)
    } else if cfg!(windows)
        && bytes.len() >= 8
        && bytes
            .chunks_exact(2)
            .filter(|pair| pair[0] != 0 && pair[1] == 0)
            .count()
            >= bytes.len().div_ceil(6)
    {
        (bytes, false)
    } else {
        return String::from_utf8_lossy(bytes);
    };
    let units = data.chunks_exact(2).map(|p| {
        if big_endian {
            u16::from_be_bytes([p[0], p[1]])
        } else {
            u16::from_le_bytes([p[0], p[1]])
        }
    });
    char::decode_utf16(units)
        .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect::<String>()
        .into()
}

pub(super) async fn run(
    workspace: &Workspace,
    args: &Value,
    mut progress: impl FnMut(&str),
) -> Result<Value, String> {
    let timeout = args
        .get("timeout_ms")
        .map(|x| {
            x.as_u64().filter(|x| (100..=600_000).contains(x)).ok_or(t!(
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
    let mut out = Captured::default();
    let mut err = Captured::default();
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
    while out_open || err_open || status.is_none() {
        tokio::select! {
            _=&mut deadline=>{timed_out=true;break;}
            result=child.wait(),if status.is_none()=>{
                status=Some(result.map_err(|e|tf!("无法等待命令结束：{e}", "Could not wait for the command to end: {e}"))?);
                group.terminate();
            }
            result=stdout.read(&mut ob),if out_open=>{let n=result.map_err(|_|t!("读取命令输出失败", "Failed to read command output"))?;out_open=n>0;out.push(&ob[..n]);dirty|=n>0;}
            result=stderr.read(&mut eb),if err_open=>{let n=result.map_err(|_|t!("读取命令错误输出失败", "Failed to read command error output"))?;err_open=n>0;err.push(&eb[..n]);dirty|=n>0;}
            _=updates.tick(),if dirty=>{
                progress(&json!({"stdout":out.text(),"stderr":err.text(),"running":true,"truncated":out.truncated()||err.truncated()}).to_string());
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
    let mut result = json!({"stdout":out.text(),"stderr":err.text(),"exit_code":status.code(),"timed_out":timed_out,"truncated":out.truncated()||err.truncated(),"elapsed_ms":started.elapsed().as_millis() as u64});
    if timed_out {
        result["error"] = json!(tf!(
            "命令执行超过 {timeout} ms，已停止进程组",
            "Command ran longer than {timeout} ms and its process group was stopped"
        ));
    } else if !status.success() {
        result["error"] = json!(match status.code() {
            Some(c) => tf!("命令退出码：{c}", "Command exit code: {c}"),
            None => t!("命令被信号终止", "Command was terminated by a signal").into(),
        });
    }
    Ok(result)
}

/// The start of a long output kept beside its end: the first error of a build is often
/// at the start, its summary at the end.
const HEAD_BYTES: usize = 16 * 1024;

/// What a command printed on one stream, at most `MAX_OUTPUT_BYTES` of it: all of it
/// while it fits, otherwise its start and its end.
#[derive(Default)]
struct Captured {
    head: Vec<u8>,
    tail: Vec<u8>,
    left_out: usize,
}

impl Captured {
    fn push(&mut self, mut bytes: &[u8]) {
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
        // Cut at whole UTF-8 characters on both sides of what was left out.
        let mut head = self.head.as_slice();
        if let Err(error) = std::str::from_utf8(head)
            && error.error_len().is_none()
        {
            head = &head[..error.valid_up_to()];
        }
        let tail = &self.tail[self
            .tail
            .iter()
            .take_while(|byte| **byte & 0xc0 == 0x80)
            .count()..];
        let left_out =
            self.left_out + (self.head.len() - head.len()) + (self.tail.len() - tail.len());
        format!(
            "{}\n[… {left_out} bytes left out …]\n{}",
            decode_output(head),
            decode_output(tail)
        )
    }
}
