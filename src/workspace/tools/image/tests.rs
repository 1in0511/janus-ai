use super::*;
use crate::workspace::fixture;
use std::fs;

fn png(width: u32, height: u32, alpha: bool) -> Vec<u8> {
    let picture = if alpha {
        DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            width,
            height,
            image::Rgba([10, 20, 30, 128]),
        ))
    } else {
        DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            width,
            height,
            image::Rgb([10, 20, 30]),
        ))
    };
    let mut bytes = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut bytes, ImageFormat::Png).unwrap();
    bytes.into_inner()
}

/// A picture in another format, as Windows and scanners save them.
pub(crate) fn encoded(width: u32, height: u32, alpha: bool, format: ImageFormat) -> Vec<u8> {
    let picture = image::load_from_memory(&png(width, height, alpha)).unwrap();
    let mut bytes = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut bytes, format).unwrap();
    bytes.into_inner()
}

#[test]
fn heic_photos_are_converted_to_jpeg_where_the_system_can() {
    // Brands of other ISO media files, such as MP4 video, are not taken for photos.
    let mut video = b"\0\0\0\x18ftypisom".to_vec();
    video.resize(64, 0);
    assert!(from_heif(&video).is_none());
    assert!(from_heif(b"\0\0").is_none());
    let mut damaged = b"\0\0\0\x18ftypheic".to_vec();
    damaged.resize(64, 0);
    assert!(from_heif(&damaged).unwrap().is_err());
    #[cfg(target_os = "macos")]
    {
        let root = fixture();
        fs::write(root.join("in.png"), png(40, 30, false)).unwrap();
        let made = std::process::Command::new("/usr/bin/sips")
            .args(["-s", "format", "heic"])
            .arg(root.join("in.png"))
            .arg("--out")
            .arg(root.join("photo.heic"))
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        let heic = fs::read(root.join("photo.heic")).unwrap();
        let jpeg = from_heif(&heic).unwrap().unwrap();
        let picture = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((picture.width(), picture.height()), (40, 30));
        // One in the workspace, which the model may have made, is left for it to
        // convert in the sandbox.
        let workspace = Workspace::open(&root).unwrap();
        let refused = view(&workspace, &json!({"path":"photo.heic"})).unwrap_err();
        assert!(refused.contains("sips"), "{refused}");
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn bmp_and_tiff_pictures_are_sent_as_png_or_jpeg() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    fs::write(
        root.join("scan.tif"),
        encoded(40, 30, false, ImageFormat::Tiff),
    )
    .unwrap();
    fs::write(
        root.join("icon.bmp"),
        encoded(20, 20, true, ImageFormat::Bmp),
    )
    .unwrap();
    let (output, picture) = view(&workspace, &json!({"path":"scan.tif"})).unwrap();
    assert_eq!(output["width"], 40);
    assert_eq!(picture.media_type, "image/jpeg");
    let sent = image::load_from_memory(picture.data.as_deref().unwrap()).unwrap();
    assert_eq!((sent.width(), sent.height()), (40, 30));
    let (_, picture) = view(&workspace, &json!({"path":"icon.bmp"})).unwrap();
    assert_eq!(picture.media_type, "image/png");
    // Already a format every service takes, a small one is left as it is.
    assert!(sendable(&png(40, 30, false)).unwrap().is_none());
    let (bytes, kind) = sendable(&encoded(40, 30, false, ImageFormat::Bmp))
        .unwrap()
        .unwrap();
    assert_eq!(kind, "image/jpeg");
    assert_eq!(image::guess_format(&bytes).unwrap(), ImageFormat::Jpeg);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_small_image_goes_as_it_is_and_a_large_one_is_scaled_down() {
    let root = fixture();
    let workspace = Workspace::open(&root).unwrap();
    fs::create_dir(root.join("out")).unwrap();
    let small = png(40, 30, false);
    fs::write(root.join("out/chart.png"), &small).unwrap();
    let (output, picture) = view(&workspace, &json!({"path":"out/chart.png"})).unwrap();
    assert_eq!(
        (output["width"].as_u64(), output["height"].as_u64()),
        (Some(40), Some(30))
    );
    assert!(output.get("shown_at").is_none());
    assert_eq!(picture.name, "chart.png");
    assert_eq!(picture.media_type, "image/png");
    assert!(picture.is_image());
    assert_eq!(picture.data.as_deref(), Some(small.as_slice()));

    fs::write(root.join("wide.png"), png(2000, 500, false)).unwrap();
    let (output, picture) = view(&workspace, &json!({"path":"wide.png"})).unwrap();
    assert_eq!(output["width"], 2000);
    assert_eq!(output["shown_at"], "1568x392");
    assert_eq!(picture.media_type, "image/jpeg");
    let sent = image::load_from_memory(picture.data.as_deref().unwrap()).unwrap();
    assert_eq!((sent.width(), sent.height()), (1568, 392));
    // Transparency stays.
    fs::write(root.join("icon.png"), png(1600, 1600, true)).unwrap();
    let (_, picture) = view(&workspace, &json!({"path":"icon.png"})).unwrap();
    assert_eq!(picture.media_type, "image/png");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_detailed_picture_is_sent_small_enough_and_opaque_ones_as_jpeg() {
    // Noise does not compress: as a 16-bit PNG with an alpha channel it would be many
    // megabytes even at the side limit.
    let mut state = 0x2545_f491_u32;
    let mut noise = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as u16
    };
    let picture = image::ImageBuffer::<image::Rgba<u16>, _>::from_fn(1600, 900, |_, _| {
        image::Rgba([noise(), noise(), noise(), u16::MAX])
    });
    let mut bytes = std::io::Cursor::new(Vec::new());
    DynamicImage::ImageRgba16(picture)
        .write_to(&mut bytes, ImageFormat::Png)
        .unwrap();
    let (_, media_type, width, height, scaled) = prepare(bytes.into_inner()).unwrap();
    assert_eq!(media_type, "image/jpeg", "no pixel is see-through");
    assert_eq!((width, height), (1600, 900));
    assert!(scaled.is_some_and(|(width, _)| width <= MAX_SIDE));

    // See-through noise stays PNG, and is made smaller until it fits.
    let picture = image::RgbaImage::from_fn(1100, 1100, |_, _| {
        let [a, b] = noise().to_le_bytes();
        image::Rgba([a, b, a ^ b, 100])
    });
    let mut bytes = std::io::Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(picture)
        .write_to(&mut bytes, ImageFormat::Png)
        .unwrap();
    let (sent, media_type, _, _, scaled) = prepare(bytes.into_inner()).unwrap();
    assert_eq!(media_type, "image/png");
    assert!(sent.len() <= MAX_SENT, "{}", sent.len());
    assert!(scaled.is_some_and(|(width, _)| width < 1100));
}

#[test]
fn only_images_inside_the_workspace_are_viewed() {
    let root = fixture();
    let outside = fixture();
    let workspace = Workspace::open(&root).unwrap();
    fs::write(root.join("notes.txt"), "not a picture").unwrap();
    let error = view(&workspace, &json!({"path":"notes.txt"})).unwrap_err();
    assert!(error.contains("PNG"), "{error}");
    fs::write(outside.join("secret.png"), png(4, 4, false)).unwrap();
    assert!(view(&workspace, &json!({"path":"../secret.png"})).is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.join("secret.png"), root.join("link.png")).unwrap();
        assert!(view(&workspace, &json!({"path":"link.png"})).is_err());
    }
    assert!(view(&workspace, &json!({"path":"missing.png"})).is_err());
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(outside).unwrap();
}

#[test]
fn a_photo_taken_upright_is_sent_upright() {
    // A phone stores a portrait photo as landscape pixels with a note to turn them a
    // quarter clockwise: here white on the left, which ends up at the top.
    let picture = image::RgbImage::from_fn(60, 20, |x, _| {
        if x < 20 {
            image::Rgb([255, 255, 255])
        } else {
            image::Rgb([0, 0, 0])
        }
    });
    let mut jpeg = std::io::Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(picture)
        .write_to(&mut jpeg, ImageFormat::Jpeg)
        .unwrap();
    let jpeg = jpeg.into_inner();
    // An Exif segment right after the start of the image: one entry, Orientation = 6.
    let mut exif = b"\xFF\xE1\x00\x22Exif\x00\x00MM\x00\x2A\x00\x00\x00\x08".to_vec();
    exif.extend_from_slice(b"\x00\x01\x01\x12\x00\x03\x00\x00\x00\x01\x00\x06\x00\x00");
    exif.extend_from_slice(b"\x00\x00\x00\x00");
    let tagged = [&jpeg[..2], &exif, &jpeg[2..]].concat();
    let (sent, media_type) = sendable(&tagged)
        .unwrap()
        .expect("turned, so written again");
    assert_eq!(media_type, "image/jpeg");
    let upright = image::load_from_memory(&sent).unwrap().to_luma8();
    assert_eq!(upright.dimensions(), (20, 60));
    assert!(upright.get_pixel(10, 5)[0] > 200, "white at the top");
    assert!(upright.get_pixel(10, 55)[0] < 50, "black at the bottom");
    // Untagged, the same small photo goes as it is.
    assert!(sendable(&jpeg).unwrap().is_none());
}
