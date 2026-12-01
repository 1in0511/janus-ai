use super::{Catalog, ProviderCatalog, aliases};
use crate::domain::{Settings, settings::ReasoningProfile};
use serde_json::Value;

const LABS: &[&str] = &[
    "openai",
    "anthropic",
    "google",
    "deepseek",
    "alibaba",
    "alibaba-cn",
    "moonshotai",
    "zhipuai",
    "zai",
    "minimax",
    "xai",
    "mistral",
];

impl Catalog {
    pub(super) fn reasoning(&self, settings: &Settings, name: &str) -> Option<ReasoningProfile> {
        let base = settings.base_url.trim().trim_end_matches('/');
        let mut candidates = Vec::new();
        if let Some(provider) = self.0.values().find(|provider| {
            provider
                .api
                .as_deref()
                .is_some_and(|api| api.trim_end_matches('/') == base)
        }) {
            candidates.extend(provider.reasoning_matches(name));
        } else if let Some(id) = crate::inference::codec::catalog_policy(settings).1 {
            candidates.extend(self.0.get(&id)?.reasoning_matches(name));
        } else if let Some((namespace, model)) = name.split_once('/') {
            candidates.extend(self.0.get(namespace)?.reasoning_matches(model));
        } else {
            // An unknown gateway may offer dated aliases. Never union conflicting
            // upstream levels: expose only the controls they agree on.
            for id in LABS {
                if let Some(provider) = self.0.get(*id) {
                    candidates.extend(provider.reasoning_matches(name));
                }
            }
        }
        let mut service = settings.clone();
        service.model = name.into();
        service.reasoning_profiles.clear();
        let mut profiles = candidates
            .into_iter()
            .filter_map(|model| parse(&service, model));
        let mut profile = profiles.next()?;
        for other in profiles {
            if profile.levels.is_empty() || other.levels.is_empty() {
                profile.levels.clear();
                return Some(profile);
            }
            if profile.kind != other.kind {
                profile.levels.clear();
                return Some(profile);
            }
            profile.levels.retain(|level| other.levels.contains(level));
            if let (Some(a), Some(b)) = (&mut profile.budget, other.budget) {
                a.min = a.min.into_iter().chain(b.min).max();
                a.max = a.max.into_iter().chain(b.max).min();
            }
        }
        Some(profile)
    }
}

impl ProviderCatalog {
    fn reasoning_matches(&self, name: &str) -> Vec<&Value> {
        let exact: Vec<_> = self
            .reasoning
            .iter()
            .filter(|(id, _)| id.eq_ignore_ascii_case(name.trim()))
            .map(|(_, model)| model)
            .collect();
        if !exact.is_empty() {
            return exact;
        }
        // Catalog IDs can be friendly aliases (deepseek-v4-flash), while
        // /models returns the dated canonical ID (deepseek-v4.1-flash-1017).
        let mut canonical = std::collections::BTreeMap::<String, Vec<&Value>>::new();
        for model in self.reasoning.values() {
            if let Some(id) = model["canonical_model_id"].as_str() {
                canonical.entry(id.into()).or_default().push(model);
                if let Some((_, suffix)) = id.split_once('/') {
                    canonical.entry(suffix.into()).or_default().push(model);
                }
            }
        }
        let canonical = aliases::matching_values(&canonical, name)
            .into_iter()
            .flatten()
            .copied()
            .collect::<Vec<_>>();
        if !canonical.is_empty() {
            return canonical;
        }
        aliases::matching_values(&self.reasoning, name)
    }
}

fn parse(settings: &Settings, model: &Value) -> Option<ReasoningProfile> {
    crate::inference::provider_profile(settings, Some(model))
}
