use eframe::egui::{IconData, SizeHint};

pub(crate) const NAME: &str = "Janus";
pub(crate) const APP_ID: &str = janus::DESKTOP_APP_ID;

const ARTWORK: &str = include_str!("../../assets/icons/app.svg");

pub(crate) fn icon_svg() -> &'static str {
    ARTWORK
}

/// The artwork follows Apple's macOS template: an 824 rounded square centred in a
/// 1024 canvas, leaving a 100px transparent margin on every side because the Dock
/// supplies its own padding and shadow. Windows and the freedesktop platforms draw an
/// icon at its full canvas size and add nothing, so the same file renders about 20%
/// smaller than every neighbouring application -- and at the 16px entry the artwork
/// gets only 12.9px to work with. Cropping the viewBox to the artwork lets it fill
/// the output instead.
///
/// The shadow layer has to be dropped as a whole element rather than stripped of its
/// filter. Under the blur it is a solid black rounded rect sharing the background
/// rect's exact geometry, and `feOffset dy="8"` is what pushes the blurred form clear
/// of the top edge. Remove only the filter and the black rect snaps back into place,
/// where the background rect's antialiased top edge lets it through: measured against
/// the unmodified artwork that is a 48-58 step darkening along y=0, versus 8-26 when
/// the element goes. Sampling a middle row misses this entirely -- compare whole
/// buffers.
#[cfg_attr(all(target_os = "macos", not(test)), allow(dead_code))]
pub(crate) fn edge_to_edge_svg() -> String {
    let cropped = icon_svg().replacen(
        r#"viewBox="0 0 1024 1024""#,
        r#"viewBox="100 100 824 824""#,
        1,
    );
    // Keep rendering rather than fail if the artwork stops carrying a shadow.
    drop_element_using(&cropped, "url(#shadow)").unwrap_or(cropped)
}

/// Remove the whole element whose attributes mention `marker`, walking out to the
/// enclosing tag. Avoids hardcoding the element text, which would silently stop
/// matching the first time the artwork is edited.
#[cfg_attr(all(target_os = "macos", not(test)), allow(dead_code))]
fn drop_element_using(svg: &str, marker: &str) -> Option<String> {
    let at = svg.find(marker)?;
    let start = svg[..at].rfind('<')?;
    let end = at + svg[at..].find("/>")? + 2;
    let mut out = String::with_capacity(svg.len());
    // The element sat on its own line; drop the indentation with it.
    out.push_str(svg[..start].trim_end());
    out.push_str(&svg[end..]);
    Some(out)
}

fn rasterize(svg: &[u8], size: u32) -> Result<IconData, String> {
    let image =
        egui_extras::image::load_svg_bytes_with_size(svg, Some(SizeHint::Size(size, size)))?;
    Ok(IconData {
        width: image.width() as u32,
        height: image.height() as u32,
        rgba: image
            .pixels
            .into_iter()
            .flat_map(|pixel| pixel.to_srgba_unmultiplied())
            .collect(),
    })
}

/// Inset for macOS, where the platform adds the margin back. Its only production
/// consumers are the macOS window icon and the .icns generator, both cfg(macos).
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub(crate) fn icon(size: u32) -> Result<IconData, String> {
    rasterize(icon_svg().as_bytes(), size)
}

/// Fills the canvas, for platforms that add no padding of their own. Its production
/// consumers are the Windows/Linux window icon and the janus-icons generator, so the
/// macOS desktop binary never reaches it outside tests.
#[cfg_attr(all(target_os = "macos", not(test)), allow(dead_code))]
pub(crate) fn icon_edge_to_edge(size: u32) -> Result<IconData, String> {
    rasterize(edge_to_edge_svg().as_bytes(), size)
}

