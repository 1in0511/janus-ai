use super::*;
use crate::{storage::attachments::Repository, ui::theme};
use std::time::{Duration, Instant};

fn frame(
    context: &egui::Context,
    files: &[Attachment],
    events: Vec<egui::Event>,
    width: f32,
) -> (egui::FullOutput, Option<usize>) {
    let mut removed = None;
    let output = context.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 650.),
            )),
            events,
            ..Default::default()
        },
        |context| {
            egui::CentralPanel::default().show(context, |ui| {
                removed = show(ui, files, true);
                let _ = ui.button("after-attachments");
            });
        },
    );
    (output, removed)
}

fn cards(output: &egui::FullOutput) -> Vec<egui::Rect> {
    output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Rect(rect)
                if rect.fill == egui::Color32::WHITE
                    && rect.stroke.color == egui::Color32::from_gray(233) =>
            {
                Some(rect.rect)
            }
            _ => None,
        })
        .collect()
}

#[test]
fn mixed_file_cards_stay_aligned_while_images_load_and_long_names_keep_remove_controls_visible() {
    let root = crate::workspace::fixture().join("Application Support 中文");
    let repository = Repository::new(&root.join("state.sqlite3"));
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(40, 20)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    let files = vec![
        repository.add_bytes("image.png", bytes.get_ref()).unwrap(),
        repository
            .add_bytes("paper.pdf", b"%PDF-1.7 fixture")
            .unwrap(),
        repository
            .add_bytes(
                &format!("{}.rs", "very-long-file-name-".repeat(20)),
                b"fn main() {}",
            )
            .unwrap(),
        repository.add_bytes("LICENSE", b"License text").unwrap(),
    ];
    let context = egui::Context::default();
    context.enable_accesskit();
    theme::apply(&context);
    crate::ui::pictures::install(&context);
    let (initial, _) = frame(&context, &files, vec![], 900.);
    let original = cards(&initial);
    assert_eq!(original.len(), 4);
    assert!(
        original
            .iter()
            .all(|rect| rect.top() == original[0].top() && rect.height() == original[0].height())
    );
    let mut controls: Vec<_> = initial
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .filter_map(|(_, node)| {
            (node.label() == Some("移除附件"))
                .then(|| node.bounds())
                .flatten()
        })
        .collect();
    assert_eq!(controls.len(), 4);
    let named = |name: &str| {
        initial
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .any(|(_, node)| {
                node.role() == egui::accesskit::Role::Button && node.label() == Some(name)
            })
    };
    assert!(
        named("LICENSE"),
        "a screen reader names each card by its file"
    );
    controls.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    for (card, control) in original.iter().zip(&controls) {
        assert!(
            card.contains(egui::pos2(control.x0 as f32, control.y0 as f32)),
            "remove control {control:?} escaped card {card:?}"
        );
        assert!(
            card.contains(egui::pos2(control.x1 as f32, control.y1 as f32)),
            "remove control {control:?} escaped card {card:?}"
        );
        assert!(((control.y0 + control.y1) as f32 / 2. - card.center().y).abs() < 1.);
    }
    let image = egui::Image::new(
        crate::ui::pictures::thumbnail(
            &format!("file://{}", files[0].path.as_ref().unwrap().display()),
            "image/png",
        )
        .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (output, _) = frame(&context, &files, vec![], 900.);
        assert_eq!(
            cards(&output),
            original,
            "decoding a thumbnail moved the other cards"
        );
        if matches!(
            image.load_for_size(&context, egui::Vec2::splat(36.)),
            Ok(egui::load::TexturePoll::Ready { .. })
        ) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "image stored under a spaced/Unicode path did not load"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let target = controls[2];
    let pos = egui::pos2(
        ((target.x0 + target.x1) / 2.) as f32,
        ((target.y0 + target.y1) / 2.) as f32,
    );
    let (_, removed) = frame(
        &context,
        &files,
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ],
        900.,
    );
    assert_eq!(removed, Some(2));
    let (narrow, _) = frame(&context, &files, vec![], 390.);
    assert!(
        cards(&narrow)
            .iter()
            .all(|rect| rect.top() == original[0].top())
    );
    for shape in &narrow.shapes {
        if let egui::Shape::Rect(rect) = &shape.shape
            && rect.fill == egui::Color32::WHITE
            && rect.stroke.color == egui::Color32::from_gray(233)
        {
            let visible = rect.rect.intersect(shape.clip_rect);
            if visible.is_positive() {
                assert!(visible.left() >= 8. && visible.right() <= 382.5);
            }
        }
    }
    std::fs::remove_dir_all(root.parent().unwrap()).unwrap();
}

fn bounds(output: &egui::FullOutput, label: &str) -> Option<egui::Rect> {
    output
        .platform_output
        .accesskit_update
        .as_ref()?
        .nodes
        .iter()
        .find_map(|(_, node)| {
            (node.label() == Some(label))
                .then(|| node.bounds())
                .flatten()
        })
        .map(|rect| {
            egui::Rect::from_min_max(
                egui::pos2(rect.x0 as f32, rect.y0 as f32),
                egui::pos2(rect.x1 as f32, rect.y1 as f32),
            )
        })
}

