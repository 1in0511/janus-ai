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
            if let crate::domain::execution::StepUpdate::Snapshot(step) = step {
                if step.result_confirmed {
                    completions += 1;
                }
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
fn retry_after_respects_dates_and_cancellation_interrupts_backoff() {
    use super::super::recovery::{delay, retry_after};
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
