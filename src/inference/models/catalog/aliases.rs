use crate::domain::model::{ContextSource, ModelContext, ModelContexts, Price};

pub(super) fn exact<'a>(contexts: &'a ModelContexts, name: &str) -> Option<&'a ModelContext> {
    contexts.get(name).or_else(|| {
        let mut matches = contexts
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case(name));
        let (_, first) = matches.next()?;
        matches.next().is_none().then_some(first)
    })
}

pub(super) fn conservative<'a>(
    contexts: impl Iterator<Item = &'a ModelContext>,
) -> Option<ModelContext> {
    let mut window = None;
    let mut input = None;
    // A price is kept only when every match agrees on it.
    let mut price: Option<Price> = None;
    // Images are taken only when every match takes them.
    let mut images = None;
    let mut output = None;
    for context in contexts {
        price = match (window, &price, &context.price) {
            (None, _, price) => price.clone(),
            (Some(_), Some(price), Some(other)) => price.agreed(other),
            _ => None,
        };
        images = match (window, images, context.images) {
            (None, _, images) => images,
            (Some(_), Some(true), Some(true)) => Some(true),
            (Some(_), Some(false), _) | (Some(_), _, Some(false)) => Some(false),
            _ => None,
        };
        window = Some(window.map_or(context.window, |n: u32| n.min(context.window)));
        if let Some(limit) = context.input {
            input = Some(input.map_or(limit, |n: u32| n.min(limit)));
        }
        if let Some(limit) = context.output {
            output = Some(output.map_or(limit, |n: u32| n.min(limit)));
        }
    }
    let mut context = ModelContext::new(
        window? as u64,
        input.map(u64::from),
        ContextSource::ModelsDevAlias,
    )?;
    context.price = price;
    context.images = images;
    context.output = output;
    Some(context)
}

pub(super) fn lookup(contexts: &ModelContexts, name: &str) -> Option<ModelContext> {
    if let Some(context) = exact(contexts, name.trim()) {
        return Some(context.clone());
    }
    let spelling = normalize(name);
    let same_spelling = conservative(
        contexts
            .iter()
            .filter_map(|(key, context)| (normalize(key) == spelling).then_some(context)),
    );
    if same_spelling.is_some() {
        return same_spelling;
    }
    let mut ancestor = spelling.as_str();
    while let Some(base) = parent(ancestor) {
        if let Some(context) = conservative(
            contexts
                .iter()
                .filter_map(|(key, context)| (normalize(key) == base).then_some(context)),
        ) {
            return Some(context);
        }
        ancestor = base;
    }
    let family = family(&spelling);
    conservative(
        contexts.iter().filter_map(|(key, context)| {
            (self::family(&normalize(key)) == family).then_some(context)
        }),
    )
}

fn normalize(name: &str) -> String {
    name.trim()
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .replace(['.', '_'], "-")
}

fn family(mut name: &str) -> &str {
    while let Some(base) = parent(name) {
        name = base;
    }
    name
}

fn parent(name: &str) -> Option<&str> {
    let base = strip_date(name)
        .or_else(|| {
            [
                "-non-thinking",
                "-nothinking",
                "-thinking",
                ":thinking",
                "-reasoning",
                ":reasoning",
                "-latest",
            ]
            .iter()
            .find_map(|suffix| name.strip_suffix(suffix))
        })
        .or_else(|| {
            reasoning_family(name)
                .then(|| {
                    ["-minimal", "-low", "-medium", "-high", "-xhigh", "-max"]
                        .iter()
                        .find_map(|suffix| name.strip_suffix(suffix))
                })
                .flatten()
        })?;
    // Require a versioned model core. Never infer from a provider or a
    // generic family name such as "deepseek" alone.
    base.bytes()
        .any(|byte| byte.is_ascii_digit())
        .then_some(base)
}

fn reasoning_family(name: &str) -> bool {
    let model = name.rsplit('/').next().unwrap_or(name);
    ["gpt-", "claude-", "o1-", "o3-", "o4-"]
        .iter()
        .any(|prefix| model.starts_with(prefix))
}

fn strip_date(name: &str) -> Option<&str> {
    let (base, tail) = name.rsplit_once(['-', ':'])?;
    if tail.len() == 8 && tail.bytes().all(|byte| byte.is_ascii_digit()) {
        if valid_date(&tail[..4], &tail[4..6], &tail[6..]) {
            return Some(base);
        }
    } else if tail.len() == 4 && tail.bytes().all(|byte| byte.is_ascii_digit()) {
        if valid_date("2000", &tail[..2], &tail[2..]) {
            return Some(base);
        }
    } else if tail.len() == 2 {
        let (before_month, month) = base.rsplit_once('-')?;
        let (model, year) = before_month.rsplit_once('-')?;
        if month.len() == 2 && year.len() == 4 && valid_date(year, month, tail) {
            return Some(model);
        }
    }
    None
}

fn valid_date(year: &str, month: &str, day: &str) -> bool {
    let (Ok(year), Ok(month), Ok(day)) = (
        year.parse::<u32>(),
        month.parse::<u32>(),
        day.parse::<u32>(),
    ) else {
        return false;
    };
    if !(2000..=2099).contains(&year) || !(1..=12).contains(&month) {
        return false;
    }
    let days = match month {
        2 => {
            if year % 4 == 0 {
                29
            } else {
                28
            }
        }
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    (1..=days).contains(&day)
}

pub(super) fn matching_values<'a, T>(
    values: &'a std::collections::BTreeMap<String, T>,
    name: &str,
) -> Vec<&'a T> {
    let exact: Vec<_> = values
        .iter()
        .filter(|(id, _)| id.eq_ignore_ascii_case(name.trim()))
        .map(|(_, value)| value)
        .collect();
    if !exact.is_empty() {
        return exact;
    }
    let spelling = normalize(name);
    let mut ancestor = spelling.as_str();
    loop {
        let matches: Vec<_> = values
            .iter()
            .filter(|(id, _)| normalize(id) == ancestor)
            .map(|(_, value)| value)
            .collect();
        if !matches.is_empty() {
            return matches;
        }
        let Some(base) = parent(ancestor) else {
            break;
        };
        ancestor = base;
    }
    // A dated snapshot can supply capabilities for an undated alias, provided
    // all matching snapshots agree on a usable set of controls.
    values
        .iter()
        .filter(|(id, _)| family(&normalize(id)) == family(&spelling))
        .map(|(_, value)| value)
        .collect()
}
