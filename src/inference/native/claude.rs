//! What Anthropic's models do differently from one another, by their names.

/// The parts of a model's name.
fn parts(name: &str) -> impl Iterator<Item = &str> {
    name.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
}

/// Whether `model` is one of Anthropic's, by its name.
pub(crate) fn named(model: &str) -> bool {
    parts(&model.to_ascii_lowercase()).any(|part| part == "claude")
}

/// The family and version in `model`'s name, however a service writes it: with hyphens or
/// points, a vendor in front, a date behind, or, as the oldest have it, the version first.
fn version(model: &str) -> Option<(String, (u32, u32))> {
    let name = model.to_ascii_lowercase();
    let mut parts = parts(&name);
    parts.find(|part| *part == "claude")?;
    let mut family = None;
    let mut numbers = Vec::new();
    for part in parts {
        match part.parse::<u32>() {
            // A date is longer.
            Ok(number) if part.len() <= 2 && numbers.len() < 2 => numbers.push(number),
            Err(_) if family.is_none() => family = Some(part.to_owned()),
            _ => break,
        }
    }
    let major = *numbers.first()?;
    Some((family?, (major, numbers.get(1).copied().unwrap_or(0))))
}

/// Whether `model` refuses thinking sent back outside the conversation it was written in.
pub(super) fn checks_thinking(model: &str) -> bool {
    version(model).is_some_and(|(family, version)| {
        version
            >= match family.as_str() {
                "fable" | "mythos" => (5, 1),
                _ => (5, 5),
            }
    })
}

/// The beta that shows what these models write between their tool calls.
pub(crate) const UPDATES_BETA: &str = "thinking-display-updates-2026-08-18";

/// Whether `model` writes its notes between tool calls as thinking, which shows as such
/// only when asked for with `UPDATES_BETA`.
pub(crate) fn writes_updates(model: &str) -> bool {
    version(model).is_some_and(|(family, version)| match family.as_str() {
        "fable" => version >= (5, 0),
        "mythos" => version >= (5, 1),
        "opus" | "sonnet" => version >= (5, 5),
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_read_from_the_names_services_use() {
        for (model, family, number) in [
            ("claude-opus-5-5", "opus", (5, 5)),
            ("claude-opus-5-5-20260918", "opus", (5, 5)),
            ("claude-opus-5-20260401", "opus", (5, 0)),
            ("anthropic/claude-opus-5.6:beta", "opus", (5, 6)),
            ("us.anthropic.claude-sonnet-5-5-v1:0", "sonnet", (5, 5)),
            ("us.anthropic.claude-sonnet-5-v1:0", "sonnet", (5, 0)),
            ("Claude-Haiku-4-5@20251001", "haiku", (4, 5)),
            ("claude-fable-5", "fable", (5, 0)),
            ("claude-3-5-sonnet-20241022", "sonnet", (3, 5)),
            ("claude-3-opus-20240229", "opus", (3, 0)),
        ] {
            assert_eq!(version(model), Some((family.to_owned(), number)), "{model}");
        }
        for model in ["claude-opus-latest", "claude-mythos-preview", "gpt-5.5", ""] {
            assert_eq!(version(model), None, "{model}");
        }
    }

    #[test]
    fn thinking_is_checked_from_the_versions_the_documentation_names() {
        for model in [
            "claude-fable-5-1",
            "claude-fable-5-2",
            "claude-mythos-5-1",
            "claude-mythos-5-2",
            "claude-opus-5-5",
            "claude-opus-5-6",
            "claude-sonnet-5-5",
            "anthropic/claude-sonnet-5.6",
            "claude-haiku-5-5",
            "claude-opus-6",
        ] {
            assert!(checks_thinking(model), "{model}");
        }
        for model in [
            "claude-fable-5",
            "claude-mythos-5",
            "claude-mythos-preview",
            "claude-opus-5",
            "claude-opus-5-20260401",
            "claude-sonnet-5",
            "claude-opus-4-8",
            "claude-sonnet-4-6",
            "claude-haiku-4-5",
            "claude-3-7-sonnet-20250219",
            "MiniMax-M3",
        ] {
            assert!(!checks_thinking(model), "{model}");
        }
    }
}