fn click(pos: egui::Pos2) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        },
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        },
    ]
}

#[test]
fn overflowing_attachments_scroll_in_one_row_and_shrink_without_stranding_cards() {
    let context = egui::Context::default();
    context.enable_accesskit();
    theme::apply(&context);
    egui_extras::install_image_loaders(&context);
    let files: Vec<_> = (0..8)
        .map(|index| Attachment {
            id: index.to_string(),
            name: format!("file-{index}.rs"),
            media_type: "text/plain".into(),
            ..Default::default()
        })
        .collect();
    let (single, _) = frame(&context, &files[..1], vec![], 390.);
    let baseline = bounds(&single, "after-attachments").unwrap();
    assert!(bounds(&single, "下一个附件").is_none());
    let (all, _) = frame(&context, &files, vec![], 390.);
    assert_eq!(
        bounds(&all, "after-attachments").unwrap().top(),
        baseline.top()
    );
    let last = cards(&all).last().copied().unwrap();
    assert!(
        last.right() <= 354.5,
        "new uploads must be scrolled into view"
    );
    let previous = bounds(&all, "上一个附件").unwrap().center();
    let (back, _) = frame(&context, &files, click(previous), 390.);
    assert!(cards(&back).last().unwrap().left() > last.left());
    let (forward, _) = frame(
        &context,
        &files,
        click(bounds(&back, "下一个附件").unwrap().center()),
        390.,
    );
    assert_eq!(cards(&forward).last(), Some(&last));
    let last_remove = last.right_center() - egui::vec2(16., 0.);
    let (_, removed) = frame(&context, &files, click(last_remove), 390.);
    assert_eq!(removed, Some(7));
    let (shrunk, _) = frame(&context, &files[..1], vec![], 390.);
    assert!(bounds(&shrunk, "下一个附件").is_none());
    assert_eq!(cards(&shrunk)[0].left(), 8.);
    assert_eq!(
        bounds(&shrunk, "after-attachments").unwrap().top(),
        baseline.top()
    );
}

#[test]
fn file_categories_keep_native_content_types_and_show_distinct_type_icons() {
    use crate::{domain::attachment::AttachmentKind, ui::atoms::Icon};
    let cases = [
        (
            "image.png",
            "image/png",
            AttachmentKind::Image,
            Icon::ImageFile,
        ),
        (
            "paper.pdf",
            "application/pdf",
            AttachmentKind::Pdf,
            Icon::PdfFile,
        ),
        (
            "app.svg",
            "text/plain",
            AttachmentKind::Code,
            Icon::CodeFile,
        ),
        (
            "app.tsx",
            "text/plain",
            AttachmentKind::Code,
            Icon::CodeFile,
        ),
        (
            "LICENSE",
            "text/plain",
            AttachmentKind::Text,
            Icon::TextFile,
        ),
    ];
    let mut icons = std::collections::BTreeSet::new();
    for (name, media_type, kind, icon) in cases {
        let attachment = Attachment {
            name: name.into(),
            media_type: media_type.into(),
            ..Default::default()
        };
        assert_eq!(attachment.kind(), kind);
        if kind == AttachmentKind::Code {
            assert!(attachment.is_text());
        }
        icons.insert(icon.svg().0);
    }
    assert_eq!(icons.len(), 4);
}

