use super::super::*;
use crate::app::settings::SETTINGS_SAVE_DELAY;

#[test]
fn settings_autosave_is_debounced_and_persists_without_leaving_the_page() {
    let mut app = app();
    let directory = attach_store(&mut app);
    let context = egui::Context::default();
    app.open_settings();
    app.settings_draft.base_url = " https://new.example.com/v1/ ".into();
    app.settings_draft.api_key = "saved-fixture-key".into();
    app.settings_edited();
    app.autosave_settings(&context);
    assert_eq!(app.state.settings.base_url, "https://api.example.com/v1");
    assert!(!app.store.as_ref().unwrap().path.exists());
    assert!(app.toast.is_none());
    assert!(app.background_requests.is_empty());

    app.settings_changed_at = Some(Instant::now() - SETTINGS_SAVE_DELAY);
    app.autosave_settings(&context);
    assert!(app.page == Page::Settings);
    assert!(app.state.settings.model.is_empty());
    assert!(app.state.settings.known_models.is_empty());
    assert_eq!(app.state.settings.api_key, "saved-fixture-key");
    assert_eq!(app.state.settings.base_url, "https://new.example.com/v1");
    let saved = app.store.as_ref().unwrap().load().unwrap();
    assert_eq!(saved.settings.base_url, "https://new.example.com/v1");
    assert_eq!(saved.settings.api_key, "saved-fixture-key");
    assert!(app.models_loading);
    assert!(matches!(
        app.background_requests.as_slice(),
        [BackgroundRequest::Models { .. }]
    ));
    assert_eq!(app.settings_draft.api_key, "saved-fixture-key");
    assert!(!app.dirty);
    assert!(!app.toast.as_ref().unwrap().error);
    assert_eq!(app.toast.as_ref().unwrap().message, "设置已自动保存");
    assert_eq!(app.state.chats[0].draft, "保留的对话草稿");
    (app.emit)(Event::Models {
        service: app.state.settings.id,
        generation: app.models_generation,
        result: Ok(vec!["available-model".into()]),
    });
    app.events();
    assert_eq!(app.state.settings.model, "available-model");
    assert!(!app.models_loading);
    app.settings_draft.api_key.clear();
    app.settings_edited();
    app.save_settings();
    let restarted = app.store.as_ref().unwrap().load().unwrap();
    assert!(restarted.settings.api_key.is_empty());
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn local_save_failures_do_not_claim_success_or_discard_the_pending_key() {
    let mut app = app();
    let directory = attach_store(&mut app);
    app.dirty = true;
    app.save_state().unwrap();
    let connection = rusqlite::Connection::open(&app.store.as_ref().unwrap().path).unwrap();
    connection.execute_batch("CREATE TRIGGER reject_settings BEFORE UPDATE ON app BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;").unwrap();
    app.open_settings();
    app.settings_draft.api_key = "pending-fixture-key".into();
    app.settings_edited();
    app.save_settings();
    assert!(app.toast.as_ref().unwrap().error);
    assert!(
        app.toast
            .as_ref()
            .unwrap()
            .message
            .starts_with("保存失败：")
    );
    assert!(app.dirty);
    assert_eq!(app.state.settings.api_key, "pending-fixture-key");
    assert!(
        app.store
            .as_ref()
            .unwrap()
            .load()
            .unwrap()
            .settings
            .api_key
            .is_empty()
    );
    connection
        .execute_batch("DROP TRIGGER reject_settings")
        .unwrap();
    drop(connection);
    app.save_state().unwrap();
    assert!(!app.dirty);
    let restarted = app.store.as_ref().unwrap().load().unwrap();
    assert_eq!(restarted.settings.api_key, "pending-fixture-key");
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn leaving_settings_flushes_edits_and_clearing_the_address_rejects_old_models() {
    let mut app = app();
    let directory = attach_store(&mut app);
    app.refresh_models();
    let old_generation = app.models_generation;
    app.open_settings();
    app.settings_draft.base_url.clear();
    app.settings_edited();
    app.close_preferences();
    assert!(app.page != Page::Settings);
    assert!(app.settings_changed_at.is_none());
    assert!(app.state.settings.base_url.is_empty());
    assert!(
        app.store
            .as_ref()
            .unwrap()
            .load()
            .unwrap()
            .settings
            .base_url
            .is_empty()
    );
    assert!(!app.models_loading);
    assert!(app.background_requests.is_empty());
    (app.emit)(Event::Models {
        service: app.state.settings.id,
        generation: old_generation,
        result: Ok(vec!["previous-service-model".into()]),
    });
    app.events();
    assert!(app.state.settings.known_models.is_empty());
    assert!(app.state.settings.model.is_empty());
    app.open_settings();
    assert!(app.settings_draft.base_url.is_empty());
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn autosave_failure_uses_an_error_toast_without_claiming_success() {
    let mut app = app();
    let directory = attach_store(&mut app);
    // A file in place of the settings directory forces a real filesystem error.
    std::fs::write(&directory, "fixture").unwrap();
    app.open_settings();
    app.settings_draft.base_url = "https://new.example.com/v1".into();
    app.settings_edited();
    app.save_settings();
    let toast = app.toast.as_ref().unwrap();
    assert!(toast.error);
    assert!(toast.message.starts_with("保存失败："));
    assert!(app.notice.is_none());
    assert!(app.page == Page::Settings);
    assert!(app.dirty);
    assert_eq!(app.state.settings.base_url, "https://new.example.com/v1");
    std::fs::remove_file(directory).unwrap();
}
