//! Pictures in chats stay decoded only while they are in view, give or take a while.
//!
//! egui keeps every image it has decoded until told to forget it, at full size even for
//! a thumbnail, so going through chats with photos and screenshots kept them all in
//! memory for the rest of the run. The pictures a chat draws are noted here, and those
//! not drawn for `KEEP_FOR` are forgotten; drawn again, they load again.
use eframe::egui;
use egui::load::{SizeHint, SizedTexture, TextureLoadResult, TexturePoll};
use std::{
    borrow::Cow,
    collections::HashMap,
    sync::{Arc, Mutex},
};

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

/// egui's loaders for pictures, with textures that fit the graphics card.
pub(crate) fn install(context: &egui::Context) {
    egui_extras::install_image_loaders(context);
    // Tried before egui's own, which is never reached.
    context.add_texture_loader(Arc::new(Fitted::default()));
    context.add_image_loader(Arc::new(Thumbnails::default()));
}

const THUMBNAIL: &str = "thumbnail://";
/// The shorter side of a thumbnail, in pixels: a card is 120 points wide at most, and a
/// pixel a point is doubled on a sharp screen.
const THUMBNAIL_SIDE: f32 = 256.;

/// The address of a small copy of the picture at `source`, made away from the window,
/// when it is of a kind this can make one of.
pub(crate) fn thumbnail(source: &str, media_type: &str) -> Option<String> {
    matches!(
        media_type,
        "image/png" | "image/jpeg" | "image/webp" | "image/bmp" | "image/tiff" | "image/x-icon"
    )
    .then(|| format!("{THUMBNAIL}{source}"))
}

/// Small copies of pictures attached to messages. egui decodes a picture where it is
/// drawn and keeps it at full size: a phone photo held up the window for 60 ms each time
/// its card was shown, and kept about 100 MB for a card 120 points wide. These are made
/// on a thread of their own, and only the small copy is kept.
/// A small copy by its address, or why it could not be made.
type Made = HashMap<String, Result<Arc<egui::ColorImage>, String>>;

#[derive(Default)]
struct Thumbnails {
    made: Arc<Mutex<Made>>,
    making: Arc<Mutex<std::collections::HashSet<String>>>,
}

impl egui::load::ImageLoader for Thumbnails {
    fn id(&self) -> &str {
        egui::generate_loader_id!(Thumbnails)
    }

    fn load(&self, context: &egui::Context, uri: &str, _: SizeHint) -> egui::load::ImageLoadResult {
        use egui::load::{BytesPoll, ImagePoll, LoadError};
        let Some(source) = uri.strip_prefix(THUMBNAIL) else {
            return Err(LoadError::NotSupported);
        };
        // A copy is finished under this lock, so it is never made twice.
        let mut making = self.making.lock().unwrap_or_else(|e| e.into_inner());
        match self.made.lock().unwrap_or_else(|e| e.into_inner()).get(uri) {
            Some(Ok(image)) => {
                return Ok(ImagePoll::Ready {
                    image: image.clone(),
                });
            }
            Some(Err(error)) => return Err(LoadError::Loading(error.clone())),
            None => {}
        }
        if making.contains(uri) {
            return Ok(ImagePoll::Pending { size: None });
        }
        let bytes = match context.try_load_bytes(source)? {
            BytesPoll::Pending { size } => return Ok(ImagePoll::Pending { size }),
            BytesPoll::Ready { bytes, .. } => bytes,
        };
        making.insert(uri.to_owned());
        let (made, making) = (self.made.clone(), self.making.clone());
        let (context, uri, source) = (context.clone(), uri.to_owned(), source.to_owned());
        std::thread::spawn(move || {
            let image = crate::crash::guarded(
                || small_copy(&bytes),
                || Err(t!("无法读取图片", "The picture could not be read").into()),
            );
            let mut making = making.lock().unwrap_or_else(|e| e.into_inner());
            made.lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(uri.clone(), image.map(Arc::new));
            making.remove(&uri);
            drop(making);
            // The file's bytes were read only for this.
            if source.starts_with("file://") {
                for loader in context.loaders().bytes.lock().iter() {
                    loader.forget(&source);
                }
            }
            context.request_repaint();
        });
        Ok(ImagePoll::Pending { size: None })
    }

    fn forget(&self, uri: &str) {
        self.made
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(uri);
    }

