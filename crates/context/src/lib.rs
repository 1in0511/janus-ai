//! The deterministic part of Janus's context builder. The host owns the messages,
//! provider encoding and usage samples. Only sizes and text enter this crate.
#![forbid(unsafe_code)]

mod history;
#[path = "policy.rt"]
mod policy;
mod text;
mod window;

pub use history::*;
pub use text::*;
pub use window::*;

/// What one item of a conversation (a request, a round of tool calls, a reply) takes in
/// full and folded. Read-only while a frame is planned.
pub trait ItemCost {
    fn inline_tokens(&self) -> usize;
    fn folded_tokens(&self) -> usize;
    /// What it adds to the folded part when it is put at the end of that: more than it
    /// takes there once the part is laid out anew.
    fn appended_tokens(&self) -> usize;
}

trait Policy {
    fn reserve(window: usize, requested: usize) -> usize;
    fn input(window: usize, detected: usize, reserve: usize) -> usize;
    fn fits(bytes: usize, tokens: usize, reserve: usize, limit: usize) -> bool;
    /// The input left beside the tools, less a tenth for estimation error.
    fn usable(input: usize, tools: usize) -> usize;
    fn frame(input: usize, tools: usize) -> usize;
    fn round(tokens: usize, fixed: usize) -> usize;
    fn allot(need: usize, left: usize, pending: usize) -> usize;
    fn floor(text: &str, offset: usize) -> usize;
    fn ceil(text: &str, offset: usize) -> usize;
    fn three_quarters(tokens: usize) -> usize;
    /// The first item kept in full once the older ones are folded.
    fn boundary<T: ItemCost>(items: &[T], cut: usize, room: &Room) -> usize;
    /// What folding an item takes out of a frame.
    fn saving<T: ItemCost>(item: &T) -> usize;
    /// The next cut, while the service still holds the frame of `from`.
    fn plan<T: ItemCost>(items: &[T], from: Cut, room: &Room, price: CachePrice) -> Cut;
    /// How soon a round comes when the best are picked, the lowest first: by its age and
    /// its size, both in doublings, and what the host adds for what it holds.
    fn rank(age: usize, tokens: usize, handicap: i64) -> i64;
    /// How often one has to be doubled to come to `n`, a hundredfold.
    fn doublings(n: usize) -> i64;
    /// The candidates that fit when they are tried in `order`.
    fn pick(rounds: &[Candidate], order: &[usize], keep: usize, carry: usize) -> Vec<usize>;
    fn further(items: usize, cut: usize) -> usize;
    /// How many of the oldest lines go for the rest to fit.
    fn left_out(sizes: &[usize], room: usize) -> usize;
}

#[cfg(test)]
mod tests;
