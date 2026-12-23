mod log;
mod worker;

#[cfg(unix)]
use super::process::terminate;
use super::{outputs::Kept, process::prepare};
use crate::{
    domain::terminal::{TerminalSnapshot, TerminalStatus},
    workspace::{Workspace, tools::string},
};
use janus::core::Lock;
use log::State;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};

type Notify = Arc<dyn Fn() + Send + Sync>;

pub(super) enum Control {
    /// Stop the process: gently, giving it `GRACE` to end on its own, or at once.
    Stop(bool),
    Input {
        text: String,
        close: bool,
        reply: oneshot::Sender<Result<(), String>>,
    },
}

struct Session {
    state: Arc<Mutex<State>>,
    #[cfg(unix)]
    pid: Arc<AtomicU32>,
    control: mpsc::UnboundedSender<Control>,
    worker: Mutex<Option<thread::JoinHandle<()>>>,
}
impl Session {
    fn stop(&self) {
        let mut state = self.state.locked();
        if !state.view.status.active() {
            return;
        }
        state.stop_requested = true;
        drop(state);
        let _ = self.control.send(Control::Stop(false));
        #[cfg(unix)]
        terminate(self.pid.load(Ordering::Acquire));
    }

    /// Asks the process to end, as the model does, and ends it after `GRACE` if it has
    /// not.
    fn stop_gently(&self) {
        let mut state = self.state.locked();
        if !state.view.status.active() {
            return;
        }
        state.stop_requested = true;
        drop(state);
        let _ = self.control.send(Control::Stop(true));
    }
}

struct Inner {
    workspace: Workspace,
    sessions: Mutex<BTreeMap<String, Arc<Session>>>,
    closed: AtomicBool,
    network: Mutex<crate::domain::settings::NetworkSettings>,
}
impl Drop for Inner {
    fn drop(&mut self) {
        close_sessions(self.sessions.get_mut().unwrap_or_else(|e| e.into_inner()));
    }
}

#[derive(Clone)]
pub(crate) struct TerminalManager(Arc<Inner>);

impl TerminalManager {
    pub(crate) fn new(workspace: Workspace) -> Self {
        Self(Arc::new(Inner {
            network: Mutex::new(workspace.network.clone()),
            workspace,
            sessions: Mutex::new(BTreeMap::new()),
            closed: AtomicBool::new(false),
        }))
    }

    /// Every session, oldest first.
    pub(crate) fn snapshots(&self) -> Vec<TerminalSnapshot> {
        let mut snapshots: Vec<_> = self
            .0
            .sessions
            .locked()
            .values()
            .map(|s| s.state.locked().snapshot(0))
            .collect();
        snapshots.sort_by_key(|snapshot| started(&snapshot.session_id));
        snapshots
    }

    pub(crate) fn set_network(&self, network: &crate::domain::settings::NetworkSettings) {
        *self.0.network.locked() = network.clone();
    }

    pub(crate) fn stop(&self, id: &str) -> Result<(), String> {
        self.session(id)?.stop();
        Ok(())
    }

    /// The processes running now, to tell apart those a request goes on to start.
    pub(crate) fn ids(&self) -> std::collections::BTreeSet<String> {
        self.0.sessions.locked().keys().cloned().collect()
    }

    /// Stops the processes started since `before`: a stopped request takes its own
    /// along, and leaves those of earlier ones, such as a dev server, running.
    pub(crate) fn stop_since(&self, before: &std::collections::BTreeSet<String>) {
        for (id, session) in self.0.sessions.locked().iter() {
            if !before.contains(id) {
                session.stop();
            }
        }
    }

    pub(crate) fn shutdown(&self) {
        self.0.closed.store(true, Ordering::Release);
        let mut sessions = std::mem::take(&mut *self.0.sessions.locked());
        close_sessions(&mut sessions);
    }

    fn session(&self, id: &str) -> Result<Arc<Session>, String> {
        let session = self.0.sessions.locked().get(id).cloned();
        session.ok_or_else(|| self.unknown(id))
    }

