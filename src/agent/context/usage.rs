use super::{Context, budget};
use crate::{
    agent::Event,
    domain::{
        Settings,
        context::{ContextUsage, UsageSource},
    },
    inference::Turn,
};
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

impl Context<'_> {
    pub(super) fn usage_source(&self) -> UsageSource {
        if self.observed.is_some() {
            UsageSource::Calibrated
        } else {
            UsageSource::Estimated
        }
    }

    pub(super) fn publish_usage(&self, settings: &Settings, tokens: usize, source: UsageSource) {
        if let Some(interaction) = self.interaction {
            (interaction.emit)(Event::ContextUsage {
                chat: interaction.chat,
                request: interaction.request,
                usage: ContextUsage::new(settings, tokens as u64, source),
            });
        }
    }

    pub(super) fn completed_usage(&self, settings: &Settings, turn: &Turn, estimate: usize) {
        if let Some(interaction) = self.interaction {
            (interaction.emit)(Event::ContextUsage {
                chat: interaction.chat,
                request: interaction.request,
                usage: turn_usage(settings, turn, estimate, self.observed.is_some()),
            });
        }
    }
}

pub(in crate::agent) fn turn_usage(
    settings: &Settings,
    turn: &Turn,
    estimate: usize,
    calibrated: bool,
) -> ContextUsage {
    let routed;
    let settings = if let Some(service) = turn
        .service_id
        .and_then(|id| settings.services().find(|s| s.id == id))
    {
        routed = settings.routed_to(service, &settings.model);
        &routed
    } else {
        settings
    };
    let input = turn.usage.input_tokens();
    let output = turn.usage.output_context_tokens();
    if input.is_some() && output.is_some() {
        return ContextUsage::new(
            settings,
            turn.usage.context_tokens().unwrap(),
            UsageSource::Reported,
        );
    }
    let generated = output.map_or_else(
        || {
            budget::text_tokens(&turn.text)
                + budget::text_tokens(turn.reasoning_content.as_deref().unwrap_or(&turn.thinking))
                + turn
                    .calls
                    .iter()
                    .map(|call| {
                        budget::text_tokens(&call.name) + budget::text_tokens(&call.arguments) + 16
                    })
                    .sum::<usize>()
        },
        |tokens| tokens as usize,
    );
    let tokens = input
        .map_or(estimate, |n| n as usize)
        .saturating_add(generated);
    let source = if input.is_some() || output.is_some() || calibrated {
        UsageSource::Calibrated
    } else {
        UsageSource::Estimated
    };
    ContextUsage::new(settings, tokens as u64, source)
}

/// Incremental visible-output estimate. No history copies or per-token requests.
/// Reasoning and tool arguments are included when the completed turn arrives.
pub(super) struct StreamUsage {
    input: usize,
    bytes: Cell<usize>,
    non_ascii: Cell<usize>,
    last: Cell<Instant>,
}

impl StreamUsage {
    pub(super) fn new(input: usize) -> Self {
        Self {
            input,
            bytes: Cell::new(0),
            non_ascii: Cell::new(0),
            last: Cell::new(Instant::now()),
        }
    }

    pub(super) fn delta(&self, text: &str) -> Option<usize> {
        self.bytes.set(self.bytes.get().saturating_add(text.len()));
        self.non_ascii.set(
            self.non_ascii
                .get()
                .saturating_add(text.chars().filter(|c| !c.is_ascii()).count()),
        );
        if self.last.get().elapsed() < Duration::from_millis(150) {
            return None;
        }
        self.last.set(Instant::now());
        Some(self.tokens())
    }

    pub(super) fn tokens(&self) -> usize {
        self.input
            .saturating_add(self.bytes.get().div_ceil(4))
            .saturating_add(self.non_ascii.get())
    }
}
