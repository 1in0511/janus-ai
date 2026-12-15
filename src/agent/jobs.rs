use super::{
    Emit, Event,
    runtime::{Reply, Session},
};
use crate::domain::Message;
use crate::domain::Settings;
use std::{future::Future, thread, time::Instant};
use tokio::sync::oneshot;

type Result<T> = std::result::Result<T, String>;

#[cfg(test)]
pub fn spawn_chat(
    settings: Settings,
    messages: Vec<Message>,
    workspace: Option<crate::workspace::Workspace>,
    chat: u64,
    request: u64,
    emit: Emit,
) -> oneshot::Sender<()> {
    spawn_chat_with_tools(settings, messages, workspace, chat, request, emit, None)
}

#[cfg(test)]
pub fn spawn_chat_with_tools(
    settings: Settings,
    messages: Vec<Message>,
    workspace: Option<crate::workspace::Workspace>,
    chat: u64,
    request: u64,
    emit: Emit,
    tools: Option<super::SessionTools>,
) -> oneshot::Sender<()> {
    spawn_request(
        settings,
        messages,
        workspace,
        RequestEvents {
            chat,
            request,
            emit,
        },
        tools,
    )
}

pub(crate) struct RequestEvents {
    pub chat: u64,
    pub request: u64,
    pub emit: Emit,
}

pub(crate) fn spawn_request(
    settings: Settings,
    messages: Vec<Message>,
    workspace: Option<crate::workspace::Workspace>,
    events: RequestEvents,
    tools: Option<super::SessionTools>,
) -> oneshot::Sender<()> {
    let chat = events.chat;
    let request = events.request;
    let tools = tools.or_else(|| {
        workspace
            .as_ref()
            .map(|w| super::SessionTools::new(w.clone()))
    });
    let (cancel, mut cancelled) = oneshot::channel();
    thread::spawn(move || {
        let emit = &events.emit;
        // A panic while the request runs still ends it, so the chat is not left waiting
        // for a reply that will never finish; the crash report says why.
        let run = std::panic::AssertUnwindSafe(|| {
            match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime.block_on(async {
                    let cancellation = janus::core::Cancellation::default();
                    let generate = async {
                        let reply = |reply| {
                            emit(match reply {
                                Reply::Text(text) => Event::Delta {
                                    chat,
                                    request,
                                    text,
                                },
                                Reply::Retract(bytes) => Event::Retract {
                                    chat,
                                    request,
                                    bytes,
                                },
                            })
                        };
                        let steps = |step| {
                            emit(Event::Step {
                                chat,
                                request,
                                step,
                            })
                        };
                        let interaction = super::tools::Interaction {
                            chat,
                            request,
                            emit: emit.clone(),
                        };
                        Session {
                            settings: &settings,
                            messages: &messages,
                            workspace: workspace.as_ref(),
                            tools: tools.as_ref(),
                            interaction: Some(&interaction),
                        }
                        .run(reply, steps, &cancellation)
                        .await
                    };
                    let generate = crate::trace::TASK.scope((chat, request), generate);
                    tokio::pin!(generate);
                    tokio::select! {
                        biased;
                        // The run stops the processes this request started; those of
                        // earlier requests keep running.
                        _ = &mut cancelled => {
                            cancellation.cancel();
                            generate.await
                        },
                        result = &mut generate => result,
                    }
                }),
                Err(_) => Err(t!("无法启动请求线程", "Could not start the request thread").into()),
            }
        });
        let result = std::panic::catch_unwind(run).unwrap_or_else(|_| {
            Err(t!(
                "Janus 内部出错，请求已停止；崩溃报告已保存在数据目录的 crash-reports 中",
                "Janus ran into an internal error and stopped the request; a crash report was saved in crash-reports in the data folder"
            )
            .into())
        });
        emit(Event::Finished {
            chat,
            request,
            error: result.err(),
        });
    });
    cancel
}

pub(crate) fn spawn_connection_test(settings: Settings, generation: u64, emit: Emit) {
    thread::spawn(move || {
        let started = Instant::now();
        let result = run_request(crate::inference::test_connection(&settings)).map(|moved| {
            if let Some(to) = moved {
                emit(Event::ServiceMoved {
                    service: settings.id,
                    from: settings.base_url.clone(),
                    to,
                    key: settings.api_key.clone(),
                });
            }
            started.elapsed()
        });
        emit(Event::ConnectionTest { generation, result });
    });
}

/// Runs `request` on a runtime of its own. A bug that panics while it runs ends it with
/// an error, so a thread listing models or testing a connection still reports back and
/// the page waiting on it does not say "Loading…" for the rest of the run.
pub(crate) fn run_request<T>(request: impl Future<Output = Result<T>>) -> Result<T> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| t!("无法启动请求线程", "Could not start the request thread").to_string())?;
    crate::crash::guarded(
        || runtime.block_on(request),
        || Err(crate::crash::internal_error()),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_request_that_panics_ends_with_an_error_instead_of_never_ending() {
        let result = super::run_request::<()>(async {
            if true {
                panic!("a bug in a reader");
            }
            Ok(())
        });
        assert!(result.unwrap_err().contains("crash-reports"));
    }
}
