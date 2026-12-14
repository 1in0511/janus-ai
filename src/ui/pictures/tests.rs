use super::*;

fn picture(format: image::ImageFormat) -> Vec<u8> {
    let picture = image::RgbaImage::from_pixel(256, 256, image::Rgba([40, 120, 200, 255]));
    let mut bytes = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut bytes, format).unwrap();
    bytes.into_inner()
}

#[test]
fn pictures_out_of_view_for_a_while_are_forgotten_and_load_again_when_drawn() {
    // egui asks for WebP pictures by their first frame, `uri#0`, and keeps their
    // textures under that name.
    for format in [image::ImageFormat::Png, image::ImageFormat::WebP] {
        let context = egui::Context::default();
        egui_extras::install_image_loaders(&context);
        let bytes = picture(format);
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
        let held = || -> (usize, usize) {
            let loaders = context.loaders();
            let decoded = loaders.image.lock().iter().map(|l| l.byte_size()).sum();
            let textures = loaders.texture.lock().iter().map(|l| l.byte_size()).sum();
            (decoded, textures)
        };
        let load = |start: f64| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            let mut time = start;
            while held().1 == 0 && std::time::Instant::now() < deadline {
                frame(time, true);
                time += 0.01;
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let (decoded, textures) = held();
            assert!(decoded >= 256 * 256 * 4, "{format:?} was decoded");
            assert!(textures > 0, "{format:?} was made a texture");
        };
        load(0.);
        // Out of view for less than the while: still there for scrolling back.
        frame(20., false);
        assert_ne!(held(), (0, 0));
        // Longer: forgotten, the texture too.
        frame(40., false);
        assert_eq!(held(), (0, 0), "{format:?}");
        // Drawn again, it loads again.
        load(41.);
    }
}

#[test]
fn the_size_a_picture_was_shown_at_outlives_the_picture() {
    let context = egui::Context::default();
    let uri = "file:///pictures/drawn.png";
    assert_eq!(last_size(&context, uri), None);
    shown(&context, uri, egui::vec2(640., 360.));
    drawn(&context, uri);
    let _ = context.run(
        egui::RawInput {
            time: Some(100.),
            ..Default::default()
        },
        release_unseen,
    );
    assert_eq!(last_size(&context, uri), Some(egui::vec2(640., 360.)));
}

#[test]
fn a_picture_larger_than_the_graphics_card_takes_is_scaled_down_to_fit() {
    // egui's own loader hands such a picture to the renderer as it is, which then stops
    // the app; one in a reply did so whenever its chat was shown.
    let context = egui::Context::default();
    install(&context);
    let wide = image::RgbaImage::from_pixel(5000, 10, image::Rgba([40, 120, 200, 255]));
    let mut bytes = std::io::Cursor::new(Vec::new());
    wide.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    let uri = "bytes://reply/wide.png";
    context.include_bytes(uri, bytes.into_inner());
    let load = |context: &egui::Context| {
        context
            .try_load_texture(uri, Default::default(), SizeHint::default())
            .ok()
            .and_then(|poll| poll.size())
    };
    let mut size = None;
    let _ = context.run(
        egui::RawInput {
            max_texture_side: Some(2048),
            ..Default::default()
        },
        |context| size = load(context),
    );
    assert_eq!(size, Some(egui::vec2(2048., 4.)));
    // Kept: asked again, it is the same texture.
    let _ = context.run(Default::default(), |context| size = load(context));
    assert_eq!(size, Some(egui::vec2(2048., 4.)));
}

#[test]
fn a_drawing_far_taller_than_wide_is_drawn_no_taller_than_a_texture() {
    // Asked for as wide as a reply, it was drawn 1400 by billions of pixels, and taking
    // that memory stopped the app.
    assert!(bounded(SizeHint::Width(1400), 2048) == SizeHint::Size(1400, 2048));
    assert!(bounded(SizeHint::Height(5000), 2048) == SizeHint::Size(2048, 2048));
    let context = egui::Context::default();
    install(&context);
    let uri = "bytes://reply/tall.svg";
    context.include_bytes(
        uri,
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="100000000"><rect width="1" height="100000000" fill="red"/></svg>"#
            .to_vec(),
    );
    let mut size = None;
    let _ = context.run(
        egui::RawInput {
            max_texture_side: Some(2048),
            ..Default::default()
        },
        |context| {
            size = context
                .try_load_texture(uri, Default::default(), SizeHint::Width(1400))
                .ok()
                .and_then(|poll| poll.size());
        },
    );
    assert_eq!(size, Some(egui::vec2(1., 2048.)));
    // One of usual shape is drawn as wide as asked.
    let uri = "bytes://reply/wide.svg";
    context.include_bytes(
        uri,
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="800" height="600"><rect width="800" height="600" fill="red"/></svg>"#
            .to_vec(),
    );
    let _ = context.run(Default::default(), |context| {
        size = context
            .try_load_texture(uri, Default::default(), SizeHint::Width(1400))
            .ok()
            .and_then(|poll| poll.size());
    });
    assert_eq!(size, Some(egui::vec2(1400., 1050.)));
}
