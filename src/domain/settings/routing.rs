use super::{ModelService, Provider, ReasoningProfile, Settings};
use std::{borrow::Cow, collections::BTreeSet};

impl Settings {
    pub(crate) fn service_available(&self, service: &ModelService) -> bool {
        service.enabled && service.configured()
    }

    pub(crate) fn selected_model(&self) -> &str {
        if self.chat_model.is_empty() {
            &self.model
        } else {
            &self.chat_model
        }
    }

    pub(crate) fn model_names(&self) -> Vec<String> {
        self.services()
            .filter(|service| self.service_available(service))
            .flat_map(|service| {
                service
                    .known_models
                    .iter()
                    .chain(std::iter::once(&service.model))
            })
            .filter(|model| !model.is_empty())
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    /// What `model` costs, from the first service that knows its price.
    pub(crate) fn model_price(&self, model: &str) -> Option<crate::domain::model::Price> {
        self.services().find_map(|service| {
            let price = service.model_contexts.get(model)?.price.clone()?;
            let (read, write) = crate::inference::cache_rates(service, model);
            Some(price.with_cache_rates(read, write))
        })
    }

    /// Whether `model` is known to take images.
    pub(crate) fn model_takes_images(&self, model: &str) -> bool {
        self.model_images(model) == Some(true)
    }

    /// Whether `model` takes images, from the first service that knows.
    pub(crate) fn model_images(&self, model: &str) -> Option<bool> {
        self.services()
            .find_map(|service| service.model_contexts.get(model)?.images)
    }

    /// Whether the model's service takes tools with it, where the service says.
    pub(crate) fn model_tools(&self, model: &str) -> Option<bool> {
        self.services()
            .find_map(|service| service.model_contexts.get(model)?.tools)
    }

    pub(crate) fn model_services(&self, model: &str) -> Vec<&ModelService> {
        let mut services: Vec<_> = self
            .services()
            .filter(|service| {
                self.service_available(service)
                    && !model.is_empty()
                    && (service.model == model
                        || service.known_models.iter().any(|name| name == model))
            })
            .collect();
        services.sort_by_key(|service| service.id);
        services
    }

    pub(crate) fn routed_to(&self, service: &ModelService, model: &str) -> Self {
        let mut settings = Self {
            connection: service.clone(),
            other_services: Vec::new(),
            chat_model: self.chat_model.clone(),
            preferences: self.preferences,
            network: self.network.clone(),
            requests: self.requests.clone(),
            instructions: self.instructions.clone(),
            disabled_tool_groups: self.disabled_tool_groups.clone(),
            mcp_servers: self.mcp_servers.clone(),
            approval: self.approval,
            // A request carries the prompt it was sent with, never the list.
            prompts: Vec::new(),
        };
        settings.model = model.into();
        if let Some((_, effort)) = self
            .services()
            .filter_map(|source| {
                source
                    .reasoning
                    .get(model)
                    .map(|effort| (source.id, *effort))
            })
            .min_by_key(|(id, _)| *id)
        {
            settings.reasoning.insert(model.into(), effort);
        }
        settings
    }

    pub(crate) fn model_reasoning(&self, model: &str) -> Option<ReasoningProfile> {
        let mut profiles = self
            .model_services(model)
            .into_iter()
            .map(|service| ReasoningProfile::for_service(&self.routed_to(service, model)));
        let mut profile = profiles.next()??;
        for other in profiles {
            let other = other?;
            profile.levels.retain(|level| other.levels.contains(level));
        }
        (!profile.levels.is_empty()).then_some(profile)
    }
}

impl ModelService {
    pub(crate) fn configured(&self) -> bool {
        reqwest::Url::parse(self.base_url.trim())
            .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
    }

    /// Whether requests would be refused for want of a key: the provider's own address
    /// takes none without one. A gateway or a server of one's own may.
    pub(crate) fn lacks_key(&self) -> bool {
        let address = self.base_url.trim().trim_end_matches('/');
        let official =
            address == self.provider.base_url() || Some(address) == self.provider.other_region();
        official
            && !self.provider.key_variables().is_empty()
            && self.headers.trim().is_empty()
            && self.key_now().is_empty()
            && variables_known()
    }

