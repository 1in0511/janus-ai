use super::agent_tools::{text_turn, tool_turn};
use super::*;

#[test]
fn every_call_in_one_turn_runs_before_another_request() {
    let root = tempfile::tempdir().unwrap();
    let calls: Vec<(&str, Value)> = (0..8)
        .map(|id| ("create_directory", json!({"path":format!("dir-{id}")})))
        .collect();
    let batch = tool_turn(false, &calls);
    let done = text_turn(false, "created");
    let (mut settings, server) = scripted_service(vec![
        ("200 OK", "application/json", &batch),
        ("200 OK", "application/json", &done),
    ]);
    settings.model = "batch-fixture".into();
    let mut answer = String::new();
    run_request(crate::agent::run(
        &settings,
        &[Message::text(Role::User, "Create directories")],
        &crate::workspace::Workspace::open(root.path()).unwrap(),
        |s| answer.push_str(&s),
        |_| {},
    ))
    .unwrap();
    assert_eq!(answer, "created");
    for id in 0..8 {
        assert!(root.path().join(format!("dir-{id}")).is_dir());
    }
    let requests = server.join().unwrap();
    // All eight ran inside the first turn; the second request carries every result.
    assert_eq!(requests.len(), 2);
    for id in 0..8 {
        assert!(requests[1].contains(&format!("dir-{id}")), "dir-{id}");
    }
}
