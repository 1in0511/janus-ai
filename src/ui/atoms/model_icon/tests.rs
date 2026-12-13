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
            if uri.ends_with("/deepseek.svg") {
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
    // Fixtures in place of the built-in logos: the first bytes kept for an address stay.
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
fn every_provider_and_model_family_has_a_built_in_logo_that_decodes_without_the_network() {
    use crate::domain::settings::Provider;
    let brands: Vec<&str> = Provider::ALL
        .iter()
        .map(|provider| provider.logo())
        .chain(FAMILIES.iter().map(|(brand, _)| *brand))
        .collect();
    for brand in &brands {
        assert!(
            LOGOS.iter().any(|(name, ..)| name == brand),
            "no logo for {brand}"
        );
    }
    for name in SINGLE_COLOR {
        assert!(LOGOS.iter().any(|(logo, ..)| *logo == name), "{name}");
    }
    // Every logo is in memory, so none can wait on the network.
    assert!(LOGOS.iter().all(|(_, uri, _)| uri.starts_with("bytes://")));
    let context = egui::Context::default();
    egui_extras::install_image_loaders(&context);
    crate::ui::theme::apply(&context);
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        context.set_theme(theme);
        for &(name, ..) in LOGOS {
            match ModelIcon::load_brand(&context, Some(name), 16.) {
                ModelIcon::Ready(texture, _) => {
                    assert_eq!(texture.size, egui::Vec2::splat(16.), "{name}")
                }
                _ => panic!("the {name} logo did not decode in {theme:?}"),
            }
        }
    }
    assert!(matches!(
        ModelIcon::load_provider(&context, Provider::SiliconFlow, 16.),
        ModelIcon::Ready(..)
    ));
    assert!(
        LOGOS
            .iter()
            .all(|(name, uri, _)| uri.ends_with(&format!("/{name}.svg")))
    );
}

#[test]
fn single_color_logos_take_the_text_color_in_the_dark_appearance() {
    let context = egui::Context::default();
    egui_extras::install_image_loaders(&context);
    context.add_bytes_loader(context.loaders().include.clone());
    context.include_bytes(
        icon_uri("gpt-5").unwrap(),
        br#"<svg fill="currentColor" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect width="24" height="24"/></svg>"#.as_slice(),
    );
    context.include_bytes(
        icon_uri("claude-sonnet-4").unwrap(),
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="10" fill="#D97757"/></svg>"##.as_slice(),
    );
    crate::ui::theme::apply(&context);
    let tints = |theme: egui::Theme| {
        context.set_theme(theme);
        ["gpt-5", "claude-sonnet-4"].map(|model| match ModelIcon::load(&context, model, 16.) {
            ModelIcon::Ready(_, tint) => tint,
            _ => panic!("{model} did not load"),
        })
    };
    assert_eq!(tints(egui::Theme::Light), [egui::Color32::WHITE; 2]);
    let text = crate::ui::theme::palette::Palette::of(egui::Theme::Dark).text;
    assert_eq!(tints(egui::Theme::Dark), [text, egui::Color32::WHITE]);
    // The logo itself was redrawn in white, so the tint is its color.
    let egui::load::BytesPoll::Ready { bytes, .. } = context
        .try_load_bytes("bytes://tintable/openai.svg")
        .unwrap()
    else {
        panic!("no tintable logo");
    };
    let svg = String::from_utf8_lossy(&bytes);
    assert!(svg.contains(r##"fill="#ffffff""##) && !svg.contains("currentColor"));
}
