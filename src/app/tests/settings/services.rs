use super::super::*;

#[test]
fn unconfigured_settings_offer_connection_setup() {
    let mut app = app();
    app.state.settings = crate::domain::Settings::default();
    app.open_settings();
    let context = egui::Context::default();
    theme::apply(&context);
    #[cfg(target_os = "macos")]
    crate::platform::macos::apply_system_fonts(&context).unwrap();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(660., 608.),
        )),
        ..Default::default()
    };
    let output = context.run(input, |context| app.settings_page(context));
    let button = |output: &egui::FullOutput, label: &str| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == label => {
                    Some(text.pos + text.galley.size() / 2.)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {label}"))
    };
    button(&output, "测试连接");
    assert_eq!(app.page, Page::Settings);
    assert!(!app.request_ready());
}

#[test]
fn a_key_pasted_into_the_first_service_goes_to_the_provider_s_own_address() {
    let mut app = app();
    app.state.settings = crate::domain::Settings::default();
    let context = egui::Context::default();
    theme::apply(&context);
    #[cfg(target_os = "macos")]
    crate::platform::macos::apply_system_fonts(&context).unwrap();
    // Settings were last left on another tab.
    crate::ui::pages::settings::show_general_tab(&context);
    app.open_service_settings();
    let screen = Some(egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(660., 900.),
    ));
    let frame = |app: &mut JanusApp, events: Vec<egui::Event>| {
        context.run(
            egui::RawInput {
                screen_rect: screen,
                events,
                ..Default::default()
            },
            |context| app.settings_page(context),
        )
    };
    let find = |output: &egui::FullOutput, label: &str| {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == label => {
                Some(text.pos + text.galley.size() / 2.)
            }
            _ => None,
        })
    };
    let output = frame(&mut app, Vec::new());
    assert!(
        find(&output, "测试连接").is_some(),
        "Model services is shown"
    );
    assert!(find(&output, "先填写 API 根地址").is_some());
    let key = find(&output, "输入 API Key").unwrap();
    let click = |pressed| egui::Event::PointerButton {
        pos: key,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(
        &mut app,
        vec![egui::Event::PointerMoved(key), click(true), click(false)],
    );
    frame(&mut app, vec![egui::Event::Text("sk-fixture".into())]);
    assert_eq!(app.settings_draft.api_key, "sk-fixture");
    assert_eq!(app.settings_draft.base_url, "https://api.openai.com/v1");
    let output = frame(&mut app, Vec::new());
    assert!(find(&output, "先填写 API 根地址").is_none());
    // An address typed without its scheme says what it lacks.
    for typed in ["api.deepseek.com/v1", "localhost:11434"] {
        app.settings_draft.base_url = typed.into();
        let output = frame(&mut app, Vec::new());
        assert!(find(&output, "先填写 API 根地址").is_none());
        assert!(
            find(&output, "API 根地址要以 http:// 或 https:// 开头").is_some(),
            "{typed}"
        );
    }
    app.settings_draft.base_url = "ftp://example.com".into();
    let output = frame(&mut app, Vec::new());
    assert!(
        find(
            &output,
            "API 根地址需为 HTTP(S) 地址，不包含账号、查询参数或片段"
        )
        .is_some()
    );
}

