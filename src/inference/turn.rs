use super::{
    Result,
    decoder::{Decoder, response_text},
    errors::{Secrets, error_detail, service_message},
    transport::{client, next_chunk, read_reply, send_chat_request},
    types::{Turn, TurnProgress},
    watch::{Limits, StreamWatch},
};
use crate::domain::Settings;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

/// What one reply may hold: its text, thinking and tool arguments together.
const MAX_REPLY_BYTES: usize = 4 << 20;
/// What one reply's stream may carry, protocol framing included.
const MAX_STREAM_BYTES: usize = 64 << 20;
/// Tries an answer the model got wrong gets on a service, the first included.
const UNUSABLE_TRIES: usize = 2;

/// One model turn whose text streams straight to the reader: once any of it has been
/// shown, a failure is reported rather than tried again. A reply that reached the output
/// limit comes back as far as it goes, with `Turn::cut_off`.
pub(crate) async fn request_turn(
    settings: &Settings,
    make_body: impl Fn() -> Value,
    delta: impl FnMut(String),
    progress: impl FnMut(TurnProgress),
) -> Result<Turn> {
    request_turn_with_limits(
        settings,
        make_body,
        delta,
        progress,
        limits(settings, false),
    )
    .await
}

/// One round of the tool loop. Nothing runs until the turn is complete, so a connection
/// lost mid-response is requested again; the caller drops the partial output when it
/// sees `TurnProgress::Restarting`. A reply that reached the output limit comes back as
/// far as it goes, with `Turn::cut_off`.
pub(crate) async fn request_round(
    settings: &Settings,
    make_body: impl Fn() -> Value,
    delta: impl FnMut(String),
    progress: impl FnMut(TurnProgress),
) -> Result<Turn> {
    request_turn_with_limits(settings, make_body, delta, progress, limits(settings, true)).await
}

/// A side request such as a chat's title: one attempt on this service alone, and a
/// failure neither waits for another try nor marks the service as failing.
pub(crate) async fn request_once(
    settings: &Settings,
    make_body: impl Fn() -> Value,
) -> Result<Turn> {
    let limits = limits(settings, false);
    tokio::time::timeout(
        limits.total,
        attempt_turn(settings, &make_body, |_| {}, |_| {}, limits),
    )
    .await
    .map_err(|_| -> String {
        t!(
            "模型请求已达到总时限",
            "The model request hit the total time limit"
        )
        .into()
    })??
    .whole()
}

fn limits(settings: &Settings, restart: bool) -> Limits {
    Limits {
        generation_idle: Duration::from_secs(settings.requests.idle_seconds),
        total: Duration::from_secs(settings.requests.total_seconds),
        restart,
    }
}

pub(super) async fn request_turn_with_limits(
    settings: &Settings,
    make_body: impl Fn() -> Value,
    delta: impl FnMut(String),
    progress: impl FnMut(TurnProgress),
    limits: Limits,
) -> Result<Turn> {
    recover(settings, make_body, delta, progress, limits).await
}

