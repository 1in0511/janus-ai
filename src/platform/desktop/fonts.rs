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
    // Hangul, which Microsoft YaHei lacks.
    let korean = [
        "Malgun Gothic",
        "Noto Sans CJK KR",
        "NanumGothic",
        "UnDotum",
    ];
    // Each file is read once and kept for the life of the program; borrowed, egui does
    // not copy it again for each size and pixel density. Collections such as Noto Sans
    // CJK hold the Chinese and Korean faces in one file.
    let mut files = std::collections::HashMap::<std::path::PathBuf, &'static [u8]>::new();
    let mut load = |id: &str, families: &[&str], weight: Weight| {
        let families: Vec<_> = families.iter().map(|family| Family::Name(family)).collect();
        let Some(face) = database.query(&Query {
            families: &families,
            weight,
            ..Default::default()
        }) else {
            return;
        };
        let Some(info) = database.face(face) else {
            return;
        };
        let path = match &info.source {
            fontdb::Source::File(path) | fontdb::Source::SharedFile(path, _) => Some(path.clone()),
            fontdb::Source::Binary(_) => None,
        };
        let index = info.index;
        let bytes = match path.as_ref().and_then(|path| files.get(path)) {
            Some(bytes) => Some(*bytes),
            None => database.with_face_data(face, |bytes, _| -> &'static [u8] {
                Box::leak(bytes.to_vec().into_boxed_slice())
            }),
        };
        let Some(bytes) = bytes else {
            return;
        };
        if let Some(path) = path {
            files.insert(path, bytes);
        }
        let mut data = FontData::from_static(bytes);
        data.index = index;
        fonts.font_data.insert(id.into(), data.into());
    };
    load("platform-ui", &ui, Weight::NORMAL);
    load("platform-code", &code, Weight::NORMAL);
    load("platform-strong", &ui, Weight::BOLD);
    load("platform-zh", &chinese, Weight::NORMAL);
    load("platform-zh-strong", &chinese, Weight::BOLD);
    load("platform-ja", &japanese, Weight::NORMAL);
    load("platform-ko", &korean, Weight::NORMAL);
    load("platform-ko-strong", &korean, Weight::BOLD);
    for (family, primary) in [
        (FontFamily::Proportional, "platform-ui"),
        (FontFamily::Monospace, "platform-code"),
    ] {
        let fallback = [primary, "platform-zh", "platform-ja", "platform-ko"]
            .into_iter()
            .filter(|name| fonts.font_data.contains_key(*name))
            .map(str::to_owned);
        fonts
            .families
            .get_mut(&family)
            .unwrap()
            .splice(0..0, fallback);
    }
    let strong = [
        "platform-strong",
        "platform-zh-strong",
        "platform-ko-strong",
    ]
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
