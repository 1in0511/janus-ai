use super::*;
use base64::Engine;
use std::{
    io::{Cursor, Read, Write},
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};

fn encoded(format: image::ImageFormat) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(1600, 800)
        .write_to(&mut bytes, format)
        .unwrap();
    bytes.into_inner()
}

fn context() -> egui::Context {
    let context = egui::Context::default();
    crate::ui::theme::apply(&context);
    egui_extras::install_image_loaders(&context);
    context.add_bytes_loader(std::sync::Arc::new(
        crate::ui::pictures::WebPictures::default(),
    ));
    context
}

fn image_rect(output: &egui::FullOutput) -> Option<egui::Rect> {
    output.shapes.iter().find_map(|shape| match &shape.shape {
        egui::Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default() => {
            Some(mesh.calc_bounds())
        }
        egui::Shape::Rect(rect) if rect.brush.is_some() => Some(rect.rect),
        _ => None,
    })
}

fn loaded(context: &egui::Context, source: &str) -> egui::FullOutput {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (output, _) = frame(context, source, vec![]);
        if image_rect(&output).is_some() {
            return output;
        }
        assert!(Instant::now() < deadline, "Markdown image did not load");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn embedded_images_decode_common_formats_stay_bounded_and_keep_link_targets() {
    for (format, mime) in [
        (image::ImageFormat::Png, "png"),
        (image::ImageFormat::Jpeg, "jpeg"),
        (image::ImageFormat::WebP, "webp"),
    ] {
        let context = context();
        let data = base64::engine::general_purpose::STANDARD.encode(encoded(format));
        let source = format!(
            "[![Image description](data:image/{mime};base64,{data})](https://example.com/image)"
        );
        let output = loaded(&context, &source);
        let rect = image_rect(&output).unwrap();
        assert!(rect.left() >= 8. && rect.right() <= 892.5);
        assert!((rect.width() / rect.height() - 2.).abs() < 0.01);
        let (clicked, _) = frame(&context, &source, click(rect.center()));
        assert!(
            clicked
                .platform_output
                .commands
                .iter()
                .any(|command| matches!(command,
                    egui::OutputCommand::OpenUrl(url) if url.url == "https://example.com/image"
                ))
        );
    }
    let context = context();
    let svg = "%3Csvg%20xmlns='http://www.w3.org/2000/svg'%20width='80'%20height='40'%3E%3Crect%20width='80'%20height='40'%20fill='red'/%3E%3C/svg%3E";
    loaded(
        &context,
        &format!("![SVG description](data:image/svg+xml,{svg})"),
    );
}

fn shows_text(output: &egui::FullOutput, label: &str) -> bool {
    output.shapes.iter().any(
        |shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == label),
    )
}

#[test]
fn remote_images_wait_for_a_click_and_failed_images_keep_readable_alt_text() {
    let png = encoded(image::ImageFormat::Png);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let source = format!("![Remote image](http://{address}/image.png)");
    let context = context();
    let button = "加载图片（127.0.0.1）";
    let mut output = None;
    for _ in 0..5 {
        let (rendered, _) = frame(&context, &source, vec![]);
        assert!(image_rect(&rendered).is_none());
        output = Some(rendered);
        thread::sleep(Duration::from_millis(40));
    }
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock),
        "a remote image was requested before the user allowed it"
    );

    let (clicked, _) = frame(&context, &source, click(position(&output.unwrap(), button)));
    assert!(image_rect(&clicked).is_none());
    assert!(context.data_mut(|data| {
        data.get_temp_mut_or_default::<std::collections::HashSet<String>>(egui::Id::new(
            "markdown-remote-images",
        ))
        .contains(&format!("http://{address}/image.png"))
    }));
    let server = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(5))
                }
                Err(error) => panic!("image request did not arrive: {error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut request = Vec::new();
        let mut buffer = [0; 1024];
        while !request.windows(4).any(|part| part == b"\r\n\r\n") {
            let read = stream.read(&mut buffer).unwrap();
            assert!(read > 0 && request.len() < 8192);
            request.extend_from_slice(&buffer[..read]);
        }
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", png.len()).unwrap();
        stream.write_all(&png).unwrap();
    });
    loaded(&context, &source);
    server.join().unwrap();

    let (failed, _) = frame(
        &context,
        "![Unavailable diagram](data:image/png;base64,invalid)",
        vec![],
    );
    assert!(shows_text(&failed, "图片：Unavailable diagram"));
}

#[test]
fn local_images_load_only_regular_files_within_the_size_limit() {
    let root = crate::workspace::fixture();
    let path = root.join("markdown image.png");
    std::fs::write(&path, encoded(image::ImageFormat::Png)).unwrap();
    let file_url = reqwest::Url::from_file_path(&path).unwrap();
    loaded(&context(), &format!("![Local image]({file_url})"));
    // As a reply carries a picture the model drew: the address in angle brackets, so
    // spaces and parentheses in the data folder's path do not end it.
    let drawn = root.join("drawn (1).png");
    std::fs::copy(&path, &drawn).unwrap();
    let drawn_url = reqwest::Url::from_file_path(&drawn).unwrap();
    loaded(
        &context(),
        &format!("Here it is.\n\n![图片](<{drawn_url}>)\n\n"),
    );

    // A relative path is the chat folder's file, and none without a folder.
    std::fs::copy(&path, root.join("chart.png")).unwrap();
    let in_folder = context();
    crate::ui::content::file_links::set_folder(&in_folder, Some(&root));
    loaded(&in_folder, "![Chart](chart.png)");
    // A space written as Markdown needs it.
    loaded(&in_folder, "![Chart](markdown%20image.png)");
    let elsewhere = context();
    for _ in 0..2 {
        let (output, _) = frame(&elsewhere, "![Chart](chart.png)", vec![]);
        assert!(image_rect(&output).is_none());
        assert!(shows_text(&output, "图片：Chart"));
    }

    let large = root.join("large.png");
    std::fs::File::create(&large)
        .unwrap()
        .set_len(20 * 1024 * 1024 + 1)
        .unwrap();
    let large = reqwest::Url::from_file_path(&large).unwrap().to_string();
    let empty = root.join("empty.png");
    std::fs::write(&empty, b"").unwrap();
    let empty = reqwest::Url::from_file_path(&empty).unwrap().to_string();
    let directory = reqwest::Url::from_directory_path(&root)
        .unwrap()
        .to_string();
    for source in [
        "/dev/zero",
        "file:///dev/zero",
        &large,
        &empty,
        &directory,
        "//host/share/x.png",
        r"\\\\host\\share\\x.png",
        "file://host/share/x.png",
        "file:////host/share/x.png",
        "ftp://example.com/x.png",
        "javascript:alert(1)",
    ] {
        let context = context();
        let markdown = format!("![Blocked]({source})");
        for _ in 0..2 {
            let (output, _) = frame(&context, &markdown, vec![]);
            assert!(image_rect(&output).is_none(), "{source} loaded");
            assert!(
                shows_text(&output, "图片：Blocked"),
                "{source} did not fall back to its alt text"
            );
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}
