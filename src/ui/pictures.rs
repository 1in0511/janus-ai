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

/// When each picture was last drawn, in egui's input time.
#[derive(Clone, Default)]
struct Drawn(HashMap<String, f64>);

fn id() -> egui::Id {
    egui::Id::new("janus-drawn-pictures")
}

/// Notes that the picture at `uri` is drawn in this frame.
pub(crate) fn drawn(context: &egui::Context, uri: &str) {
    let now = context.input(|input| input.time);
    context.data_mut(|data| {
        let drawn = &mut data.get_temp_mut_or_default::<Drawn>(id()).0;
        match drawn.get_mut(uri) {
            Some(at) => *at = now,
            None => {
                drawn.insert(uri.to_owned(), now);
            }
        }
    });
}

/// Forgets the pictures not drawn for a while. Runs once a frame, after it is drawn.
pub(crate) fn release_unseen(context: &egui::Context) {
    let now = context.input(|input| input.time);
    let stale: Vec<String> = context.data_mut(|data| {
        let drawn = &mut data.get_temp_mut_or_default::<Drawn>(id()).0;
        let stale: Vec<String> = drawn
            .iter()
            .filter(|(_, at)| now - **at > KEEP_FOR)
            .map(|(uri, _)| uri.clone())
            .collect();
        for uri in &stale {
            drawn.remove(uri);
        }
        stale
    });
    for uri in stale {
        context.forget_image(&uri);
    }
}

#[cfg(test)]
mod tests;
