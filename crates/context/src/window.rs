use super::{
    ItemCost, Policy,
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
/// When one more would be too many, this many stay: dropping a picture changes what a
/// service holds from there on, so several go at once.
pub const KEPT_IMAGES: usize = 2;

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
/// any previous discount and count a quarter more on the next attempt, and at
/// least somewhat more than the `limit` the request was thought to keep to: the
/// same request must not seem to fit again.
pub fn refused_tokens(estimate: usize, scale: f64, limit: usize) -> usize {
    let counted = ((estimate as f64 / scale) as usize).max(estimate);
    let over = |tokens: usize, part: usize| tokens.saturating_add(tokens / part);
    over(counted, 4).max(over(limit, 8))
}

/// Limits for a workspace frame, before any tool result arrives. Byte limits are
/// weighted at four units per estimated token.
#[derive(Clone, Copy)]
pub struct FrameBudget {
    pub tokens: usize,
    /// All the input a request may hold beside the tools.
    usable: usize,
    pub index_bytes: usize,
    pub recent_bytes: usize,
    /// For the lines that folded tool calls leave behind.
    pub label_tokens: usize,
}

/// What the rounds before the newest one keep after a fold. Measured on recorded runs:
/// with this much in view, all but one call in two hundred still see everything they
/// quote from earlier rounds, and more of it costs more than it finds.
const KEEP_TOKENS: usize = 24_000;
/// What they keep when the service holds nothing of the last frame any more and the best
/// of them are picked one by one: two thirds of it then hold more of what gets quoted.
const PICK_TOKENS: usize = 16_000;

impl FrameBudget {
    pub fn new(input: usize, tools: usize) -> Self {
        let tokens = Limits::frame(input, tools);
        Self {
            tokens,
            usable: Limits::usable(input, tools).max(tokens),
            // One quarter for the index and half for the last two exchanges.
            index_bytes: tokens.min(INDEX_BYTES),
            recent_bytes: (tokens / 2).clamp(MIN_SHARE_BYTES, INLINE_BYTES),
            label_tokens: (tokens / 8).clamp(MIN_SHARE_BYTES / 4, INDEX_BYTES / 4),
        }
    }

    pub fn tools_fit(input: usize, tools: usize) -> bool {
        Limits::fits(0, tools, MIN_FRAME_TOKENS, input)
    }

    /// The newest round always stays visible. Give it half a frame, up to
    /// three quarters of what remains after the fixed prefix.
    pub fn round(self, fixed: usize) -> RoundBudget {
        RoundBudget(Limits::round(self.total(fixed), fixed))
    }

    /// The most a frame may take. A request that is long itself, such as a pasted book,
    /// gets room for its work on top of it where the model has it.
    pub fn total(self, fixed: usize) -> usize {
        self.usable
            .min(fixed.saturating_add(self.tokens / 2))
            .max(self.tokens)
    }

    /// What the rounds before the newest may take after a fold. At most half of what is
    /// free, so that several more rounds fit before the next one.
    pub fn keep(self, fixed: usize, newest: usize) -> usize {
        let free = self
            .total(fixed)
            .saturating_sub(fixed.saturating_add(newest));
        KEEP_TOKENS.min(free / 2)
    }

    /// The same when they are picked one by one.
    pub fn pick(self, fixed: usize, newest: usize) -> usize {
        self.keep(fixed, newest).min(PICK_TOKENS)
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

/// What a cached and a newly cached token cost, in thousandths of a plain input token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CachePrice {
    pub read: u32,
    pub write: u32,
}

/// What decides how much of a conversation a frame shows in full, in estimated tokens.
#[derive(Clone, Copy, Debug)]
pub struct Room {
    /// Sent wherever the cut is: the system text and the part already folded.
    pub fixed: usize,
    /// The most a frame may take.
    pub budget: usize,
    /// What the rounds before the newest one may take after a fold.
    pub keep: usize,
    /// What they may take, those of the current request counted, for a round of an
    /// earlier request to stay as well.
    pub carry: usize,
    /// Where the current request starts.
    pub own: usize,
    /// What can be added to the folded part before it is laid out anew, and how much of
    /// it is then sent again.
    pub spare: usize,
    pub relaid: usize,
}

/// Where a frame stops being folded: the items before `at` are shortened, the rest is
/// shown as it happened. It only moves forwards.
///
/// Between two folds a request only adds to the one before, and the service reads the
/// rest from its cache. Older rounds nobody looks at any more stay in it, and every
/// request pays the cached price for them. Folding them makes the service store what
/// follows them again, at the full price. The cut moves once the first has added up to
/// the second, which costs at most twice what knowing the future would.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Cut {
    pub at: usize,
    /// What rounds before the cut take that are shown in full all the same, after the
    /// folded part. They go with the next fold.
    pub aside: usize,
    pub(crate) paid: u128,
}

impl Cut {
    /// A cut set by the host, with nothing paid yet.
    pub fn new(at: usize) -> Self {
        Self::with_aside(at, 0)
    }

    /// The same, with rounds before it that take `aside` shown in full.
    pub fn with_aside(at: usize, aside: usize) -> Self {
        Self { at, aside, paid: 0 }
    }

    /// Plan the next frame of a conversation the service still holds the last one of. A
    /// frame over its budget folds at once, further than usual if it has to; the newest
    /// item always stays.
    pub fn plan<T: ItemCost>(self, items: &[T], room: Room, price: CachePrice) -> Self {
        Limits::plan(items, self, &room, price)
    }

    /// Fold more after a failed size check or a refusal: first the rounds set aside. Once
    /// only the newest item is left, the host can only shorten that one.
    pub fn further(self, items: usize) -> Option<Self> {
        if self.aside > 0 {
            return Some(Self::new(self.at));
        }
        let at = Limits::further(items, self.at);
        (at > self.at).then_some(Self::new(at))
    }
}

/// A round that may be shown in full after the folded part, when everything is sent anew
/// in any case and the rounds need not be the latest ones.
#[derive(Clone, Copy, Debug)]
pub struct Candidate {
    /// What showing it takes.
    pub tokens: usize,
    /// What came after it.
    pub age: usize,
    /// What its kind counts against it, where twice the size counts a hundred.
    pub handicap: i64,
    /// It belongs to an earlier request.
    pub earlier: bool,
}

/// Which rounds to show, by their place in `rounds`, oldest first: `keep` tokens of them
/// at most, and `carry` of those of earlier requests. The nearer, the smaller and the
/// likelier to be needed a round is, the sooner it is taken.
pub fn pick(rounds: &[Candidate], keep: usize, carry: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..rounds.len()).collect();
    order.sort_by_key(|&i| {
        let round = rounds[i];
        (
            Limits::rank(round.age, round.tokens, round.handicap),
            std::cmp::Reverse(i),
        )
    });
    let mut picked = Limits::pick(rounds, &order, keep, carry);
    picked.sort_unstable();
    picked
}

/// How many of the oldest lines to leave out for the rest to fit `room`. When not all
/// fit, half of the room is left free, so that the next folds only add lines.
pub fn left_out(sizes: &[usize], room: usize) -> usize {
    Limits::left_out(sizes, room)
}
