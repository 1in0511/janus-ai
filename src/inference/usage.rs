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
            parts.push(format!("输入 {input} tokens"));
        }
        if let Some(output) = self.output {
            parts.push(format!("输出 {output} tokens"));
        }
        if parts.is_empty() {
            if let Some(total) = self.total {
                parts.push(format!("共 {total} tokens"));
            }
        }
        if let Some(reasoning) = self.reasoning.filter(|count| *count > 0) {
            let label = if self.output.is_some() && !self.reasoning_separate {
                "其中推理"
            } else {
                "推理"
            };
            parts.push(format!("{label} {reasoning} tokens"));
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}
