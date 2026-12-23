use super::{Result, usage::TokenUsage};
use serde_json::Value;

pub(crate) use janus::core::ToolCall;

pub(super) fn tool_call(value: &Value) -> ToolCall {
    let function = value.get("function").unwrap_or(value);
    ToolCall {
        index: 0,
        id: value
            .get("call_id")
            .or_else(|| value.get("id"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .into(),
        name: function
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .into(),
        arguments: function
            .get("arguments")
            .and_then(Value::as_str)
            .unwrap_or("")
            .into(),
    }
}

pub(crate) enum TurnProgress {
    Retrying {
        attempt: usize,
        delay: std::time::Duration,
    },
    /// The connection failed after part of the response had arrived; that partial
    /// output is void and the whole turn is requested again after `delay`.
    Restarting {
        attempt: usize,
        delay: std::time::Duration,
    },
    Requesting,
    Connected,
    Receiving,
    Reasoning(crate::domain::execution::TextUpdate),
    ReasoningFinished,
    /// The model is thinking, and the service shows none of it for now.
    Thinking,
    Heartbeat,
    ToolPreparing(ToolCall),
}

#[derive(Default)]
pub(crate) struct Turn {
    pub service_id: Option<u64>,
    pub origin: Option<String>,
    pub text: String,
    pub calls: Vec<ToolCall>,
    pub output: Vec<Value>,
    pub reasoning_content: Option<String>,
    pub thinking: String,
    /// What the model says beside its calls in its thinking, whether or not it also wrote
    /// text; `note` is the one to read.
    pub thinking_note: Option<String>,
    pub usage: TokenUsage,
    pub finish_reason: Option<String>,
    /// The call the output limit cut off while it was written. It is not among `calls`,
    /// and `output` is without it.
    pub unfinished: Option<Unfinished>,
}

/// A call cut off in the middle, with the turn's `output` as it was with it.
pub(crate) struct Unfinished {
    pub call: ToolCall,
    output: Vec<Value>,
}

impl Turn {
    /// Whether the reply stopped at the output limit. What it holds can be used and sent
    /// back: `calls` are the ones written to their end.
    pub(crate) fn cut_off(&self) -> bool {
        self.finish_reason.as_deref() == Some("length")
    }

    /// The turn as a round of the tool loop: after a reply that was cut off, the calls it
    /// had written run. One cut off in the middle is among them again, marked as such, so
    /// that the model writes the content in parts. A turn still cut off after this holds
    /// text at most, and can go on.
    pub(crate) fn round(mut self) -> Result<Self> {
        if !self.cut_off() {
            return Ok(self);
        }
        let begun = |cut: &Unfinished| !cut.call.arguments.trim().is_empty();
        if let Some(Unfinished { mut call, output }) = self.unfinished.take().filter(begun) {
            call.arguments = crate::agent::tools::unreadable(&call.arguments, true);
            self.calls.push(call);
            self.output = output;
        }
        if self.calls.is_empty() {
            return Ok(self);
        }
        self.finish_reason = Some("tool_calls".into());
        self.validate()
    }

    /// The turn for a caller that does not go on after a reply that was cut off.
    pub(crate) fn whole(self) -> Result<Self> {
        let turn = self.round()?;
        if turn.cut_off() {
            return Err(t!("模型输出达到长度限制（finish_reason=length），本轮未完成，未执行本轮工具；已保留收到的文本，可继续或调整模型输出限制。", "The model output hit the length limit (finish_reason=length), so this turn is incomplete and no tools were run; the received text is kept, and you can continue or raise the output limit.").into());
        }
        Ok(turn)
    }

    /// Takes out of a reply that was cut off the call it was writing, and the thinking it
    /// ends with: sent back, a call without a result is refused, and so is thinking that
    /// nothing followed.
    pub(super) fn drop_unfinished(&mut self) {
        let call = self
            .calls
            .pop_if(|call| serde_json::from_str::<Value>(&call.arguments).is_err());
        let unfinished = |block: &Value| match block["type"].as_str() {
            Some("tool_use") => call.as_ref().is_some_and(|call| block["id"] == call.id),
            Some("function_call") => call
                .as_ref()
                .is_some_and(|call| block["call_id"] == call.id),
            Some("thinking" | "redacted_thinking" | "reasoning") => true,
            _ => false,
        };
        let output = self.output.clone();
        for output in &mut self.output {
            match output.get_mut("janus_provider_output") {
                Some(Value::Array(blocks)) => {
                    while blocks.pop_if(|block| unfinished(block)).is_some() {}
                }
                // Read as they arrived, by their place in the reply.
                Some(Value::Object(blocks)) => {
                    while let Some(last) = blocks
                        .keys()
                        .filter_map(|place| place.parse::<u64>().ok())
                        .max()
                        .map(|place| place.to_string())
                        .filter(|place| blocks.get(place).is_some_and(unfinished))
                    {
                        blocks.remove(&last);
                    }
                }
                _ => {}
            }
        }
        self.unfinished = call.map(|call| Unfinished { call, output });
    }

    /// What the round leaves behind when the model wrote no visible text beside its calls:
    /// the notes it wrote as thinking, or else the end of the summary of its thinking.
    pub(crate) fn note(&self) -> Option<&str> {
        self.thinking_note
            .as_deref()
            .filter(|_| self.text.trim().is_empty())
    }

    /// Thinking written inside the reply was taken out of it, so the text shown while
    /// it streamed is not the reply, even when nothing is left.
    pub(crate) fn thinking_taken_from_text(&self) -> bool {
        self.output
            .iter()
            .any(|output| output.get(super::decoder::INLINE_THINKING).is_some())
    }

    /// Reject a reply that prints tool-call markup as prose instead of making a
    /// structured call. Markdown is parsed so documentation, quoted examples and code
    /// blocks stay valid replies; raw provider markup is never converted into a call.
    pub(crate) fn validate_tool_text(&self) -> Result<()> {
        let mut code = 0;
        let mut quote = 0;
        let mut prose = String::new();
        use pulldown_cmark::{Event, Parser, Tag, TagEnd};
        for event in Parser::new(&self.text) {
            match event {
                Event::Start(Tag::CodeBlock(_)) => code += 1,
                Event::End(TagEnd::CodeBlock) => code -= 1,
                Event::Start(Tag::BlockQuote(_)) => quote += 1,
                Event::End(TagEnd::BlockQuote(_)) => quote -= 1,
                Event::Text(text) | Event::Html(text) | Event::InlineHtml(text)
                    if code == 0 && quote == 0 =>
                {
                    prose.push_str(&text);
                }
                Event::SoftBreak | Event::HardBreak if code == 0 && quote == 0 => {
                    prose.push('\n');
                }
                _ => {}
            }
        }
        if let Some(format) = raw_tool_markup(&prose) {
            return Err(tf!(
                "模型把工具调用（{format} 格式）写成了普通文本，模型服务没有把它转为工具调用，未执行本轮工具。自己部署的模型服务要打开与模型相符的工具调用解析，如 vLLM 和 SGLang 的 --tool-call-parser、llama.cpp 的 --jinja；其他服务请检查它对工具调用的支持。停用或卸载的工具不会执行。",
                "The model wrote its tool calls as plain text ({format} format) and the model service did not turn them into tool calls, so no tools were run this turn. A model service you host yourself needs tool-call parsing that matches the model turned on, such as --tool-call-parser for vLLM and SGLang or --jinja for llama.cpp; for other services, check their tool call support. Disabled or uninstalled tools are not run."
            ));
        }
        Ok(())
    }

    /// Mends arguments a smaller model got wrong as JSON, or a server encoded twice, where
    /// what was meant is plain: they run and are replayed as mended, since servers that
    /// read past calls' arguments would refuse them as written.
    pub(super) fn mend_arguments(&mut self) {
        for call in &mut self.calls {
            if !call.arguments.trim().is_empty()
                && !matches!(serde_json::from_str(&call.arguments), Ok(Value::Object(_)))
                && let Some(mended) =
                    crate::agent::tools::mended_arguments(&call.name, &call.arguments)
            {
                call.arguments = mended;
            }
        }
    }

    pub(super) fn validate(mut self) -> Result<Self> {
        match self.finish_reason.as_deref() {
            // Zhipu names it `model_context_window_exceeded`, and Mistral `model_length`.
            Some("context_window_exceeded" | "model_context_window_exceeded" | "model_length") => {
                return Err(tf!(
                    "模型上下文窗口超限（context_window_exceeded），未执行本轮工具。 {}",
                    "The model's context window was exceeded (context_window_exceeded), so no tools were run this turn. {}",
                    super::errors::CONTEXT_LIMIT_TAG
                ));
            }
            // Zhipu ends with `sensitive` where others say `content_filter`, and with
            // `network_error` for its own failures; vLLM and SGLang with `abort`, and
            // OpenRouter with `error`, where the request failed partway.
            Some(reason @ ("content_filter" | "sensitive")) => {
                return Err(super::endings::filtered(reason));
            }
            Some(
                reason @ ("insufficient_system_resource"
                | "network_error"
                | "abort"
                | "error"
                | "pause_turn"),
            ) => {
                return Err(tf!(
                    "模型服务中断了输出（finish_reason={reason}），本轮未完成，未执行本轮工具。",
                    "The model service cut off the output (finish_reason={reason}), so this turn is incomplete and no tools were run."
                ));
            }
            Some(reason @ ("incomplete" | "failed" | "cancelled" | "queued" | "in_progress")) => {
                return Err(tf!(
                    "模型响应未完成（status={reason}），未执行本轮工具。",
                    "The model response is incomplete (status={reason}), so no tools were run this turn."
                ));
            }
            Some("tool_calls") if self.calls.is_empty() => {
                return Err(t!("模型以工具调用结束（finish_reason=tool_calls），但未返回工具调用，未执行本轮工具；请检查模型服务的工具调用兼容性。", "The model ended with tool calls (finish_reason=tool_calls) but returned none, so no tools were run this turn; check the service's tool call compatibility.").into());
            }
            Some("function_call") => {
                return Err(t!("模型返回了旧版 function_call，当前需要 tool_calls 格式，未执行本轮工具；请检查模型服务的工具调用兼容性。", "The model returned a legacy function_call but the tool_calls format is required, so no tools were run this turn; check the service's tool call compatibility.").into());
            }
            Some(reason)
                if reason == "schema_enforcement_failed"
                    || !self.calls.is_empty() && unknown_ending(reason) =>
            {
                return Err(super::endings::unknown(reason));
            }
            _ => {}
        }
        // A call to a tool that takes no parameters may stream no arguments at all, as
        // Claude does with an empty first delta.
        for call in &mut self.calls {
            if call.arguments.trim().is_empty() {
                call.arguments = "{}".into();
            }
        }
        self.mend_arguments();
        if self.calls.iter().any(|call| {
            call.id.is_empty()
                || call.id.len() > 256
                || call.name.is_empty()
                || call.name.len() > 128
                || call.arguments.len() > 1_114_112
                || serde_json::from_str::<Value>(&call.arguments).is_err()
        }) {
            return Err(t!("模型返回的工具调用不完整或超过限制，未执行本轮工具", "The model's tool calls were incomplete or over the limit, so no tools were run this turn").into());
        }
        let mut ids = std::collections::HashSet::new();
        if self.calls.iter().any(|call| !ids.insert(&call.id)) {
            return Err(t!(
                "模型返回了重复的工具调用编号，未执行本轮工具",
                "The model returned duplicate tool call IDs, so no tools were run this turn"
            )
            .into());
        }
        Ok(self)
    }
}

/// Whether a finish reason is neither one of a whole reply, under the names services give
/// it, nor one `validate` explains. Such a reason may say that the calls must not run, as
/// Anthropic's `schema_enforcement_failed` does.
pub(super) fn unknown_ending(reason: &str) -> bool {
    !matches!(
        reason.to_ascii_lowercase().as_str(),
        "" | "stop"
            | "tool_calls"
            | "tool_call"
            | "tool_use"
            | "end_turn"
            | "stop_sequence"
            | "completed"
            | "complete"
            | "eos"
            | "eos_token"
            | "end"
            | "done"
            | "length"
            | "context_window_exceeded"
            | "model_context_window_exceeded"
            | "model_length"
            | "content_filter"
            | "sensitive"
            | "insufficient_system_resource"
            | "network_error"
            | "abort"
            | "error"
            | "pause_turn"
            | "incomplete"
            | "failed"
            | "cancelled"
            | "queued"
            | "in_progress"
            | "function_call"
    )
}

/// The tool-call markup a model printed as prose, by the name of its format. Models
/// print it when the service does not parse their calls: a self-hosted server started
/// without the parser that matches the model, or a chat template that lacks tools.
/// Each format must look like an actual call, not a mention of the token.
fn raw_tool_markup(prose: &str) -> Option<&'static str> {
    let after = |marker: &'static str| prose.split(marker).skip(1);
    let dsml = ["<｜DSML｜", "<|DSML|"].into_iter().any(|marker| {
        after(marker).any(|suffix| {
            suffix
                .trim_start()
                .strip_prefix("invoke")
                .is_some_and(|attributes| {
                    attributes.starts_with(char::is_whitespace)
                        && attributes
                            .trim_start()
                            .strip_prefix("name")
                            .is_some_and(|value| value.trim_start().starts_with('='))
                })
        })
    });
    if dsml {
        return Some("DSML");
    }
    // Hermes, used by Qwen and many others: a JSON object; Qwen3-Coder puts
    // `<function=name>` inside, GLM a name followed by `<arg_key>` pairs.
    let tagged = after("<tool_call>").any(|suffix| {
        let call = suffix
            .split("</tool_call>")
            .next()
            .unwrap_or_default()
            .trim();
        call.starts_with('{') || call.starts_with("<function=") || call.contains("<arg_key>")
    });
    if tagged {
        return Some("<tool_call>");
    }
    if after("<function=").any(|suffix| suffix.contains("</function>")) {
        return Some("<function=…>");
    }
    // Mistral: a JSON list, or a name followed by `[ARGS]` in newer models.
    let mistral = after("[TOOL_CALLS]").any(|suffix| {
        let suffix = suffix.trim_start();
        suffix.starts_with(['[', '{']) || suffix.contains("[ARGS]")
    });
    if mistral {
        return Some("[TOOL_CALLS]");
    }
    // Llama 3.1 and later: a JSON call or a built-in tool's `name.call(…)`.
    let python_tag = after("<|python_tag|>").any(|suffix| {
        let suffix = suffix.trim_start();
        suffix.starts_with('{') || suffix.contains(".call(")
    });
    if python_tag {
        return Some("<|python_tag|>");
    }
    [
        ("<｜tool▁calls▁begin｜>", "DeepSeek"),
        ("<｜tool▁call▁begin｜>", "DeepSeek"),
        ("<|tool_calls_section_begin|>", "Kimi"),
        ("<|tool_call_begin|>", "Kimi"),
    ]
    .into_iter()
    .find(|(marker, _)| prose.contains(marker))
    .map(|(_, format)| format)
    .or_else(|| {
        // Markdown reads `<minimax:tool_call>` as a link and drops the brackets.
        (prose.contains("minimax:tool_call") && prose.contains("<invoke ")).then_some("MiniMax")
    })
    .or_else(|| {
        // gpt-oss (Harmony): a message addressed to a function.
        (prose.contains("to=functions.") && prose.contains("<|message|>")).then_some("Harmony")
    })
}
