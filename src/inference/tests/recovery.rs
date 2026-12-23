use super::*;
use crate::inference::TurnProgress;

const DONE: &str = r#"{"choices":[{"message":{"content":"done"},"finish_reason":"stop"}]}"#;

#[test]
fn transient_statuses_retry_but_authentication_and_partial_output_do_not() {
    let (mut settings, server) = scripted_service(vec![
        (
            "429 Too Many Requests",
            "application/json",
            r#"{"error":{"message":"slow down"}}"#,
        ),
        (
            "503 Unavailable",
            "application/json",
            r#"{"error":{"message":"busy"}}"#,
        ),
        ("200 OK", "application/json", DONE),
    ]);
    settings.model = "retry-fixture".into();
    let mut retries = 0;
    let turn = run_request(super::super::request_turn(
        &settings,
        || crate::inference::request_body(&settings, &[]),
        |_| {},
        |p| {
            if matches!(p, TurnProgress::Retrying { .. }) {
                retries += 1;
            }
        },
    ))
    .unwrap();
    assert_eq!(turn.text, "done");
    assert_eq!(retries, 2);
    assert_eq!(server.join().unwrap().len(), 3);

    for (status, kind, body) in [
        (
            "401 Unauthorized",
            "application/json",
            r#"{"error":{"message":"invalid key"}}"#,
        ),
        (
            "200 OK",
            "text/event-stream",
            "data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n",
        ),
    ] {
        let (mut settings, server) = scripted_service(vec![(status, kind, body)]);
        settings.model = "retry-fixture".into();
        let mut retries = 0;
        let mut text = String::new();
        let result = run_request(super::super::request_turn(
            &settings,
            || crate::inference::request_body(&settings, &[]),
            |s| text.push_str(&s),
            |p| {
                if matches!(p, TurnProgress::Retrying { .. }) {
                    retries += 1;
                }
            },
        ));
        assert!(result.is_err());
        assert_eq!(retries, 0);
        if kind == "text/event-stream" {
            assert_eq!(text, "partial");
        }
        assert_eq!(server.join().unwrap().len(), 1);
    }
}

#[test]
fn overload_reported_in_the_stream_or_as_529_is_retried_but_a_bad_request_is_not() {
    let overloaded =
        "data: {\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n\n";
    let (mut settings, server) = scripted_service(vec![
        ("200 OK", "text/event-stream", overloaded),
        (
            "529 Overloaded",
            "application/json",
            r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
        ),
        (
            "200 OK",
            "application/json",
            r#"{"error":{"code":503,"status":"UNAVAILABLE","message":"try later"}}"#,
        ),
        ("200 OK", "application/json", DONE),
    ]);
    settings.model = "overload-fixture".into();
    let turn = run_request(super::super::request_turn(
        &settings,
        || crate::inference::request_body(&settings, &[]),
        |_| {},
        |_| {},
    ))
    .unwrap();
    assert_eq!(turn.text, "done");
    assert_eq!(server.join().unwrap().len(), 4);

    let invalid =
        "data: {\"error\":{\"type\":\"invalid_request_error\",\"message\":\"bad field\"}}\n\n";
    let (mut settings, server) = scripted_service(vec![("200 OK", "text/event-stream", invalid)]);
    settings.model = "invalid-fixture".into();
    let error = run_request(super::super::request_turn(
        &settings,
        || crate::inference::request_body(&settings, &[]),
        |_| {},
        |_| {},
    ))
    .err()
    .unwrap();
    assert!(error.contains("bad field"), "{error}");
    assert_eq!(server.join().unwrap().len(), 1);
}

