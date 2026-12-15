use super::*;
use crate::domain::{attachment::Attachment, settings::Provider};
use crate::inference::Api;

fn attachment(name: &str, media: &str, data: &[u8]) -> Attachment {
    Attachment {
        name: name.into(),
        media_type: media.into(),
        data: Some(data.into()),
        byte_len: data.len() as u64,
        ..Default::default()
    }
}

#[test]
fn each_protocol_sends_images_documents_and_text_as_native_content_parts() {
    let message = Message {
        replay: None,
        role: Role::User,
        content: "read these".into(),
        reasoning_content: None,
        attachments: vec![
            attachment("photo.png", "image/png", b"image"),
            attachment("paper.pdf", "application/pdf", b"%PDF-document"),
            attachment("app.rs", "text/plain", b"fn main() {}"),
        ],
    };
    let settings = support::codec_settings(Api::Native);
    let chat = request_body(&settings, std::slice::from_ref(&message), Api::Chat);
    assert_eq!(
        chat["messages"][0]["content"][1]["image_url"]["url"],
        "data:image/png;base64,aW1hZ2U="
    );
    assert_eq!(
        chat["messages"][0]["content"][2]["file"]["filename"],
        "paper.pdf"
    );
    let responses = request_body(&settings, std::slice::from_ref(&message), Api::Responses);
    assert_eq!(responses["input"][0]["content"][1]["type"], "input_image");
    assert_eq!(responses["input"][0]["content"][2]["type"], "input_file");
    assert!(
        responses["input"][0]["content"][3]["text"]
            .as_str()
            .unwrap()
            .contains("fn main() {}")
    );
    let claude = request_body(&settings, std::slice::from_ref(&message), Api::Anthropic);
    assert_eq!(
        claude["messages"][0]["content"][1]["source"]["media_type"],
        "image/png"
    );
    assert_eq!(claude["messages"][0]["content"][2]["type"], "document");
    let gemini = request_body(&settings, std::slice::from_ref(&message), Api::Gemini);
    assert_eq!(
        gemini["contents"][0]["parts"][2]["inlineData"]["mimeType"],
        "application/pdf"
    );
    let mut message = message;
    message
        .attachments
        .retain(|a| a.media_type != "application/pdf");
    let ollama = request_body(&settings, &[message], Api::Ollama);
    assert_eq!(ollama["messages"][0]["images"][0], "aW1hZ2U=");
    assert!(
        ollama["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("app.rs")
    );
}

#[test]
fn attachments_only_messages_are_not_filtered_and_a_pdf_without_text_fails_before_network() {
    let mut messages = vec![Message {
        replay: None,
        role: Role::User,
        content: String::new(),
        reasoning_content: None,
        attachments: vec![attachment("paper.pdf", "application/pdf", b"%PDF-file")],
    }];
    for api in [Api::Anthropic, Api::Gemini, Api::Responses] {
        let body = request_body(&support::codec_settings(api), &messages, api);
        assert!(body.to_string().contains("application/pdf"));
    }
    let settings = Settings {
        connection: crate::domain::settings::ModelService {
            provider: Provider::Ollama,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(
        crate::inference::prepare_attachments(&settings, &mut messages)
            .unwrap_err()
            .contains("PDF")
    );
}

#[test]
fn services_that_cannot_read_pdfs_get_their_text() {
    let content = "BT /F1 12 Tf 72 700 Td (Quarterly revenue rose 12%.) Tj ET";
    let pdf = format!(
        "%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
         2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
         3 0 obj << /Type /Page /Parent 2 0 R /Contents 4 0 R \
         /Resources << /Font << /F1 << /Subtype /Type1 /BaseFont /Helvetica >> >> >> >> endobj\n\
         4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
         trailer << /Root 1 0 R >>\n%%EOF",
        content.len()
    );
    let message = || Message {
        replay: None,
        role: Role::User,
        content: "summarize".into(),
        reasoning_content: None,
        attachments: vec![attachment("report.pdf", "application/pdf", pdf.as_bytes())],
    };
    for provider in [Provider::DeepSeek, Provider::Ollama] {
        let settings = Settings {
            connection: crate::domain::settings::ModelService {
                provider,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut messages = vec![message()];
        crate::inference::prepare_attachments(&settings, &mut messages).unwrap();
        let file = &messages[0].attachments[0];
        assert_eq!(
            (file.name.as_str(), file.media_type.as_str()),
            ("report.pdf", "text/plain")
        );
        let text = file.text().unwrap();
        assert!(text.ends_with("\n\nQuarterly revenue rose 12%."), "{text}");
        assert!(text.contains("in place of the file"), "{text}");
        // A PDF with no text stops the message it is sent with, and goes as a note once
        // it is further back, so the chat can go on.
        let scan = |content: &str| Message {
            content: content.into(),
            attachments: vec![attachment(
                "scan.pdf",
                "application/pdf",
                b"%PDF-1.4\n%%EOF",
            )],
            ..message()
        };
        let mut messages = vec![scan("read this")];
        let error = crate::inference::prepare_attachments(&settings, &mut messages).unwrap_err();
        assert!(error.contains("scan.pdf"), "{error}");
        let mut messages = vec![scan("read this"), message()];
        crate::inference::prepare_attachments(&settings, &mut messages).unwrap();
        let note = messages[0].attachments[0].text().unwrap();
        assert!(note.starts_with("(Janus could not send this PDF"), "{note}");
    }
    let official = |provider: Provider, base_url: &str| Settings {
        connection: crate::domain::settings::ModelService {
            provider,
            base_url: base_url.into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let reads = |settings: &Settings| {
        let mut messages = vec![message()];
        crate::inference::prepare_attachments(settings, &mut messages).unwrap();
        messages[0].attachments[0].is_pdf()
    };
    assert!(
        reads(&official(Provider::OpenAi, "https://api.openai.com/v1")),
        "OpenAI reads the PDF itself"
    );
    assert!(reads(&official(
        Provider::Anthropic,
        "https://api.anthropic.com"
    )));
    // LM Studio and gateways set up with the OpenAI preset get the text, as does
    // MiniMax, which speaks Anthropic's protocol.
    assert!(!reads(&official(
        Provider::OpenAi,
        "http://localhost:1234/v1"
    )));
    assert!(!reads(&official(
        Provider::MiniMax,
        "https://api.minimaxi.com/anthropic"
    )));
}

#[test]
fn a_picture_an_older_janus_kept_whole_is_sent_smaller() {
    // A wide screenshot, as 1.0.2 kept it: over 8000 pixels a side, which Claude refuses.
    let picture = image::RgbImage::from_fn(9000, 40, |x, y| {
        image::Rgb([(x % 251) as u8, (y % 241) as u8, ((x ^ y) % 239) as u8])
    });
    let mut wide = std::io::Cursor::new(Vec::new());
    picture
        .write_to(&mut wide, image::ImageFormat::Png)
        .unwrap();
    let mut kept = attachment("wide.png", "image/png", wide.get_ref());
    kept.id = "kept-by-an-older-janus".into();
    let mut messages = vec![Message {
        replay: None,
        role: Role::User,
        content: "look".into(),
        reasoning_content: None,
        attachments: vec![kept],
    }];
    let settings = Settings::default();
    for _ in 0..2 {
        let mut messages = messages.clone();
        crate::inference::prepare_attachments(&settings, &mut messages).unwrap();
        let sent = &messages[0].attachments[0];
        let data = sent.data.as_deref().unwrap();
        assert_eq!(sent.byte_len, data.len() as u64);
        let (width, height) = image::load_from_memory(data)
            .unwrap()
            .into_rgb8()
            .dimensions();
        assert!(width.max(height) < 8000, "{width}x{height}");
    }
    // One within what services take goes as it is.
    let small =
        crate::workspace::tools::image::tests::encoded(40, 30, false, image::ImageFormat::Png);
    messages[0].attachments = vec![attachment("small.png", "image/png", &small)];
    crate::inference::prepare_attachments(&settings, &mut messages).unwrap();
    assert_eq!(
        messages[0].attachments[0].data.as_deref(),
        Some(small.as_slice())
    );
}

#[test]
fn an_attachment_gone_from_an_earlier_message_goes_as_a_note() {
    let gone = Attachment {
        name: "photo.png".into(),
        media_type: "image/png".into(),
        byte_len: 10,
        ..Default::default()
    };
    let message = |content: &str, attachments: Vec<Attachment>| Message {
        replay: None,
        role: Role::User,
        content: content.into(),
        reasoning_content: None,
        attachments,
    };
    let settings = Settings::default();
    let mut messages = vec![
        message("look", vec![gone.clone()]),
        message("and now?", Vec::new()),
    ];
    crate::inference::prepare_attachments(&settings, &mut messages).unwrap();
    let note = &messages[0].attachments[0];
    assert_eq!(
        (note.name.as_str(), note.media_type.as_str()),
        ("photo.png", "text/plain")
    );
    assert!(
        note.text()
            .unwrap()
            .starts_with("(This attachment is no longer available"),
        "{:?}",
        note.text()
    );
    // The message being sent needs its own.
    let mut messages = vec![message("look", vec![gone])];
    assert!(crate::inference::prepare_attachments(&settings, &mut messages).is_err());
}

#[test]
fn a_pdf_too_long_for_the_service_goes_as_its_text() {
    // 120 pages, each saying the same line.
    let pages = 120;
    let content = "BT /F1 12 Tf 72 700 Td (Chapter text.) Tj ET";
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        format!(
            "<< /Type /Pages /Kids [{}] /Count {pages} >>",
            (0..pages)
                .map(|i| format!("{} 0 R", i + 4))
                .collect::<Vec<_>>()
                .join(" ")
        ),
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        ),
    ];
    for _ in 0..pages {
        objects.push(
            "<< /Type /Page /Parent 2 0 R /Contents 3 0 R /Resources << /Font << /F1 \
             << /Subtype /Type1 /BaseFont /Helvetica >> >> >> >>"
                .into(),
        );
    }
    let mut pdf = String::from("%PDF-1.4\n");
    for (number, body) in (1..).zip(&objects) {
        pdf.push_str(&format!("{number} 0 obj {body} endobj\n"));
    }
    pdf.push_str("trailer << /Root 1 0 R >>\n%%EOF");
    let settings = Settings {
        connection: crate::domain::settings::ModelService {
            provider: Provider::OpenAi,
            base_url: "https://api.openai.com/v1".into(),
            context_window_tokens: 1_000_000,
            ..Default::default()
        },
        ..Default::default()
    };
    let send = |pdf: &[u8]| {
        let mut messages = vec![Message {
            replay: None,
            role: Role::User,
            content: "summarize".into(),
            reasoning_content: None,
            attachments: vec![attachment("book.pdf", "application/pdf", pdf)],
        }];
        crate::inference::prepare_attachments(&settings, &mut messages).unwrap();
        messages.remove(0).attachments.remove(0)
    };
    let file = send(pdf.as_bytes());
    assert_eq!(file.media_type, "text/plain");
    assert!(file.text().unwrap().contains("Chapter text."));
    // A short one still goes as it is.
    let short = pdf.replace(&format!("/Count {pages}"), "/Count 1");
    let short = short.replacen(
        &format!(
            "[{}]",
            (0..pages)
                .map(|i| format!("{} 0 R", i + 4))
                .collect::<Vec<_>>()
                .join(" ")
        ),
        "[4 0 R]",
        1,
    );
    assert!(send(short.as_bytes()).is_pdf());
    // Claude refuses encrypted PDFs, even ones that open without a password: those go
    // as their text, and one that needs a password goes as it is.
    let locked = send(include_bytes!("../../pdf/fixtures/locked-aes-128.pdf"));
    assert_eq!(locked.media_type, "text/plain");
    assert!(locked.text().unwrap().contains("Locked Hello"));
    assert!(send(include_bytes!("../../pdf/fixtures/password-aes-128.pdf")).is_pdf());
}

#[test]
fn text_too_long_for_the_window_goes_as_its_start_and_end() {
    let settings = |window: u32| Settings {
        connection: crate::domain::settings::ModelService {
            provider: Provider::OpenAi,
            base_url: "https://api.openai.com/v1".into(),
            context_window_tokens: window,
            ..Default::default()
        },
        ..Default::default()
    };
    let log: String = (1..=20_000)
        .map(|line| format!("line {line} ok\n"))
        .collect();
    let send = |window: u32, text: &str| {
        let mut messages = vec![Message {
            replay: None,
            role: Role::User,
            content: "why did it fail?".into(),
            reasoning_content: None,
            attachments: vec![attachment("app.log", "text/plain", text.as_bytes())],
        }];
        crate::inference::prepare_attachments(&settings(window), &mut messages).unwrap();
        messages.remove(0).attachments.remove(0)
    };
    // It fits a large window whole.
    assert_eq!(send(1_000_000, &log).text().unwrap(), log);
    // In a 32K window, a quarter of it each from the start and the end, at line ends: 8K
    // tokens of about three bytes.
    let file = send(32_000, &log);
    let text = file.text().unwrap();
    assert!(text.starts_with("line 1 ok\n"), "{}", &text[..40]);
    assert!(text.ends_with("line 20000 ok\n"));
    let (start, rest) = text.split_once("\n[… ").unwrap();
    let (note, end) = rest.split_once("]\n").unwrap();
    assert!(
        start.len() <= 24_000 && start.len() > 23_900,
        "{}",
        start.len()
    );
    assert!(end.len() <= 24_000 && end.len() > 23_900, "{}", end.len());
    assert!(
        start.ends_with(" ok") && end.starts_with("line "),
        "{start:?}"
    );
    assert!(
        note.contains("KB in the middle of this file are left out"),
        "{note}"
    );
    // Chinese takes more of the window for its bytes.
    let chinese = "日志内容".repeat(20_000);
    let file = send(32_000, &chinese);
    let text = file.text().unwrap();
    let (start, rest) = text.split_once("\n[… ").unwrap();
    let end = rest.split_once("]\n").unwrap().1;
    let count = |text: &str| text.len().div_ceil(3) + text.chars().count().div_ceil(2);
    assert!(
        count(start) <= 8_000 && count(start) > 7_900,
        "{}",
        count(start)
    );
    assert!(count(end) <= 8_000 && count(end) > 7_900, "{}", count(end));
    // The files of one message share the window: two that each fit alone are both cut,
    // and a small one next to a long one stays whole.
    let half: String = (1..=4_000)
        .map(|line| format!("line {line} ok\n"))
        .collect();
    let send_all = |files: &[(&str, &str)]| {
        let mut messages = vec![Message {
            replay: None,
            role: Role::User,
            content: "compare them".into(),
            reasoning_content: None,
            attachments: files
                .iter()
                .map(|(name, text)| attachment(name, "text/plain", text.as_bytes()))
                .collect(),
        }];
        crate::inference::prepare_attachments(&settings(32_000), &mut messages).unwrap();
        messages
            .remove(0)
            .attachments
            .iter()
            .map(|file| file.text().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(send_all(&[("a.log", &half)]), std::slice::from_ref(&half));
    let both = send_all(&[("a.log", &half), ("b.log", &half)]);
    assert!(both.iter().all(|text| text.contains("left out by Janus")));
    assert!(both[0].len() + both[1].len() < 72_000, "{}", both[0].len());
    let pair = send_all(&[("small.txt", "the config"), ("app.log", &log)]);
    assert_eq!(pair[0], "the config");
    assert!(pair[1].contains("left out by Janus"));
}

#[test]
fn pictures_sent_before_go_as_a_note_to_a_model_that_reads_none() {
    use crate::domain::model::{ContextSource, ModelContext};
    let message = |content: &str, attachments: Vec<Attachment>| Message {
        replay: None,
        role: Role::User,
        content: content.into(),
        reasoning_content: None,
        attachments,
    };
    let picture =
        crate::workspace::tools::image::tests::encoded(40, 30, false, image::ImageFormat::Png);
    let chat = vec![
        message("look", vec![attachment("photo.png", "image/png", &picture)]),
        message("and now?", Vec::new()),
    ];
    let mut settings = support::codec_settings(Api::Chat);
    settings.model = "text-only".into();
    for (images, kept) in [(Some(false), false), (Some(true), true), (None, true)] {
        let mut context = ModelContext::new(128000, None, ContextSource::ModelsDev).unwrap();
        context.images = images;
        settings.model_contexts.insert("text-only".into(), context);
        let mut messages = chat.clone();
        crate::inference::prepare_attachments(&settings, &mut messages).unwrap();
        let body = request_body(&settings, &messages, Api::Chat).to_string();
        assert_eq!(body.contains("image_url"), kept, "{images:?}: {body}");
        assert_eq!(
            body.contains("this model cannot see pictures"),
            !kept,
            "{images:?}"
        );
    }
}
