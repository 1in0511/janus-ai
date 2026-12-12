use core_foundation::{
    base::{CFType, CFTypeRef, TCFType},
    string::{CFString, CFStringRef},
    url::CFURL,
};
use eframe::egui::{self, FontData, FontDefinitions, FontFamily};
use std::{
    collections::HashMap,
    ffi::c_void,
    io,
    path::{Path, PathBuf},
    ptr,
    sync::{Mutex, OnceLock},
};

#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
    static kCTFontURLAttribute: CFStringRef;
    fn CTFontCreateUIFontForLanguage(kind: u32, size: f64, language: CFStringRef) -> CFTypeRef;
    fn CTFontCreateWithName(name: CFStringRef, size: f64, matrix: *const c_void) -> CFTypeRef;
    fn CTFontCopyAttribute(font: CFTypeRef, attribute: CFStringRef) -> CFTypeRef;
    fn CTFontCopyPostScriptName(font: CFTypeRef) -> CFStringRef;
}

pub fn apply_system_fonts(context: &egui::Context) -> io::Result<()> {
    context.set_fonts(system_fonts()?);
    Ok(())
}

fn system_fonts() -> io::Result<FontDefinitions> {
    // SAFETY: CoreText accepts null for the current language and size zero for
    // the system default. Each Create/Copy result is checked and owned by CFType.
    let system = take_created(unsafe { CTFontCreateUIFontForLanguage(2, 0., ptr::null()) })?;
    // egui cannot select a weight axis in the variable UI font. Use the system's
    // static bold face so the glyph outlines themselves carry the heavier weight.
    let strong = named_font("HelveticaNeue-Bold")?;
    let monospace = take_created(unsafe { CTFontCreateUIFontForLanguage(1, 0., ptr::null()) })?;
    let mut fonts = FontDefinitions::default();
    fonts.font_data.remove("Ubuntu-Light");
    fonts.font_data.remove("Hack");
    for (name, data) in [
        ("macos-ui", font_data(&system)?),
        ("macos-ui-strong", font_data(&strong)?),
        (
            "macos-cjk",
            cjk_font(["PingFangSC-Regular", "HiraginoSansGB-W3"], 0)?,
        ),
        (
            "macos-cjk-strong",
            cjk_font(["PingFangSC-Semibold", "HiraginoSansGB-W6"], 600)?,
        ),
        ("macos-monospace", font_data(&monospace)?),
    ] {
        fonts.font_data.insert(name.into(), data.into());
    }
    // Hangul, which neither the system font nor PingFang has.
    for (name, face) in [
        ("macos-korean", "AppleSDGothicNeo-Regular"),
        ("macos-korean-strong", "AppleSDGothicNeo-Bold"),
    ] {
        if let Some(data) = covering(face, "한국어 텍스트") {
            fonts.font_data.insert(name.into(), data.into());
        }
    }
    let korean = |name: &str| fonts.font_data.contains_key(name).then(|| name.to_owned());
    for (family, primary) in [
        (FontFamily::Proportional, "macos-ui"),
        (FontFamily::Monospace, "macos-monospace"),
    ] {
        let mut names = vec![primary.into(), "macos-cjk".into()];
        names.extend(korean("macos-korean"));
        names.extend(
            fonts.families[&family]
                .iter()
                .filter(|name| fonts.font_data.contains_key(*name))
                .cloned(),
        );
        fonts.families.insert(family, names);
    }
    let mut strong_names = vec!["macos-ui-strong".into(), "macos-cjk-strong".into()];
    strong_names.extend(korean("macos-korean-strong"));
    strong_names.extend(fonts.families[&FontFamily::Proportional].iter().cloned());
    fonts.families.insert(
        FontFamily::Name(crate::ui::theme::STRONG_FONT_FAMILY.into()),
        strong_names,
    );
    Ok(fonts)
}

fn named_font(name: &str) -> io::Result<CFType> {
    let name = CFString::new(name);
    // SAFETY: The name stays alive and a null matrix selects the default transform.
    take_created(unsafe { CTFontCreateWithName(name.as_concrete_TypeRef(), 0., ptr::null()) })
}

fn cjk_font(candidates: [&str; 2], minimum_weight: u16) -> io::Result<FontData> {
    // Some system versions expose PingFang weights as variable instances
    // or select faces without the outlines needed by egui.
    for name in candidates {
        let Ok(data) = named_font(name).and_then(|font| font_data(&font)) else {
            continue;
        };
        let usable = ttf_parser::Face::parse(&data.font, data.index).is_ok_and(|face| {
            face.weight().to_number() >= minimum_weight
                && "新对话发送消息".chars().all(|character| {
                    face.glyph_index(character)
                        .and_then(|glyph| face.glyph_bounding_box(glyph))
                        .is_some_and(|bounds| bounds.width() > 0 && bounds.height() > 0)
                })
        });
        if usable {
            return Ok(data);
        }
    }
    Err(io::Error::other(
        "macOS could not resolve a Chinese system font with outlines",
    ))
}

/// The face named `name` when it draws every character of `sample`; CoreText gives
/// another font for a name it does not have.
fn covering(name: &str, sample: &str) -> Option<FontData> {
    let data = named_font(name).and_then(|font| font_data(&font)).ok()?;
    let face = ttf_parser::Face::parse(&data.font, data.index).ok()?;
    sample
        .chars()
        .filter(|character| !character.is_whitespace())
        .all(|character| {
            face.glyph_index(character)
                .and_then(|glyph| face.glyph_bounding_box(glyph))
                .is_some()
        })
        .then_some(data)
}