#[test]
fn failover_pins_the_continuation_and_does_not_repeat_executed_tools() {
    let error = r#"{"error":{"message":"temporarily busy"}}"#;
    let (mut settings, failed) =
        scripted_service(vec![("503 Unavailable", "application/json", error); 3]);
    let write = super::agent_tools::tool_turn(
        false,
        &[("write_file", json!({"path":"once.txt","content":"one"}))],
    );
    let done = super::agent_tools::text_turn(false, "written");
    let (mut fallback, healthy) = scripted_service(vec![
        ("200 OK", "application/json", &write),
        ("200 OK", "application/json", &done),
    ]);
    settings.model = "failover-fixture".into();
    fallback.id = 2;
    fallback.model = settings.model.clone();
    settings.other_services.push(fallback.connection);
    let root = crate::workspace::fixture();
    let mut completions = 0;
    run_request(crate::agent::run(
        &settings,
        &[Message {
            replay: None,
            attachments: vec![],
            role: Role::User,
            content: "Write once".into(),
            reasoning_content: None,
        }],
        &crate::workspace::Workspace::open(&root).unwrap(),
        |_| {},
        |step| {
            if let crate::domain::execution::StepUpdate::Snapshot(step) = step
                && step.result_confirmed
            {
                completions += 1;
            }
        },
    ))
    .unwrap();
    assert_eq!(completions, 1);
    assert_eq!(fs::read_to_string(root.join("once.txt")).unwrap(), "one");
    assert_eq!(failed.join().unwrap().len(), 3);
    let requests = healthy.join().unwrap();
    assert_eq!(requests.len(), 2);
    // The continuation after the failover carries the executed call's result, so
    // the model is not invited to write the file a second time.
    let body: Value = serde_json::from_str(requests[1].split_once("\r\n\r\n").unwrap().1).unwrap();
    assert!(body.to_string().contains("once.txt"), "{body}");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_key_balance_or_quota_one_service_refuses_moves_on_to_the_next_that_serves_the_model() {
    for (status, body) in [
        ("401 Unauthorized", r#"{"error":{"message":"invalid key"}}"#),
        (
            "402 Payment Required",
            r#"{"error":{"message":"Insufficient Balance"}}"#,
        ),
        (
            "429 Too Many Requests",
            r#"{"error":{"message":"You exceeded your current quota.","type":"insufficient_quota","code":"insufficient_quota"}}"#,
        ),
    ] {
        let (mut settings, refused) = scripted_service(vec![(status, "application/json", body)]);
        let (mut fallback, healthy) = scripted_service(vec![("200 OK", "application/json", DONE)]);
        settings.model = "elsewhere-fixture".into();
        fallback.id = 2;
        fallback.model = settings.model.clone();
        settings.other_services.push(fallback.connection);
        let turn = run_request(super::super::request_turn(
            &settings,
            || crate::inference::request_body(&settings, &[]),
            |_| {},
            |_| {},
        ))
        .unwrap();
        assert_eq!(turn.text, "done", "{status}");
        assert_eq!(turn.service_id, Some(2));
        assert_eq!(refused.join().unwrap().len(), 1);
        assert_eq!(healthy.join().unwrap().len(), 1);
    }
    // A request no service would take is not sent to the next.
    let (mut settings, refused) = scripted_service(vec![(
        "400 Bad Request",
        "application/json",
        r#"{"error":{"message":"bad field"}}"#,
    )]);
    let (mut fallback, unused) = scripted_service(vec![]);
    settings.model = "elsewhere-fixture".into();
    fallback.id = 2;
    fallback.model = settings.model.clone();
    settings.other_services.push(fallback.connection);
    let error = run_request(super::super::request_turn(
        &settings,
        || crate::inference::request_body(&settings, &[]),
        |_| {},
        |_| {},
    ))
    .err()
    .unwrap();
    assert!(error.contains("bad field"), "{error}");
    assert!(!error.contains("自动恢复"), "{error}");
    assert_eq!(refused.join().unwrap().len(), 1);
    assert!(unused.join().unwrap().is_empty());
}

#[test]
fn a_service_that_asks_for_a_long_wait_gives_way_to_the_next_that_serves_the_model() {
    // More than the request may take in all, as Azure asks when a quota is used up, or
    // only longer than a quick try would wait.
    for wait in ["3600", "30"] {
        let header = format!("application/json\r\nRetry-After: {wait}");
        let (mut settings, limited) = scripted_service(vec![(
            "429 Too Many Requests",
            header.leak(),
            r#"{"error":{"message":"Rate limit reached for requests"}}"#,
        )]);
        let (mut fallback, healthy) = scripted_service(vec![("200 OK", "application/json", DONE)]);
        settings.model = "elsewhere-fixture".into();
        fallback.id = 2;
        fallback.model = settings.model.clone();
        settings.other_services.push(fallback.connection);
        let started = std::time::Instant::now();
        let turn = run_request(super::super::request_turn(
            &settings,
            || crate::inference::request_body(&settings, &[]),
            |_| {},
            |_| {},
        ))
        .unwrap();
        assert_eq!(turn.text, "done", "{wait}");
        assert_eq!(turn.service_id, Some(2));
        assert!(started.elapsed() < Duration::from_secs(10), "{wait}");
        assert_eq!(limited.join().unwrap().len(), 1);
        assert_eq!(healthy.join().unwrap().len(), 1);
    }
}

#[test]
fn a_service_left_for_a_long_wait_is_come_back_to_when_the_next_one_refuses() {
    let (mut settings, limited) = scripted_service(vec![
        (
            "429 Too Many Requests",
            "application/json\r\nRetry-After: 1",
            r#"{"error":{"message":"Rate limit reached for requests"}}"#,
        ),
        ("200 OK", "application/json", DONE),
    ]);
    let (mut fallback, refusing) = scripted_service(vec![(
        "401 Unauthorized",
        "application/json",
        r#"{"error":{"message":"invalid key"}}"#,
    )]);
    settings.model = "elsewhere-fixture".into();
    fallback.id = 2;
    fallback.model = settings.model.clone();
    settings.other_services.push(fallback.connection);
    let started = std::time::Instant::now();
    let turn = run_request(super::super::request_turn(
        &settings,
        || crate::inference::request_body(&settings, &[]),
        |_| {},
        |_| {},
    ))
    .unwrap();
    assert_eq!(turn.text, "done");
    assert_eq!(turn.service_id, Some(settings.id));
    // The wait it asked for was kept.
    assert!(started.elapsed() >= Duration::from_millis(900));
    assert_eq!(limited.join().unwrap().len(), 2);
    assert_eq!(refusing.join().unwrap().len(), 1);
}

#[test]
fn a_reply_the_connection_cuts_off_partway_is_asked_for_again() {
    for (content_type, cut) in [
        (
            "text/event-stream",
            r#"data: {"choices":[{"delta":{"content":"he"#,
        ),
        (
            "application/json",
            r#"{"choices":[{"message":{"content":"he"#,
        ),
    ] {
        let (mut settings, server) = scripted_service(vec![
            ("200 OK", content_type, cut),
            ("200 OK", "application/json", DONE),
        ]);
        settings.model = "retry-fixture".into();
        let turn = run_request(super::super::request_turn(
            &settings,
            || crate::inference::request_body(&settings, &[]),
            |_| {},
            |_| {},
        ))
        .unwrap_or_else(|error| panic!("{content_type}: {error}"));
        assert_eq!(turn.text, "done", "{content_type}");
        assert_eq!(server.join().unwrap().len(), 2);
    }
}

#[test]
fn a_reply_that_is_coming_along_is_not_cut_off_and_every_try_has_its_own_clock() {
    let limits = super::super::watch::Limits {
        generation_idle: Duration::from_secs(1),
        total: Duration::from_secs(2),
        restart: false,
    };
    let ask = |replies: Vec<Vec<(u64, String)>>| {
        let (mut settings, server) = paced_service(replies);
        settings.model = "clock-fixture".into();
        let turn = run_request(super::super::turn::request_turn_with_limits(
            &settings,
            || crate::inference::request_body(&settings, &[]),
            |_| {},
            |_| {},
            limits,
        ));
        server.join().unwrap();
        turn.map(|turn| turn.text)
    };
    // A reply written for longer than the total limit.
    let mut long = vec![(0, SSE_HEAD.to_owned())];
    long.extend((0..25).map(|_| {
        let word = json!({"choices":[{"delta":{"content":"x"}}]});
        (100, format!("data: {word}\n\n"))
    }));
    let finish = json!({"choices":[{"delta":{},"finish_reason":"stop"}]});
    long.push((0, format!("data: {finish}\n\ndata: [DONE]\n\n")));
    assert_eq!(ask(vec![long]).unwrap(), "x".repeat(25));
    // The first try brings nothing for a second; the next takes longer than what would
    // have been left of the limit.
    let silent = vec![(0, SSE_HEAD.to_owned()), (1300, String::new())];
    let whole = vec![
        (
            0,
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                DONE.len()
            ),
        ),
        (1400, DONE.to_owned()),
    ];
    assert_eq!(ask(vec![silent, whole]).unwrap(), "done");
}

#[test]
fn retry_after_respects_dates_and_cancellation_interrupts_backoff() {
    use super::super::recovery::{Advice, delay};
    let retry_after = |headers: &reqwest::header::HeaderMap| Advice::of(headers).wait;
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert("retry-after", "120".parse().unwrap());
    assert_eq!(delay(0, retry_after(&headers)), Duration::from_secs(120));
    headers.insert(
        "retry-after",
        httpdate::fmt_http_date(std::time::SystemTime::now() + Duration::from_secs(120))
            .parse()
            .unwrap(),
    );
    assert!(retry_after(&headers).unwrap() >= Duration::from_secs(118));
    let (mut settings, server) = scripted_service(vec![(
        "503 Unavailable",
        "application/json",
        r#"{"error":{"message":"busy"}}"#,
    )]);
    settings.model = "cancel-retry".into();
    let cancel = janus::core::Cancellation::default();
    let observed = cancel.clone();
    let started = Instant::now();
    run_request(async {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {},
            result = super::super::request_turn(&settings, || crate::inference::request_body(&settings,&[]), |_| {}, |p| {
                if matches!(p, TurnProgress::Retrying { .. }) { observed.cancel(); }
            }) => panic!("unexpected completion: {:?}", result.err()),
        }
        Ok(())
    }).unwrap();
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(server.join().unwrap().len(), 1);
}

