//! What the user is told when a model or its service ends a reply early, and what to do then.
use serde_json::Value;

/// A request Anthropic's service declined, or whose reply it stopped partway, with the
/// `stop_details` it gave, of which each field may be missing. The same model usually
/// declines the same request again, and another one may answer it, except where the model
/// was asked to write out its reasoning: then the request has to change.
pub(super) fn refusal(details: &Value) -> String {
    let field = |name: &str| {
        details[name]
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
    };
    let mut message: String = match field("category") {
        Some("reasoning_extraction") => t!(
            "模型不会在回复中写出自己的思考过程，因此拒绝了这个请求，未执行本轮工具。请去掉消息或指令中要求写出思考过程的部分，然后重试。",
            "The model does not write out its own reasoning, so it declined this request and no tools were run this turn. Take out what asks for it in the message or the instructions, then retry."
        )
        .into(),
        category => {
            let about = category
                .map(|category| tf!("（{}）", " ({})", topic(category)))
                .unwrap_or_default();
            tf!(
                "模型拒绝了这个请求{about}，未执行本轮工具。可以换一种说法，或换一个模型，然后重试。",
                "The model declined this request{about}, so no tools were run this turn. Rephrase it or pick another model, then retry."
            )
        }
    };
    if let Some(explanation) = field("explanation") {
        message.push_str(&tf!(
            "服务的说明：{explanation}",
            " The service says: {explanation}"
        ));
    }
    message
}

/// What a category of declined requests is about; one not known here is named as it is.
fn topic(category: &str) -> &str {
    match category {
        "cyber" => t!("网络安全", "cybersecurity"),
        "bio" => t!("生物", "biology"),
        "cryptanalysis" => t!("密码破解", "breaking cryptography"),
        "frontier_llm" => t!("前沿大模型研发", "building frontier models"),
        "general_harms" => t!("可能有害的内容", "possibly harmful content"),
        category => category,
    }
}

/// A reply the service's content filter stopped.
pub(super) fn filtered(reason: &str) -> String {
    tf!(
        "模型服务的内容过滤中断了输出（finish_reason={reason}），本轮未完成，未执行本轮工具。可以换一种说法，或换一个模型，然后重试。",
        "The model service's content filter stopped the reply (finish_reason={reason}), so this turn is incomplete and no tools were run. Rephrase the request or pick another model, then retry."
    )
}

/// A reply that ended for a reason Janus does not know, or that says to discard it.
pub(super) fn unknown(reason: &str) -> String {
    tf!(
        "模型服务以 Janus 不认识的原因结束了回复（finish_reason={reason}），未执行本轮工具。请重试；如果仍然这样，请换一个模型。",
        "The model service ended the reply for a reason Janus does not know (finish_reason={reason}), so no tools were run this turn. Retry, or pick another model if it keeps happening."
    )
}

/// A request Google's service did not take.
pub(super) fn blocked_by_gemini(reason: &str) -> String {
    tf!(
        "Gemini 拒绝了请求（{reason}）。可以换一种说法，或换一个模型，然后重试。",
        "Gemini rejected the request ({reason}). Rephrase it or pick another model, then retry."
    )
}

/// A reply Google's service ended before it was whole.
pub(super) fn stopped_by_gemini(reason: &str) -> String {
    match reason {
        "SAFETY"
        | "PROHIBITED_CONTENT"
        | "BLOCKLIST"
        | "SPII"
        | "IMAGE_SAFETY"
        | "IMAGE_PROHIBITED_CONTENT"
        | "MODEL_ARMOR"
        | "ESCALATION" => tf!(
            "Gemini 的安全过滤中断了输出（{reason}），未执行本轮工具。可以换一种说法，或换一个模型，然后重试。",
            "Gemini's safety filter stopped the reply ({reason}), so no tools were run this turn. Rephrase the request or pick another model, then retry."
        ),
        "RECITATION" | "IMAGE_RECITATION" => tf!(
            "Gemini 的回复与已有的作品过于相似，因此中断了输出（{reason}），未执行本轮工具。可以要求它用自己的话写，或换一个模型，然后重试。",
            "Gemini stopped because the reply came too close to an existing work ({reason}), so no tools were run this turn. Ask for it in its own words or pick another model, then retry."
        ),
        "LANGUAGE" => tf!(
            "Gemini 不支持回复所用的语言，因此中断了输出（{reason}），未执行本轮工具。请换一种语言或换一个模型，然后重试。",
            "Gemini stopped because it does not support the language of the reply ({reason}), so no tools were run this turn. Use another language or pick another model, then retry."
        ),
        _ => tf!(
            "Gemini 中断了输出（{reason}），未执行本轮工具。请重试；如果仍然这样，请换一个模型。",
            "Gemini cut off the output ({reason}), so no tools were run this turn. Retry, or pick another model if it keeps happening."
        ),
    }
}
