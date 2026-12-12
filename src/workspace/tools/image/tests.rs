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