#[test]
fn a_service_says_whether_and_when_to_try_again() {
    use super::super::recovery::Advice;
    let advice = |headers: &[(&'static str, &'static str)]| {
        let mut map = reqwest::header::HeaderMap::new();
        for (name, value) in headers {
            map.insert(*name, value.parse().unwrap());
        }
        Advice::of(&map)
    };
    for (headers, again, wait) in [
        (&[("x-should-retry", "true")][..], Some(true), None),
        (&[("x-should-retry", "false")], Some(false), None),
        (&[("x-should-retry", "maybe")], None, None),
        (&[("retry-after", "2.5")], None, Some(2500)),
        // Given to the millisecond as well.
        (
            &[("retry-after-ms", "1250"), ("retry-after", "2")],
            None,
            Some(1250),
        ),
        (
            &[("retry-after-ms", "soon"), ("retry-after", "2")],
            None,
            Some(2000),
        ),
        // Nothing to wait for, or no time at all.
        (&[("retry-after", "0")], None, None),
        (&[("retry-after", "-5")], None, None),
        (&[("retry-after", "1e300")], None, None),
        (
            &[("retry-after", "Sun, 06 Nov 1994 08:49:37 GMT")],
            None,
            None,
        ),
    ] {
        let expected = Advice {
            again,
            wait: wait.map(Duration::from_millis),
        };
        assert_eq!(advice(headers), expected, "{headers:?}");
    }

    let ask = |script: Vec<(&'static str, &'static str, &'static str)>, fallback: bool| {
        let (mut settings, server) = scripted_service(script);
        settings.model = "advice-fixture".into();
        let next = fallback.then(|| {
            let (mut next, healthy) = scripted_service(vec![("200 OK", "application/json", DONE)]);
            next.id = 2;
            next.model = settings.model.clone();
            settings.other_services.push(next.connection);
            healthy
        });
        let result = run_request(super::super::request_turn(
            &settings,
            || crate::inference::request_body(&settings, &[]),
            |_| {},
            |_| {},
        ));
        if let Some(next) = next {
            assert_eq!(next.join().unwrap().len(), 1);
        }
        (result.map(|turn| turn.text), server.join().unwrap().len())
    };
    let done = ("200 OK", "application/json", DONE);
    let error = r#"{"error":{"message":"not this time"}}"#;
    // A failure that would come again, though its status is one of a passing failure:
    // another service may still answer.
    let final_failure = (
        "500 Internal Server Error",
        "application/json\r\nx-should-retry: false",
        error,
    );
    let (result, requests) = ask(vec![final_failure], false);
    assert!(result.unwrap_err().contains("not this time"));
    assert_eq!(requests, 1);
    let (result, requests) = ask(vec![final_failure], true);
    assert_eq!((result.unwrap().as_str(), requests), ("done", 1));
    for passing in [
        (
            "425 Too Early",
            "application/json\r\nx-should-retry: true",
            error,
        ),
        ("409 Conflict", "application/json", error),
        // A limit on use that lifts at once is one on the rate of requests.
        (
            "429 Too Many Requests",
            "application/json\r\nretry-after-ms: 20",
            r#"{"error":{"message":"The usage limit of 3 requests a second is reached"}}"#,
        ),
    ] {
        let (result, requests) = ask(vec![passing, done], false);
        assert_eq!(
            (result.unwrap().as_str(), requests),
            ("done", 2),
            "{passing:?}"
        );
    }
    // A wait longer than recovery goes on is said, with what to do.
    let (result, requests) = ask(
        vec![(
            "429 Too Many Requests",
            "application/json\r\nRetry-After: 5400",
            r#"{"error":{"message":"Rate limit reached for tokens per day"}}"#,
        )],
        false,
    );
    let error = result.unwrap_err();
    assert!(error.contains("tokens per day"), "{error}");
    assert!(
        error.contains("90 分钟") && error.contains("重试"),
        "{error}"
    );
    assert_eq!(requests, 1);
}

