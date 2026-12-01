use eframe::egui::{self, FontData, FontDefinitions, FontFamily};
use fontdb::{Database, Family, Query, Weight};

pub(crate) fn apply_system_fonts(context: &egui::Context) {
    let mut database = Database::new();
    database.load_system_fonts();
    let mut fonts = FontDefinitions::default();
    let ui = ["Segoe UI", "Noto Sans", "DejaVu Sans", "Liberation Sans"];
    let code = [
        "Cascadia Mono",
        "Consolas",
        "DejaVu Sans Mono",
        "Liberation Mono",
    ];
    let chinese = [
        "Microsoft YaHei UI",
        "Microsoft YaHei",
        "Microsoft JhengHei UI",
        "SimSun",
        "Noto Sans CJK SC",
        "WenQuanYi Zen Hei",
        "Droid Sans Fallback",
    ];
    let japanese = ["Yu Gothic UI", "Yu Gothic", "Meiryo", "Noto Sans CJK JP"];
    let mut load = |id: &str, families: &[&str], weight: Weight| {
        let families: Vec<_> = families.iter().map(|family| Family::Name(family)).collect();
        if let Some(face) = database.query(&Query {
            families: &families,
            weight,
            ..Default::default()
        }) {
            if let Some(data) = database.with_face_data(face, |bytes, index| {
                let mut data = FontData::from_owned(bytes.to_vec());
                data.index = index;
                data
            }) {
                fonts.font_data.insert(id.into(), data.into());
            }
        }
    };
    load("platform-ui", &ui, Weight::NORMAL);
    load("platform-code", &code, Weight::NORMAL);
    load("platform-strong", &ui, Weight::BOLD);
    load("platform-zh", &chinese, Weight::NORMAL);
    load("platform-zh-strong", &chinese, Weight::BOLD);
    load("platform-ja", &japanese, Weight::NORMAL);
    for (family, primary) in [
        (FontFamily::Proportional, "platform-ui"),
        (FontFamily::Monospace, "platform-code"),
    ] {
        let fallback = [primary, "platform-zh", "platform-ja"]
            .into_iter()
            .filter(|name| fonts.font_data.contains_key(*name))
            .map(str::to_owned);
        fonts
            .families
            .get_mut(&family)
            .unwrap()
            .splice(0..0, fallback);
    }
    let strong = ["platform-strong", "platform-zh-strong"]
        .into_iter()
        .filter(|name| fonts.font_data.contains_key(*name))
        .map(str::to_owned)
        .chain(fonts.families[&FontFamily::Proportional].iter().cloned())
        .collect();
    fonts.families.insert(
        FontFamily::Name(crate::ui::theme::STRONG_FONT_FAMILY.into()),
        strong,
    );
    context.set_fonts(fonts);
}
