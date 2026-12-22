//! A page of a tool's results, no more of them than one answer is shown whole with.
use serde_json::Value;

/// Most the entries of a page weigh. An answer is shown whole up to 32 KiB; a longer one
/// loses its middle, with nothing to ask for the rest by.
const WEIGHT: usize = 24 * 1024;

pub(super) struct Page {
    pub entries: Vec<Value>,
    weight: usize,
    limit: usize,
}

impl Page {
    pub(super) fn of(limit: usize) -> Self {
        Self {
            entries: Vec::new(),
            weight: 0,
            limit,
        }
    }

    /// Adds `entry`, unless the page is full. The first is taken whatever it weighs, so
    /// that reading page by page always gets on.
    pub(super) fn add(&mut self, entry: Value) -> bool {
        let weight = janus_context::weight(&entry.to_string()) + 1;
        if self.room() == 0 || !self.entries.is_empty() && self.weight + weight > WEIGHT {
            return false;
        }
        self.weight += weight;
        self.entries.push(entry);
        true
    }

    /// How many more entries the page takes at most.
    pub(super) fn room(&self) -> usize {
        self.limit - self.entries.len()
    }
}