    /// Why there is no session `id`, with those there are.
    fn unknown(&self, id: &str) -> String {
        let (running, ended): (Vec<_>, Vec<_>) = self
            .snapshots()
            .into_iter()
            .partition(|session| session.status.active());
        let ids = |sessions: &[TerminalSnapshot]| {
            let ids = sessions.iter().map(|session| session.session_id.as_str());
            ids.collect::<Vec<_>>().join(", ")
        };
        let id: String = id.chars().take(40).collect();
        match (&running[..], &ended[..]) {
            ([], []) => tf!(
                "此对话中没有终端会话 {id}，也没有别的会话：还没有启动过，或者 Janus 重启后已经结束。用 start_process 启动",
                "This chat has no terminal session {id}, nor any other: none was started, or Janus was restarted since, which ends them. Start one with start_process"
            ),
            ([], ended) => tf!(
                "此对话中没有终端会话 {id}，也没有正在运行的；已结束、仍可读取输出的有：{}",
                "This chat has no terminal session {id}, and none is running. Ended, with output that can still be read: {}",
                ids(ended)
            ),
            (running, _) => tf!(
                "此对话中没有终端会话 {id}；正在运行的有：{}",
                "This chat has no terminal session {id}. Running: {}",
                ids(running)
            ),
        }
    }