async fn recover(
    settings: &Settings,
    make_body: impl Fn() -> Value,
    mut delta: impl FnMut(String),
    mut progress: impl FnMut(TurnProgress),
    limits: Limits,
) -> Result<Turn> {
    let mut routes = vec![settings.clone()];
    routes.extend(
        settings
            .model_services(&settings.model)
            .into_iter()
            .filter(|service| service.id != settings.id)
            .map(|service| settings.routed_to(service, &settings.model)),
    );
    routes.sort_by_key(|route| !super::recovery::available(route));
    // A service left for a long wait it asked for is come back to once that wait is
    // over, should every other one fail.
    let mut routes: Vec<(Settings, Option<tokio::time::Instant>)> =
        routes.into_iter().map(|route| (route, None)).collect();
    // Recovery ends once the tries that brought nothing and the waits between tries have
    // cost as much as one reply may keep the reader waiting. A reply that came along
    // before its connection was lost costs nothing, and each try has a clock of its own.
    let mut lost = Duration::ZERO;
    let spent = |last: String| {
        tf!(
            "{last}（自动恢复已达到 {} 秒的总时限）",
            "{last} (automatic recovery hit its limit of {} seconds)",
            limits.total.as_secs()
        )
    };
    let visible = std::sync::atomic::AtomicBool::new(false);
    let coming = std::sync::atomic::AtomicBool::new(false);
    let mut last = String::new();
    let mut first = String::new();
    // What the first failure said, and whether the last says the same.
    let mut cause = String::new();
    let mut same = true;
    let mut retries = 0;
    // A turn whose garbled tool arguments are marked, used should no later try go
    // through.
    let mut kept: Option<(Turn, Settings)> = None;
    let mut route_index = 0;
    while let Some((route, back_at)) = routes.get(route_index).cloned() {
        let route = &route;
        let final_route = route_index + 1 == routes.len();
        route_index += 1;
        if let Some(back_at) = back_at {
            let wait = back_at.saturating_duration_since(tokio::time::Instant::now());
            if wait >= limits.total.saturating_sub(lost) {
                break;
            }
            lost += wait;
            retries += 1;
            progress(TurnProgress::Retrying {
                attempt: retries,
                delay: wait,
            });
            tokio::time::sleep(wait).await;
        }
        let tries = if final_route {
            super::recovery::ATTEMPTS
        } else {
            super::recovery::FAILOVER_ATTEMPTS
        };
        // Unusable answers on this service, apart from its other failures: one is asked
        // for again whatever failed before it.
        let mut unusable = 0;
        for attempt in 0..tries {
            let tried = Instant::now();
            let result = attempt_turn(
                route,
                &make_body,
                &mut |text| {
                    visible.store(true, std::sync::atomic::Ordering::Relaxed);
                    coming.store(true, std::sync::atomic::Ordering::Relaxed);
                    delta(text);
                },
                &mut |update| {
                    if matches!(
                        &update,
                        TurnProgress::Reasoning(_) | TurnProgress::ToolPreparing(_)
                    ) {
                        visible.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    if !matches!(
                        &update,
                        TurnProgress::Requesting
                            | TurnProgress::Connected
                            | TurnProgress::Heartbeat
                    ) {
                        coming.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    progress(update);
                },
                limits,
            )
            .await;
            match result {
                Ok(mut turn) => {
                    super::recovery::success(route);
                    turn.service_id = Some(route.id);
                    turn.origin = Some(super::protocol::origin(route));
                    return Ok(turn);
                }
                Err(error) => {
                    last = error.told();
                    if first.is_empty() {
                        first.clone_from(&last);
                        cause = error.gist();
                    }
                    same = cause == error.gist();
                    let shown = visible.swap(false, std::sync::atomic::Ordering::Relaxed);
                    if !coming.swap(false, std::sync::atomic::Ordering::Relaxed) {
                        lost += tried.elapsed();
                    }
                    if error.unusable {
                        unusable += 1;
                    }
                    let fresh = error.fallback.is_some();
                    if let Some(super::recovery::Fallback(turn)) = error.fallback {
                        let mut turn = *turn;
                        turn.service_id = Some(route.id);
                        turn.origin = Some(super::protocol::origin(route));
                        kept = Some((turn, route.clone()));
                    }
                    // A key, balance or model this service refuses: the next service that
                    // serves the model is asked straight away, where there is one.
                    let elsewhere = !error.retryable && error.elsewhere && !final_route;
                    if !error.retryable && !elsewhere
                        || shown && !limits.restart
                        || error.unusable && unusable >= UNUSABLE_TRIES
                    {
                        // Text this try showed stays, and a turn kept from before it
                        // would not match it.
                        if shown && !limits.restart && !fresh {
                            return Err(last);
                        }
                        return given_up(kept, last);
                    }
                    if !error.unusable {
                        super::recovery::failed(route);
                    }
                    if elsewhere {
                        retries += 1;
                        progress(TurnProgress::Retrying {
                            attempt: retries,
                            delay: Duration::ZERO,
                        });
                        break;
                    }
                    let again_here = attempt + 1 < tries;
                    if !again_here && final_route {
                        break;
                    }
                    // Another try on this service waits; switching to the next does not.
                    let delay = if again_here {
                        super::recovery::delay(attempt, error.delay)
                    } else {
                        Duration::ZERO
                    };
                    let left = limits.total.saturating_sub(lost);
                    // A service that asks for a long wait, as a used-up rate limit does,
                    // or for more than the time left, gives way to the next one.
                    let long_wait = error
                        .delay
                        .is_some_and(|wait| wait > super::recovery::QUICK_WAIT);
                    let switch = !final_route && again_here && (long_wait || delay >= left);
                    if final_route && delay >= left {
                        let error = match error.delay {
                            Some(wait) => super::recovery::asks_to_wait(&last, wait),
                            None => spent(last),
                        };
                        return given_up(kept, error);
                    }
                    if switch && long_wait && back_at.is_none() && delay < left {
                        routes.push((route.clone(), Some(tokio::time::Instant::now() + delay)));
                    }
                    let delay = if switch { Duration::ZERO } else { delay };
                    retries += 1;
                    progress(if shown {
                        TurnProgress::Restarting {
                            attempt: retries,
                            delay,
                        }
                    } else {
                        TurnProgress::Retrying {
                            attempt: retries,
                            delay,
                        }
                    });
                    if switch {
                        break;
                    }
                    lost += delay;
                    tokio::time::sleep(delay).await;
                }
            }
        }
    }
    if same {
        given_up(kept, last)
    } else {
        given_up(
            kept,
            tf!(
                "{first}（自动恢复未成功：{last}）",
                "{first} (automatic recovery failed: {last})"
            ),
        )
    }
}

/// What a request ends with once no try went through: a turn kept from a try whose tool
/// arguments came back garbled, marked so the model is told of them, else the error.
fn given_up(kept: Option<(Turn, Settings)>, error: String) -> Result<Turn> {
    match kept {
        Some((turn, route)) => {
            super::recovery::success(&route);
            Ok(turn)
        }
        None => Err(error),
    }
}

async fn attempt_turn(
    settings: &Settings,
    make_body: &impl Fn() -> Value,
    mut delta: impl FnMut(String),
    mut progress: impl FnMut(TurnProgress),
    limits: Limits,
) -> super::recovery::Result<Turn> {
    let make_body = || super::protocol::for_route(make_body(), settings);
    if settings.model.trim().is_empty() {
        return Err(t!(
            "请先在对话输入框中选择模型",
            "Select a model in the chat input first"
        )
        .into());
    }
    let http = client(settings)?;
    progress(TurnProgress::Requesting);
    let body = make_body();
    let (mut response, mut codec) = send_chat_request(&http, settings, &body).await?;
    if !response.status().is_success() {
        let status = response.status();
        let refusal = super::errors::refusal(response, &Secrets::of(settings)).await;
        let (error, quota, advice) = (refusal.message, refusal.quota, refusal.advice);
        let first_id = refusal.request;
        // Decided by the first refusal: another protocol tried after it may fail for
        // reasons of its own.
        let first_hint = super::errors::picture_hint(settings, &body, status.as_u16(), &error);
        let explained = |status: u16, mut error: String| {
            let hint = first_hint
                .clone()
                .or_else(|| super::errors::picture_hint(settings, &body, status, &error))
                .or_else(|| super::errors::protocol_hint(settings, status, &error));
            if let Some(hint) = hint {
                error.push('\n');
                error.push_str(&hint);
            }
            error
        };
        let wire = codec.retry(settings, &body, status.as_u16(), &error)?;
        let Some(wire) = wire else {
            return Err(super::recovery::Failure::http(
                status.as_u16(),
                explained(status.as_u16(), error),
                advice,
            )
            .out_of_quota(quota)
            .numbered(first_id));
        };
        progress(TurnProgress::Requesting);
        response = super::transport::send_wire(&http, settings, &codec, wire).await?;
        // A service may refuse one thing after another, such as streaming a model and
        // then summarizing its thinking, or each level of thinking down to the one it
        // takes; each is left out once.
        let mut resent = 1;
        while !response.status().is_success() {
            let second = response.status().as_u16();
            // The other protocol not being there either says nothing new: the first
            // refusal, such as a model that does not exist, is the one to read.
            if matches!(second, 404 | 405 | 501) {
                return Err(super::recovery::Failure::http(
                    status.as_u16(),
                    explained(status.as_u16(), error),
                    advice,
                )
                .out_of_quota(quota)
                .numbered(first_id));
            }
            let refusal = super::errors::refusal(response, &Secrets::of(settings)).await;
            if resent < 6
                && let Some(wire) = codec.retry(settings, &body, second, &refusal.message)?
            {
                resent += 1;
                progress(TurnProgress::Requesting);
                response = super::transport::send_wire(&http, settings, &codec, wire).await?;
                continue;
            }
            return Err(super::recovery::Failure::http(
                second,
                explained(second, refusal.message),
                refusal.advice,
            )
            .out_of_quota(refusal.quota)
            .numbered(refusal.request));
        }
    }
    progress(TurnProgress::Connected);
    // A wrong address often reaches a website, a login page or a gateway's start page,
    // which answers 200 with HTML; read as a stream it only looked like a dropped
    // connection, and was retried.
    if super::errors::is_web_page(response.headers()) {
        return Err(super::errors::web_page_error(response).await.into());
    }
    let mut id = super::errors::request_id(response.headers(), &Value::Null);
    let is_json = codec.framing == crate::inference::wire_types::Framing::Json
        || response
            .headers()
            .get("content-type")
            .and_then(|h| h.to_str().ok())
            .is_some_and(|t| t.contains("application/json"));
    if is_json {
        let value = tokio::time::timeout(limits.total, read_reply(response))
            .await
            .map_err(|_| {
                tf!(
                    "等待模型完整响应超过 {} 秒，请检查模型服务状态。", "Waiting for the full model response took over {} seconds; check the model service.",
                    limits.total.as_secs()
                )
            })??;
        let mut decoder = Decoder::with_codec(codec);
        let value = decoder.convert_complete(value)?;
        // Captured first: a reasoning field, even an empty one, replaces the thinking
        // shown so far, and the thinking written inside the reply comes after it.
        decoder.capture_complete(&value);
        let text = decoder.split_complete(response_text(&value));
        let has_text = !text.trim().is_empty();
        if has_text {
            delta(text.clone());
        }
        if value.get("error").is_some_and(|error| !error.is_null()) {
            let detail = service_message(&value).unwrap_or(
                t!(
                    "服务未说明错误原因",
                    "The service gave no reason for the error"
                )
                .into(),
            );
            let mut message = tf!(
                "模型服务返回错误：{}",
                "The model service returned an error: {}",
                error_detail(&detail, &Secrets::of(settings))
            );
            if super::errors::context_limit(&value) {
                message.push(' ');
                message.push_str(super::errors::CONTEXT_LIMIT_TAG);
            }
            if super::errors::unusable(&value) {
                return Err(super::recovery::Failure::unusable(message).numbered(id));
            }
            return Err(super::recovery::Failure {
                message,
                retryable: super::errors::transient(&value),
                delay: None,
                unusable: false,
                elsewhere: false,
                request: id,
                fallback: None,
            });
        }
        if let Some(error) = decoder.error.take() {
            return Err(stream_failure(&decoder, &error, &Secrets::of(settings)).numbered(id));
        }
        if !decoder.done {
            return Err(t!(
                "模型响应缺少完成标记，未执行本轮工具",
                "The model response has no completion marker, so no tools were run this turn"
            )
            .into());
        }
        let turn = checked(decoder.into_turn(text), false)?;
        if !turn.thinking.is_empty() {
            progress(TurnProgress::Reasoning(
                crate::domain::execution::TextUpdate {
                    offset: 0,
                    text: turn.thinking.clone(),
                },
            ));
            progress(TurnProgress::ReasoningFinished);
        }
        for call in &turn.calls {
            progress(TurnProgress::ToolPreparing(call.clone()));
        }
        if !has_text && turn.calls.is_empty() && !turn.cut_off() {
            return Err(super::recovery::Failure::unusable(t!(
                "模型未返回文本回复",
                "The model returned no text reply"
            )));
        }
        return Ok(turn);
    }
    let quiet = codec.thinks_quietly();
    let unchecked = codec.unchecked_arguments();
    let mut decoder = Decoder::with_codec(codec);
    let mut received = false;
    let mut answer = String::new();
    let mut total = 0;
    let mut watch = StreamWatch::new(limits).quiet_start(quiet);
    let mut previous_generation = 0;
    let mut reasoning_finished = false;
    let mut activity_at = Instant::now() - Duration::from_secs(1);
    let mut preview_at = Instant::now();
    let mut previews: BTreeMap<u64, (String, usize)> = BTreeMap::new();
    loop {
        let chunk = tokio::select! {
            result=next_chunk(&mut response)=>result?,
            _=tokio::time::sleep_until(watch.deadline())=>return Err(watch.error()),
        };
        let Some(chunk) = chunk else {
            break;
        };
        // The stream wraps every few characters in a JSON event, so what the model wrote
        // is capped, and the stream itself only far above it.
        total += chunk.len();
        if total > MAX_STREAM_BYTES {
            return Err(t!(
                "模型服务发送的数据超过 64 MiB，已停止接收。",
                "The model service sent over 64 MiB; stopped receiving."
            )
            .into());
        }
        let had_answer = received;
        for text in decoder
            .feed(&chunk)
            .map_err(|error| error_detail(&error, &Secrets::of(settings)))?
        {
            received = true;
            answer.push_str(&text);
            delta(text);
        }
        watch.observe(decoder.generated_bytes, decoder.alive_events);
        if decoder.generated_bytes > MAX_REPLY_BYTES {
            return Err(t!(
                "本轮回复超过 4 MiB，请缩小任务后重试。",
                "This reply is over 4 MiB; narrow the task and retry."
            )
            .into());
        }
        if let Some(update) = decoder.take_thinking_update() {
            progress(TurnProgress::Reasoning(update));
            previous_generation = decoder.generated_bytes;
            activity_at = Instant::now();
        } else if activity_at.elapsed() >= Duration::from_millis(200)
            || decoder.done
            || decoder.error.is_some()
        {
            let update = if decoder.generated_bytes > previous_generation {
                Some(TurnProgress::Receiving)
            } else if activity_at.elapsed() < Duration::from_secs(1) {
                None
            } else if decoder.thinking_open {
                Some(TurnProgress::Thinking)
            } else {
                Some(TurnProgress::Heartbeat)
            };
            if let Some(update) = update {
                progress(update);
                previous_generation = decoder.generated_bytes;
                activity_at = Instant::now();
            }
        }
        for (index, call) in &decoder.tool_calls {
            let signature = (call.name.clone(), call.arguments.len());
            let previous = previews.get(index);
            if previous.is_none()
                || (previous != Some(&signature)
                    && (preview_at.elapsed() >= Duration::from_millis(100) || decoder.done))
            {
                let mut call = call.clone();
                call.index = *index;
                progress(TurnProgress::ToolPreparing(call));
                previews.insert(*index, signature);
                preview_at = Instant::now();
            }
        }
        if decoder.reasoning_finished && !reasoning_finished {
            progress(TurnProgress::ReasoningFinished);
            reasoning_finished = true;
        }
        if received && !had_answer {
            progress(TurnProgress::Receiving);
            previous_generation = decoder.generated_bytes;
            activity_at = Instant::now();
        }
        if let Some(error) = decoder.error.take() {
            return Err(stream_failure(&decoder, &error, &Secrets::of(settings)).numbered(id));
        }
        if decoder.done {
            let Some(wire) = decoder.rest(settings, &body)? else {
                break;
            };
            let next = super::transport::send_wire(&http, settings, decoder.codec(), wire).await?;
            // Without the rest, the reply is one cut off at the output limit.
            if !next.status().is_success() {
                break;
            }
            response = next;
            id = super::errors::request_id(response.headers(), &Value::Null);
            decoder.read_on();
            watch = StreamWatch::new(limits).quiet_start(quiet);
        }
    }
    if !decoder.done {
        // An event cut off by the connection closing reads as broken: the connection
        // ended early, which another try may get past. One that is whole but unreadable,
        // as an error the service wrote as plain text, is said as it is.
        let texts = match decoder.feed(b"\n\n") {
            Ok(texts) => texts,
            Err(_) if decoder.cut_off() => return Err(ended_early()),
            Err(error) => return Err(error_detail(&error, &Secrets::of(settings)).into()),
        };
        for text in texts {
            received = true;
            answer.push_str(&text);
            delta(text);
        }
        if let Some(update) = decoder.take_thinking_update() {
            progress(TurnProgress::Reasoning(update));
        }
        if decoder.reasoning_finished && !reasoning_finished {
            progress(TurnProgress::ReasoningFinished);
        }
        if let Some(error) = decoder.error.take() {
            return Err(stream_failure(&decoder, &error, &Secrets::of(settings)).numbered(id));
        }
    }
    if !decoder.done {
        for text in decoder.finish_stream()? {
            received = true;
            answer.push_str(&text);
            delta(text);
        }
    }
    if !decoder.done {
        return Err(ended_early());
    }
    super::connections::finish(response);
    let turn = checked(decoder.into_turn(answer), unchecked)?;
    // Thinking that streamed as text and was then taken out of it, or only blank lines,
    // is no reply either, where the turn may go once more: shown, it is replaced. A
    // turn that cannot keeps it, and shows nothing as the reply.
    let blank = limits.restart && turn.text.trim().is_empty();
    if (!received || blank) && turn.calls.is_empty() && !turn.cut_off() {
        // As Gemini sometimes answers tool results: asking again usually gets a reply.
        return Err(super::recovery::Failure::unusable(t!(
            "模型未返回文本回复",
            "The model returned no text reply"
        )));
    }
    for call in &turn.calls {
        progress(TurnProgress::ToolPreparing(call.clone()));
    }
    Ok(turn)
}

/// A finished turn as it can be used. DeepSeek's "server busy" finish, and the finishes
/// that say the service failed partway, are tried again, as the next try usually goes
/// through, and tool calls whose arguments are not JSON are asked for once more, as a
/// model that garbled them once seldom does so twice. A reply cut off by the output limit
/// is not asked for again, as it would be cut off at the same place. Arguments that came
/// `unchecked`, as Anthropic's models write them, are marked at once, as it documents.
fn checked(mut turn: Turn, unchecked: bool) -> super::recovery::Result<Turn> {
    let busy = matches!(
        turn.finish_reason.as_deref(),
        Some("insufficient_system_resource" | "network_error" | "abort" | "error")
    );
    let unknown = turn
        .finish_reason
        .as_deref()
        .is_some_and(super::types::unknown_ending);
    let cut_off = turn.cut_off();
    if cut_off {
        turn.drop_unfinished();
    }
    turn.mend_arguments();
    let unreadable = |arguments: &str| {
        !arguments.trim().is_empty()
            && serde_json::from_str::<serde_json::Value>(arguments).is_err()
    };
    let garbled = turn.calls.iter().any(|call| unreadable(&call.arguments));
    // Asked for once more; if they come back garbled again, the calls run with their
    // arguments marked, so each says what went wrong and the rest of the round runs.
    if garbled && !busy {
        for call in &mut turn.calls {
            if unreadable(&call.arguments) {
                call.arguments = crate::agent::tools::unreadable(&call.arguments, false);
            }
        }
        if !cut_off && !unchecked {
            return Err(match turn.validate() {
                Ok(marked) => super::recovery::Failure {
                    fallback: Some(super::recovery::Fallback(Box::new(marked))),
                    ..super::recovery::Failure::unusable(t!(
                        "模型返回的工具调用不完整或超过限制，未执行本轮工具",
                        "The model's tool calls were incomplete or over the limit, so no tools were run this turn"
                    ))
                },
                Err(error) => super::recovery::Failure::unusable(error),
            });
        }
    }
    turn.validate().map_err(|error| {
        if busy {
            super::recovery::Failure::transient(error)
        } else if garbled || unknown {
            super::recovery::Failure::unusable(error)
        } else {
            error.into()
        }
    })
}

/// An error the service reported inside its response, retried when it says to try
/// again later.
fn stream_failure(decoder: &Decoder, error: &str, secrets: &Secrets) -> super::recovery::Failure {
    let mut message = error_detail(error, secrets);
    if decoder.error_context_limit {
        message.push(' ');
        message.push_str(super::errors::CONTEXT_LIMIT_TAG);
    }
    if decoder.error_unusable {
        return super::recovery::Failure::unusable(message);
    }
    super::recovery::Failure {
        message,
        retryable: decoder.error_transient,
        delay: None,
        unusable: false,
        elsewhere: false,
        request: None,
        fallback: None,
    }
}

/// A stream that stopped before the service said it was done.
fn ended_early() -> super::recovery::Failure {
    super::recovery::Failure::transient(t!(
        "模型连接提前结束，已保留收到的内容，可点击重试。",
        "The model connection ended early. What arrived is kept; click Retry to try again."
    ))
}
