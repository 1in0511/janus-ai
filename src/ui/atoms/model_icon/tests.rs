use super::*;

#[test]
fn model_family_takes_priority_over_host_without_matching_unrelated_names() {
    assert_eq!(
        brand("openai/deepseek-r1-distill-qwen-7b"),
        Some("deepseek")
    );
    assert_eq!(
        brand("openrouter/anthropic/Claude-Sonnet-4"),
        Some("claude")
    );
    assert_eq!(brand("Qwen3.5:latest"), Some("qwen"));
    assert_eq!(brand("google/gemma-3-27b"), Some("gemma"));
    assert_eq!(brand("custom-gpt-helper"), None);
    assert_eq!(brand("metadata-model"), None);
    assert_eq!(brand(""), None);
}

#[test]
fn loading_icons_show_a_spinner_and_failed_or_unknown_icons_are_hidden() {
    use egui::load::{BytesLoadResult, BytesLoader, BytesPoll, LoadError};
    struct PendingIcon;
    impl BytesLoader for PendingIcon {
        fn id(&self) -> &str {
            "pending-brand-icon"
        }
        fn load(&self, _: &egui::Context, uri: &str) -> BytesLoadResult {
            if uri.ends_with("/deepseek-color.svg") {
                Ok(BytesPoll::Pending { size: None })
            } else {
                Err(LoadError::NotSupported)
            }
        }
        fn forget(&self, _: &str) {}
        fn forget_all(&self) {}
        fn byte_size(&self) -> usize {
            0
        }
    }
    let context = egui::Context::default();
    egui_extras::install_image_loaders(&context);
    // Serve the CDN fixtures from memory before the HTTP loader is consulted.
    context.add_bytes_loader(context.loaders().include.clone());
    context.add_bytes_loader(std::sync::Arc::new(PendingIcon));
    context.include_bytes(
        icon_uri("claude-sonnet-4").unwrap(),
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="10" fill="#D97757"/></svg>"##.as_slice(),
    );
    context.include_bytes(icon_uri("qwen3").unwrap(), b"invalid SVG".as_slice());
    let mut visible = Vec::new();
    let output = context.run(
        egui::RawInput {
            time: Some(1.),
            ..Default::default()
        },
        |context| {
            egui::CentralPanel::default().show(context, |ui| {
                for (index, model) in ["claude-sonnet-4", "deepseek-v3", "qwen3", "custom-model"]
                    .iter()
                    .enumerate()
                {
                    let rect = Rect::from_min_size(
                        egui::pos2(20. + index as f32 * 24., 20.),
                        egui::Vec2::splat(16.),
                    );
                    let icon = ModelIcon::load(context, model, 16.);
                    visible.push(icon.is_visible());
                    icon.paint(ui, rect);
                }
            });
        },
    );
    let textures: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default() => {
                Some((mesh.calc_bounds(), mesh.texture_id))
            }
            egui::Shape::Rect(rect) => rect
                .brush
                .as_ref()
                .map(|brush| (rect.rect, brush.fill_texture_id)),
            _ => None,
        })
        .map(|(rect, texture)| {
            assert!(rect.width() <= 16. && rect.height() <= 16.);
            texture
        })
        .collect();
    assert_eq!(textures.len(), 1);
    assert_eq!(visible, [true, true, false, false]);
    assert_eq!(
        output
            .shapes
            .iter()
            .filter(|shape| matches!(&shape.shape, egui::Shape::Path(_)))
            .count(),
        1
    );
    assert!(
        !output
            .shapes
            .iter()
            .any(|shape| matches!(&shape.shape, egui::Shape::Text(_)))
    );
}

#[test]
#[ignore = "requires external CDN access"]
fn brand_svgs_load_and_decode_through_the_actual_https_image_loader() {
    use std::time::{Duration, Instant};
    let context = egui::Context::default();
    egui_extras::install_image_loaders(&context);
    for model in ["gpt-4o", "claude-sonnet-4", "deepseek-v3", "qwen3"] {
        let image =
            egui::Image::new(icon_uri(model).unwrap()).fit_to_exact_size(egui::Vec2::splat(16.));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match image.load_for_size(&context, egui::Vec2::splat(16.)) {
                Ok(TexturePoll::Ready { texture }) => {
                    assert_eq!(texture.size, egui::Vec2::splat(16.));
                    break;
                }
                Ok(TexturePoll::Pending { .. }) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Ok(_) => panic!("{model} CDN icon timed out"),
                Err(error) => panic!("{model} CDN icon did not load: {error}"),
            }
        }
    }
}
