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
