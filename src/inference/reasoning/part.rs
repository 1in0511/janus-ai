#[derive(Default)]
pub(super) struct Part {
    pub text: String,
    pub dirty: Option<usize>,
}

impl Part {
    pub(super) fn append(&mut self, text: &str) {
        if !text.is_empty() {
            self.dirty = Some(self.dirty.unwrap_or(self.text.len()));
            self.text.push_str(text);
        }
    }

    pub(super) fn replace(&mut self, text: &str) -> usize {
        if self.text == text {
            return 0;
        }
        let added = text.len().saturating_sub(self.text.len());
        let mut prefix = self
            .text
            .bytes()
            .zip(text.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        while !text.is_char_boundary(prefix) {
            prefix -= 1;
        }
        self.dirty = Some(self.dirty.map_or(prefix, |old| old.min(prefix)));
        self.text.clear();
        self.text.push_str(text);
        added
    }
}
