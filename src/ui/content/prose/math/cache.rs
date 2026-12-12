use super::Formula;
use eframe::egui;
use latex_rust::{Color, Dim, MathFont, MathStyle, SvgOptions};
use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    sync::{Arc, LazyLock, Mutex},
};

static FONT: LazyLock<Result<MathFont, latex_rust::Error>> = LazyLock::new(MathFont::stix_two_math);
/// Room for every formula of a long, math-heavy reply: all of them are looked up each
/// frame it is drawn, so a cache smaller than that would render them all again each time.
const MAX_ENTRIES: usize = 2048;
const MAX_BYTES: usize = 16 * 1024 * 1024;

type Rendered = Result<Arc<Formula>, ()>;
struct Entry {
    result: Rendered,
    bytes: usize,
    used: u64,
}
#[derive(Default)]
struct Cache {
    entries: HashMap<(String, bool), Entry>,
    bytes: usize,
    clock: u64,
}

fn render(source: &str, display: bool) -> Rendered {
    if source.len() > 8192 {
        return Err(());
    }
    let font = FONT.as_ref().map_err(|_| ())?;
    let ast = latex_rust::parse(source).map_err(|_| ())?;
    let tree = latex_rust::layout(
        &ast,
        font,
        if display {
            MathStyle::Display
        } else {
            MathStyle::Text
        },
    )
    .map_err(|_| ())?;
    let dimension = |dim: &Dim| dim.to_svg_string().parse::<f32>().unwrap_or(0.);
    let size = egui::vec2(
        dimension(&tree.width),
        dimension(&(&tree.height + &tree.depth)),
    );
    if !size.is_finite() || size.min_elem() <= 0. || size.max_elem() > 10000. {
        return Err(());
    }
    let options = SvgOptions {
        font_size_pt: Dim::from_i64(16),
        color: Color::rgb(255, 255, 255),
        display,
    };
    let svg = latex_rust::render_svg(&tree, font, &options).map_err(|_| ())?;
    if svg.len() > MAX_BYTES {
        return Err(());
    }
    let mut hash = DefaultHasher::new();
    (source, display).hash(&mut hash);
    Ok(Arc::new(Formula {
        uri: format!("bytes://math/{:016x}.svg", hash.finish()),
        svg: svg.into_bytes().into(),
        size,
    }))
}

pub(super) fn get(context: &egui::Context, source: &str, display: bool) -> Rendered {
    let cache = context.data_mut(|data| {
        data.get_temp_mut_or_default::<Arc<Mutex<Cache>>>(egui::Id::new("math-layout-cache"))
            .clone()
    });
    let mut cache = cache.lock().unwrap_or_else(|error| error.into_inner());
    cache.clock += 1;
    let clock = cache.clock;
    if let Some(entry) = cache.entries.get_mut(&(source.to_owned(), display)) {
        entry.used = clock;
        return entry.result.clone();
    }
    let result = render(source, display);
    let bytes = source.len() + result.as_ref().map_or(0, |formula| formula.svg.len());
    if bytes <= MAX_BYTES {
        while cache.entries.len() >= MAX_ENTRIES || cache.bytes + bytes > MAX_BYTES {
            let Some(oldest) = cache
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            let entry = cache.entries.remove(&oldest).unwrap();
            cache.bytes -= entry.bytes;
            if let Ok(formula) = entry.result {
                context.forget_image(&formula.uri);
            }
        }
        cache.bytes += bytes;
        cache.entries.insert(
            (source.to_owned(), display),
            Entry {
                result: result.clone(),
                bytes,
                used: clock,
            },
        );
    }
    result
}