fn take_created(object: CFTypeRef) -> io::Result<CFType> {
    if object.is_null() {
        return Err(io::Error::other("macOS could not resolve a system font"));
    }
    // SAFETY: Callers pass a non-null Create/Copy result with one owned reference.
    Ok(unsafe { CFType::wrap_under_create_rule(object) })
}

fn font_data(font: &CFType) -> io::Result<FontData> {
    // SAFETY: The reference is a live CTFont and both functions return owned CF objects.
    let (url, name) = unsafe {
        (
            take_created(CTFontCopyAttribute(
                font.as_CFTypeRef(),
                kCTFontURLAttribute,
            ))?,
            take_created(CTFontCopyPostScriptName(font.as_CFTypeRef()).cast())?,
        )
    };
    let path = url
        .downcast::<CFURL>()
        .and_then(|url| url.to_path())
        .ok_or_else(|| io::Error::other("macOS system font has no file URL"))?;
    let name = name
        .downcast::<CFString>()
        .ok_or_else(|| io::Error::other("macOS system font has no PostScript name"))?
        .to_string();
    let bytes = file_bytes(&path)?;
    let face_count = ttf_parser::fonts_in_collection(bytes).unwrap_or(1);
    let index = (0..face_count)
        .find(|&index| {
            ttf_parser::Face::parse(bytes, index).is_ok_and(|face| {
                face.names().into_iter().any(|entry| {
                    entry.name_id == ttf_parser::name_id::POST_SCRIPT_NAME
                        && (entry.to_string().as_deref() == Some(name.as_str())
                            || entry.name == name.as_bytes())
                })
            })
        })
        .or_else(|| (face_count == 1).then_some(0))
        .ok_or_else(|| io::Error::other(format!("system font face not found: {name}")))?;
    // Borrowed, the data is not copied again for each size and pixel density.
    let mut data = FontData::from_static(bytes);
    data.index = index;
    Ok(data)
}

/// A font file, mapped once for the life of the program: PingFang alone is about 80 MB,
/// and only the glyphs drawn are ever read in. CoreText maps the same system files,
/// which are replaced, never rewritten in place, when the system updates them.
fn file_bytes(path: &Path) -> io::Result<&'static [u8]> {
    use std::os::fd::AsRawFd;
    static FILES: OnceLock<Mutex<HashMap<PathBuf, &'static [u8]>>> = OnceLock::new();
    let mut files = FILES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(bytes) = files.get(path) {
        return Ok(bytes);
    }
    let file = std::fs::File::open(path)?;
    let length = usize::try_from(file.metadata()?.len()).map_err(io::Error::other)?;
    if length == 0 {
        return Err(io::Error::other("macOS system font file is empty"));
    }
    // SAFETY: a private read-only mapping of an open file, of its whole length; it is
    // never unmapped, and stays valid once the descriptor is closed.
    let address = unsafe {
        libc::mmap(
            ptr::null_mut(),
            length,
            libc::PROT_READ,
            libc::MAP_PRIVATE,
            file.as_raw_fd(),
            0,
        )
    };
    let bytes: &'static [u8] = if address == libc::MAP_FAILED {
        Box::leak(std::fs::read(path)?.into_boxed_slice())
    } else {
        // SAFETY: the mapping holds `length` readable bytes for the rest of the program.
        unsafe { std::slice::from_raw_parts(address.cast::<u8>(), length) }
    };
    files.insert(path.to_path_buf(), bytes);
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_fonts_cover_english_and_chinese() {
        let fonts = system_fonts().expect("load the installed macOS system fonts");
        for family in [
            FontFamily::Proportional,
            FontFamily::Monospace,
            FontFamily::Name(crate::ui::theme::STRONG_FONT_FAMILY.into()),
        ] {
            let names = &fonts.families[&family];
            assert!(names[0].starts_with("macos-"));
            for character in "发送消息 Janus 123 한국어".chars() {
                assert!(
                    names.iter().any(|name| {
                        let data = &fonts.font_data[name];
                        ttf_parser::Face::parse(&data.font, data.index)
                            .is_ok_and(|face| face.glyph_index(character).is_some())
                    }),
                    "missing system glyph: {character}"
                );
            }
        }
        assert!(!fonts.font_data.contains_key("Ubuntu-Light"));
        assert!(!fonts.font_data.contains_key("Hack"));
        for name in ["macos-ui-strong", "macos-cjk-strong"] {
            let data = &fonts.font_data[name];
            let face = ttf_parser::Face::parse(&data.font, data.index).unwrap();
            assert!(
                face.weight().to_number() >= 600,
                "{name} must be a real bold face"
            );
        }
    }

    #[test]
    fn system_fonts_render_visible_glyphs() {
        for pixels_per_point in [1., 2.] {
            let fonts = egui::epaint::text::Fonts::new(
                pixels_per_point,
                4096,
                system_fonts().expect("load macOS fonts"),
            );
            for family in [
                FontFamily::Proportional,
                FontFamily::Monospace,
                FontFamily::Name(crate::ui::theme::STRONG_FONT_FAMILY.into()),
            ] {
                for character in "新对话设置发送消息Janus123한국어".chars() {
                    let galley = fonts.layout_no_wrap(
                        character.to_string(),
                        egui::FontId::new(15., family.clone()),
                        egui::Color32::BLACK,
                    );
                    assert!(
                        galley
                            .rows
                            .iter()
                            .any(|row| !row.visuals.glyph_vertex_range.is_empty()),
                        "invisible glyph: {character}, {family:?}, scale {pixels_per_point}"
                    );
                }
            }
        }
    }
}
