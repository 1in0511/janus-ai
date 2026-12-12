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
    pub usage: TokenUsage,
    pub finish_reason: Option<String>,
}

impl Turn {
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
                _ => {}
            }
        }
        let raw_call = ["<｜DSML｜", "<|DSML|"].iter().any(|marker| {
            prose.split(marker).skip(1).any(|suffix| {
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
        if raw_call {
            return Err(t!("模型服务将 DSML 工具调用作为普通文本返回，未执行本轮工具。请检查模型服务的工具调用兼容性；停用或卸载的工具不会执行。", "The model service returned DSML tool calls as plain text, so no tools were run this turn. Check the service's tool call compatibility; disabled or uninstalled tools are not run.").into());
        }
        Ok(())
    }

    pub(super) fn validate(mut self) -> Result<Self> {
        match self.finish_reason.as_deref() {
            Some("context_window_exceeded") => {
                return Err(tf!(
                    "模型上下文窗口超限（context_window_exceeded），未执行本轮工具。 {}",
                    "The model's context window was exceeded (context_window_exceeded), so no tools were run this turn. {}",
                    super::errors::CONTEXT_LIMIT_TAG
                ));
            }

            Some("length") => {
                return Err(t!("模型输出达到长度限制（finish_reason=length），本轮未完成，未执行本轮工具；已保留收到的文本，可继续或调整模型输出限制。", "The model output hit the length limit (finish_reason=length), so this turn is incomplete and no tools were run; the received text is kept, and you can continue or raise the output limit.").into());
            }
            Some(reason @ ("content_filter" | "insufficient_system_resource" | "pause_turn")) => {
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
            _ => {}
        }
        // A call to a tool that takes no parameters may stream no arguments at all, as
        // Claude does with an empty first delta.
        for call in &mut self.calls {
            if call.arguments.trim().is_empty() {
                call.arguments = "{}".into();
            }
        }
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
