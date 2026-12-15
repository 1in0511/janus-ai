use crate::{
    domain::changes::{Diff, LineKind},
    ui::theme::{self, code_font_size},
};
use eframe::egui;
use std::sync::Arc;

#[cfg(test)]
pub(in crate::ui::content) use crate::ui::theme::{
    DIFF_ADDED_BACKGROUND as ADDED_BACKGROUND, DIFF_ADDED_TEXT as ADDED_TEXT,
    DIFF_REMOVED_BACKGROUND as REMOVED_BACKGROUND, DIFF_REMOVED_TEXT as REMOVED_TEXT,
};
/// How much of the files' text worked out diffs are kept for.
const KEPT_BYTES: usize = 32 * 1024 * 1024;

#[derive(Default)]
struct Kept {
    diffs: std::collections::HashMap<u64, (Arc<Diff>, usize, u64)>,
    bytes: usize,
    clock: u64,
}

/// The lines `after` added to and removed from `before`, kept from frame to frame:
/// egui's frame cache forgets a diff the first frame its reply is out of view, and a
/// long file written anew took tens of milliseconds to compare again, for each file a
/// reply changed, each time the reply came back into view.
pub(super) fn kept(ui: &egui::Ui, before: &str, after: &str) -> Arc<Diff> {
    use std::hash::{Hash, Hasher};
    use std::sync::Mutex;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    // The diff holds a note in the language Janus shows.
    (before, after, crate::i18n::english()).hash(&mut hasher);
    let key = hasher.finish();
    let store = ui.ctx().data_mut(|data| {
        data.get_temp_mut_or_default::<Arc<Mutex<Kept>>>(egui::Id::new("kept-diffs"))
            .clone()
    });
    let lock = || store.lock().unwrap_or_else(|error| error.into_inner());
    {
        let mut kept = lock();
        kept.clock += 1;
        let clock = kept.clock;
        if let Some((diff, _, used)) = kept.diffs.get_mut(&key) {
            *used = clock;
            return diff.clone();
        }
    }
    let diff = Arc::new(Diff::between(before, after));
    let bytes = diff.source.len()
        + diff.lines.len() * std::mem::size_of::<crate::domain::changes::DiffLine>();
    if bytes <= KEPT_BYTES {
        let mut kept = lock();
        while kept.bytes + bytes > KEPT_BYTES {
            let Some(oldest) = kept
                .diffs
                .iter()
                .min_by_key(|(_, (.., used))| *used)
                .map(|(key, _)| *key)
            else {
                break;
            };
            if let Some((_, size, _)) = kept.diffs.remove(&oldest) {
                kept.bytes -= size;
            }
        }
        kept.bytes += bytes;
        let clock = kept.clock;
        kept.diffs.insert(key, (diff.clone(), bytes, clock));
    }
    diff
}

pub(super) fn diff_layout(ui: &egui::Ui, diff: &Diff) -> egui::text::LayoutJob {
    let colors = theme::palette(ui.ctx());
    let mut job = egui::text::LayoutJob::default();
    for line in &diff.lines {
        let color = match line.kind {
            LineKind::Added => colors.diff_added_text(),
            LineKind::Removed => colors.diff_removed_text(),
            LineKind::Context => ui.visuals().text_color(),
        };
        job.append(
            &diff.source[line.range.clone()],
            0.,
            egui::TextFormat::simple(egui::FontId::monospace(code_font_size(ui.ctx())), color),
        );
    }
    job
}

#[cfg(test)]
mod tests {
    use eframe::egui;

    #[test]
    fn a_kept_diff_notes_a_missing_line_break_in_the_language_shown() {
        let context = egui::Context::default();
        let shown = |english| {
            crate::i18n::english_on_this_thread(english);
            let mut source = String::new();
            let _ = context.run(egui::RawInput::default(), |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    source = super::kept(ui, "a", "b").source.clone();
                });
            });
            source
        };
        assert!(shown(false).contains("文件末尾没有换行"));
        // Switched to English, the same change is not shown from the Chinese copy.
        assert!(shown(true).contains("No newline at end of file"));
        crate::i18n::english_on_this_thread(false);
    }
}
