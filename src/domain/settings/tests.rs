use super::*;

#[test]
fn custom_services_are_available_with_a_valid_endpoint() {
    let mut settings = Settings::default();
    assert!(!settings.service_available(&settings.connection));
    settings.base_url = "https://models.example/v1".into();
    assert!(settings.service_available(&settings.connection));
}

#[test]
fn services_keep_independent_credentials_models_and_protocol_references() {
    let mut settings = Settings {
        connection: ModelService {
            base_url: "https://one.example/v1".into(),
            model: "one".into(),
            api_key: "first".into(),
            protocol: ApiProtocol::Responses,
            ..Default::default()
        },
        ..Default::default()
    };
    assert_eq!(settings.base_url, "https://one.example/v1");
    assert_eq!(settings.preferences.font_size, 15.);
    assert!(settings.auto_context_window);
    let first = settings.id;
    settings.add_service();
    settings.base_url = "https://two.example/v1".into();
    settings.api_key = "second".into();
    settings.model = "two".into();
    let second = settings.id;
    assert!(settings.switch_service(first));
    assert_eq!(settings.api_key, "first");
    assert_eq!(settings.model, "one");
    assert_eq!(settings.protocol, ApiProtocol::Responses);
    let mut loaded: Settings =
        serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
    assert!(loaded.switch_service(second));
    assert_eq!(loaded.model, "two");
    assert_eq!(loaded.api_key, "second");
    assert!(loaded.remove_service());
    assert!(loaded.remove_service());
    assert!(loaded.protocol == ApiProtocol::Auto);
    assert!(loaded.api_key.is_empty());
    assert!(!loaded.remove_service());
}

#[test]
fn model_windows_are_selected_per_model_and_survive_settings_serialization() {
    use crate::domain::model::{ContextSource, ModelContext};
    let mut settings = Settings::default();
    settings.model_contexts.insert(
        "a".into(),
        ModelContext::new(128000, None, ContextSource::ModelsDev).unwrap(),
    );
    settings.model_contexts.insert(
        "b".into(),
        ModelContext::new(200000, None, ContextSource::Service).unwrap(),
    );
    let mut restored: Settings =
        serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
    for (model, window) in [("a", 128000), ("b", 200000), ("unknown", 32768)] {
        restored.model = model.into();
        assert_eq!(restored.context_window(), window);
    }
    restored.model = "a".into();
    restored.auto_context_window = false;
    restored.context_window_tokens = 64000;
    assert_eq!(restored.context_window(), 64000);
    restored.add_service();
    assert_eq!(restored.context_window(), 32768);
    assert!(restored.model_contexts.is_empty());
}

#[test]
fn preferences_are_bounded_and_proxy_scopes_keep_local_addresses_direct() {
    let mut settings = Settings::default();
    settings.preferences.font_size = 100.;
    settings.preferences.line_spacing = f32::NAN;
    settings.requests.idle_seconds = 1000;
    settings.requests.total_seconds = 1;
    settings.normalize();
    assert_eq!(settings.preferences.font_size, 22.);
    assert_eq!(settings.preferences.line_spacing, 1.65);
    assert_eq!(settings.requests.total_seconds, 1000);
    settings.network = NetworkSettings {
        mode: ProxyMode::Custom,
        scope: ProxyScope::Both,
        proxy_url: "http://127.0.0.1:7890".into(),
        ..Default::default()
    };
    settings.network.validate().unwrap();
    let environment = settings.network.tool_environment().unwrap();
    assert!(
        environment
            .iter()
            .any(|(key, value)| key == "HTTPS_PROXY" && value == "http://127.0.0.1:7890")
    );
    assert!(
        environment
            .iter()
            .any(|(key, value)| key == "NO_PROXY" && value.to_string_lossy().contains("127.0.0.1"))
    );
    settings.network.scope = ProxyScope::Tools;
    assert_eq!(settings.network.for_model(), ProxyMode::Auto);
    settings.network.proxy_url = "file:///etc".into();
    assert!(settings.network.tool_environment().is_err());
}

#[test]
fn openai_is_the_default_and_needs_an_address() {
    assert_eq!(ModelService::default().provider, Provider::OpenAi);
    // A new service is not configured until an address is given.
    assert!(!ModelService::default().configured());
}

#[test]
fn services_named_by_default_follow_the_interface_language() {
    let mut settings = Settings::default();
    settings.connection.name = "默认服务".into();
    settings.other_services.push(ModelService {
        name: "My gateway".into(),
        ..Default::default()
    });
    crate::i18n::english_on_this_thread(true);
    settings.localize_default_names();
    crate::i18n::english_on_this_thread(false);
    assert_eq!(settings.connection.name, "Default service");
    assert_eq!(settings.other_services[0].name, "My gateway");
    settings.localize_default_names();
    assert_eq!(settings.connection.name, "默认服务");
}

#[test]
fn chat_instructions_follow_the_default_ones_or_stand_alone() {
    let mut settings = Settings::default();
    settings.add_chat_instructions("  ");
    assert_eq!(settings.instructions, "");
    settings.add_chat_instructions(" Play a pirate. ");
    assert_eq!(settings.instructions, "Play a pirate.");
    let mut settings = Settings {
        instructions: "Answer in English.\n".into(),
        ..Default::default()
    };
    settings.add_chat_instructions("Play a pirate.");
    assert_eq!(
        settings.instructions,
        "Answer in English.\n\nFor this chat:\nPlay a pirate."
    );
}