    fn forget_all(&self) {
        self.made.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    fn byte_size(&self) -> usize {
        self.made
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter_map(|image| image.as_ref().ok())
            .map(|image| image.pixels.len() * 4)
            .sum()
    }
}

/// The picture in `bytes`, its shorter side scaled down to `THUMBNAIL_SIDE` and its
/// longer one kept within a texture.
fn small_copy(bytes: &[u8]) -> Result<egui::ColorImage, String> {
    let image = image::load_from_memory(bytes).map_err(|error| error.to_string())?;
    let (width, height) = (image.width() as f32, image.height() as f32);
    let scale = (THUMBNAIL_SIDE / width.min(height).max(1.))
        .min(2048. / width.max(height))
        .min(1.);
    let image = if scale < 1. {
        image.resize_exact(
            ((width * scale).round() as u32).max(1),
            ((height * scale).round() as u32).max(1),
            image::imageops::FilterType::Triangle,
        )
    } else {
        image
    };
    let size = [image.width() as usize, image.height() as usize];
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        size,
        image.to_rgba8().as_raw(),
    ))
}

/// egui's texture loader, except that a picture wider or taller than the graphics card
/// takes is scaled down to fit: egui hands it on as it is, and the renderer then stops
/// the app. A picture in a reply, such as a full-page screenshot or one a model points
/// at, can be that large, and the chat that holds it would close the window whenever it
/// is shown.
#[derive(Default)]
struct Fitted {
    textures: Mutex<HashMap<(Cow<'static, str>, egui::TextureOptions), egui::TextureHandle>>,
}

impl egui::load::TextureLoader for Fitted {
    fn id(&self) -> &str {
        egui::generate_loader_id!(Fitted)
    }

    fn load(
        &self,
        context: &egui::Context,
        uri: &str,
        options: egui::TextureOptions,
        size_hint: SizeHint,
    ) -> TextureLoadResult {
        let mut textures = self.textures.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(handle) = textures.get(&(Cow::Borrowed(uri), options)) {
            return Ok(TexturePoll::Ready {
                texture: SizedTexture::from_handle(handle),
            });
        }
        let side = context.input(|input| input.max_texture_side);
        let image = match context.try_load_image(uri, bounded(size_hint, side))? {
            egui::load::ImagePoll::Pending { size } => return Ok(TexturePoll::Pending { size }),
            egui::load::ImagePoll::Ready { image } => image,
        };
        let image = if image.size.iter().any(|&length| length > side) {
            Arc::new(fit(&image, side).ok_or_else(|| {
                egui::load::LoadError::Loading(t!("图片太大", "The picture is too large").into())
            })?)
        } else {
            image
        };
        let handle = context.load_texture(uri, image, options);
        let texture = SizedTexture::from_handle(&handle);
        textures.insert((Cow::Owned(uri.to_owned()), options), handle);
        Ok(TexturePoll::Ready { texture })
    }

    fn forget(&self, uri: &str) {
        self.textures
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(held, _), _| held != uri);
    }

    fn forget_all(&self) {
        self.textures
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    fn end_pass(&self, _: usize) {}

    fn byte_size(&self) -> usize {
        self.textures
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .map(egui::TextureHandle::byte_size)
            .sum()
    }
}

/// `hint` with no side longer than `side`. A drawing (SVG) is drawn to fit the size asked
/// for, keeping its shape: one a pixel wide and a hundred million high, asked for as wide
/// as a reply, would be drawn billions of pixels high, more memory than there is, and the
/// app would be stopped. Within `side` it is drawn a pixel wide and `side` high; others
/// are drawn as before.
fn bounded(hint: SizeHint, side: usize) -> SizeHint {
    let side = u32::try_from(side).unwrap_or(u32::MAX);
    match hint {
        SizeHint::Width(width) => SizeHint::Size(width.min(side), side),
        SizeHint::Height(height) => SizeHint::Size(side, height.min(side)),
        SizeHint::Size(width, height) => SizeHint::Size(width.min(side), height.min(side)),
        SizeHint::Scale(_) => hint,
    }
}

/// `image` scaled down so neither side is longer than `side`, keeping its shape.
fn fit(image: &egui::ColorImage, side: usize) -> Option<egui::ColorImage> {
    let [width, height] = image.size;
    let scale = side as f64 / width.max(height) as f64;
    let scaled = |length: usize| ((length as f64 * scale).round() as usize).clamp(1, side);
    let size = [scaled(width), scaled(height)];
    // Colours stay premultiplied by their alpha, which blends right when scaled.
    let source = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(
        u32::try_from(width).ok()?,
        u32::try_from(height).ok()?,
        image.as_raw(),
    )?;
    let resized = image::imageops::resize(
        &source,
        u32::try_from(size[0]).ok()?,
        u32::try_from(size[1]).ok()?,
        image::imageops::FilterType::Triangle,
    );
    Some(egui::ColorImage::from_rgba_premultiplied(
        size,
        resized.as_raw(),
    ))
}

#[cfg(test)]
mod tests;