#[test]
fn waits_between_tries_differ_and_stop_growing() {
    use super::super::recovery::delay;
    let first = delay(0, None).max(delay(0, None));
    let whole = Duration::from_millis(10);
    let waits: Vec<_> = (0..50).map(|_| delay(0, None)).collect();
    assert!(
        waits
            .iter()
            .all(|wait| (whole * 3 / 4..=whole).contains(wait)),
        "{waits:?}"
    );
    assert!(waits.iter().any(|wait| *wait != first), "{waits:?}");
    for attempt in [20, 1000] {
        let wait = delay(attempt, None);
        assert!(
            (Duration::from_secs(45)..=Duration::from_secs(60)).contains(&wait),
            "{wait:?}"
        );
    }
}

#[test]
fn a_limit_on_spending_or_use_is_said_at_once_with_what_to_do() {
    for (status, body, returns) in [
        (
            "429 Too Many Requests",
            r#"{"type":"error","error":{"type":"rate_limit_error","message":"You have crossed your monthly threshold. You will regain access on 2026-09-01 at 00:00 UTC.","details":{"error_code":"enforced_spend_limit_reached"}}}"#,
            "2026-09-01",
        ),
        (
            "400 Bad Request",
            r#"{"type":"error","error":{"type":"invalid_request_error","message":"You have reached your specified API usage limits. You will regain access on 2026-10-01 at 00:00 UTC."}}"#,
            "2026-10-01",
        ),
        (
            "429 Too Many Requests",
            r#"{"error":{"code":"1308","message":"已达到 5 小时的使用上限。您的限额将在 2026-08-01 12:00:00 重置。"}}"#,
            "2026-08-01",
        ),
        (
            "429 Too Many Requests",
            r#"{"error":{"type":"rate_limit_error","message":"usage limit exceeded, 5-hour window (2056)"}}"#,
            "5-hour",
        ),
    ] {
        let (mut settings, limited) = scripted_service(vec![(status, "application/json", body)]);
        settings.model = "spent-fixture".into();
        let ask = |settings: &Settings| {
            run_request(super::super::request_turn(
                settings,
                || crate::inference::request_body(settings, &[]),
                |_| {},
                |_| {},
            ))
        };
        let error = ask(&settings).err().unwrap();
        assert_eq!(limited.join().unwrap().len(), 1, "{error}");
        assert!(error.contains(returns), "{error}");
        assert!(
            error.contains("限额") && error.contains("控制台"),
            "{error}"
        );
        assert!(!error.contains("请求参数"), "{error}");
        // Another service that serves the model is asked instead.
        let (mut settings, limited) = scripted_service(vec![(status, "application/json", body)]);
        let (mut fallback, healthy) = scripted_service(vec![("200 OK", "application/json", DONE)]);
        settings.model = "spent-fixture".into();
        fallback.id = 2;
        fallback.model = settings.model.clone();
        settings.other_services.push(fallback.connection);
        assert_eq!(ask(&settings).unwrap().text, "done", "{body}");
        assert_eq!(limited.join().unwrap().len(), 1);
        assert_eq!(healthy.join().unwrap().len(), 1);
    }
}