    /// The API key requests carry: the one typed in or, while the address is the
    /// provider's own, the one in the environment variable its own tools read. The
    /// first time, waits for the login shell's environment to be read.
    pub(crate) fn key(&self) -> Cow<'_, str> {
        self.key_with(true)
    }

    /// The same key without waiting for the login shell's environment.
    pub(crate) fn key_now(&self) -> Cow<'_, str> {
        self.key_with(false)
    }

    fn key_with(&self, wait: bool) -> Cow<'_, str> {
        if !self.api_key.trim().is_empty() {
            return Cow::Borrowed(&self.api_key);
        }
        self.environment_key(wait)
            .map_or(Cow::Borrowed(""), |(_, key)| Cow::Owned(key))
    }

    /// The environment variable the key is taken from, and the key, when none is typed
    /// in. Only at the provider's own address, in either region: a gateway, proxy or
    /// any other address never gets a key it was not given.
    pub(crate) fn environment_key(&self, wait: bool) -> Option<(&'static str, String)> {
        if !self.api_key.trim().is_empty() {
            return None;
        }
        let address = self.base_url.trim().trim_end_matches('/');
        if address != self.provider.base_url() && Some(address) != self.provider.other_region() {
            return None;
        }
        self.provider.key_variables().iter().find_map(|&name| {
            if !meant_for(self.provider, name, wait) {
                return None;
            }
            let key = super::clean_key(&variable(name, wait)?);
            (!key.is_empty()).then_some((name, key))
        })
    }
}

/// Whether the key in variable `name` is for `provider`. One set with an address of
/// another service beside it, as `OPENAI_BASE_URL` points the OpenAI tools at a
/// compatible service, is that service's key, and never goes to the provider.
fn meant_for(provider: Provider, name: &str, wait: bool) -> bool {
    let Some(address) = name
        .strip_suffix("_API_KEY")
        .and_then(|stem| variable(&format!("{stem}_BASE_URL"), wait))
    else {
        return true;
    };
    let host = |url: &str| {
        reqwest::Url::parse(url.trim())
            .ok()?
            .host_str()
            .map(str::to_ascii_lowercase)
    };
    let Some(set) = host(&address) else {
        return false;
    };
    [Some(provider.base_url()), provider.other_region()]
        .into_iter()
        .flatten()
        .any(|own| host(own).as_deref() == Some(set.as_str()))
}

/// The first preset provider whose usual environment variable holds a key, and the
/// variable, for a first start to offer. Waits for the login shell's environment.
pub(crate) fn environment_provider() -> Option<(Provider, &'static str)> {
    Provider::ALL.into_iter().find_map(|provider| {
        let service = ModelService {
            provider,
            base_url: provider.base_url().into(),
            ..Default::default()
        };
        Some((provider, service.environment_key(true)?.0))
    })
}

/// A variable of Janus's own environment or, as an app opened from the Finder or a
/// desktop launcher lacks those a shell profile sets, of the login shell's.
#[cfg(not(test))]
pub(super) fn variable(name: &str, wait: bool) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            let login = match wait {
                true => Some(crate::platform::login::environment()),
                false => crate::platform::login::environment_if_read(),
            };
            login?.get(name).cloned()
        })
}

/// Whether every variable has been read: the login shell takes a moment after the start.
fn variables_known() -> bool {
    cfg!(test) || crate::platform::login::environment_if_read().is_some()
}

#[cfg(test)]
thread_local! {
    /// The environment variables a test sets: tests never read the real environment,
    /// which may hold the developer's own keys.
    pub(crate) static VARIABLES: std::cell::RefCell<std::collections::HashMap<String, String>> =
        Default::default();
}

#[cfg(test)]
pub(super) fn variable(name: &str, _wait: bool) -> Option<String> {
    VARIABLES.with_borrow(|variables| variables.get(name).cloned())
}
