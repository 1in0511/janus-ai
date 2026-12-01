#[path = "../src/ui/identity.rs"]
mod identity;

use eframe::icon_data::IconDataExt;
use image::codecs::ico::{IcoEncoder, IcoFrame};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

fn main() -> io::Result<()> {
    let output = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or_else(|| io::Error::other("usage: janus-icons <output-directory>"))?,
    );
    fs::create_dir_all(&output)?;
    fs::write(output.join("app.svg"), identity::icon_svg())?;
    fs::write(
        output.join("sign.svg"),
        include_str!("../assets/icons/sign.svg"),
    )?;
    // Desktop environments draw this at its full size, like Windows does.
    let png = identity::icon_edge_to_edge(256).map_err(io::Error::other)?;
    fs::write(
        output.join("app.png"),
        png.to_png_bytes().map_err(io::Error::other)?,
    )?;
    windows_icon(&output)?;
    #[cfg(target_os = "macos")]
    macos_icon(&output)?;
    println!(
        "Generated {} icons ({}): {}",
        identity::NAME,
        identity::APP_ID,
        output.display()
    );
    Ok(())
}

fn windows_icon(output: &Path) -> io::Result<()> {
    let frames = [16, 24, 32, 48, 64, 128, 256]
        .into_iter()
        .map(|size| {
            let image = identity::icon_edge_to_edge(size).map_err(io::Error::other)?;
            IcoFrame::as_png(&image.rgba, size, size, image::ExtendedColorType::Rgba8)
                .map_err(io::Error::other)
        })
        .collect::<io::Result<Vec<_>>>()?;
    IcoEncoder::new(fs::File::create(output.join("app.ico"))?)
        .encode_images(&frames)
        .map_err(io::Error::other)
}

#[cfg(target_os = "macos")]
fn macos_icon(output: &Path) -> io::Result<()> {
    let iconset = output.join("app.iconset");
    fs::create_dir_all(&iconset)?;
    for size in [16, 32, 128, 256, 512] {
        for scale in [1, 2] {
            let suffix = if scale == 2 { "@2x" } else { "" };
            let image = identity::icon(size * scale).map_err(io::Error::other)?;
            let png = image.to_png_bytes().map_err(io::Error::other)?;
            fs::write(iconset.join(format!("icon_{size}x{size}{suffix}.png")), png)?;
        }
    }
    let icon = output.join("app.icns");
    let status = std::process::Command::new("/usr/bin/iconutil")
        .args(["--convert", "icns", "--output"])
        .arg(&icon)
        .arg(iconset)
        .status()?;
    if !status.success() {
        return Err(io::Error::other("macOS icon generation failed"));
    }
    Ok(())
}