#[test]
fn a_tool_round_cut_off_mid_response_is_requested_again_without_running_its_preview() {
    // The first attempt streams part of a tool call and then the connection ends.
    let cut = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"type\":\"function\",\"function\":{\"name\":\"write_file\",\"arguments\":\"{\\\"path\\\"\"}}]}}]}\n\n";
    let write = super::agent_tools::tool_turn(
        false,
        &[("write_file", json!({"path":"once.txt","content":"one"}))],
    );
    let done = super::agent_tools::text_turn(false, "written");
    let (mut settings, server) = scripted_service(vec![
        ("200 OK", "text/event-stream", cut),
        ("200 OK", "application/json", &write),
        ("200 OK", "application/json", &done),
    ]);
    settings.model = "restart-fixture".into();
    let root = crate::workspace::fixture();
    let mut answer = String::new();
    let mut steps = Vec::new();
    run_request(crate::agent::run(
        &settings,
        &[Message {
            replay: None,
            attachments: vec![],
            role: Role::User,
            content: "Write once".into(),
            reasoning_content: None,
        }],
        &crate::workspace::Workspace::open(&root).unwrap(),
        |text| answer.push_str(&text),
        |step| step.record(&mut steps),
    ))
    .unwrap();
    assert_eq!(answer, "written");
    assert_eq!(fs::read_to_string(root.join("once.txt")).unwrap(), "one");
    assert_eq!(server.join().unwrap().len(), 3);
    use crate::domain::execution::{StepKind, StepStatus};
    // Snapshots are recorded in order; the last one for an id is its final state.
    let latest = |id: &str| steps.iter().rev().find(|s| s.id == id).unwrap();
    assert_eq!(latest("model:1").status, StepStatus::Failed);
    let preview = latest("tool:1:0");
    assert_eq!(preview.status, StepStatus::Failed);
    assert!(!preview.result_confirmed);
    let mut ran: Vec<_> = steps
        .iter()
        .filter(|s| s.kind == StepKind::Tool && s.result_confirmed)
        .map(|s| s.id.as_str())
        .collect();
    ran.dedup();
    assert_eq!(ran, ["tool:1:retry:0"]);
    assert_eq!(latest("model:1:retry").status, StepStatus::Completed);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_workspace_reply_streams_each_round_and_a_restart_takes_back_what_it_showed() {
    // The first attempt streams half a sentence and the connection ends; the round is
    // asked again, says its plan with a call, and the next round answers.
    let cut = "data: {\"choices\":[{\"delta\":{\"content\":\"half a pl\"}}]}\n\n";
    let plan = json!({"choices":[{"message":{"content":"the plan",
        "tool_calls":[{"id":"c1","type":"function","function":{"name":"write_file",
            "arguments":"{\"path\":\"once.txt\",\"content\":\"one\"}"}}]},
        "finish_reason":"tool_calls"}]})
    .to_string();
    let done = super::agent_tools::text_turn(false, "written");
    let (mut settings, server) = scripted_service(vec![
        ("200 OK", "text/event-stream", cut),
        ("200 OK", "application/json", &plan),
        ("200 OK", "application/json", &done),
    ]);
    settings.model = "stream-fixture".into();
    let root = crate::workspace::fixture();
    let mut answer = String::new();
    run_request(crate::agent::run(
        &settings,
        &[Message {
            replay: None,
            attachments: vec![],
            role: Role::User,
            content: "Write once".into(),
            reasoning_content: None,
        }],
        &crate::workspace::Workspace::open(&root).unwrap(),
        |text| answer.push_str(&text),
        |_| {},
    ))
    .unwrap();
    // What each round said is part of the reply, a paragraph apiece, and the abandoned
    // attempt left nothing behind.
    assert_eq!(answer, "the plan\n\nwritten");
    assert_eq!(server.join().unwrap().len(), 3);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_single_service_keeps_trying_through_a_longer_outage_then_gives_up() {
    let busy = (
        "503 Unavailable",
        "application/json",
        r#"{"error":{"message":"busy"}}"#,
    );
    let attempts = super::super::recovery::ATTEMPTS;
    let mut script = vec![busy; attempts - 1];
    script.push(("200 OK", "application/json", DONE));
    let (mut settings, server) = scripted_service(script);
    settings.model = "outage-fixture".into();
    let mut delays = Vec::new();
    let turn = run_request(super::super::request_turn(
        &settings,
        || crate::inference::request_body(&settings, &[]),
        |_| {},
        |p| {
            if let TurnProgress::Retrying { delay, .. } = p {
                delays.push(delay);
            }
        },
    ))
    .unwrap();
    assert_eq!(turn.text, "done");
    assert_eq!(server.join().unwrap().len(), attempts);
    // Each wait is about twice as long.
    assert!(
        delays.windows(2).all(|pair| pair[1] > pair[0]),
        "{delays:?}"
    );

    let (mut settings, server) = scripted_service(vec![busy; attempts]);
    settings.model = "outage-fixture".into();
    let result = run_request(super::super::request_turn(
        &settings,
        || crate::inference::request_body(&settings, &[]),
        |_| {},
        |_| {},
    ));
    assert!(result.is_err());
    assert_eq!(server.join().unwrap().len(), attempts);
}

#[test]
fn a_reply_is_capped_by_what_it_holds_not_by_the_events_around_it() {
    let frame = |text: &str| {
        format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"{text}\"}}}}]}}\n\n")
    };
    let finish =
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";

    // Many small deltas: over 4 MiB on the wire, well under it in text.
    let small = frame(&"x".repeat(20));
    let chatty = small.repeat(90_000) + finish;
    assert!(chatty.len() > 4 << 20);
    let (mut settings, server) = scripted_service(vec![("200 OK", "text/event-stream", &chatty)]);
    settings.model = "cap-fixture".into();
    let turn = run_request(super::super::request_turn(
        &settings,
        || crate::inference::request_body(&settings, &[]),
        |_| {},
        |_| {},
    ))
    .unwrap();
    assert_eq!(turn.text.len(), 20 * 90_000);
    server.join().unwrap();

    // A reply that itself holds more than 4 MiB is stopped.
    let large = frame(&"y".repeat(64 << 10));
    let oversized = large.repeat(70) + finish;
    let (mut settings, server) =
        scripted_service(vec![("200 OK", "text/event-stream", &oversized)]);
    settings.model = "cap-fixture".into();
    let error = run_request(super::super::request_turn(
        &settings,
        || crate::inference::request_body(&settings, &[]),
        |_| {},
        |_| {},
    ))
    .err()
    .unwrap();
    assert!(error.contains("4 MiB"), "{error}");
    let _ = server.join();
}

#[derive(Debug)]
struct Cause(&'static str, Option<std::io::Error>);

impl std::fmt::Display for Cause {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.0)
    }
}

