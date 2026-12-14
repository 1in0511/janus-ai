use serde_json::Value;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TokenUsage {
    input: Option<u64>,
    cached: Option<u64>,
    output: Option<u64>,
    reasoning: Option<u64>,
    reasoning_separate: bool,
    total: Option<u64>,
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
        self.cached = usage
            .pointer("/prompt_tokens_details/cached_tokens")
            .and_then(Value::as_u64)
            .or(self.cached);
        self.output = usage["completion_tokens"].as_u64().or(self.output);
        self.reasoning = usage
            .pointer("/completion_tokens_details/reasoning_tokens")
            .and_then(Value::as_u64)
            .or(self.reasoning);
        self.total = usage["total_tokens"].as_u64().or(self.total);
    }

    /// The usage kept with a model step, when the service reported any.
    pub(crate) fn recorded(&self) -> Option<crate::domain::execution::Usage> {
        let output = self.output_context_tokens();
        if self.input.is_none() && output.is_none() {
            return None;
        }
        let input = self.input.unwrap_or(0);
        Some(crate::domain::execution::Usage {
            input,
            cached: self.cached.unwrap_or(0).min(input),
            output: output.unwrap_or(0),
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
            parts.push(tf!("输入 {input} tokens", "Input {input} tokens"));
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
                    "其中推理 {reasoning} tokens",
                    "incl. {reasoning} thinking tokens"
                )
            } else {
                tf!("推理 {reasoning} tokens", "Thinking {reasoning} tokens")
            });
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}
