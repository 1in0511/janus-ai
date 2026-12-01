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
fn attachments_only_messages_are_not_filtered_and_unsupported_pdf_fails_before_network() {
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