/// The variant this platform draws correctly, so callers do not each repeat the
/// cfg. macOS supplies the margin and shadow itself and wants Apple's template;
/// Windows and the freedesktop desktops draw the canvas as given.
///
/// The janus-icons binary includes this file via `#[path]` and asks for both variants
/// explicitly, so it never calls this one.
#[allow(dead_code)]
pub(crate) fn platform_icon(size: u32) -> Result<IconData, String> {
    #[cfg(target_os = "macos")]
    return icon(size);
    #[cfg(not(target_os = "macos"))]
    return icon_edge_to_edge(size);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_windows_icon_fills_its_canvas_while_the_macos_one_keeps_apples_margin() {
        let opaque_bounds = |icon: &IconData| {
            let (w, h) = (icon.width as usize, icon.height as usize);
            let (mut left, mut top, mut right, mut bottom) = (w, h, 0usize, 0usize);
            for y in 0..h {
                for x in 0..w {
                    if icon.rgba[(y * w + x) * 4 + 3] > 8 {
                        left = left.min(x);
                        top = top.min(y);
                        right = right.max(x);
                        bottom = bottom.max(y);
                    }
                }
            }
            (
                left,
                top,
                w.saturating_sub(right + 1),
                h.saturating_sub(bottom + 1),
            )
        };

        // Apple's template: a 100/1024 margin, so just under 10% on each side.
        let inset = icon(256).unwrap();
        let (l, t, r, b) = opaque_bounds(&inset);
        for edge in [l, t, r, b] {
            assert!(
                (18..=32).contains(&edge),
                "macOS artwork should keep its ~10% margin, got {l},{t},{r},{b}"
            );
        }

        // Windows draws at full canvas size, so the artwork must reach the edges.
        let filled = icon_edge_to_edge(256).unwrap();
        let (l, t, r, b) = opaque_bounds(&filled);
        for edge in [l, t, r, b] {
            assert!(
                edge <= 2,
                "windows artwork must reach the canvas edge, got {l},{t},{r},{b}"
            );
        }
        // Same drawing, just scaled up: the rounded square is still a rounded square,
        // so the corners stay transparent.
        let w = filled.width as usize;
        assert!(filled.rgba[3] <= 8, "corner should remain transparent");
        assert!(filled.rgba[(w - 1) * 4 + 3] <= 8);

        // platform_icon must hand back the variant this build actually targets.
        let (l, t, r, b) = opaque_bounds(&platform_icon(256).unwrap());
        if cfg!(target_os = "macos") {
            for edge in [l, t, r, b] {
                assert!(
                    (18..=32).contains(&edge),
                    "macOS builds need the inset artwork, got {l},{t},{r},{b}"
                );
            }
        } else {
            for edge in [l, t, r, b] {
                assert!(
                    edge <= 2,
                    "this platform draws the canvas as given and needs the filled                      artwork, got {l},{t},{r},{b}"
                );
            }
        }
    }

    #[test]
    fn the_filled_icon_has_no_dark_seam_where_the_shadow_layer_sat() {
        // The defect this guards: stripping the shadow's filter instead of removing
        // the element leaves a black rect under the background rect, showing through
        // the antialiased top edge. It appears only on the outermost rows, so the
        // check has to sweep them rather than sample a middle row.
        let background = [0xEFu8, 0xEB, 0xE8];
        for size in [16u32, 32, 48, 256] {
            let icon = icon_edge_to_edge(size).unwrap();
            let w = icon.width as usize;
            for y in [0, w - 1] {
                for x in 0..w {
                    let px = &icon.rgba[(y * w + x) * 4..(y * w + x) * 4 + 4];
                    if px[3] < 200 {
                        continue; // corner rounding, legitimately transparent
                    }
                    let drift = (0..3).map(|c| px[c].abs_diff(background[c])).max().unwrap();
                    assert!(
                        drift < 40,
                        "{size}px row {y} x={x} is {:?}, {drift} steps from the                          background {background:?}: a shadow layer is showing through",
                        &px[..3]
                    );
                }
            }
        }
    }
}
