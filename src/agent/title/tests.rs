use super::title;
use crate::{agent::run_request, inference::tests::support::scripted_service};

#[test]
fn the_title_comes_from_the_model_without_its_decoration() {
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"**Title:** \\u201cFix the login bug.\\u201d\\n\\nHere is why.\"},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (mut settings, server) = scripted_service(vec![("200 OK", "text/event-stream", body)]);
    settings.model = "title-fixture".into();
    let result = run_request(title(
        &settings,
        "Login fails after reset",
        "The token expired.",
    ));
    assert_eq!(result.unwrap(), "Fix the login bug");
    let request = server.join().unwrap().remove(0);
    let body: serde_json::Value =
        serde_json::from_str(&request[request.find("\r\n\r\n").unwrap() + 4..]).unwrap();
    assert_eq!(body["model"], "title-fixture");
    let messages = body["messages"].to_string();
    assert!(messages.contains("Name this conversation"), "{messages}");
    assert!(messages.contains("Login fails after reset"), "{messages}");
    assert!(messages.contains("The token expired."), "{messages}");
}

#[test]
fn a_failed_or_empty_answer_gives_no_title() {
    let empty = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"\\u201c \\u201d\"},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (mut settings, server) = scripted_service(vec![
        ("200 OK", "text/event-stream", empty),
        (
            "400 Bad Request",
            "application/json",
            r#"{"error":{"message":"no"}}"#,
        ),
    ]);
    settings.model = "title-fixture".into();
    assert!(run_request(title(&settings, "question", "answer")).is_err());
    assert!(run_request(title(&settings, "question", "answer")).is_err());
    assert_eq!(server.join().unwrap().len(), 2);
}

#[test]
fn a_failed_title_is_not_tried_again_and_leaves_the_service_healthy() {
    let titled = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"Rotating logs\"},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (mut settings, server) = scripted_service(vec![
        (
            "503 Service Unavailable",
            "application/json",
            r#"{"error":{"message":"busy"}}"#,
        ),
        ("200 OK", "text/event-stream", titled),
    ]);
    settings.model = "title-fixture".into();
    // A retry would have reached the second answer and returned a title.
    assert!(run_request(title(&settings, "question", "answer")).is_err());
    assert!(crate::inference::service_healthy(&settings));
    assert_eq!(
        run_request(title(&settings, "question", "answer")).unwrap(),
        "Rotating logs"
    );
    assert_eq!(server.join().unwrap().len(), 2);
}

#[test]
fn a_title_turns_thinking_off_when_it_can_and_otherwise_thinks_least_without_a_short_limit() {
    use crate::domain::settings::{ReasoningEffort as Effort, ReasoningKind, ReasoningProfile};
    let titled = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"Rotating logs\"},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (mut settings, server) = scripted_service(vec![
        ("200 OK", "text/event-stream", titled),
        ("200 OK", "text/event-stream", titled),
    ]);
    settings.model = "title-fixture".into();
    settings
        .reasoning
        .insert("title-fixture".into(), Effort::High);
    let profile = |levels: &[Effort]| ReasoningProfile {
        kind: ReasoningKind::OpenRouter,
        levels: levels.to_vec(),
        budget: None,
        controls: Default::default(),
        default: None,
    };
    settings.reasoning_profiles.insert(
        "title-fixture".into(),
        profile(&[Effort::Off, Effort::Low, Effort::High]),
    );
    run_request(title(&settings, "question", "answer")).unwrap();
    settings.reasoning_profiles.insert(
        "title-fixture".into(),
        profile(&[Effort::Medium, Effort::Low, Effort::High]),
    );
    run_request(title(&settings, "question", "answer")).unwrap();
    let bodies: Vec<serde_json::Value> = server
        .join()
        .unwrap()
        .iter()
        .map(|request| {
            serde_json::from_str(&request[request.find("\r\n\r\n").unwrap() + 4..]).unwrap()
        })
        .collect();
    assert_eq!(bodies[0]["reasoning"]["effort"], "none");
    assert_eq!(bodies[0]["max_tokens"], 256);
    assert_eq!(bodies[1]["reasoning"]["effort"], "low");
    assert!(bodies[1].get("max_tokens").is_none(), "{}", bodies[1]);
}

#[test]
fn search_queries_come_without_thinking_labels_or_quotes() {
    use super::tidy_query;
    for (answer, query) in [
        ("egui Wayland support", Some("egui Wayland support")),
        (
            "<think>The user means egui.</think>\n\n**Query:** “egui  Wayland”\nBecause…",
            Some("egui Wayland"),
        ),
        (
            "搜索词：  《三体》 电视剧 播出时间",
            Some("《三体》 电视剧 播出时间"),
        ),
        ("`rust 1.90 release date`", Some("rust 1.90 release date")),
        ("  \n\"\"\n", None),
    ] {
        assert_eq!(tidy_query(answer).as_deref(), query, "{answer}");
    }
    assert_eq!(tidy_query(&"word ".repeat(60)), None);
}
