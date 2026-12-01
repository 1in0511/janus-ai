use super::*;
use serde_json::json;
#[test]
fn binary_attachments_are_not_estimated_as_base64_text_tokens() {
    let encoded = "A".repeat(1_000_000);
    for value in [
        json!({"messages":[{"content":[{"type":"image_url","image_url":{"url":format!("data:image/png;base64,{encoded}")}}]}]}),
        json!({"contents":[{"parts":[{"inlineData":{"mimeType":"image/png","data":encoded}}]}]}),
        json!({"messages":[{"images":[encoded]}]}),
    ] {
        let size = budget::request_size(&value);
        assert!(size.tokens < 5000, "{}", size.tokens);
        assert!(size.bytes > 1_000_000);
    }
}

#[test]
fn the_workspace_frame_carries_no_redundant_framing_and_no_empty_headings() {
    use crate::domain::{Message, Role, Settings};
    let root = tempfile::tempdir().unwrap();
    let workspace = crate::workspace::Workspace::open(root.path()).unwrap();
    let settings = Settings::default();
    let goal = [Message::text(Role::User, "count the lines of a.txt")];

    let framed = prepare::messages(&settings, &goal, Some(&workspace), None).unwrap();
    let system = framed
        .iter()
        .find(|m| m.role == Role::System)
        .expect("a workspace frame always carries a system message");

    // Tool availability travels in the request's own tool list, so restating it (or
    // the sandbox rules) in the system frame only adds tokens to every round.
    for redundant in [
        "Only tools explicitly supplied",
        "historical tool calls",
        "Only report work supported by execution evidence",
        "Ask the user for required input",
        "OS filesystem sandbox",
        "private temporary home",
        "Never claim a command",
    ] {
        assert!(
            !system.content.contains(redundant),
            "redundant framing is back in the workspace frame: {redundant:?}"
        );
    }
    // Still required: the sandbox genuinely sees a different path than tool arguments.
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    assert!(system.content.contains("/workspace"));
    assert!(system.content.contains("Answer in the user's language"));
    assert!(system.content.contains("relative to this workspace"));
    // Nothing sits under either heading here, so neither should be spent.
    assert!(
        !system.content.contains("User preferences:"),
        "{}",
        system.content
    );
    assert!(
        !system.content.contains("Project instructions:"),
        "{}",
        system.content
    );

    // When there is something to say, the heading comes back with it.
    let configured = Settings {
        instructions: "always answer in Japanese".into(),
        ..Default::default()
    };
    let framed = prepare::messages(&configured, &goal, Some(&workspace), None).unwrap();
    let system = framed.iter().find(|m| m.role == Role::System).unwrap();
    assert!(
        system
            .content
            .contains("User preferences:\nalways answer in Japanese")
    );
    assert!(!system.content.contains("Project instructions:"));

    std::fs::write(root.path().join("AGENTS.md"), "run the formatter first").unwrap();
    let framed = prepare::messages(&settings, &goal, Some(&workspace), None).unwrap();
    let system = framed.iter().find(|m| m.role == Role::System).unwrap();
    assert!(system.content.contains("Project instructions:"));
    assert!(system.content.contains("run the formatter first"));
    assert!(!system.content.contains("User preferences:"));
}
