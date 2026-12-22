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
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Price {
    pub input: f64,
    pub output: f64,
    /// Input read from the provider's prompt cache, when it is billed apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<f64>,
    /// Input written to that cache, when it is billed apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write: Option<f64>,
    /// Other prices for longer prompts, the shortest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<PriceStep>,
}

/// The price of a request whose prompt has more than `over` tokens, those read from the
/// cache and written to it included.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct PriceStep {
    pub over: u64,
    #[serde(flatten)]
    pub price: Price,
}

impl Price {
    /// A price from a models.dev `cost` entry; free or unpriced models have none.
    pub(crate) fn from_catalog(cost: &serde_json::Value) -> Option<Self> {
        let mut price = Self::rates(cost)?;
        let step = |over: Option<u64>, cost| {
            Some(PriceStep {
                over: over?,
                price: Self::rates(cost)?,
            })
        };
        price.steps = match cost["tiers"].as_array() {
            Some(tiers) => tiers
                .iter()
                .filter(|cost| cost["tier"]["type"].as_str().is_none_or(|t| t == "context"))
                .filter_map(|cost| step(cost["tier"]["size"].as_u64(), cost))
                .collect(),
            None => Vec::from_iter(step(Some(200_000), &cost["context_over_200k"])),
        };
        price.steps.sort_by_key(|step| step.over);
        (price.input > 0. || price.output > 0.).then_some(price)
    }

    fn rates(cost: &serde_json::Value) -> Option<Self> {
        let rate = |key: &str| {
            cost[key]
                .as_f64()
                .filter(|rate| rate.is_finite() && *rate >= 0.)
        };
        Some(Self {
            input: rate("input")?,
            output: rate("output")?,
            cache_read: rate("cache_read"),
            cache_write: rate("cache_write"),
            steps: Vec::new(),
        })
    }

    /// The price two listings of one model agree on. What only one of them tells is taken
    /// from it: many leave out what the cache costs, or that a longer prompt costs more.
    pub(crate) fn agreed(&self, other: &Self) -> Option<Self> {
        let same = |a: Option<f64>, b: Option<f64>| a.is_none() || b.is_none() || a == b;
        if (self.input, self.output) != (other.input, other.output)
            || !same(self.cache_read, other.cache_read)
        {
            return None;
        }
        let writes = self.cache_write.or(other.cache_write);
        Some(Self {
            cache_read: self.cache_read.or(other.cache_read),
            cache_write: writes.filter(|_| same(self.cache_write, other.cache_write)),
            steps: if self.steps.is_empty() || self.steps == other.steps {
                other.steps.clone()
            } else if other.steps.is_empty() {
                self.steps.clone()
            } else {
                Vec::new()
            },
            ..*self
        })
    }

    /// This price with input read from the cache and written to it at so many times what
    /// plain input costs, where it does not say.
    pub(crate) fn with_cache_rates(mut self, read: Option<f64>, write: f64) -> Self {
        let fill = |price: &mut Self| {
            price.cache_read = price.cache_read.or(read.map(|rate| price.input * rate));
            price.cache_write.get_or_insert(price.input * write);
        };
        fill(&mut self);
        self.steps.iter_mut().for_each(|step| fill(&mut step.price));
        self
    }

    /// What `usage` costs at this price.
    pub(crate) fn cost(&self, usage: &super::execution::Usage) -> f64 {
        let step = self.steps.iter().rev().find(|step| usage.input > step.over);
        let price = step.map_or(self, |step| &step.price);
        let cached = usage.cached.min(usage.input);
        let written = usage.cache_write.min(usage.input - cached);
        let plain = usage.input - cached - written;
        (plain as f64 * price.input
            + cached as f64 * price.cache_read.unwrap_or(price.input)
            + written as f64 * price.cache_write.unwrap_or(price.input)
            + usage.output as f64 * price.output)
            / 1e6
    }

