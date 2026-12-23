use super::{Context, budget};
use crate::{
    agent::{Event, tools::Interaction},
    domain::{
        Message, Role, Settings,
        context::{Content, ContextUsage, Frame, Part, UsageSource},
    },
    inference::Turn,
};
use janus_context::TextSize;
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

    /// What the next call sends: the last request asks, everything else came before.
    pub(super) fn frame(&self, scale: f64) -> Frame {
        let asked = (self.messages.iter())
            .rposition(|message| message.role == Role::User)
            .unwrap_or(0);
        plain_frame(&self.messages, asked, (0, 0), 1, scale)
    }

    pub(super) fn publish_usage(
        &self,
        settings: &Settings,
        tokens: usize,
        source: UsageSource,
        frame: &Frame,
    ) {
        let usage = ContextUsage::new(settings, tokens as u64, source);
        publish(self.interaction, usage.with_frame(frame.clone()));
    }

    pub(super) fn completed_usage(
        &self,
        settings: &Settings,
        turn: &Turn,
        estimate: usize,
        frame: Frame,
    ) {
        let usage = turn_usage(settings, turn, estimate, self.observed.is_some());
        publish(self.interaction, usage.with_frame(frame));
    }
}

/// What a chat without a folder sends, in sizes: the conversation as it was said. The
/// current request is the message at `asked`; what follows it are its calls so far.
pub(in crate::agent) fn plain_frame(
    messages: &[Message],
    asked: usize,
    tools: (usize, usize),
    round: usize,
    scale: f64,
) -> Frame {
    let mut parts = [
        (Content::Tools, tools.0, tools.1),
        (Content::Instructions, 0, 0),
        (Content::Earlier, 0, 0),
        (Content::Request, 0, 0),
        (Content::Steps, 0, 0),
    ];
    for (i, message) in messages.iter().enumerate() {
        let (part, count) = match (&message.role, i.cmp(&asked)) {
            (Role::System, _) => (1, 1),
            (Role::User, std::cmp::Ordering::Less) => (2, 1),
            (_, std::cmp::Ordering::Less) => (2, 0),
            (_, std::cmp::Ordering::Equal) => (3, 1),
            (..) => (4, message.replay.as_ref().map_or(0, |r| r.turn.calls.len())),
        };
        parts[part].1 += count;
        parts[part].2 += message_tokens(message);
    }
    let parts = parts.map(|(content, count, tokens)| Part {
        content,
        count,
        tokens: (tokens as f64 / scale) as u64,
    });
    Frame::new(round, parts)
}

fn message_tokens(message: &Message) -> usize {
    let text = |text: &str| budget::text_tokens(text);
    let replay = message.replay.as_ref().map_or(0, |replay| {
        let calls = replay.turn.calls.iter().map(|call| text(&call.arguments));
        let results = replay.results.iter().map(|result| text(result));
        calls.chain(results).sum()
    });
    let pictures = message.attachments.iter().filter(|file| file.is_image());
    text(&message.content) + replay + pictures.count() * budget::IMAGE_TOKENS + 8
}

/// Tells the meter of the chat what its context now takes.
pub(in crate::agent) fn publish(interaction: Option<&Interaction>, usage: ContextUsage) {
    if let Some(interaction) = interaction {
        (interaction.emit)(Event::ContextUsage {
            chat: interaction.chat,
            request: interaction.request,
            usage,
        });
    }
}

/// What a request about to go out is expected to take: the meter would otherwise show
/// the last request's figure, or nothing, until the first answer is in.
pub(in crate::agent) fn expected_usage(
    settings: &Settings,
    estimate: usize,
    scale: f64,
) -> ContextUsage {
    let tokens = (estimate as f64 / scale) as u64;
    ContextUsage::new(settings, tokens, UsageSource::Estimated)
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
    output: Cell<TextSize>,
    last: Cell<Instant>,
}

impl StreamUsage {
    pub(super) fn new(input: usize) -> Self {
        Self {
            input,
            output: Cell::new(TextSize::default()),
            last: Cell::new(Instant::now()),
        }
    }

    pub(super) fn delta(&self, text: &str) -> Option<usize> {
        self.output.set(self.output.get().append(text));
        if self.last.get().elapsed() < Duration::from_millis(150) {
            return None;
        }
        self.last.set(Instant::now());
        Some(self.tokens())
    }

    pub(super) fn tokens(&self) -> usize {
        self.input.saturating_add(self.output.get().tokens())
    }
}
