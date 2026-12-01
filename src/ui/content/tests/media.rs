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

#[test]
fn local_and_http_images_load_and_failed_images_keep_readable_alt_text() {
    let root = crate::workspace::fixture();
    let png = encoded(image::ImageFormat::Png);
    let path = root.join("markdown image.png");
    std::fs::write(&path, &png).unwrap();
    let file_url = reqwest::Url::from_file_path(&path).unwrap();
    loaded(&context(), &format!("![Local image]({file_url})"));

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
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
    loaded(
        &context(),
        &format!("![Remote image](http://{address}/image.png)"),
    );
    server.join().unwrap();
    let (failed, _) = frame(
        &context(),
        "![Unavailable diagram](data:image/png;base64,invalid)",
        vec![],
    );
    assert!(failed.shapes.iter().any(|shape| matches!(&shape.shape,
        egui::Shape::Text(text) if text.galley.job.text == "图片：Unavailable diagram"
    )));
    std::fs::remove_dir_all(root).unwrap();
}