#[test]
fn changing_only_the_provider_invalidates_cached_models_and_stale_results() {
    let mut app = app();
    let directory = attach_store(&mut app);
    app.state.settings.known_models = vec!["original-model".into()];
    app.refresh_models();
    let generation = app.models_generation;
    app.open_settings();
    app.settings_draft.provider = crate::domain::settings::Provider::Anthropic;
    app.settings_edited();
    app.save_settings();
    assert!(app.state.settings.model.is_empty());
    assert!(app.state.settings.known_models.is_empty());
    assert!(app.models_generation > generation);
    (app.emit)(Event::Models {
        service: app.state.settings.id,
        generation,
        result: Ok(vec!["stale-model".into()]),
    });
    app.events();
    assert!(app.state.settings.model.is_empty());
    let saved = app.store.as_ref().unwrap().load().unwrap().settings;
    assert_eq!(saved.provider, crate::domain::settings::Provider::Anthropic);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn switching_saved_services_preserves_each_model_and_rejects_stale_discovery() {
    let mut app = app();
    let directory = attach_store(&mut app);
    let first = app.state.settings.id;
    app.refresh_models();
    let old_generation = app.models_generation;
    app.open_settings();
    app.settings_draft.add_service();
    app.settings_draft.base_url = "https://second.example/v1".into();
    app.settings_draft.api_key = "second-fixture".into();
    app.settings_draft.model = "second-model".into();
    let second = app.settings_draft.id;
    app.settings_edited();
    app.save_settings();
    assert_eq!(app.state.settings.model, "second-model");
    (app.emit)(Event::Models {
        service: app.state.settings.id,
        generation: old_generation,
        result: Ok(vec!["wrong".into()]),
    });
    app.events();
    assert_eq!(app.state.settings.model, "second-model");
    app.settings_draft.switch_service(first);
    app.settings_edited();
    app.save_settings();
    assert_eq!(app.state.settings.model, "original-model");
    assert!(app.state.settings.api_key.is_empty());
    app.settings_draft.switch_service(second);
    app.settings_edited();
    app.save_settings();
    assert_eq!(app.state.settings.api_key, "second-fixture");
    assert_eq!(app.state.settings.model, "second-model");
    app.save_state().unwrap();
    let settings = app.store.as_ref().unwrap().load().unwrap().settings;
    assert_eq!(settings.id, second);
    assert_eq!(settings.other_services[0].model, "original-model");
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn connection_edits_are_invalidated_even_when_switching_before_the_autosave_debounce() {
    let mut app = app();
    let directory = attach_store(&mut app);
    let first = app.state.settings.id;
    app.open_settings();
    app.settings_draft.base_url = "https://changed.example/v1".into();
    app.settings_draft.add_service();
    app.settings_edited();
    app.save_settings();
    app.settings_draft.switch_service(first);
    app.settings_edited();
    app.save_settings();
    assert_eq!(app.state.settings.base_url, "https://changed.example/v1");
    assert!(app.state.settings.model.is_empty());
    assert!(app.state.settings.known_models.is_empty());
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn leaving_settings_keeps_model_discovery_and_rejects_old_connection_tests() {
    let mut app = app();
    let (cancel, _receiver) = oneshot::channel();
    app.active.insert(1, Active::reply(1, cancel));
    app.refresh_models();
    let generation = app.models_generation;
    app.background_requests.clear();
    app.open_settings();
    app.settings_draft.api_key = "  ".into();
    app.settings_edited();
    app.open_settings();
    assert_eq!(app.settings_draft.api_key, "  ");
    app.test_connection();
    let connection_generation = app.connection_generation;
    app.close_preferences();
    assert!(app.models_loading);
    (app.emit)(Event::ConnectionTest {
        generation: connection_generation,
        result: Ok(Duration::from_millis(20)),
    });
    (app.emit)(Event::Models {
        service: app.state.settings.id,
        generation,
        result: Ok(vec!["original-model".into(), "another-model".into()]),
    });
    app.events();
    assert!(app.page != Page::Settings);
    assert!(!app.models_loading);
    assert!(app.settings_draft.api_key.is_empty());
    assert_eq!(app.connection_status, ConnectionStatus::Idle);
    assert_eq!(app.state.settings.known_models.len(), 2);
    assert_eq!(app.state.settings.model, "original-model");
    assert_eq!(app.state.selected, Some(1));
    assert_eq!(app.state.chats[0].draft, "保留的对话草稿");
    assert!(app.active.contains_key(&1));
}

#[test]
fn switching_connections_rejects_the_previous_services_model_list() {
    let mut app = app();
    app.refresh_models();
    let previous_generation = app.models_generation;
    app.open_settings();
    app.settings_draft.base_url = "https://other.example.com/v1".into();
    app.settings_edited();
    app.save_settings();
    (app.emit)(Event::Models {
        service: app.state.settings.id,
        generation: previous_generation,
        result: Ok(vec!["wrong-service-model".into()]),
    });
    app.events();
    assert!(app.models_loading);
    assert!(app.state.settings.model.is_empty());
    assert!(app.state.settings.known_models.is_empty());
    assert_eq!(app.background_requests.len(), 1);
    (app.emit)(Event::Models {
        service: app.state.settings.id,
        generation: app.models_generation,
        result: Ok(vec!["current-service-model".into()]),
    });
    app.events();
    assert_eq!(app.state.settings.model, "current-service-model");
}

#[test]
fn connection_test_results_belong_to_the_current_draft_only() {
    let mut app = app();
    app.open_settings();
    app.test_connection();
    let old_generation = app.connection_generation;
    app.settings_draft.base_url = "https://new.example.com/v1".into();
    app.reset_connection_test();
    (app.emit)(Event::ConnectionTest {
        generation: old_generation,
        result: Ok(Duration::from_millis(20)),
    });
    app.events();
    assert_eq!(app.connection_status, ConnectionStatus::Idle);
    assert_eq!(app.state.settings.base_url, "https://api.example.com/v1");
    app.test_connection();
    (app.emit)(Event::ConnectionTest {
        generation: app.connection_generation,
        result: Err("HTTP 401".into()),
    });
    app.events();
    assert_eq!(
        app.connection_status,
        ConnectionStatus::Failed("HTTP 401".into())
    );
    assert_eq!(app.state.settings.model, "original-model");
}

#[test]
fn context_metadata_survives_autosave_and_stale_service_events_are_ignored() {
    use crate::domain::model::{ContextSource, ModelContext};
    let mut app = app();
    let directory = attach_store(&mut app);
    app.refresh_models();
    let generation = app.models_generation;
    (app.emit)(Event::Models {
        service: app.state.settings.id,
        generation,
        result: Ok(vec!["original-model".into()]),
    });
    let contexts = [(
        "original-model".into(),
        ModelContext::new(128000, None, ContextSource::ModelsDev).unwrap(),
    )]
    .into();
    (app.emit)(Event::ModelContexts {
        service: app.state.settings.id,
        generation,
        contexts,
        updated_at: 42,
    });
    app.events();
    assert_eq!(app.state.settings.context_window(), 128000);
    assert_eq!(app.settings_draft.context_window(), 128000);
    app.open_settings();
    app.settings_draft.name = "Renamed service".into();
    app.settings_edited();
    app.save_settings();
    assert_eq!(
        app.store
            .as_ref()
            .unwrap()
            .load()
            .unwrap()
            .settings
            .context_window(),
        128000
    );
    app.settings_draft.base_url = "https://changed.example/v1".into();
    app.settings_edited();
    app.save_settings();
    assert!(app.state.settings.model_contexts.is_empty());
    (app.emit)(Event::ModelContexts {
        service: app.state.settings.id,
        generation,
        contexts: [(
            "stale".into(),
            ModelContext::new(999999, None, ContextSource::ModelsDev).unwrap(),
        )]
        .into(),
        updated_at: 43,
    });
    app.events();
    assert!(app.state.settings.model_contexts.is_empty());
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn a_service_whose_key_worked_in_the_providers_other_region_moves_there_and_says_so() {
    let mut app = app();
    let usual = crate::domain::settings::Provider::Moonshot.base_url();
    let other = "https://api.moonshot.cn/v1";
    app.state.settings.connection.provider = crate::domain::settings::Provider::Moonshot;
    app.state.settings.connection.base_url = usual.into();
    app.state.settings.connection.api_key = "their-key".into();
    app.open_settings();
    // The key was pasted with a line break, which requests leave out.
    app.settings_draft.api_key = "their-key\n".into();
    let service = app.state.settings.id;
    (app.emit)(Event::ServiceMoved {
        service,
        from: usual.into(),
        to: other.into(),
        key: "their-key".into(),
    });
    app.events();
    assert_eq!(app.state.settings.base_url, other);
    assert_eq!(app.settings_draft.base_url, other);
    assert!(app.dirty);
    let toast = app.toast.take().expect("a note on the move");
    assert!(
        !toast.error && toast.message.contains(other),
        "{}",
        toast.message
    );
    // The address field keeps the slash typed at its end, which requests leave out:
    // the address that was tried is still the one saved and the one in the field.
    let typed = "https://api.moonshot.cn/";
    app.settings_draft.base_url = typed.into();
    app.state.settings.connection.base_url = typed.trim_end_matches('/').into();
    (app.emit)(Event::ServiceMoved {
        service,
        from: typed.into(),
        to: other.into(),
        key: "their-key".into(),
    });
    app.events();
    assert_eq!(app.state.settings.base_url, other);
    assert_eq!(app.settings_draft.base_url, other);
    assert!(app.toast.take().is_some());
    // An address changed meanwhile stays as it is, and so does every service but the
    // one that was tried.
    let gateway = "https://gateway.example.com/v1";
    app.settings_draft.base_url = gateway.into();
    app.state.settings.connection.base_url = gateway.into();
    app.settings_draft.api_key = String::new();
    app.state.settings.connection.api_key = String::new();
    for (service, from) in [(service, usual), (service + 1000, gateway)] {
        (app.emit)(Event::ServiceMoved {
            service,
            from: from.into(),
            to: other.into(),
            key: String::new(),
        });
    }
    app.events();
    assert_eq!(app.settings_draft.base_url, gateway);
    assert_eq!(app.state.settings.base_url, gateway);
    assert!(app.toast.is_none());
    // Nor does one whose key was changed since: the new key may be this region's.
    app.settings_draft.api_key = "this-region-key".into();
    app.state.settings.connection.api_key = "this-region-key".into();
    (app.emit)(Event::ServiceMoved {
        service,
        from: gateway.into(),
        to: other.into(),
        key: String::new(),
    });
    app.events();
    assert_eq!(app.state.settings.base_url, gateway);
    assert!(app.toast.is_none());
    app.settings_draft.api_key = String::new();
    app.state.settings.connection.api_key = String::new();
    // A server that answered at /v1 says so, not that the key is another region's.
    (app.emit)(Event::ServiceMoved {
        service,
        from: gateway.into(),
        to: format!("{gateway}/v1"),
        key: String::new(),
    });
    app.events();
    assert_eq!(app.state.settings.base_url, format!("{gateway}/v1"));
    let toast = app.toast.take().unwrap();
    assert!(
        toast.message.contains("/v1/v1") && !toast.message.contains("区域"),
        "{}",
        toast.message
    );
}
