//! The deterministic part of Janus's context builder. The host owns the messages,
//! provider encoding and usage samples. Only sizes and text enter this crate.
//!
//! Cargo and Rattle compile the same implementations. The Rattle crate root
//! (`lib.rt`) adds contracts to this interface and loads the same tests.
#![forbid(unsafe_code)]

mod history;
#[path = "policy.rt"]
mod policy;
mod text;
mod window;

pub use history::*;
pub use text::*;
pub use window::*;

/// The two cached sizes of a completed round. Read-only for the duration of a fit.
pub trait RoundCost {
    fn inline_tokens(&self) -> usize;
    fn folded_tokens(&self) -> usize;
}

trait Policy {
    fn reserve(window: usize, requested: usize) -> usize;
    fn input(window: usize, detected: usize, reserve: usize) -> usize;
    fn fits(bytes: usize, tokens: usize, reserve: usize, limit: usize) -> bool;
    fn frame(input: usize, tools: usize) -> usize;
    fn round(tokens: usize, fixed: usize) -> usize;
    fn allot(need: usize, left: usize, pending: usize) -> usize;
    fn floor(text: &str, offset: usize) -> usize;
    fn ceil(text: &str, offset: usize) -> usize;
    fn three_quarters(tokens: usize) -> usize;
    fn target(fixed: usize, budget: usize) -> usize;
    fn fold<T: RoundCost>(
        rounds: &[T],
        fixed: usize,
        budget: usize,
        folded: usize,
        terse: usize,
    ) -> (usize, usize);
    fn further(rounds: usize, folded: usize, terse: usize) -> (usize, usize);
}

#[cfg(test)]
mod tests;
