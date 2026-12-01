use super::Formula;
use eframe::egui;
use latex_rust::{Color, Dim, MathFont, MathStyle, SvgOptions};
use std::{
    collections::{VecDeque, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    sync::{Arc, LazyLock, Mutex},
};

static FONT: LazyLock<Result<MathFont, latex_rust::Error>> = LazyLock::new(MathFont::stix_two_math);
const MAX_ENTRIES: usize = 64;
const MAX_BYTES: usize = 2 * 1024 * 1024;

type Rendered = Result<Arc<Formula>, ()>;
struct Entry {
    source: String,
    display: bool,
    result: Rendered,
    bytes: usize,
}
#[derive(Default)]
struct Cache {
    entries: VecDeque<Entry>,
    bytes: usize,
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
    if let Some(position) = cache
        .entries
        .iter()
        .position(|entry| entry.source == source && entry.display == display)
    {
        let entry = cache.entries.remove(position).unwrap();
        let result = entry.result.clone();
        cache.entries.push_front(entry);
        return result;
    }
    let result = render(source, display);
    let bytes = source.len() + result.as_ref().map_or(0, |formula| formula.svg.len());
    if bytes <= MAX_BYTES {
        while cache.entries.len() >= MAX_ENTRIES || cache.bytes + bytes > MAX_BYTES {
            let entry = cache.entries.pop_back().unwrap();
            cache.bytes -= entry.bytes;
            if let Ok(formula) = entry.result {
                context.forget_image(&formula.uri);
            }
        }
        cache.bytes += bytes;
        cache.entries.push_front(Entry {
            source: source.into(),
            display,
            result: result.clone(),
            bytes,
        });
    }
    result
}
