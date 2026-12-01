use super::{
    Renderer,
    anchors::slug,
    inline::{InlineStyle, inline, label},
    tree::{self, Node},
};
use crate::ui::theme;
use eframe::egui::{self, Frame, Margin, Stroke};

impl Renderer<'_> {
    pub(super) fn heading(
        &mut self,
        ui: &mut egui::Ui,
        node: &Node<'_>,
        id: Option<&str>,
        style: InlineStyle<'_>,
    ) {
        let response = ui.scope(|ui| {
            inline(
                ui,
                &node.children.iter().collect::<Vec<_>>(),
                InlineStyle {
                    strong: true,
                    ..style
                },
            )
        });
        if let Some(document) = style.document {
            let target = id
                .map(str::to_owned)
                .unwrap_or_else(|| slug(&tree::text(&node.children)));
            document.register(ui, &target, response.response.rect);
        }
    }

    pub(super) fn quote(&mut self, ui: &mut egui::Ui, node: &Node<'_>, style: InlineStyle<'_>) {
        let response = Frame::NONE
            .inner_margin(Margin {
                left: 18,
                right: 0,
                top: 0,
                bottom: 0,
            })
            .show(ui, |ui| {
                self.sequence(
                    ui,
                    &node.children,
                    InlineStyle {
                        weak: true,
                        ..style
                    },
                );
            });
        let rect = response.response.rect;
        ui.painter().vline(
            rect.left() + 1.,
            rect.y_range(),
            Stroke::new(2.0_f32, theme::palette(ui.ctx()).border),
        );
    }

    pub(super) fn rule(&self, ui: &mut egui::Ui, style: InlineStyle<'_>) {
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 12.), egui::Sense::hover());
        ui.painter().hline(
            rect.x_range(),
            rect.center().y,
            Stroke::new(
                ui.ctx().pixels_per_point().recip(),
                theme::palette(ui.ctx()).border,
            ),
        );
        if let Some(stream) = style.stream {
            stream.block_tail(rect);
        }
    }

    pub(super) fn footnote(
        &mut self,
        ui: &mut egui::Ui,
        node: &Node<'_>,
        name: &str,
        style: InlineStyle<'_>,
    ) {
        if !self.footnotes_started {
            self.rule(ui, style);
            self.footnotes_started = true;
        }
        let number = style
            .document
            .map(|doc| doc.number(name))
            .unwrap_or_else(|| name.into());
        let target = format!("#fnref-{name}");
        let response = ui.horizontal_top(|ui| {
            label(
                ui,
                &format!("[{number}]"),
                InlineStyle {
                    link: Some(&target),
                    ..style
                },
            );
            ui.vertical(|ui| {
                self.sequence(
                    ui,
                    &node.children,
                    InlineStyle {
                        weak: true,
                        ..style
                    },
                )
            });
        });
        if let Some(document) = style.document {
            document.register(ui, &format!("fn-{name}"), response.response.rect);
        }
    }
}
