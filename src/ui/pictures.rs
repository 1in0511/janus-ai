//! Pictures in chats stay decoded only while they are in view, give or take a while.
//!
//! egui keeps every image it has decoded until told to forget it, at full size even for
//! a thumbnail, so going through chats with photos and screenshots kept them all in
//! memory for the rest of the run. The pictures a chat draws are noted here, and those
//! not drawn for `KEEP_FOR` are forgotten; drawn again, they load again.
use eframe::egui;
use std::collections::HashMap;

/// How long a picture out of view stays decoded, so scrolling back is instant.
const KEEP_FOR: f64 = 30.;

/// When each picture was last drawn, in egui's input time, and the size it was last
/// shown at, which is kept after it is forgotten.
#[derive(Clone, Default)]
struct Drawn {
    at: HashMap<String, f64>,
    sizes: HashMap<String, egui::Vec2>,
}

fn id() -> egui::Id {
    egui::Id::new("janus-drawn-pictures")
}

/// Notes that the picture at `uri` is drawn in this frame.
pub(crate) fn drawn(context: &egui::Context, uri: &str) {
    let now = context.input(|input| input.time);
    context.data_mut(|data| {
        let drawn = &mut data.get_temp_mut_or_default::<Drawn>(id()).at;
        match drawn.get_mut(uri) {
            Some(at) => *at = now,
            None => {
                drawn.insert(uri.to_owned(), now);
            }
        }
    });
}

/// Notes the size the picture at `uri` was shown at, once loaded.
pub(crate) fn shown(context: &egui::Context, uri: &str, size: egui::Vec2) {
    context.data_mut(|data| {
        let sizes = &mut data.get_temp_mut_or_default::<Drawn>(id()).sizes;
        if sizes.get(uri) != Some(&size) {
            sizes.insert(uri.to_owned(), size);
        }
    });
}

/// The size the picture at `uri` was last shown at: while it loads again, it keeps its
/// room, so what is around it does not jump.
pub(crate) fn last_size(context: &egui::Context, uri: &str) -> Option<egui::Vec2> {
    context.data_mut(|data| {
        data.get_temp_mut_or_default::<Drawn>(id())
            .sizes
            .get(uri)
            .copied()
    })
}

/// Forgets the pictures not drawn for a while. Runs once a frame, after it is drawn.
pub(crate) fn release_unseen(context: &egui::Context) {
    let now = context.input(|input| input.time);
    let stale: Vec<String> = context.data_mut(|data| {
        data.get_temp_mut_or_default::<Drawn>(id())
            .at
            .iter()
            .filter(|(_, at)| now - **at > KEEP_FOR)
            .map(|(uri, _)| uri.clone())
            .collect()
    });
    for uri in stale {
        // A file still being read is left alone: egui's loader expects to find it
        // waiting when the read ends, and panics otherwise.
        if matches!(
            context.try_load_bytes(&uri),
            Ok(egui::load::BytesPoll::Pending { .. })
        ) {
            continue;
        }
        context.data_mut(|data| {
            data.get_temp_mut_or_default::<Drawn>(id()).at.remove(&uri);
        });
        context.forget_image(&uri);
        // egui asks for WebP pictures, which may be animated, by their first frame.
        context.forget_image(&format!("{uri}#0"));
    }
}

#[cfg(test)]
mod tests;
