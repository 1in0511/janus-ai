use serde_json::Value;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TokenUsage {
    input: Option<u64>,
    cached: Option<u64>,
    cache_write: Option<u64>,
    output: Option<u64>,
    reasoning: Option<u64>,
    reasoning_separate: bool,
    total: Option<u64>,
    /// What further requests for the rest of the same reply read again: paid for each
    /// time, and part of the conversation once.
    again: Read,
    /// What the service says the reply cost.
    cost: Option<f64>,
}

/// Input a request read, how much of it from the cache, and how much it left there.
#[derive(Clone, Copy, Debug, Default)]
struct Read {
    input: u64,
    cached: u64,
    written: u64,
}

impl Read {
    fn and(self, more: Self) -> Self {
        Self {
            input: self.input.saturating_add(more.input),
            cached: self.cached.saturating_add(more.cached),
            written: self.written.saturating_add(more.written),
        }
    }
}

impl TokenUsage {
    pub(crate) fn cached_tokens(&self) -> Option<u64> {
        self.cached
    }
    pub(crate) fn reported_output(&self) -> Option<u64> {
        self.output
    }
    pub(crate) fn reported_reasoning(&self) -> Option<u64> {
        self.reasoning
    }
    pub(super) fn capture(&mut self, value: &Value) {
        let Some(usage) = value.get("usage").filter(|u| !u.is_null()) else {
            return;
        };
        self.reasoning_separate = usage["reasoning_separate"]
            .as_bool()
            .unwrap_or(self.reasoning_separate);
        self.input = usage["prompt_tokens"].as_u64().or(self.input);
        let most = |paths: &[&str]| {
            let counts = paths
                .iter()
                .filter_map(|path| usage.pointer(path)?.as_u64());
            counts.max()
        };
        // Moonshot counts them beside the totals, and some services under a name of
        // their own.
        self.cached = most(&[
            "/prompt_tokens_details/cached_tokens",
            "/cached_tokens",
            "/prompt_cache_hit_tokens",
        ])
        .or(self.cached);
        // Alibaba names them as Anthropic does.
        self.cache_write = most(&[
            "/prompt_tokens_details/cache_write_tokens",
            "/prompt_tokens_details/cache_creation_input_tokens",
        ])
        .or(self.cache_write);
        self.output = usage["completion_tokens"].as_u64().or(self.output);
        self.reasoning = usage
            .pointer("/completion_tokens_details/reasoning_tokens")
            .and_then(Value::as_u64)
            .or(self.reasoning);
        self.total = usage["total_tokens"].as_u64().or(self.total);
        let cost = |path: &str| {
            let cost = usage.pointer(path)?.as_f64()?;
            (cost.is_finite() && cost >= 0.).then_some(cost)
        };
        if let Some(charged) = cost("/cost") {
            // With the user's own key at a provider, that provider bills its part.
            let own = usage["is_byok"] == true;
            let billed = cost("/cost_details/upstream_inference_cost").filter(|_| own);
            self.cost = Some(charged + billed.unwrap_or(0.));
        }
    }

    /// Leaves out what the service says the reply cost, which may be in credits or another
    /// currency where the service is not known to count in US dollars.
    pub(super) fn without_cost(self) -> Self {
        Self { cost: None, ..self }
    }

    /// The usage of a reply written in parts, of which `self` counts the ones before the
    /// request that `rest` counts.
    pub(super) fn then(self, rest: Self) -> Self {
        let sum = |before: Option<u64>, after: Option<u64>| match (before, after) {
            (Some(before), Some(after)) => Some(before.saturating_add(after)),
            (before, after) => before.or(after),
        };
        Self {
            output: sum(self.output, rest.output),
            reasoning: sum(self.reasoning, rest.reasoning),
            total: sum(self.total, rest.total),
            again: self.again.and(rest.read()),
            // With one of them unknown, the whole is better told from the price.
            cost: self
                .cost
                .zip(rest.cost)
                .map(|(before, after)| before + after),
            ..self
        }
    }

    fn read(&self) -> Read {
        let input = self.input.unwrap_or(0);
        let cached = self.cached.unwrap_or(0).min(input);
        Read {
            input,
            cached,
            written: self.cache_write.unwrap_or(0).min(input - cached),
        }
    }

    /// The usage kept with a model step, when the service reported any.
    pub(crate) fn recorded(&self) -> Option<crate::domain::execution::Usage> {
        let output = self.output_context_tokens();
        if self.input.is_none() && output.is_none() {
            return None;
        }
        let read = self.read().and(self.again);
        Some(crate::domain::execution::Usage {
            input: read.input,
            cached: read.cached,
            cache_write: read.written,
            output: output.unwrap_or(0),
            charged: self.cost.map(|dollars| (dollars * 1e9).round() as u64),
        })
    }

    pub(crate) fn input_tokens(&self) -> Option<u64> {
        self.input
    }

    pub(crate) fn output_context_tokens(&self) -> Option<u64> {
        self.output.map(|output| {
            output.saturating_add(if self.reasoning_separate {
                self.reasoning.unwrap_or(0)
            } else {
                0
            })
        })
    }

    pub(crate) fn context_tokens(&self) -> Option<u64> {
        self.input.map(|input| {
            input
                .saturating_add(self.output.unwrap_or(0))
                .saturating_add(if self.reasoning_separate {
                    self.reasoning.unwrap_or(0)
                } else {
                    0
                })
        })
    }

    pub(crate) fn summary(&self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(input) = self.input {
            let cached = self.recorded().and_then(|usage| usage.cached_percent());
            parts.push(match cached {
                Some(cached) => tf!(
                    "输入 {input} tokens（缓存 {cached}%）",
                    "Input {input} tokens ({cached}% cached)"
                ),
                None => tf!("输入 {input} tokens", "Input {input} tokens"),
            });
        }
        if let Some(output) = self.output {
            parts.push(tf!("输出 {output} tokens", "Output {output} tokens"));
        }
        if parts.is_empty()
            && let Some(total) = self.total
        {
            parts.push(tf!("共 {total} tokens", "Total {total} tokens"));
        }
        if let Some(reasoning) = self.reasoning.filter(|count| *count > 0) {
            parts.push(if self.output.is_some() && !self.reasoning_separate {
                tf!(
                    "其中思考 {reasoning} tokens",
                    "incl. {reasoning} thinking tokens"
                )
            } else {
                tf!("思考 {reasoning} tokens", "Thinking {reasoning} tokens")
            });
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}
