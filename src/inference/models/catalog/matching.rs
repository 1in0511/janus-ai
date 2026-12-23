use super::{Catalog, ProviderCatalog, aliases};
use crate::domain::{
    Settings,
    model::{ModelContext, Price},
};

impl ProviderCatalog {
    fn lookup(&self, name: &str) -> Option<ModelContext> {
        aliases::lookup(&self.contexts, name)
    }
}

impl Catalog {
    /// What the service itself charges for a model, where its address or the provider it is
    /// set up as is one the catalog lists. Others charge other prices for the same model.
    pub(super) fn price(&self, settings: &Settings, name: &str) -> Option<Price> {
        let base = settings.base_url.trim().trim_end_matches('/');
        let listed = self.0.values().find(|provider| {
            let api = provider.api.as_deref();
            api.is_some_and(|api| api.trim_end_matches('/') == base)
        });
        let own = match listed {
            Some(provider) => provider,
            None => self
                .0
                .get(&crate::inference::codec::catalog_policy(settings).1?)?,
        };
        own.lookup(name)?.price
    }

    pub(super) fn lookup(&self, name: &str) -> Option<ModelContext> {
        // The selected protocol and endpoint do not identify the model's
        // catalog category. Search every category by model ID instead.
        let exact: Vec<_> = self
            .0
            .values()
            .filter_map(|provider| aliases::exact(&provider.contexts, name.trim()))
            .collect();
        if let Some(first) = exact.first() {
            return if exact.iter().all(|context| *context == *first) {
                Some((*first).clone())
            } else {
                aliases::conservative(exact.into_iter())
            };
        }
        // Aliases and conflicting records are estimates. Do not let category
        // ordering choose a larger capacity for the same model.
        let inferred: Vec<_> = self
            .0
            .values()
            .filter_map(|provider| provider.lookup(name))
            .collect();
        aliases::conservative(inferred.iter())
    }
}
