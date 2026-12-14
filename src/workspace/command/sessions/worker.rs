use super::{Control, Notify, State};
use crate::{
    domain::terminal::TerminalStatus,
    workspace::command::process::{GRACE, Prepared},
};
use janus::core::Lock;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::{mpsc, oneshot},
};

pub(super) async fn run(
    prepared: Prepared,
    state: Arc<Mutex<State>>,
    pid: Arc<AtomicU32>,
    control: mpsc::UnboundedReceiver<Control>,
    notify: Notify,
    ready: oneshot::Sender<Result<(), String>>,
) {
    let result = execute(prepared, &state, &pid, control, &notify, ready).await;
    pid.store(0, Ordering::Release);
    if let Err(error) = result {
        state
            .locked()
            .finish(TerminalStatus::Failed, None, Some(error));
    }
    notify();
}

async fn execute(
    prepared: Prepared,
    state: &Arc<Mutex<State>>,
    pid: &AtomicU32,
    mut control: mpsc::UnboundedReceiver<Control>,
    notify: &Notify,
    ready: oneshot::Sender<Result<(), String>>,
) -> Result<(), String> {
    let mut prepared = prepared;
    if state.locked().stop_requested {
        state.locked().finish(TerminalStatus::Stopped, None, None);
        let _ = ready.send(Err(
            t!("终端启动已取消", "Terminal start was cancelled").into()
        ));
        return Ok(());
    }
    let (mut child, group) = match prepared.spawn() {
        Ok(process) => process,
        Err(error) => {
            let _ = ready.send(Err(error.clone()));
            return Err(error);
        }
    };
    #[cfg(unix)]
    pid.store(group.pid, Ordering::Release);
    if state.locked().stop_requested {
        group.terminate();
    }
    let mut stdin = child.stdin.take();
    let mut stdout = child
        .stdout
        .take()
        .ok_or(t!("无法捕获终端输出", "Could not capture terminal output"))?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or(t!("无法捕获终端错误", "Could not capture terminal errors"))?;
    state.locked().view.status = TerminalStatus::Running;
    let _ = ready.send(Ok(()));
    notify();
    let (mut out_open, mut err_open) = (true, true);
    let (mut ob, mut eb) = ([0u8; 4096], [0u8; 4096]);
    let mut status = None;
    let mut stopped = false;
    let mut dirty = false;
    let mut updates = tokio::time::interval(Duration::from_millis(80));
    updates.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut control_open = true;
    let mut drain_deadline = tokio::time::Instant::now() + Duration::from_secs(86400);
    // When a process asked to end is ended if it has not.
    let mut kill_at: Option<tokio::time::Instant> = None;
    // Whether it ended before it was asked to: its own exit code then stands.
    let mut on_its_own = false;
    while out_open || err_open || status.is_none() {
        tokio::select! {
            result=child.wait(), if status.is_none()=>{
                status=Some(result.map_err(|e|tf!("等待终端退出失败：{e}", "Failed to wait for the terminal to exit: {e}"))?);
                on_its_own = !stopped && !state.locked().stop_requested;
                group.terminate();
                drain_deadline=tokio::time::Instant::now()+Duration::from_millis(250);
            }
            result=stdout.read(&mut ob),if out_open=>{
                let n=result.map_err(|_|t!("读取终端输出失败", "Failed to read terminal output"))?;out_open=n>0;
                state.locked().append(&ob[..n],false);
                dirty |= n>0;
            }
            result=stderr.read(&mut eb),if err_open=>{
                let n=result.map_err(|_|t!("读取终端错误失败", "Failed to read terminal errors"))?;err_open=n>0;
                state.locked().append(&eb[..n],true);
                dirty |= n>0;
            }
            _=tokio::time::sleep_until(drain_deadline),if status.is_some()=>break,
            _=tokio::time::sleep_until(kill_at.unwrap_or(drain_deadline)),if kill_at.is_some() && status.is_none()=>{
                group.terminate();
                kill_at=None;
            }
            _=updates.tick(),if dirty=>{notify();dirty=false;}
            command=control.recv(),if control_open=>{
                match command {
                    Some(Control::Input{text,close,reply})=>{
                        let result=match &mut stdin {
                            Some(input)=>write_input(input,text.as_bytes()).await,
                            None=>Err(t!("标准输入已经关闭", "Standard input is already closed").into()),
                        };
                        if close {stdin=None;}
                        let _=reply.send(result);
                    }
                    Some(Control::Stop(_))|None if status.is_some()=>{
                        control_open=false;
                        stdin=None;
                    }
                    Some(Control::Stop(true)) if group.interrupt()=>{
                        control_open=false;
                        stopped=true;
                        stdin=None;
                        kill_at=Some(tokio::time::Instant::now()+GRACE);
                    }
                    Some(Control::Stop(_))|None=>{
                        control_open=false;
                        stopped=true;
                        group.terminate();
                        stdin=None;
                        status=Some(child.wait().await.map_err(|_|t!("无法回收终端进程", "Could not reap the terminal process"))?);
                        drain_deadline=tokio::time::Instant::now()+Duration::from_millis(250);
                    }
                }
            }
        }
    }
    pid.store(0, Ordering::Release);
    let status = status.unwrap();
    stopped = !on_its_own && (stopped || state.locked().stop_requested);
    let terminal_status = if stopped {
        TerminalStatus::Stopped
    } else if status.success() {
        TerminalStatus::Exited
    } else {
        TerminalStatus::Failed
    };
    let error =
        (!stopped && !status.success()).then(|| tf!("终端退出：{}", "Terminal exited: {}", status));
    state.locked().finish(terminal_status, status.code(), error);
    Ok(())
}

/// Writes `bytes` to a process for at most half a second. When it stops reading part way,
/// the error says how much it got, so that sending the input again does not repeat it.
async fn write_input(input: &mut tokio::process::ChildStdin, bytes: &[u8]) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
    let mut written = 0;
    while written < bytes.len() {
        // An unfinished write that is given up on has written nothing.
        match tokio::time::timeout_at(deadline, input.write(&bytes[written..])).await {
            Ok(Ok(count)) if count > 0 => written += count,
            Ok(_) => {
                return Err(t!(
                    "无法写入进程标准输入",
                    "Could not write to the process's standard input"
                )
                .into());
            }
            Err(_) if written == 0 => {
                return Err(t!(
                    "进程未读取标准输入，写入超时",
                    "The process did not read standard input, write timed out"
                )
                .into());
            }
            Err(_) => {
                let total = bytes.len();
                return Err(tf!(
                    "进程没有读完输入：{total} 字节中只送出了前 {written} 字节，其余没有发送",
                    "The process stopped reading its input: only the first {written} of {total} bytes were sent, the rest were not"
                ));
            }
        }
    }
    Ok(())
}
