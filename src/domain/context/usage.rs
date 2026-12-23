use crate::domain::{Settings, settings::Provider};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum UsageSource {
    Estimated,
    Calibrated,
    Reported,
}

/// A small snapshot of the latest inference context, never a scan of the UI history.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ContextUsage {
    pub tokens: u64,
    pub source: UsageSource,
    origin: UsageOrigin,
    /// What the call was sent, in sizes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<super::Frame>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct UsageOrigin {
    service: u64,
    model: String,
    base_url: String,
    provider: Provider,
    instructions: String,
}

impl ContextUsage {
    pub(crate) fn new(settings: &Settings, tokens: u64, source: UsageSource) -> Self {
        Self {
            tokens,
            source,
            origin: UsageOrigin::new(settings),
            frame: None,
        }
    }

    pub(crate) fn with_frame(mut self, frame: super::Frame) -> Self {
        self.frame = Some(frame);
        self
    }

    pub(crate) fn matches(&self, settings: &Settings) -> bool {
        self.origin.matches(settings)
    }

    /// The service that answered, when it was `model` that did.
    pub(crate) fn service(&self, model: &str) -> Option<u64> {
        (self.origin.model == model).then_some(self.origin.service)
    }
}

impl UsageOrigin {
    pub(super) fn new(settings: &Settings) -> Self {
        Self {
            service: settings.id,
            model: settings.model.clone(),
            base_url: settings.base_url.trim().trim_end_matches('/').into(),
            provider: settings.provider,
            instructions: settings.instructions.clone(),
        }
    }

    pub(super) fn matches(&self, settings: &Settings) -> bool {
        self.service == settings.id
            && self.model == settings.model
            && self.base_url == settings.base_url.trim().trim_end_matches('/')
            && self.provider == settings.provider
            && self.instructions == settings.instructions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_is_scoped_to_the_model_and_prompt_without_storing_credentials() {
        let mut settings = Settings {
            connection: crate::domain::settings::ModelService {
                api_key: "private-fixture-key".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let usage = ContextUsage::new(&settings, 1024, UsageSource::Reported);
        let json = serde_json::to_string(&usage).unwrap();
        assert!(!json.contains("private-fixture-key"));
        let usage: ContextUsage = serde_json::from_str(&json).unwrap();
        assert!(usage.matches(&settings));
        settings.context_window_tokens *= 2;
        assert!(usage.matches(&settings));
        for changed in [
            {
                let mut s = settings.clone();
                s.model = "other".into();
                s
            },
            {
                let mut s = settings.clone();
                s.id += 1;
                s
            },
            {
                let mut s = settings.clone();
                s.base_url = "https://example.test".into();
                s
            },
            {
                let mut s = settings.clone();
                s.instructions = "Use Rust".into();
                s
            },
            {
                let mut s = settings.clone();
                s.provider = Provider::Anthropic;
                s
            },
        ] {
            assert!(!usage.matches(&changed));
        }
    }

    #[test]
    fn restart_normalization_does_not_invalidate_the_same_endpoint() {
        let mut settings = Settings {
            connection: crate::domain::settings::ModelService {
                base_url: " https://example.test/v1/ ".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let value = serde_json::to_value(ContextUsage::new(&settings, 1024, UsageSource::Reported))
            .unwrap();
        let restored: ContextUsage = serde_json::from_value(value).unwrap();
        settings.normalize();
        assert!(restored.matches(&settings));
    }
}
