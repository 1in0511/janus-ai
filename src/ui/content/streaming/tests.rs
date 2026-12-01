use super::*;

#[test]
fn entry_fade_reuses_the_layout_and_does_not_replay_when_more_text_arrives() {
    let context = egui::Context::default();
    for time in [1., 1.09, 2., 3.] {
        let text = if time < 3. {
            "hello world\nnext line"
        } else {
            "hello world\nnext line appended"
        };
        let mut original = None;
        let output = context.run(
            egui::RawInput {
                time: Some(time),
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    let galley = ui.fonts(|fonts| {
                        fonts.layout_job(egui::text::LayoutJob::simple(
                            text.into(),
                            egui::FontId::proportional(15.),
                            egui::Color32::BLACK,
                            100.,
                        ))
                    });
                    let stream = Stream {
                        animate: true,
                        end: &Cell::new(None),
                        settles_at: &Cell::new(0.),
                    };
                    let response = stream.label(ui, Id::new("reply"), galley.clone());
                    assert_eq!(response.rect.size(), galley.size());
                    original = Some(galley);
                });
            },
        );
        if time > 1. {
            let displayed = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text),
                    _ => None,
                })
                .unwrap();
            assert!(Arc::ptr_eq(&displayed.galley, &original.unwrap()));
            assert_eq!(displayed.galley.job.text, text);
            if time < 2. {
                assert!(displayed.opacity_factor < 1.);
            } else {
                assert_eq!(displayed.opacity_factor, 1.);
            }
        }
    }
}
