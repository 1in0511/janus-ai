use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub(crate) type ModelContexts = BTreeMap<String, ModelContext>;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ContextSource {
    Service,
    ModelsDev,
    ModelsDevAlias,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ModelContext {
    pub window: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<u32>,
    pub source: ContextSource,
}

impl ModelContext {
    pub(crate) fn new(window: u64, input: Option<u64>, source: ContextSource) -> Option<Self> {
        if !(1..=16_777_216).contains(&window) {
            return None;
        }
        Some(Self {
            window: window as u32,
            input: input.filter(|n| *n > 0).map(|n| n.min(window) as u32),
            source,
        })
    }

    pub(crate) fn valid(&self) -> bool {
        (1..=16_777_216).contains(&self.window)
            && self
                .input
                .is_none_or(|input| input > 0 && input <= self.window)
    }
}