impl std::error::Error for Cause {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.1.as_ref().map(|io| io as _)
    }
}

#[test]
fn unreachable_services_are_told_apart_and_rejected_certificates_are_not_retried() {
    use super::super::transport::Unreachable;
    let of = |cause: Cause| Unreachable::from_causes(Some(&cause));
    let io = |kind, text: &str| Some(std::io::Error::new(kind, text.to_owned()));
    assert_eq!(
        of(Cause(
            "dns error",
            io(
                std::io::ErrorKind::Other,
                "failed to lookup address information"
            )
        )),
        Unreachable::UnknownHost
    );
    assert_eq!(
        of(Cause(
            "client error (Connect)",
            io(
                std::io::ErrorKind::InvalidData,
                "invalid peer certificate: UnknownIssuer"
            )
        )),
        Unreachable::Certificate("invalid peer certificate: UnknownIssuer".into())
    );
    assert!(!Unreachable::Certificate(String::new()).retryable());
    assert_eq!(
        of(Cause(
            "client error (Connect)",
            io(std::io::ErrorKind::ConnectionReset, "reset")
        )),
        Unreachable::Interrupted
    );
    assert_eq!(
        of(Cause("tunnel failed", None)),
        Unreachable::Other(Some("tunnel failed".into()))
    );

    // A real refusal: nothing listens on a port that was just freed.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let error = run_request(async {
        Ok::<_, String>(
            client
                .get(format!("http://127.0.0.1:{port}/v1/models"))
                .send()
                .await
                .unwrap_err(),
        )
    })
    .unwrap();
    assert_eq!(Unreachable::of(&error), Unreachable::Refused);
    let message = super::super::transport::connection_error(error);
    assert!(message.contains("127.0.0.1"), "{message}");
    assert!(message.contains("拒绝"), "{message}");
}

