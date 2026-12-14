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
fn a_small_copy_out_of_view_for_a_while_lets_go_of_the_bytes_it_was_made_from() {
    // A card of a picture not yet sent hands its bytes over in memory each frame it is
    // shown; once it is gone, nothing else would let go of them.
    let context = egui::Context::default();
    install(&context);
    let source = "bytes://attachments/unsent";
    let uri = thumbnail(source, "image/png").unwrap();
    let bytes = picture(image::ImageFormat::Png);
    let frame = |time: f64, show: bool| {
        let _ = context.run(
            egui::RawInput {
                time: Some(time),
                ..Default::default()
            },
            |context| {
                if show {
                    drawn(context, &uri);
                    context.include_bytes(source, bytes.clone());
                    let _ = egui::Image::new(&uri).load_for_size(context, egui::vec2(64., 64.));
                }
                release_unseen(context);
            },
        );
    };
    let held = |kind: &str| -> usize {
        let loaders = context.loaders();
        match kind {
            "bytes" => loaders.bytes.lock().iter().map(|l| l.byte_size()).sum(),
            _ => loaders.texture.lock().iter().map(|l| l.byte_size()).sum(),
        }
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut time = 0.;
    while held("textures") == 0 {
        assert!(std::time::Instant::now() < deadline, "the copy was shown");
        frame(time, true);
        time += 0.01;
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(held("bytes"), bytes.len());
    frame(40., false);
    assert_eq!((held("bytes"), held("textures")), (0, 0));
}

#[test]
fn a_phone_photo_stored_on_its_side_is_shown_as_it_was_taken() {
    // A phone stores a photo taken upright as a landscape one, with a note to turn it.
    let mut jpeg = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(60, 20, image::Rgb([200, 200, 200]))
        .write_to(&mut jpeg, image::ImageFormat::Jpeg)
        .unwrap();
    let jpeg = jpeg.into_inner();
    // An Exif segment right after the start of the image: one entry, Orientation = 6.
    let mut exif = b"\xFF\xE1\x00\x22Exif\x00\x00MM\x00\x2A\x00\x00\x00\x08".to_vec();
    exif.extend_from_slice(b"\x00\x01\x01\x12\x00\x03\x00\x00\x00\x01\x00\x06\x00\x00");
    exif.extend_from_slice(b"\x00\x00\x00\x00");
    let photo = [&jpeg[..2], &exif, &jpeg[2..]].concat();
    let context = egui::Context::default();
    install(&context);
    let source = "bytes://attachments/photo";
    context.include_bytes(source, photo);
    for uri in [
        thumbnail(source, "image/jpeg").unwrap(),
        upright(source, "image/jpeg").unwrap(),
    ] {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let size = loop {
            match context.try_load_image(&uri, SizeHint::default()) {
                Ok(egui::load::ImagePoll::Ready { image }) => break image.size,
                Ok(egui::load::ImagePoll::Pending { .. }) => {
                    assert!(std::time::Instant::now() < deadline, "{uri} was made");
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(error) => panic!("{uri}: {error}"),
            }
        };
        assert_eq!(size, [20, 60], "{uri} stands upright");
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
