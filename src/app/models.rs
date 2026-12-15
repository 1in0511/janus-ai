use super::{BackgroundRequest, JanusApp};
use crate::domain::{model::ModelContexts, settings::ReasoningProfile};
use std::{collections::BTreeMap, time::Instant};

impl JanusApp {
    pub(super) fn refresh_models(&mut self) {
        self.models_generation += 1;
        self.models_pending.clear();
        self.models_error = None;
        self.models_last_attempt = Some(Instant::now());
        self.background_requests
            .retain(|request| !matches!(request, BackgroundRequest::Models { .. }));
        for service in self
            .state
            .settings
            .services()
            .filter(|service| self.state.settings.service_available(service))
        {
            self.models_pending.insert(service.id);
            self.background_requests.push(BackgroundRequest::Models {
                settings: self.state.settings.routed_to(service, &service.model),
                generation: self.models_generation,
            });
        }
        self.models_loading = !self.models_pending.is_empty();
    }

    /// Moves the service to its provider's address in the other region, where its key
    /// worked, unless its address or key was changed meanwhile: another key may belong
    /// to the region it is in.
    pub(super) fn service_moved(&mut self, service: u64, from: &str, key: &str, to: String) {
        let mut moved = false;
        for settings in [&mut self.state.settings, &mut self.settings_draft] {
            for target in
                std::iter::once(&mut settings.connection).chain(&mut settings.other_services)
            {
                // Requests send the key cleaned and the address trimmed; Settings keeps
                // both as typed, such as a slash at the end of the address.
                if target.id == service
                    && same_address(&target.base_url, from)
                    && crate::domain::settings::clean_key(&target.api_key) == key
                {
                    target.base_url = to.clone();
                    moved = true;
                }
            }
        }
        if moved {
            self.dirty = true;
            let region = std::iter::once(&self.state.settings.connection)
                .chain(&self.state.settings.other_services)
                .any(|target| {
                    target.id == service && target.provider.other_region() == Some(to.as_str())
                });
            self.show_toast(
                if region {
                    tf!(
                        "这个 API Key 属于服务商的另一个区域（国内站与国际站账号不通），地址已改为 {to}",
                        "This API key is for the provider's other region (mainland China and international accounts are separate), so the API base URL is now {to}"
                    )
                } else {
                    tf!(
                        "你填写的 API 根地址没有响应，{to} 有响应，已改用后者",
                        "The service did not answer at the API base URL you entered but did at {to}, so Janus now uses that"
                    )
                },
                false,
            );
        }
    }

    pub(super) fn models_received(&mut self, service: u64, result: Result<Vec<String>, String>) {
        if !self.models_pending.remove(&service) {
            return;
        }
        self.models_loading = !self.models_pending.is_empty();
        let target = std::iter::once(&mut self.state.settings.connection)
            .chain(&mut self.state.settings.other_services)
            .find(|target| target.id == service);
        match (result, target) {
            (Ok(models), Some(target)) => {
                let models = target.with_custom_models(models);
                if !models.contains(&target.model) {
                    target.model = first_chat_model(&models);
                }
                target.known_models = models;
            }
            (Ok(_), None) => {}
            (Err(error), target) => {
                // The models named by hand still work when the service lists none.
                if let Some(target) = target.filter(|target| target.known_models.is_empty()) {
                    target.known_models = target.custom_model_names();
                    if target.model.is_empty() {
                        target.model = first_chat_model(&target.known_models);
                    }
                }
                self.models_error = Some(error);
            }
        }
        // The chat model is named outright once models are known: left empty, it would
        // follow whichever service Settings shows.
        let settings = &mut self.state.settings;
        if settings.chat_model.is_empty() {
            settings.chat_model =
                if !settings.model.is_empty() && settings.service_available(&settings.connection) {
                    settings.model.clone()
                } else {
                    first_chat_model(&settings.model_names())
                };
        }
        self.sync_model_metadata(service);
        self.dirty = true;
    }

    pub(super) fn reasoning_received(
        &mut self,
        service: u64,
        profiles: BTreeMap<String, ReasoningProfile>,
    ) {
        if let Some(target) = std::iter::once(&mut self.state.settings.connection)
            .chain(&mut self.state.settings.other_services)
            .find(|target| target.id == service)
        {
            target.reasoning_profiles = profiles;
            self.sync_model_metadata(service);
            self.dirty = true;
        }
    }

    pub(super) fn contexts_received(
        &mut self,
        service: u64,
        contexts: ModelContexts,
        updated_at: u64,
    ) {
        if let Some(target) = std::iter::once(&mut self.state.settings.connection)
            .chain(&mut self.state.settings.other_services)
            .find(|target| target.id == service)
        {
            target.model_contexts = contexts;
            target.model_contexts_updated_at = updated_at;
            self.sync_model_metadata(service);
            self.dirty = true;
        }
    }

    fn sync_model_metadata(&mut self, service: u64) {
        let Some(source) = self
            .state
            .settings
            .services()
            .find(|target| target.id == service)
        else {
            return;
        };
        if let Some(target) = std::iter::once(&mut self.settings_draft.connection)
            .chain(&mut self.settings_draft.other_services)
            .find(|target| target.id == service)
        {
            target.model.clone_from(&source.model);
            target.known_models.clone_from(&source.known_models);
            target.model_contexts.clone_from(&source.model_contexts);
            target.model_contexts_updated_at = source.model_contexts_updated_at;
            target
                .reasoning_profiles
                .clone_from(&source.reasoning_profiles);
        }
        self.settings_draft
            .chat_model
            .clone_from(&self.state.settings.chat_model);
    }
}

/// The first model that can chat, passing over embedding models such as
/// `nomic-embed-text` that a local Ollama often lists first.
fn first_chat_model(models: &[String]) -> String {
    let embedding = |name: &String| {
        let name = name.to_lowercase();
        name.contains("embed") || name.contains("minilm") || name.starts_with("bge-")
    };
    models
        .iter()
        .find(|name| !embedding(name))
        .or(models.first())
        .cloned()
        .unwrap_or_default()
}

fn same_address(one: &str, other: &str) -> bool {
    let [one, other] = [one, other].map(|address| address.trim().trim_end_matches('/'));
    one == other
}