    /// What an input token read from the cache costs relative to a plain one.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn read_rate(&self) -> f64 {
        self.relative(self.cache_read)
    }

    /// What an input token written to the cache costs relative to a plain one.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn write_rate(&self) -> f64 {
        self.relative(self.cache_write)
    }

    /// As much as a plain one where nothing is known.
    fn relative(&self, price: Option<f64>) -> f64 {
        price
            .filter(|_| self.input > 0.)
            .map_or(1., |price| price / self.input)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::execution::Usage;
    use serde_json::json;

    fn listed(cost: serde_json::Value) -> Price {
        Price::from_catalog(&cost).unwrap()
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn each_part_of_the_input_has_its_own_price() {
        let price = listed(json!({"input":4,"output":20,"cache_read":0.2,"cache_write":5}));
        let usage = Usage {
            input: 1_000_000,
            cached: 600_000,
            cache_write: 300_000,
            output: 100_000,
            ..Default::default()
        };
        // 0.1M plain at $4, 0.6M read at $0.20, 0.3M written at $5 and 0.1M out at $20.
        assert!(close(price.cost(&usage), 0.4 + 0.12 + 1.5 + 2.));
        assert_eq!(usage.total(), 1_100_000);
        assert!(close(price.read_rate(), 0.05) && close(price.write_rate(), 1.25));
        // Both cost what the rest does where the list does not say.
        let price = listed(json!({"input":4,"output":20}));
        assert!(close(price.cost(&usage), 4. + 2.));
        assert_eq!((price.read_rate(), price.write_rate()), (1., 1.));
        let filled = price.with_cache_rates(Some(0.1), 1.25);
        assert_eq!(
            (filled.cache_read, filled.cache_write),
            (Some(0.4), Some(5.))
        );
        let kept = filled.clone().with_cache_rates(Some(0.5), 2.);
        assert_eq!(kept, filled);
        // Counts that contradict each other do not make the input longer than it is.
        let wrong = Usage {
            input: 10,
            cached: 8,
            cache_write: 8,
            ..Default::default()
        };
        assert!(close(
            listed(json!({"input":1,"output":1})).cost(&wrong),
            1e-5
        ));
    }

    #[test]
    fn a_longer_prompt_has_the_price_of_its_length_for_all_its_tokens() {
        let longer = json!({"input":0.5,"output":2.5,"cache_read":0.05,"cache_write":0.625});
        let mut tier = longer.clone();
        tier["tier"] = json!({"type":"context","size":100_000});
        let mut cost = json!({"input":0.1,"output":0.5,"cache_read":0.01,"cache_write":0.125});
        cost["tiers"] = json!([tier]);
        let price = listed(cost.clone());
        let of = |input| {
            let usage = Usage {
                input,
                cached: 90_000,
                cache_write: 9_999,
                output: 1_000,
                ..Default::default()
            };
            price.cost(&usage) * 1e6
        };
        let short = |plain: f64| plain * 0.1 + 900. + 9_999. * 0.125 + 500.;
        assert!(close(of(99_999), short(0.)), "{}", of(99_999));
        assert!(close(of(100_000), short(1.)), "{}", of(100_000));
        // The tokens read and written count toward the length.
        let long = 2. * 0.5 + 4_500. + 9_999. * 0.625 + 2_500.;
        assert!(close(of(100_001), long), "{}", of(100_001));
        // Settings keep it, and an older form of the list names one limit for all.
        let kept: Price = serde_json::from_value(json!(price)).unwrap();
        assert_eq!(kept, price);
        cost.as_object_mut().unwrap().remove("tiers");
        cost["context_over_200k"] = longer;
        let price = listed(cost);
        assert_eq!(price.steps.len(), 1);
        assert_eq!(
            (price.steps[0].over, price.steps[0].price.input),
            (200_000, 0.5)
        );
        // The longest limit a prompt is over counts, in whatever order they are listed.
        let step = |size: u64, input: f64| json!({"input":input,"output":0,"tier":{"size":size}});
        let price = listed(json!({"input":1,"output":0,"tiers":[step(128, 3.), step(32, 2.)]}));
        for (input, rate) in [(32, 1.), (33, 2.), (128, 2.), (129, 3.)] {
            let usage = Usage {
                input,
                ..Default::default()
            };
            assert!(close(price.cost(&usage) * 1e6, input as f64 * rate));
        }
    }

    #[test]
    fn listings_of_a_model_agree_on_what_none_of_them_contradicts() {
        let bare = listed(json!({"input":3,"output":15}));
        let full = listed(
            json!({"input":3,"output":15,"cache_read":0.3,"cache_write":3.75,"context_over_200k":{"input":6,"output":22.5}}),
        );
        assert_eq!(bare.agreed(&full), Some(full.clone()));
        assert_eq!(full.agreed(&bare), Some(full.clone()));
        let other = listed(json!({"input":3,"output":15,"cache_read":0.3,"cache_write":6}));
        let agreed = full.agreed(&other).unwrap();
        assert_eq!((agreed.cache_read, agreed.cache_write), (Some(0.3), None));
        assert_eq!(agreed.steps, full.steps);
        for cost in [
            json!({"input":3,"output":15,"cache_read":1.5}),
            json!({"input":3.5,"output":15}),
        ] {
            assert_eq!(full.agreed(&listed(cost)), None);
        }
    }

    #[test]
    fn a_price_saved_before_writes_and_steps_were_kept_loads() {
        let saved = r#"{"input":3.0,"output":15.0,"cache_read":0.3}"#;
        let price: Price = serde_json::from_str(saved).unwrap();
        assert_eq!((price.cache_read, price.cache_write), (Some(0.3), None));
        assert_eq!(serde_json::to_string(&price).unwrap(), saved);
    }
}
