use super::JanusApp;
use crate::domain::{Settings, settings::ReasoningProfile};

impl JanusApp {
    /// Where the next message of chat `id` goes with the model in use. Previewing a route
    /// never advances the round-robin cursor.
    pub(super) fn next_route(&self, id: Option<u64>) -> Option<Settings> {
        self.next_route_for(id, self.state.settings.selected_model())
    }

    /// The next route for `model`, as `next_route` is for the model in use.
    ///
    /// A chat stays with the service that answered it last: that one still holds the
    /// chat in its prompt cache, and thinking is signed by the service that wrote it.
    /// Chats take turns: a new one starts with the next service.
    pub(super) fn next_route_for(&self, id: Option<u64>, model: &str) -> Option<Settings> {
        let settings = &self.state.settings;
        let services = settings.model_services(model);
        let place = |id: u64| services.iter().position(|service| service.id == id);
        let answered = id
            .and_then(|id| self.state.chats.iter().find(|chat| chat.id == id))
            .and_then(|chat| chat.context_usage.as_ref()?.service(model))
            .and_then(place);
        let index = answered.unwrap_or_else(|| {
            self.route_cursor
                .get(model)
                .and_then(|last| place(*last))
                .map_or(0, |index| (index + 1) % services.len().max(1))
        });
        let selected = (0..services.len())
            .map(|offset| services[(index + offset) % services.len()])
            .find(|service| crate::inference::service_healthy(&settings.routed_to(service, model)))
            .or_else(|| services.get(index).copied())?;
        let mut routed = settings.routed_to(selected, model);
        if let Some(profile) = settings.model_reasoning(model) {
            let effort = profile.selected(&routed);
            routed.reasoning.insert(model.into(), effort);
        }
        Some(routed)
    }

    pub(super) fn take_route_for(&mut self, id: u64, model: &str) -> Option<Settings> {
        let settings = self.next_route_for(Some(id), model)?;
        self.route_cursor
            .insert(settings.model.clone(), settings.id);
        Some(settings)
    }

    pub(super) fn display_settings(&self, id: u64) -> Settings {
        let settings = &self.state.settings;
        let chat = self.state.chats.iter().find(|item| item.id == id);
        let instructions = chat.map_or("", |chat| chat.instructions.as_str());
        let read_only =
            settings.preferences.read_only && chat.is_some_and(|chat| chat.workspace.is_some());
        if let Some(usage) = chat.and_then(|chat| chat.context_usage.as_ref()) {
            for service in settings.model_services(settings.selected_model()) {
                let mut routed = settings.routed_to(service, settings.selected_model());
                routed.add_chat_instructions(instructions);
                if read_only {
                    routed.make_read_only();
                }
                if usage.matches(&routed) {
                    return routed;
                }
            }
        }
        let mut settings = self.next_route(Some(id)).unwrap_or_else(|| {
            let mut settings = settings.clone();
            settings.model = settings.selected_model().into();
            settings
        });
        settings.add_chat_instructions(instructions);
        if read_only {
            settings.make_read_only();
        }
        settings
    }

    pub(super) fn composer_settings(&self, chat: u64) -> Settings {
        let mut settings = self.display_settings(chat);
        let profile = self
            .state
            .settings
            .model_reasoning(&settings.model)
            .unwrap_or_else(|| {
                ReasoningProfile::empty(crate::domain::settings::ReasoningKind::OpenAi)
            });
        let model = settings.model.clone();
        settings.reasoning_profiles.insert(model, profile);
        settings
    }
}
