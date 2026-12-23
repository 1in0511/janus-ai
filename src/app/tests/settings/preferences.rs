use super::super::*;

#[test]
fn general_settings_preserve_model_discovery_and_survive_restart() {
    let mut app = app();
    let directory = attach_store(&mut app);
    app.state.settings.known_models = vec!["original-model".into()];
    app.open_settings();
    app.settings_draft.preferences.font_size = 19.;
    app.settings_draft.preferences.send_shortcut =
        crate::domain::settings::SendShortcut::CommandEnter;
    app.settings_draft.instructions = "用中文回答。".into();
    app.settings_edited();
    app.save_settings();
    assert_eq!(app.state.settings.model, "original-model");
    assert_eq!(app.state.settings.known_models, ["original-model"]);
    assert!(!app.models_loading);
    assert!(app.background_requests.is_empty());
    let settings = app.store.as_ref().unwrap().load().unwrap().settings;
    assert_eq!(settings.preferences.font_size, 19.);
    assert_eq!(
        settings.preferences.send_shortcut,
        crate::domain::settings::SendShortcut::CommandEnter
    );
    assert_eq!(settings.instructions, "用中文回答。");
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn project_instructions_autosave_to_the_workspace_and_failed_edits_remain_available() {
    let mut app = app();
    let root = crate::workspace::fixture();
    app.state.chats[0].set_workspace(Some(root.clone()));
    app.open_settings();
    app.settings_workspace.as_mut().unwrap().text = "Use cargo test.".into();
    app.settings_edited();
    app.save_settings();
    assert_eq!(
        std::fs::read_to_string(root.join(".janus/instructions.md")).unwrap(),
        "Use cargo test."
    );
    std::fs::remove_file(root.join(".janus/instructions.md")).unwrap();
    std::fs::create_dir(root.join(".janus/instructions.md")).unwrap();
    app.settings_workspace.as_mut().unwrap().text = "Unwritten draft".into();
    app.settings_edited();
    app.save_settings();
    assert!(app.toast.as_ref().unwrap().error);
    app.close_preferences();
    app.open_settings();
    assert_eq!(
        app.settings_workspace.as_ref().unwrap().text,
        "Unwritten draft"
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn settings_list_the_skills_of_the_chat_and_what_keeps_some_from_being_used() {
    let mut app = app();
    let root = crate::workspace::fixture();
    let long = "Writes the notes of a release from its commits, in the project's own words, \
                and asks about whatever they leave open before anything is published.";
    for (name, text) in [
        (
            "notes",
            format!("---\nname: notes\ndescription: {long}\n---\nSteps"),
        ),
        ("broken", "no metadata".into()),
    ] {
        let folder = root.join(".janus/skills").join(name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("SKILL.md"), text).unwrap();
    }
    // Rules further in are known once a request has come upon them.
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(root.join("src/AGENTS.md"), "Be brief.\n".repeat(3_000)).unwrap();
    let workspace = crate::workspace::Workspace::open(&root).unwrap();
    let session = crate::agent::SessionTools::new(workspace);
    let listed = crate::agent::run_request(async {
        let call = session.execute("list_directory", r#"{"path":"src"}"#, None, |_| {});
        Ok(call.await.output)
    });
    assert!(listed.unwrap().contains("folder_rules"));
    app.tool_sessions.insert(1, session);
    app.state.chats[0].set_workspace(Some(root.clone()));

    let context = egui::Context::default();
    theme::apply(&context);
    let frame = |app: &mut JanusApp| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(660., 1400.),
            )),
            ..Default::default()
        };
        let output = context.run(input, |context| app.settings_page(context));
        let mut shown = String::new();
        for shape in &output.shapes {
            if let egui::Shape::Text(text) = &shape.shape {
                let right = text.pos.x + text.galley.size().x;
                assert!(right <= 660.5, "overflow: {}", text.galley.job.text);
                shown.push_str(&text.galley.job.text);
                shown.push('\n');
            }
        }
        shown
    };
    app.open_settings();
    frame(&mut app);
    assert!(app.settings_skills.is_none(), "read before they are shown");
    crate::ui::pages::settings::show_workspace_tab(&context);
    let deadline = Instant::now() + Duration::from_secs(20);
    let shown = loop {
        let shown = frame(&mut app);
        if !shown.contains("正在读取…") {
            break shown;
        }
        assert!(Instant::now() < deadline, "{shown}");
        std::thread::sleep(Duration::from_millis(10));
    };
    let rules = janus::paths::plain(&root).join("src").join("AGENTS.md");
    for expected in [
        "notes",
        long,
        "可用 1 个",
        "broken",
        "frontmatter",
        &rules.display().to_string(),
    ] {
        assert!(shown.contains(expected), "{expected}: {shown}");
    }
    app.tool_sessions.remove(&1).unwrap().shutdown();
    std::fs::remove_dir_all(root).unwrap();
}
