use crate::inference::native::{
    model::Api,
    reasoning::{ReasoningEffort, ReasoningKind, ReasoningProfile},
};
use serde_json::Value;

pub(crate) fn profile(model: &Value, api: Api) -> Option<ReasoningProfile> {
    use ReasoningEffort::*;
    use ReasoningKind::*;
    let ordered = [Off, Minimal, Low, Medium, High, Xhigh, Max];
    // OpenRouter names the level a model thinks at when none is asked for. "none" stands
    // for a model that thinks only on request, not for a level to start at.
    let default = model
        .pointer("/reasoning/default_effort")
        .and_then(|value| ordered[1..].iter().find(|level| value == level.value()));
    let (kind, levels) = if let Some(values) = model
        .pointer("/reasoning/supported_efforts")
        .and_then(Value::as_array)
    {
        let mandatory = model
            .pointer("/reasoning/mandatory")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        (
            OpenRouter,
            ordered
                .into_iter()
                .filter(|level| {
                    (!mandatory || *level != Off) && values.iter().any(|v| v == level.value())
                })
                .collect::<Vec<_>>(),
        )
    } else if api == Api::Anthropic {
        let thinking = model.pointer("/capabilities/thinking")?;
        let supports = |name: &str| {
            thinking
                .pointer(&format!("/types/{name}/supported"))
                .and_then(Value::as_bool)
                == Some(true)
        };
        let adaptive = supports("adaptive");
        let kind = if adaptive {
            AnthropicAdaptive
        } else {
            AnthropicBudget
        };
        let mut levels = Vec::new();
        if supports("disabled") {
            levels.push(Off);
        }
        if adaptive {
            for level in [Low, Medium, High, Xhigh, Max] {
                if model
                    .pointer(&format!("/capabilities/effort/{}/supported", level.value()))
                    .and_then(Value::as_bool)
                    == Some(true)
                {
                    levels.push(level);
                }
            }
            if levels.iter().all(|level| *level == Off) {
                levels.push(On);
            }
        } else if supports("enabled") {
            levels.extend([Low, Medium, High]);
        }
        (kind, levels)
    } else {
        return None;
    };
    Some(ReasoningProfile {
        kind,
        levels,
        budget: None,
        controls: Default::default(),
        default: default.copied(),
    })
}
