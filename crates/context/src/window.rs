use super::{
    Policy, RoundCost,
    policy::{Limits, MIN_FRAME_TOKENS},
};

/// Maximum weight of a tool result shown inline.
pub const INLINE_BYTES: usize = 32 * 1024;
/// Weight of the earlier request index before per-window scaling.
pub const INDEX_BYTES: usize = 32 * 1024;
/// Even a large group of parallel calls can read at least one page per call.
pub const MIN_SHARE_BYTES: usize = 1024;
/// The latest pictures are kept across tool rounds.
pub const MAX_IMAGES: usize = 4;

/// A configured output cap takes precedence over the provider's default.
/// Some providers request more than the usual quarter-window reserve.
pub fn input_limit(
    window: usize,
    detected: Option<usize>,
    configured: Option<usize>,
    requested: Option<usize>,
) -> usize {
    let reserve = configured.unwrap_or_else(|| Limits::reserve(window, requested.unwrap_or(0)));
    Limits::input(window, detected.unwrap_or(window), reserve)
}

/// Token and transport limits apply together. The tool reserve can be released
/// when even the smallest chat history would otherwise be refused.
pub fn fits(bytes: usize, counted: usize, reserve: usize, input: usize) -> bool {
    Limits::fits(bytes, counted, reserve, input)
}

/// Space available to text files in one message, or to a PDF sent as a file.
pub fn attachment_budget(window: usize) -> usize {
    Limits::three_quarters(window)
}

/// Estimated tokens per token reported by the service. Ignore short samples
/// and leave a tenth of any apparent gain for a possible change of language.
pub fn calibration_sample(estimated: usize, actual: usize) -> Option<f64> {
    if actual == 0 || estimated < 2000 {
        return None;
    }
    let ratio = (estimated as f64 / actual as f64).clamp(0.5, 2.0);
    Some(if ratio > 1.0 {
        (ratio * 0.9).max(1.0)
    } else {
        ratio
    })
}

/// A refusal means the current sample undercounts this request. Disregard
/// any previous discount and count a quarter more on the next attempt.
pub fn refused_tokens(estimate: usize, scale: f64) -> usize {
    let counted = ((estimate as f64 / scale) as usize).max(estimate);
    counted.saturating_add(counted / 4)
}

/// Limits for the fixed part of a workspace frame, before tool results arrive.
/// Byte limits are weighted at four units per estimated token.
#[derive(Clone, Copy)]
pub struct FrameBudget {
    pub tokens: usize,
    pub index_bytes: usize,
    pub recent_bytes: usize,
}

impl FrameBudget {
    pub fn new(input: usize, tools: usize) -> Self {
        let tokens = Limits::frame(input, tools);
        Self {
            tokens,
            // One quarter for the index and half for the last two exchanges.
            index_bytes: tokens.min(INDEX_BYTES),
            recent_bytes: (tokens / 2).clamp(MIN_SHARE_BYTES, INLINE_BYTES),
        }
    }

    pub fn tools_fit(input: usize, tools: usize) -> bool {
        Limits::fits(0, tools, MIN_FRAME_TOKENS, input)
    }

    /// The newest round always stays visible. Give it half a frame, up to
    /// three quarters of what remains after the fixed prefix.
    pub fn round(self, fixed: usize) -> RoundBudget {
        RoundBudget(Limits::round(self.tokens, fixed))
    }
}

#[derive(Clone, Copy)]
pub struct RoundBudget(usize);

impl RoundBudget {
    pub fn share(self, calls: usize) -> usize {
        Limits::allot(INLINE_BYTES, self.0, calls).max(MIN_SHARE_BYTES)
    }
}

/// A field's or file's measured cost and the space left for it in a shared pool.
pub struct Share {
    pub needed: usize,
    pub allowed: usize,
}

/// Pay for short values in full before dividing what remains among long ones.
/// Return shares in input order so the caller can update the values in place.
pub fn fair_shares(sizes: impl Iterator<Item = usize>, budget: usize) -> Vec<Share> {
    let mut shares: Vec<Share> = sizes.map(|needed| Share { needed, allowed: 0 }).collect();
    let mut order: Vec<usize> = (0..shares.len()).collect();
    order.sort_by_key(|&i| shares[i].needed);
    let mut left = budget;
    for (done, &i) in order.iter().enumerate() {
        let share = &mut shares[i];
        share.allowed = Limits::allot(share.needed, left, order.len() - done);
        left -= share.allowed;
    }
    shares
}

/// Counts of the oldest rounds rendered as labels and of those summarized by
/// one reference range. Both move forwards as a request grows.
#[derive(Clone, Copy, Default)]
pub struct Folding {
    pub folded: usize,
    pub terse: usize,
}

impl Folding {
    /// Keep the prefix stable while the current cut fits. On overflow, fold
    /// toward a lower target so the next few rounds can reuse the prefix.
    /// Account for each replacement once, even when labels exceed inline costs.
    pub fn fit<T: RoundCost>(self, fixed: usize, rounds: &[T], budget: usize) -> Self {
        let (folded, terse) = Limits::fold(rounds, fixed, budget, self.folded, self.terse);
        Self { folded, terse }
    }

    /// Advance after a failed packet check or a provider refusal. Once all
    /// earlier rounds are terse, the host can only clip the newest results.
    pub fn further(self, rounds: usize) -> Option<Self> {
        let (folded, terse) = Limits::further(rounds, self.folded, self.terse);
        if folded == self.folded && terse == self.terse {
            return None;
        }
        Some(Self { folded, terse })
    }
}
