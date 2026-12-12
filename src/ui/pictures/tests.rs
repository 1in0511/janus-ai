use super::*;

fn png() -> Vec<u8> {
    let picture = image::RgbaImage::from_pixel(256, 256, image::Rgba([40, 120, 200, 255]));
    let mut bytes = std::io::Cursor::new(Vec::new());
    picture
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

#[test]
fn pictures_out_of_view_for_a_while_are_forgotten_and_load_again_when_drawn() {
    let context = egui::Context::default();
    egui_extras::install_image_loaders(&context);
    let bytes = png();
    let uri = "bytes://attachments/picture-test";
    let frame = |time: f64, show: bool| {
        let _ = context.run(
            egui::RawInput {
                time: Some(time),
                ..Default::default()
            },
            |context| {
                if show {
                    drawn(context, uri);
                    let _ = egui::Image::from_bytes(uri, bytes.clone())
                        .load_for_size(context, egui::vec2(64., 64.));
                }
                release_unseen(context);
            },
        );
    };
    let decoded = || -> usize {
        context
            .loaders()
            .image
            .lock()
            .iter()
            .map(|loader| loader.byte_size())
            .sum()
    };
    let load = |start: f64| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut time = start;
        while decoded() == 0 && std::time::Instant::now() < deadline {
            frame(time, true);
            time += 0.01;
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(decoded() >= 256 * 256 * 4, "the picture was decoded");
    };
    load(0.);
    // Out of view for less than the while: still there for scrolling back.
    frame(20., false);
    assert!(decoded() > 0);
    // Longer: forgotten.
    frame(40., false);
    assert_eq!(decoded(), 0);
    // Drawn again, it loads again.
    load(41.);
}