    pub(crate) async fn execute(
        &self,
        name: &str,
        args: &Value,
        notify: Notify,
    ) -> Result<Value, String> {
        if self.0.closed.load(Ordering::Acquire) {
            return Err(t!(
                "终端会话已关闭，请重新开始任务",
                "The terminal session is closed. Start the task again"
            )
            .into());
        }
        if name == "start_process" {
            return self.start(args, notify).await;
        }
        if name == "list_processes" {
            let sessions:Vec<Value>=self.snapshots().into_iter().map(|s|json!({"session_id":s.session_id,"command":s.command,"working_directory":s.working_directory,"status":s.status,"cursor":s.cursor,"exit_code":s.exit_code,"error":s.error})).collect();
            return Ok(json!({"sessions":sessions}));
        }
        let session = self.session(string(args, "session_id")?)?;
        match name {
            "read_process_output" => {
                let cursor = args
                    .get("cursor")
                    .map(|v| {
                        v.as_u64().ok_or(t!(
                            "cursor 必须为非负整数",
                            "cursor must be a non-negative integer"
                        ))
                    })
                    .transpose()?
                    .unwrap_or(0);
                let wait = args
                    .get("wait_ms")
                    .map(|v| {
                        v.as_u64().filter(|v| *v <= 10000).ok_or(t!(
                            "wait_ms 必须在 0 到 10000 之间",
                            "wait_ms must be between 0 and 10000"
                        ))
                    })
                    .transpose()?
                    .unwrap_or(0);
                let deadline = tokio::time::Instant::now() + Duration::from_millis(wait);
                loop {
                    let view = {
                        let mut state = session.state.locked();
                        let view = state.snapshot(cursor);
                        if cursor <= view.cursor {
                            state.read = state.read.max(view.cursor);
                        }
                        view
                    };
                    if cursor > view.cursor {
                        return Err(tf!(
                            "cursor {cursor} 超出当前输出范围，现在到 {}：从这里读之后的输出，或不带 cursor 读取保留的全部输出",
                            "cursor {cursor} is beyond the current output, which is at {}: read on from there, or without a cursor for all that is kept",
                            view.cursor
                        ));
                    }
                    if view.cursor > cursor
                        || !view.status.active()
                        || tokio::time::Instant::now() >= deadline
                    {
                        return Ok(json!(view));
                    }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            }
            "send_process_input" => {
                if !session.state.locked().view.status.active() {
                    return Err(
                        t!("终端进程已经结束", "The terminal process has already ended").into(),
                    );
                }
                let text = args
                    .get("input")
                    .map(|v| {
                        v.as_str()
                            .ok_or(t!("input 必须为字符串", "input must be a string"))
                    })
                    .transpose()?
                    .unwrap_or("");
                let close = args
                    .get("close_stdin")
                    .map(|v| {
                        crate::workspace::tools::boolean(v).ok_or(t!(
                            "close_stdin 必须为布尔值",
                            "close_stdin must be a boolean"
                        ))
                    })
                    .transpose()?
                    .unwrap_or(false);
                if text.len() > 16384 || (text.is_empty() && !close) {
                    return Err(t!(
                        "请输入不超过 16 KiB 的文本，或关闭标准输入",
                        "Enter at most 16 KiB of text, or close standard input"
                    )
                    .into());
                }
                let (reply, receiver) = oneshot::channel();
                session
                    .control
                    .send(Control::Input {
                        text: text.into(),
                        close,
                        reply,
                    })
                    .map_err(|_| t!("进程输入已经关闭", "The process's input is already closed"))?;
                receiver
                    .await
                    .map_err(|_| t!("进程已经结束", "The process has already ended"))??;
                Ok(
                    json!({"session_id":string(args,"session_id")?,"sent_bytes":text.len(),"stdin_closed":close}),
                )
            }
            "stop_process" => {
                session.stop_gently();
                // Past the time a process is given to end on its own.
                for _ in 0..(super::process::GRACE.as_millis() / 25 + 40) {
                    let view = {
                        let state = session.state.locked();
                        state.snapshot(state.read)
                    };
                    if !view.status.active() {
                        return Ok(json!(view));
                    }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                Err(t!(
                    "已发送停止信号，正在等待进程退出",
                    "Stop signal sent, waiting for the process to exit"
                )
                .into())
            }
            _ => Err(t!("未知的终端工具", "Unknown terminal tool").into()),
        }
    }

    async fn start(&self, args: &Value, notify: Notify) -> Result<Value, String> {
        let mut workspace = self.0.workspace.clone();
        workspace.network = self.0.network.locked().clone();
        let prepared = prepare(&workspace, args, true)?;
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = format!("term-{}", NEXT.fetch_add(1, Ordering::Relaxed) + 1);
        let mut state = State::new(
            id.clone(),
            prepared.source.clone(),
            prepared.directory.clone(),
        );
        state.kept = [Kept::new(&workspace), Kept::new(&workspace)];
        let state = Arc::new(Mutex::new(state));
        let pid = Arc::new(AtomicU32::new(0));
        let (sender, control) = mpsc::unbounded_channel();
        let session = Arc::new(Session {
            state: state.clone(),
            #[cfg(unix)]
            pid: pid.clone(),
            control: sender,
            worker: Mutex::new(None),
        });
        let (ready, receiver) = oneshot::channel();
        {
            let mut sessions = self.0.sessions.locked();
            if self.0.closed.load(Ordering::Acquire) {
                return Err(t!("终端会话已关闭", "The terminal session is closed").into());
            }
            if sessions
                .values()
                .filter(|s| s.state.locked().view.status.active())
                .count()
                >= 8
            {
                return Err(t!("此对话最多保留 8 个运行中的终端，请先停止不需要的进程", "This chat can keep at most 8 running terminals. Stop the ones you do not need first").into());
            }
            if sessions.len() >= 32 {
                let oldest = sessions
                    .iter()
                    .filter(|(_, s)| !s.state.locked().view.status.active())
                    .map(|(id, _)| id.clone())
                    .min_by_key(|id| started(id));
                if let Some(oldest) = oldest {
                    sessions.remove(&oldest);
                }
            }
            sessions.insert(id.clone(), session.clone());
            // Publish the worker under the same lock used by shutdown. A retired
            // session must not spawn a worker after shutdown has finished joining.
            let worker = thread::Builder::new()
                .name(format!("terminal-{id}"))
                .spawn(move || {
                    match tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    {
                        Ok(runtime) => runtime
                            .block_on(worker::run(prepared, state, pid, control, notify, ready)),
                        Err(error) => {
                            let error = tf!(
                                "无法启动终端线程：{error}",
                                "Could not start the terminal thread: {error}"
                            );
                            state.locked().finish(
                                TerminalStatus::Failed,
                                None,
                                Some(error.clone()),
                            );
                            let _ = ready.send(Err(error));
                            notify();
                        }
                    }
                })
                .map_err(|e| {
                    tf!(
                        "无法启动终端线程：{e}",
                        "Could not start the terminal thread: {e}"
                    )
                });
            match worker {
                Ok(worker) => *session.worker.locked() = Some(worker),
                Err(error) => {
                    sessions.remove(&id);
                    return Err(error);
                }
            }
        }
        receiver
            .await
            .map_err(|_| t!("终端启动被中断", "Terminal start was interrupted"))??;
        let mut state = session.state.locked();
        let view = state.snapshot(0);
        state.read = view.cursor;
        Ok(json!(view))
    }
}

/// The order a session started in, from its id: `term-10` came after `term-9`, though
/// it sorts before it as text.
fn started(id: &str) -> u64 {
    id.rsplit('-')
        .next()
        .and_then(|number| number.parse().ok())
        .unwrap_or(0)
}

// Join workers as well as killing their groups, so their private homes, pipes,
// sandbox guards and output buffers are gone when the session is retired.
fn close_sessions(sessions: &mut BTreeMap<String, Arc<Session>>) {
    for session in sessions.values() {
        session.stop();
    }
    for session in sessions.values() {
        if let Some(worker) = session.worker.locked().take() {
            let _ = worker.join();
        }
    }
    sessions.clear();
}

#[cfg(test)]
mod tests {
    #[test]
    fn sessions_sort_by_when_they_started_not_as_text() {
        let mut ids = ["term-10", "term-9", "term-100", "term-1"];
        ids.sort_by_key(|id| super::started(id));
        assert_eq!(ids, ["term-1", "term-9", "term-10", "term-100"]);
    }
}
