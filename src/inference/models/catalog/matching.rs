use super::{Catalog, ProviderCatalog, aliases};
use crate::domain::model::ModelContext;

impl ProviderCatalog {
    fn lookup(&self, name: &str) -> Option<ModelContext> {
        aliases::lookup(&self.contexts, name)
    }
}

impl Catalog {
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
