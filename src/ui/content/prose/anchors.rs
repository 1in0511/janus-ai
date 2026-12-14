use super::tree::Node;
use eframe::egui::{self, Id, Rect};
use pulldown_cmark::Event;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
};

pub(super) struct Document {
    id: Id,
    footnotes: HashMap<String, usize>,
    references: RefCell<HashSet<String>>,
}

impl Document {
    pub(super) fn new(id: Id, nodes: &[Node<'_>]) -> Self {
        fn collect(nodes: &[Node<'_>], labels: &mut HashMap<String, usize>) {
            for node in nodes {
                if let Event::FootnoteReference(label) = &node.event {
                    let number = labels.len() + 1;
                    labels.entry(label.to_string()).or_insert(number);
                }
                collect(&node.children, labels);
            }
        }
        let mut footnotes = HashMap::new();
        collect(nodes, &mut footnotes);
        Self {
            id,
            footnotes,
            references: Default::default(),
        }
    }

    /// What a run of text starting at `offset` in the source is known by.
    pub(super) fn text_at(&self, offset: usize) -> Id {
        self.id.with(("text-run", offset))
    }

    pub(super) fn number(&self, label: &str) -> String {
        self.footnotes
            .get(label)
            .map(usize::to_string)
            .unwrap_or_else(|| label.into())
    }

    pub(super) fn register(&self, ui: &egui::Ui, target: &str, rect: Rect) {
        ui.data_mut(|data| data.insert_temp(self.id.with(target), rect));
    }

    pub(super) fn reference(&self, ui: &egui::Ui, label: &str, rect: Rect) {
        if self.references.borrow_mut().insert(label.into()) {
            self.register(ui, &format!("fnref-{label}"), rect);
        }
    }

    pub(super) fn follow(&self, ui: &egui::Ui, target: &str) {
        if let Some(rect) = ui.data(|data| data.get_temp::<Rect>(self.id.with(target))) {
            ui.scroll_to_rect(rect, Some(egui::Align::Min));
        }
    }
}

pub(super) fn slug(text: &str) -> String {
    text.to_lowercase()
        .split_whitespace()
        .map(|word| {
            word.chars()
                .filter(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_'))
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("-")
}