#[test]
fn an_empty_answer_is_asked_for_once_more_and_used_up_quota_not_at_all() {
    let empty = r#"{"choices":[{"message":{"content":""},"finish_reason":"stop"}]}"#;
    let ask = |script: Vec<(&'static str, &'static str, &'static str)>| {
        let (mut settings, server) = scripted_service(script);
        settings.model = "retry-fixture".into();
        let result = run_request(super::super::request_turn(
            &settings,
            || crate::inference::request_body(&settings, &[]),
            |_| {},
            |_| {},
        ));
        (result, server.join().unwrap().len())
    };
    // Asked again once: the second answer is used.
    let (result, requests) = ask(vec![
        ("200 OK", "application/json", empty),
        ("200 OK", "application/json", DONE),
    ]);
    assert_eq!(result.unwrap().text, "done");
    assert_eq!(requests, 2);
    // Empty again: no third try.
    let (result, requests) = ask(vec![
        ("200 OK", "application/json", empty),
        ("200 OK", "application/json", empty),
    ]);
    assert!(result.is_err());
    assert_eq!(requests, 2);
    // A failure before it does not use up the second ask.
    let (result, requests) = ask(vec![
        (
            "503 Service Unavailable",
            "application/json",
            r#"{"error":{"message":"busy"}}"#,
        ),
        ("200 OK", "application/json", empty),
        ("200 OK", "application/json", DONE),
    ]);
    assert_eq!(result.unwrap().text, "done");
    assert_eq!(requests, 3);
    // A streamed reply that was only thinking, whose opening tag the model's template
    // wrote, taken out of its text once it closed, or only blank lines, is no reply: a
    // workspace round asks again, taking back what it showed. A chat that keeps what it
    // showed keeps the turn, whose reply is blank: asked again, it would show twice.
    for streamed in [
        "data: {\"choices\":[{\"delta\":{\"content\":\"pondering\\n</think>\\n\\n\"}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"\\n\\n\"}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
    ] {
        let (mut settings, server) = scripted_service(vec![
            ("200 OK", "text/event-stream", streamed),
            ("200 OK", "application/json", DONE),
        ]);
        settings.model = "retry-fixture".into();
        let turn = run_request(super::super::request_round(
            &settings,
            || crate::inference::request_body(&settings, &[]),
            |_| {},
            |_| {},
        ))
        .unwrap();
        assert_eq!(turn.text, "done", "{streamed}");
        assert_eq!(server.join().unwrap().len(), 2);
        let (result, requests) = ask(vec![("200 OK", "text/event-stream", streamed)]);
        assert_eq!(result.unwrap().text.trim(), "", "{streamed}");
        assert_eq!(requests, 1);
    }
    // A reply with nothing in it at all is said to be empty, not cut off.
    let (result, requests) = ask(vec![
        ("200 OK", "application/json", ""),
        ("200 OK", "application/json", " "),
    ]);
    let error = result.err().unwrap();
    assert!(
        error.contains("空的回复") && !error.contains("没有传完"),
        "{error}"
    );
    assert_eq!(requests, 2);
    // Out of credit: said at once.
    let (result, requests) = ask(vec![(
        "429 Too Many Requests",
        "application/json",
        r#"{"error":{"message":"You exceeded your current quota.","type":"insufficient_quota","code":"insufficient_quota"}}"#,
    )]);
    assert!(result.err().unwrap().contains("quota"));
    assert_eq!(requests, 1);
    // DeepSeek's "server busy" finish is tried again (here before it showed anything:
    // text already shown is taken back only where the caller allows restarts).
    // So are the finishes that say the service failed partway: Zhipu's, vLLM's and
    // SGLang's, and OpenRouter's.
    for reason in [
        "insufficient_system_resource",
        "network_error",
        "abort",
        "error",
    ] {
        let failed =
            format!(r#"{{"choices":[{{"message":{{"content":""}},"finish_reason":"{reason}"}}]}}"#);
        let (result, requests) = ask(vec![
            ("200 OK", "application/json", failed.leak()),
            ("200 OK", "application/json", DONE),
        ]);
        assert_eq!(result.unwrap().text, "done", "{reason}");
        assert_eq!(requests, 2);
    }
    // Tool arguments that are not JSON are asked for once more.
    let (result, requests) = ask(vec![
        (
            "200 OK",
            "application/json",
            r#"{"choices":[{"message":{"content":"","tool_calls":[{"id":"c1","type":"function","function":{"name":"read_file","arguments":"{\"path\": "}}]},"finish_reason":"tool_calls"}]}"#,
        ),
        ("200 OK", "application/json", DONE),
    ]);
    assert_eq!(result.unwrap().text, "done");
    assert_eq!(requests, 2);
    // Garbled again: the turn is used, its call marked, so the request goes on and the
    // model is told what went wrong.
    let garbled = r#"{"choices":[{"message":{"content":"","tool_calls":[{"id":"c1","type":"function","function":{"name":"write_file","arguments":"{\"path\": \"a.py\", \"content\": \"print(\"hi\")\"}"}}]},"finish_reason":"tool_calls"}]}"#;
    let (result, requests) = ask(vec![
        ("200 OK", "application/json", garbled),
        ("200 OK", "application/json", garbled),
    ]);
    let turn = result.unwrap();
    assert_eq!(requests, 2);
    let arguments: serde_json::Value = serde_json::from_str(&turn.calls[0].arguments).unwrap();
    assert!(
        arguments["janus_unreadable_arguments"]
            .as_str()
            .unwrap()
            .contains("print("),
        "{arguments}"
    );
    // Garbled on the last try there is, or before a try that fails outright: the marked
    // turn is still used.
    let busy = (
        "503 Service Unavailable",
        "application/json",
        r#"{"error":{"message":"busy"}}"#,
    );
    let mut script = vec![busy; super::super::recovery::ATTEMPTS - 1];
    script.push(("200 OK", "application/json", garbled));
    let (result, requests) = ask(script);
    assert!(result.is_ok_and(|turn| turn.calls.len() == 1));
    assert_eq!(requests, super::super::recovery::ATTEMPTS);
    let (result, requests) = ask(vec![
        ("200 OK", "application/json", garbled),
        (
            "400 Bad Request",
            "application/json",
            r#"{"error":{"message":"bad field"}}"#,
        ),
    ]);
    assert!(result.is_ok_and(|turn| turn.calls.len() == 1));
    assert_eq!(requests, 2);
}

#[test]
fn an_error_names_the_request_for_the_service_s_support() {
    let refused = r#"{"error":{"message":"bad field"}}"#;
    for (status, kind, body, id) in [
        (
            "400 Bad Request",
            "application/json\r\nx-request-id: req-header",
            refused,
            "req-header",
        ),
        (
            "400 Bad Request",
            "application/json",
            r#"{"error":{"message":"bad field"},"request_id":"req_body"}"#,
            "req_body",
        ),
        (
            "400 Bad Request",
            "application/json\r\nx-request-id: req-said",
            r#"{"error":{"message":"bad field, see req-said"}}"#,
            "req-said",
        ),
        (
            "200 OK",
            "application/json\r\nrequest-id: req_whole",
            refused,
            "req_whole",
        ),
        (
            "200 OK",
            "text/event-stream\r\nrequest-id: req_stream",
            "data: {\"error\":{\"message\":\"bad field\"}}\n\n",
            "req_stream",
        ),
    ] {
        let (mut settings, server) = scripted_service(vec![(status, kind, body)]);
        settings.model = "numbered-fixture".into();
        let error = run_request(crate::inference::request_round(
            &settings,
            || serde_json::json!({"messages":[],"stream":true}),
            |_| {},
            |_| {},
        ))
        .err()
        .unwrap();
        assert!(error.contains("bad field"), "{error}");
        assert_eq!(error.matches(id).count(), 1, "{error}");
        server.join().unwrap();
    }

    // One that comes again is told once, though each request has a number of its own.
    let tries: Vec<_> = (0..super::super::recovery::ATTEMPTS)
        .map(|n| {
            (
                format!("application/json\r\nx-request-id: req-{n}"),
                format!(r#"{{"error":{{"message":"it failed, see req-{n}"}}}}"#),
            )
        })
        .collect();
    let (mut settings, server) = scripted_service(
        tries
            .iter()
            .map(|(kind, body)| ("500 Internal Server Error", kind.as_str(), body.as_str()))
            .collect(),
    );
    settings.model = "numbered-fixture".into();
    let error = run_request(crate::inference::request_round(
        &settings,
        || serde_json::json!({"messages":[],"stream":true}),
        |_| {},
        |_| {},
    ))
    .err()
    .unwrap();
    assert_eq!(error.matches("it failed").count(), 1, "{error}");
    server.join().unwrap();
}