#[test]
fn a_click_on_a_card_shows_the_attachment_and_its_text_as_the_model_gets_it() {
    use crate::ui::components::attachment_preview::{Preview, requested, show as preview};
    let root = crate::workspace::fixture();
    let repository = Repository::new(&root.join("state.sqlite3"));
    let pdf = crate::office::tests::pdf_saying("Quarterly revenue rose");
    let files = vec![
        repository
            .add_bytes("notes.txt", b"first line\nsecond line")
            .unwrap(),
        repository.add_bytes("report.pdf", pdf.as_bytes()).unwrap(),
        repository
            .add_bytes("scan.pdf", b"%PDF-1.4 no pages")
            .unwrap(),
    ];
    let context = egui::Context::default();
    theme::apply(&context);
    let (output, _) = frame(&context, &files, vec![], 900.);
    let card = cards(&output)[0];
    // A click on the card, its name or its size asks to show it; one on its remove
    // button does not.
    for at in [
        card.center(),
        egui::pos2(card.left() + 64., card.center().y - 7.),
        egui::pos2(card.left() + 64., card.center().y + 8.),
    ] {
        let (_, removed) = frame(&context, &files, click(at), 900.);
        assert_eq!(removed, None);
        assert_eq!(
            requested(&context).map(|file| file.name),
            Some("notes.txt".into()),
            "{at:?}"
        );
        frame(&context, &files, vec![], 900.);
    }
    let close = egui::pos2(card.right() - 16., card.center().y);
    let (_, removed) = frame(&context, &files, click(close), 900.);
    assert_eq!(removed, Some(0));
    assert!(requested(&context).is_none());
    // The preview reads the text off the UI thread: a PDF's as Janus takes it out.
    let read = |file: &Attachment, window: usize| {
        let mut shown = Preview::new(&context, file.clone(), window);
        let until = Instant::now() + Duration::from_secs(5);
        while shown.text().is_none() && Instant::now() < until {
            let _ = context.run(egui::RawInput::default(), |context| {
                assert!(preview(context, &mut shown));
            });
            std::thread::sleep(Duration::from_millis(5));
        }
        shown
    };
    for (file, expected) in [
        (&files[0], "first line\nsecond line"),
        (&files[1], "Quarterly revenue rose"),
        (&files[2], "扫描件"),
    ] {
        let shown = read(file, 1_000_000);
        let text = shown.text().unwrap_or_default();
        assert!(text.contains(expected), "{text}");
        assert!(!shown.cut_to_fit());
    }
    // Text too long for the model's window is said to go as its start and end.
    let log: String = (1..=4_000)
        .map(|line| format!("line {line} ok\n"))
        .collect();
    let long = repository.add_bytes("app.log", log.as_bytes()).unwrap();
    assert!(read(&long, 8_000).cut_to_fit());
    assert!(!read(&long, 1_000_000).cut_to_fit());
    // A long PDF keeps the reader's note of where its text stops.
    let pdf = crate::office::tests::pdf_saying(&"Revenue rose. ".repeat(20_000));
    let book = repository.add_bytes("book.pdf", pdf.as_bytes()).unwrap();
    let shown = read(&book, 1_000_000);
    let text = shown.text().unwrap_or_default();
    assert!(
        text.contains("[The text stops here, on page 1 of 1"),
        "{}",
        &text[text.len().saturating_sub(300)..]
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_large_photo_is_shown_from_a_small_copy_made_away_from_the_window() {
    let root = crate::workspace::fixture();
    let repository = Repository::new(&root.join("state.sqlite3"));
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(4000, 3000)
        .write_to(&mut bytes, image::ImageFormat::Jpeg)
        .unwrap();
    let mut photo = repository.add_bytes("photo.jpg", bytes.get_ref()).unwrap();
    for data in [None, Some(bytes.into_inner().into())] {
        // Kept as a file, as sent messages are, and in memory, as before sending.
        photo.data = data;
        let files = [photo.clone()];
        let context = egui::Context::default();
        theme::apply(&context);
        crate::ui::pictures::install(&context);
        let started = Instant::now();
        frame(&context, &files, vec![], 900.);
        assert!(
            // Decoding the photo here took seconds in a test build.
            started.elapsed() < Duration::from_secs(1),
            "the first frame does not wait for the photo: {:?}",
            started.elapsed()
        );
        let held = |kind: &str| -> usize {
            let loaders = context.loaders();
            match kind {
                "images" => loaders.image.lock().iter().map(|l| l.byte_size()).sum(),
                _ => loaders.texture.lock().iter().map(|l| l.byte_size()).sum(),
            }
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        while held("textures") == 0 {
            assert!(
                Instant::now() < deadline,
                "the photo's card never showed it"
            );
            std::thread::sleep(Duration::from_millis(5));
            frame(&context, &files, vec![], 900.);
        }
        // 341 × 256 pixels, not 4000 × 3000: about 350 KB each, not 48 MB.
        assert!(held("textures") < 1 << 20, "{}", held("textures"));
        assert!(held("images") < 1 << 20, "{}", held("images"));
    }
}

#[test]
fn a_photo_scrolled_away_before_it_was_read_leaves_nothing_behind() {
    let root = crate::workspace::fixture();
    let repository = Repository::new(&root.join("state.sqlite3"));
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(400, 300)
        .write_to(&mut bytes, image::ImageFormat::Jpeg)
        .unwrap();
    let photo = repository.add_bytes("photo.jpg", bytes.get_ref()).unwrap();
    let context = egui::Context::default();
    theme::apply(&context);
    crate::ui::pictures::install(&context);
    // Drawn once, as every row is on the frame a chat opens, then skipped.
    frame(&context, &[photo], vec![], 900.);
    let made = |context: &egui::Context| -> usize {
        context
            .loaders()
            .image
            .lock()
            .iter()
            .map(|loader| loader.byte_size())
            .sum()
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while made(&context) == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    // The file was read for the copy only: nothing keeps its bytes, which nothing would
    // ever let go of while the card is out of view.
    let held: usize = context
        .loaders()
        .bytes
        .lock()
        .iter()
        .map(|loader| loader.byte_size())
        .sum();
    assert!(held < bytes.get_ref().len(), "{held} bytes held");
    assert!(made(&context) > 0, "the small copy was never made");
}
