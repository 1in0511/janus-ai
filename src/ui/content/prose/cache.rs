use super::tree::Node;
use eframe::egui;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_ENTRIES: usize = 32;

struct Entry {
    source: String,
    nodes: Arc<Vec<Node<'static>>>,
}
#[derive(Default)]
struct Cache {
    entries: VecDeque<Entry>,
    bytes: usize,
}

pub(super) fn nodes(context: &egui::Context, source: &str) -> Arc<Vec<Node<'static>>> {
    let cache = context.data_mut(|data| {
        data.get_temp_mut_or_default::<Arc<Mutex<Cache>>>(egui::Id::new("parsed-markdown-cache"))
            .clone()
    });
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(position) = cache
        .entries
        .iter()
        .position(|entry| entry.source == source)
    {
        let entry = cache.entries.remove(position).unwrap();
        let result = entry.nodes.clone();
        cache.entries.push_front(entry);
        return result;
    }
    let nodes = Arc::new(super::details::parse(source, 0, 0));
    if source.len() <= MAX_BYTES {
        while cache.entries.len() >= MAX_ENTRIES || cache.bytes + source.len() > MAX_BYTES {
            let entry = cache.entries.pop_back().unwrap();
            cache.bytes -= entry.source.len();
        }
        cache.bytes += source.len();
        cache.entries.push_front(Entry {
            source: source.into(),
            nodes: nodes.clone(),
        });
    }
    nodes
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reuses_parsed_content_and_bounds_history() {
        let context = egui::Context::default();
        let first = nodes(&context, "**hello**");
        assert!(Arc::ptr_eq(&first, &nodes(&context, "**hello**")));
        assert!(!Arc::ptr_eq(&first, &nodes(&context, "**changed**")));
        for i in 0..MAX_ENTRIES {
            nodes(&context, &format!("message {i}"));
        }
        assert!(!Arc::ptr_eq(&first, &nodes(&context, "**hello**")));
    }
}
