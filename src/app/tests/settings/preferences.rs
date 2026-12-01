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
