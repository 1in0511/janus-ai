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
    /// What the model costs, as models.dev lists it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<Price>,
    /// Whether the model takes images, where the catalog says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<bool>,
    /// The most tokens it writes in one reply, where the service or catalog says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<u32>,
    /// Whether the service takes tools with the model, where it says: Ollama refuses a
    /// request with tools for a model it does not know to call them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<bool>,
}

/// US dollars per million tokens.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Price {
    pub input: f64,
    pub output: f64,
    /// Input read from the provider's prompt cache, when it is billed apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<f64>,
}

impl Price {
    /// A price from a models.dev `cost` entry; free or unpriced models have none.
    pub(crate) fn from_catalog(cost: &serde_json::Value) -> Option<Self> {
        let rate = |key: &str| {
            cost[key]
                .as_f64()
                .filter(|rate| rate.is_finite() && *rate >= 0.)
        };
        let price = Self {
            input: rate("input")?,
            output: rate("output")?,
            cache_read: rate("cache_read"),
        };
        (price.input > 0. || price.output > 0.).then_some(price)
    }

    /// What `usage` costs at this price.
    pub(crate) fn cost(&self, usage: &super::execution::Usage) -> f64 {
        let cached = usage.cached.min(usage.input);
        let cache_rate = self.cache_read.unwrap_or(self.input);
        ((usage.input - cached) as f64 * self.input
            + cached as f64 * cache_rate
            + usage.output as f64 * self.output)
            / 1e6
    }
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
            price: None,
            images: None,
            output: None,
            tools: None,
        })
    }

    /// An output limit as a service or catalog gives it, when it is one.
    pub(crate) fn output_limit(tokens: Option<u64>) -> Option<u32> {
        tokens
            .filter(|tokens| (1..=16_777_216).contains(tokens))
            .map(|tokens| tokens as u32)
    }

    pub(crate) fn valid(&self) -> bool {
        (1..=16_777_216).contains(&self.window)
            && self
                .input
                .is_none_or(|input| input > 0 && input <= self.window)
    }
}
