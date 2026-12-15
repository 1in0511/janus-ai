use super::{Problem, content::unify, fonts::MAC_ROMAN, objects::ascii85, text};
use flate2::{Compression, write::ZlibEncoder};
use std::io::Write;

const ALL: usize = usize::MAX;

/// A PDF of the numbered objects, with `trailer` as its trailer dictionary if given.
fn file(objects: &[(u32, Vec<u8>)], trailer: Option<&str>) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    for (number, body) in objects {
        out.extend(format!("{number} 0 obj\n").bytes());
        out.extend(body);
        out.extend(b"\nendobj\n");
    }
    if let Some(trailer) = trailer {
        out.extend(format!("trailer\n{trailer}\n").bytes());
    }
    out.extend(b"%%EOF\n");
    out
}

/// A PDF whose objects are numbered from 1 in order, object 1 the catalog.
fn pdf(objects: &[Vec<u8>]) -> Vec<u8> {
    let numbered: Vec<_> = (1..).zip(objects.iter().cloned()).collect();
    file(&numbered, Some("<< /Root 1 0 R /Size 99 >>"))
}

fn object(text: &str) -> Vec<u8> {
    text.as_bytes().to_vec()
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend(data);
    out.extend(b"\nendstream");
    out
}

fn compressed(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).unwrap();
    stream(
        &format!("{dict} /Filter /FlateDecode"),
        &encoder.finish().unwrap(),
    )
}

/// One page drawn by `content`, with Helvetica as F1 beside `fonts`, and `extra` as
/// objects 5 on.
fn page(content: &[u8], fonts: &str, extra: &[Vec<u8>]) -> Vec<u8> {
    let mut objects = vec![
        object("<< /Type /Catalog /Pages 2 0 R >>"),
        object("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        object(&format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources \
             << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> {fonts} >> >> >>"
        )),
        compressed("", content),
    ];
    objects.extend_from_slice(extra);
    pdf(&objects)
}

fn text_of(file: &[u8]) -> String {
    text(file, ALL).unwrap()
}

#[test]
fn lines_and_word_gaps_come_from_where_the_text_is_drawn() {
    let content = b"BT /F1 12 Tf 14 TL 72 700 Td (Hello) Tj ( World) Tj 0 -14 Td \
                    [(Second)-300(line)] TJ T* (Third line) Tj ET\n\
                    BT /F1 12 Tf 72 600 Td [(Ke)20(rned)] TJ ET";
    assert_eq!(
        text_of(&page(content, "", &[])),
        "Hello World\nSecond line\nThird line\nKerned"
    );
}

#[test]
fn composite_fonts_are_read_through_their_unicode_map() {
    let cmap = b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
        1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
        2 beginbfchar <0001> <4F60> <0002> <597D> endbfchar\n\
        1 beginbfrange <0010> <0012> <0041> endbfrange\n\
        1 beginbfrange <0020> <0021> [<D83DDE00> <00660069>] endbfrange\n\
        endcmap CMapName currentdict /CMap defineresource pop end end";
    let content = b"BT /F2 10 Tf 72 700 Td <00010002> Tj 0 -12 Td <001000110012> Tj \
                    0 -12 Td <00200021> Tj ET";
    let file = page(
        content,
        "/F2 5 0 R",
        &[
            object(
                "<< /Type /Font /Subtype /Type0 /BaseFont /SimSun /Encoding /Identity-H \
                 /DescendantFonts [6 0 R] /ToUnicode 7 0 R >>",
            ),
            object(
                "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /SimSun \
                 /W [1 [1000 1000] 16 18 500] >>",
            ),
            compressed("", cmap),
        ],
    );
    assert_eq!(text_of(&file), "你好\nABC\n😀fi");
}

#[test]
fn unicode_cmaps_and_glyph_names_give_text_without_a_unicode_map() {
    let content = b"BT /F2 10 Tf 72 700 Td <4E2D6587> Tj ET\n\
                    BT /F3 10 Tf 72 680 Td <0102030405> Tj (d) Tj ET";
    let file = page(
        content,
        "/F2 5 0 R /F3 6 0 R",
        &[
            object(
                "<< /Type /Font /Subtype /Type0 /BaseFont /STSong-Light \
                 /Encoding /UniGB-UCS2-H /DescendantFonts [<< /Subtype /CIDFontType0 >>] >>",
            ),
            object(
                "<< /Type /Font /Subtype /Type1 /BaseFont /Custom \
                 /Encoding << /Differences [1 /fi /uni00E9 /a.sc /eacute /Udieresis] >> >>",
            ),
        ],
    );
    assert_eq!(text_of(&file), "中文\nfiéaéÜd");
}

#[test]
fn fonts_whose_codes_are_gbk_big5_or_shift_jis_bytes_give_their_text() {
    let content = b"BT /F2 10 Tf 72 700 Td <D6D0CEC4> Tj (AB) Tj ET\n\
                    BT /F3 10 Tf 72 680 Td <A4A4A4E5> Tj ET\n\
                    BT /F4 10 Tf 72 660 Td <93FA967BB1> Tj ET";
    let font = |cmap: &str| {
        object(&format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /Song /Encoding /{cmap} \
             /DescendantFonts [<< /Subtype /CIDFontType0 >>] >>"
        ))
    };
    let file = page(
        content,
        "/F2 5 0 R /F3 6 0 R /F4 7 0 R",
        &[font("GBK-EUC-H"), font("ETen-B5-H"), font("90ms-RKSJ-H")],
    );
    assert_eq!(text_of(&file), "中文AB\n中文\n日本ｱ");
}

#[test]
fn objects_in_object_streams_and_a_root_in_a_cross_reference_stream_are_found() {
    let pages = "<< /Type /Pages /Kids [4 0 R] /Count 1 >>";
    let page =
        "<< /Type /Page /Parent 3 0 R /Contents 2 0 R /Resources << /Font << /F1 5 0 R >> >> >>";
    let header = format!("3 0 4 {} ", pages.len() + 1);
    let packed = format!("{header}{pages} {page}");
    let file = file(
        &[
            (1, object("<< /Type /Catalog /Pages 3 0 R >>")),
            (
                2,
                compressed("", b"BT /F1 9 Tf 10 10 Td (Packed away) Tj ET"),
            ),
            (
                5,
                object("<< /Type /Font /Subtype /Type1 /BaseFont /Times-Roman >>"),
            ),
            (
                6,
                compressed(
                    &format!("/Type /ObjStm /N 2 /First {}", header.len()),
                    packed.as_bytes(),
                ),
            ),
            (
                7,
                stream("/Type /XRef /Root 1 0 R /Size 8 /W [1 2 1]", &[0; 32]),
            ),
        ],
        None,
    );
    assert_eq!(text_of(&file), "Packed away");
}

#[test]
fn text_inside_forms_is_read_and_inline_images_are_skipped() {
    let content = b"q 1 0 0 1 50 50 cm /Fm1 Do Q\n\
                    BI /W 4 /H 1 /BPC 8 /CS /G ID \x01\xffEI(\x02 EI\n\
                    BT /F1 12 Tf 72 100 Td (After the image) Tj ET";
    let form = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Matrix [1 0 0 1 0 500] \
         /Resources << /Font << /F9 6 0 R >> >>",
        b"BT /F9 10 Tf 0 0 Td (From a form) Tj ET",
    );
    let file = pdf(&[
        object("<< /Type /Catalog /Pages 2 0 R >>"),
        object("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        object(
            "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /XObject << /Fm1 5 0 R >> \
             /Font << /F1 6 0 R >> >> >>",
        ),
        compressed("", content),
        form,
        object("<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>"),
    ]);
    assert_eq!(text_of(&file), "From a form\nAfter the image");
}

#[test]
fn pages_are_marked_and_text_past_the_limit_is_left_out() {
    let hex: String = b"BT /F1 12 Tf 0 0 Td (Third) Tj ET"
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let mut objects = vec![
        object("<< /Type /Catalog /Pages 2 0 R >>"),
        object(
            "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 \
             /Resources << /Font << /F1 9 0 R >> >> >>",
        ),
    ];
    for content in [6, 7, 8] {
        objects.push(object(&format!(
            "<< /Type /Page /Parent 2 0 R /Contents {content} 0 R >>"
        )));
    }
    objects.push(compressed("", b"BT /F1 12 Tf 0 0 Td (First page) Tj ET"));
    objects.push(compressed("", b"q 0 0 10 10 re f Q"));
    objects.push(stream(
        "/Filter /ASCIIHexDecode",
        format!("{hex}>").as_bytes(),
    ));
    objects.push(object(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    ));
    let file = pdf(&objects);
    assert_eq!(super::page_count(&file), Some(3));
    assert_eq!(super::page_count(b"not a pdf"), None);
    assert_eq!(
        text_of(&file),
        "[Page 1]\nFirst page\n\n[Page 2]\n(no text on this page)\n\n[Page 3]\nThird"
    );
    let cut = text(&file, 30).unwrap();
    assert!(
        cut.starts_with("[Page 1]\nFirst page\n\n[Page 2]\n\n\n[The text stops here"),
        "{cut}"
    );
    assert!(
        cut.ends_with("on page 2 of 3; the rest of the PDF is left out.]"),
        "{cut}"
    );
}

#[test]
fn pages_past_what_janus_reads_are_not_said_to_have_no_text() {
    let mut first = b"BT /F1 12 Tf 0 0 Td (First page) Tj ET ".to_vec();
    first.extend(b"0 0 m ".repeat(300));
    let mut objects = vec![
        object("<< /Type /Catalog /Pages 2 0 R >>"),
        object(
            "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 \
             /Resources << /Font << /F1 9 0 R >> >> >>",
        ),
    ];
    for content in [6, 7, 8] {
        objects.push(object(&format!(
            "<< /Type /Page /Parent 2 0 R /Contents {content} 0 R >>"
        )));
    }
    objects.push(stream("", &first));
    objects.push(stream("", b"BT /F1 12 Tf 0 0 Td (Second page) Tj ET"));
    objects.push(stream("", b"BT /F1 12 Tf 0 0 Td (Third page) Tj ET"));
    objects.push(object(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    ));
    let file = pdf(&objects);
    let (text, _) = super::text_within(&file, ALL, first.len() + 5);
    let text = text.unwrap();
    assert_eq!(
        text,
        "[Page 1]\nFirst page\n\n[Page 2]\n(not read)\n\n\
         [The pages draw more than Janus reads from one file, so it stopped on page 2 of 3; \
         the rest of the PDF is left out.]"
    );
    // With room for all of it, every page is read.
    let (text, _) = super::text_within(&file, ALL, ALL);
    assert!(text.unwrap().ends_with("[Page 3]\nThird page"));
}

#[test]
fn a_form_drawn_past_the_limit_is_left_out_and_later_pages_are_read() {
    // As a chart draws the same marker for each of its points.
    let objects = vec![
        object("<< /Type /Catalog /Pages 2 0 R >>"),
        object(
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 \
             /Resources << /Font << /F1 7 0 R >> /XObject << /Fm 8 0 R >> >> >>",
        ),
        object("<< /Type /Page /Parent 2 0 R /Contents 5 0 R >>"),
        object("<< /Type /Page /Parent 2 0 R /Contents 6 0 R >>"),
        stream("", &b"/Fm Do ".repeat(100_001)),
        stream("", b"BT /F1 12 Tf 0 0 Td (Second page) Tj ET"),
        object("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
        stream("/Type /XObject /Subtype /Form /BBox [0 0 1 1]", b"0 0 m"),
    ];
    let (text, _) = super::text_within(&pdf(&objects), ALL, ALL);
    let text = text.unwrap();
    assert!(text.ends_with("[Page 2]\nSecond page"), "{text}");
    assert!(!text.contains("stopped"), "{text}");
}

#[test]
fn files_that_are_not_readable_say_why() {
    assert_eq!(text(b"hello", ALL), Err(Problem::NotPdf));
    let scanned = page(b"q 612 0 0 792 0 0 cm /Im1 Do Q", "", &[]);
    assert_eq!(text(&scanned, ALL), Err(Problem::NoText));
    let mut encrypted = page(b"BT /F1 12 Tf (secret) Tj ET", "", &[]);
    encrypted.extend(b"trailer\n<< /Root 1 0 R /Encrypt 9 0 R >>\n");
    assert_eq!(text(&encrypted, ALL), Err(Problem::Encrypted));
}

#[test]
fn files_locked_only_against_changes_open_and_ones_with_a_password_do_not() {
    // RC4 and AES-128 files written by macOS with only an owner password, and AES-256
    // ones as Acrobat writes them, with and without a password to open them.
    for (file, expected) in [
        (
            &include_bytes!("fixtures/locked-rc4-40.pdf")[..],
            "Locked Hello",
        ),
        (
            include_bytes!("fixtures/locked-rc4-128.pdf"),
            "Locked Hello",
        ),
        (
            include_bytes!("fixtures/locked-aes-128.pdf"),
            "Locked Hello",
        ),
        (
            include_bytes!("fixtures/locked-aes-256.pdf"),
            "Locked with AES-256",
        ),
    ] {
        assert_eq!(text(file, ALL).as_deref(), Ok(expected));
    }
    for file in [
        &include_bytes!("fixtures/password-aes-128.pdf")[..],
        include_bytes!("fixtures/password-aes-256.pdf"),
    ] {
        assert_eq!(text(file, ALL), Err(Problem::Encrypted));
    }
}

#[test]
fn form_fields_of_a_file_locked_only_against_changes_read_in_the_clear() {
    // A filled form saved as an update to an RC4 file: the field's strings are
    // encrypted with its object's key, as Acrobat writes them.
    let locked = include_bytes!("fixtures/locked-rc4-128.pdf");
    let hex = |bytes: Vec<u8>| {
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    let name = hex(super::document::Document::encrypted_string(
        locked, 20, b"Name",
    ));
    let mut value = vec![0xfe, 0xff];
    value.extend("张三".encode_utf16().flat_map(u16::to_be_bytes));
    let value = hex(super::document::Document::encrypted_string(
        locked, 20, &value,
    ));
    let mut file = locked.to_vec();
    file.extend(
        format!(
            "9 0 obj\n<< /Version /1.6 /Pages 4 0 R /Type /Catalog /AcroForm << /Fields [20 0 R] >> >>\nendobj\n\
             20 0 obj\n<< /FT /Tx /T <{name}> /V <{value}> >>\nendobj\n%%EOF\n"
        )
        .as_bytes(),
    );
    assert_eq!(
        text(&file, ALL).as_deref(),
        Ok("Locked Hello\n\n[Form fields]\nName: 张三")
    );
}

#[test]
fn damaged_files_never_panic() {
    let file = page(
        b"BT /F1 12 Tf 72 700 Td [(Hello)-250(World)] TJ (\\101\\102) Tj <414> Tj ET",
        "",
        &[],
    );
    assert_eq!(text_of(&file), "Hello WorldABA@");
    for end in (0..file.len()).step_by(7) {
        let _ = text(&file[..end], ALL);
    }
    for index in (0..file.len()).step_by(5) {
        let mut broken = file.clone();
        broken[index] = broken[index].wrapping_add(97);
        let _ = text(&broken, ALL);
    }
    let deep = format!("%PDF-1.4\n1 0 obj {} endobj", "[".repeat(100_000));
    let _ = text(deep.as_bytes(), ALL);
}

#[test]
fn ascii85_and_the_mac_roman_table_decode() {
    assert_eq!(ascii85(b"87cURD_*#-6q/=~>"), b"Hello, PDF!");
    assert_eq!(ascii85(b"z~>"), [0; 4]);
    assert_eq!(MAC_ROMAN.chars().count(), 128);
}

#[test]
fn radicals_read_as_the_characters_they_stand_for() {
    let text: String = "第\u{2f00}章 甲\u{2f45} 第\u{2f06}\u{2eda} \u{2fd5}"
        .chars()
        .map(unify)
        .collect();
    assert_eq!(text, "第一章 甲方 第二页 龠");
}

#[test]
fn small_files_that_ask_for_a_lot_of_work_stop_early() {
    let started = std::time::Instant::now();
    let ranges = "<0000> <FFFF> <0041>\n".repeat(80);
    let cmap = format!("begincmap {} beginbfrange\n{ranges}endbfrange endcmap", 80);
    let widths = "0 65535 500 ".repeat(80);
    // A form that draws itself ten times, as deep as forms go.
    let form = "/X1 Do ".repeat(10);
    let file = page(
        b"BT /F2 10 Tf 72 700 Td <0000> Tj ET /X1 Do\n\
          BT /F3 10 Tf 72 680 Td (AB) Tj ET",
        "/F2 5 0 R /F3 8 0 R >> /XObject << /X1 7 0 R",
        &[
            object(&format!(
                "<< /Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H \
                 /ToUnicode 6 0 R /DescendantFonts [<< /Subtype /CIDFontType2 /W [{widths}] >>] >>"
            )),
            compressed("", cmap.as_bytes()),
            stream(
                "/Type /XObject /Subtype /Form /Resources << /XObject << /X1 7 0 R >> >>",
                form.as_bytes(),
            ),
            object(
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 4294967295 \
                 /Widths [500 500] >>",
            ),
        ],
    );
    assert_eq!(text(&file, ALL), Ok("A\nAB".to_owned()));
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn a_large_empty_form_drawn_many_times_counts_each_time_it_is_read() {
    let started = std::time::Instant::now();
    let mut form = vec![b' '; 1 << 20];
    form.extend(b"BT /F1 10 Tf 72 700 Td (Z) Tj ET");
    let file = page(
        format!(
            "{}BT /F1 10 Tf 72 600 Td (END) Tj ET",
            "/X1 Do ".repeat(1_000)
        )
        .as_bytes(),
        "/F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> /XObject << /X1 5 0 R",
        &[compressed(
            "/Type /XObject /Subtype /Form /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >>",
            &form,
        )],
    );
    let read = text(&file, ALL).unwrap();
    let drawn = read.matches('Z').count();
    assert!(read.contains("END") && drawn > 0 && drawn < 10, "{drawn}");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn an_object_stream_naming_one_place_many_times_reads_it_once() {
    let started = std::time::Instant::now();
    let header: String = (10..310).map(|number| format!("{number} 0 ")).collect();
    let packed = format!("{header}[{}]", "0 ".repeat(100_000));
    let file = pdf(&[
        object("<< /Type /Catalog /Pages 2 0 R >>"),
        object("<< /Type /Pages /Kids [] /Count 0 >>"),
        compressed(
            &format!("/Type /ObjStm /N 300 /First {}", header.len()),
            packed.as_bytes(),
        ),
    ]);
    let _ = text(&file, ALL);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn fonts_sharing_one_huge_map_share_one_budget() {
    // Twelve fonts whose shared map names every two-byte code four times over; each
    // shows "A" once.
    let ranges = "<0000> <FFFF> <0000>\n".repeat(4);
    let cmap = format!("begincmap 4 beginbfrange\n{ranges}endbfrange endcmap");
    let fonts: String = (0..12).map(|index| format!("/G{index} 5 0 R ")).collect();
    let content: String = (0..12)
        .map(|index| {
            format!(
                "BT /G{index} 10 Tf 72 {} Td <0041> Tj ET\n",
                700 - 20 * index
            )
        })
        .collect();
    let file = page(
        content.as_bytes(),
        &fonts,
        &[
            object(
                "<< /Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H \
                 /ToUnicode 6 0 R /DescendantFonts [<< /Subtype /CIDFontType2 >>] >>",
            ),
            compressed("", cmap.as_bytes()),
        ],
    );
    // One font object, read once.
    assert_eq!(text(&file, ALL).unwrap().matches('A').count(), 12);
    // As many font objects: past what the document may hold, the rest go without.
    let separate: String = (0..12)
        .map(|index| format!("/G{index} {} 0 R ", 7 + index))
        .collect();
    let mut extra = vec![
        object("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
        compressed("", cmap.as_bytes()),
    ];
    extra.extend((0..12).map(|_| {
        object(
            "<< /Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H \
             /ToUnicode 6 0 R /DescendantFonts [<< /Subtype /CIDFontType2 >>] >>",
        )
    }));
    let file = page(content.as_bytes(), &separate, &extra);
    assert_eq!(text(&file, ALL).unwrap().matches('A').count(), 4);
}

#[test]
fn what_was_typed_into_a_form_follows_the_pages() {
    let file = pdf(&[
        object(
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [5 0 R 6 0 R 7 0 R 8 0 R 9 0 R] >> >>",
        ),
        object("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        object(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources \
             << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> >>",
        ),
        compressed("", b"BT /F1 12 Tf 72 700 Td (Application form) Tj ET"),
        object("<< /FT /Tx /T (Name) /V (Ada Lovelace) >>"),
        object("<< /FT /Tx /T (City) /V <FEFF53174EAC> >>"),
        object("<< /FT /Btn /T (Agree) /V /Yes >>"),
        object("<< /FT /Btn /T (Spam) /V /Off >>"),
        object("<< /T (Address) /Kids [10 0 R 11 0 R] >>"),
        object("<< /FT /Tx /T (Street) /V (1 Main St) /Parent 9 0 R >>"),
        object("<< /FT /Tx /T (Unit) /V () /Parent 9 0 R >>"),
    ]);
    assert_eq!(
        text_of(&file),
        "Application form\n\n[Form fields]\nName: Ada Lovelace\nCity: 北京\nAgree: Yes\n\
         Address.Street: 1 Main St"
    );
}

#[test]
fn an_object_saved_again_in_a_later_object_stream_replaces_the_first() {
    let resources = "/Resources << /Font << /F1 << /Subtype /Type1 /BaseFont /Helvetica >> >> >>";
    let newer = "<< /Type /Pages /Kids [5 0 R] /Count 1 >>";
    let packed = format!("2 0 {newer}");
    let file = file(
        &[
            (1, object("<< /Type /Catalog /Pages 2 0 R >>")),
            (2, object("<< /Type /Pages /Kids [3 0 R] /Count 1 >>")),
            (
                3,
                object(&format!(
                    "<< /Type /Page /Parent 2 0 R /Contents 4 0 R {resources} >>"
                )),
            ),
            (4, compressed("", b"BT /F1 9 Tf 10 10 Td (Old) Tj ET")),
            (
                5,
                object(&format!(
                    "<< /Type /Page /Parent 2 0 R /Contents 6 0 R {resources} >>"
                )),
            ),
            (6, compressed("", b"BT /F1 9 Tf 10 10 Td (New) Tj ET")),
            (
                7,
                compressed("/Type /ObjStm /N 1 /First 4", packed.as_bytes()),
            ),
        ],
        Some("<< /Root 1 0 R /Size 8 >>"),
    );
    assert_eq!(text_of(&file), "New");
}

/// LZW as PDF writers write it, with a clear code first and whenever the table fills.
fn lzw_encode(data: &[u8]) -> Vec<u8> {
    let width = |next: usize| match next {
        2048.. => 12,
        1024.. => 11,
        512.. => 10,
        _ => 9,
    };
    let (mut out, mut buffer, mut bits) = (Vec::new(), 0u64, 0u32);
    let mut emit = |code: usize, width: u32| {
        buffer = (buffer << width) | code as u64;
        bits += width;
        while bits >= 8 {
            out.push((buffer >> (bits - 8)) as u8);
            bits -= 8;
        }
    };
    let fresh = || -> std::collections::HashMap<Vec<u8>, usize> {
        (0..=255u8)
            .map(|byte| (vec![byte], byte as usize))
            .collect()
    };
    let (mut table, mut next) = (fresh(), 258);
    emit(256, 9);
    let mut current: Vec<u8> = Vec::new();
    for &byte in data {
        let mut longer = current.clone();
        longer.push(byte);
        if table.contains_key(&longer) {
            current = longer;
            continue;
        }
        emit(table[&current], width(next));
        table.insert(longer, next);
        next += 1;
        if next == 4096 {
            emit(256, 12);
            (table, next) = (fresh(), 258);
        }
        current = vec![byte];
    }
    if !current.is_empty() {
        emit(table[&current], width(next));
        next += 1;
    }
    emit(257, width(next));
    emit(0, 7);
    out
}

#[test]
fn lzw_streams_decode() {
    use super::document::lzw;
    // The example in the PDF specification.
    assert_eq!(
        lzw(&[0x80, 0x0b, 0x60, 0x50, 0x22, 0x0c, 0x0c, 0x85, 0x01], ALL),
        [0x2d, 0x2d, 0x2d, 0x2d, 0x2d, 0x41, 0x2d, 0x2d, 0x2d, 0x42]
    );
    // Long enough for every code width and for the table to fill and clear twice.
    let mut seed = 7u32;
    let data: Vec<u8> = (0..60_000)
        .map(|_| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            b"abcdefgh "[(seed >> 16) as usize % 9]
        })
        .collect();
    let encoded = lzw_encode(&data);
    assert_eq!(lzw(&encoded, ALL), data);
    assert_eq!(lzw(&encoded, 1000), data[..1000]);
    let file = pdf(&[
        object("<< /Type /Catalog /Pages 2 0 R >>"),
        object("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        object(
            "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources \
             << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> >>",
        ),
        stream(
            "/Filter /LZWDecode",
            &lzw_encode(b"BT /F1 12 Tf 72 700 Td (Packed the old way) Tj ET"),
        ),
    ]);
    assert_eq!(text_of(&file), "Packed the old way");
}

#[test]
fn text_in_fonts_that_cannot_be_decoded_is_named_as_such() {
    let font = "<< /Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H \
                /DescendantFonts [<< /Subtype /CIDFontType2 >>] >>";
    let codes = "<0102030405060708090a0b0c0d0e0f10111213141516171819> Tj ".repeat(2);
    let unreadable = page(
        format!("BT /F2 10 Tf 72 700 Td {codes} ET").as_bytes(),
        "/F2 5 0 R",
        &[object(font)],
    );
    assert_eq!(text(&unreadable, ALL), Err(Problem::Unmapped));
    let mixed = page(
        format!("BT /F1 10 Tf 72 720 Td (Title) Tj ET BT /F2 10 Tf 72 700 Td {codes} ET")
            .as_bytes(),
        "/F2 5 0 R",
        &[object(font)],
    );
    let read = text(&mixed, ALL).unwrap();
    assert!(read.starts_with("Title\n\n[About 26 characters"), "{read}");
}

#[test]
fn text_past_what_one_file_may_decode_is_said_to_be_missing() {
    let mut content = b"BT /F1 12 Tf 72 700 Td (First) Tj ET\n".to_vec();
    content.resize(5 << 20, b' ');
    let file = page(&content, "", &[]);
    let read = text(&file, ALL).unwrap();
    assert!(read.starts_with("First\n\n[The PDF holds more"), "{read}");
    let small = page(b"BT /F1 12 Tf 72 700 Td (First) Tj ET", "", &[]);
    assert_eq!(text(&small, ALL), Ok("First".to_owned()));
}

#[test]
fn embedded_type1_fonts_give_their_own_encoding_and_glyph_names_cover_greek_and_math() {
    // As TeX embeds Computer Modern: the encoding is the font program's own.
    let program = |encoding: &str| {
        format!(
            "%!PS-AdobeFont-1.0: CMR10\n/FontName /CMR10 def\n{encoding}\ncurrentdict end\ncurrentfile eexec\n"
        )
    };
    let own = program(
        "/Encoding 256 array\n0 1 255 {1 index exch /.notdef put} for\n\
         dup 12 /fi put\ndup 123 /endash put\ndup 92 /quotedblleft put\ndup 34 /quotedblright put\n\
         readonly def",
    );
    let standard = program("/Encoding StandardEncoding def");
    let font = |file: u32| {
        format!(
            "<< /Type /Font /Subtype /Type1 /BaseFont /CMR10 /FontDescriptor \
             << /Type /FontDescriptor /FontFile {file} 0 R >> >>"
        )
    };
    let file = page(
        b"BT /F2 10 Tf 72 700 Td (\\014nd \\173 \\\\quoted\") Tj ET \
          BT /F3 10 Tf 72 680 Td (it\\047s \\256ne) Tj ET \
          BT /F4 10 Tf 72 660 Td (abcdef) Tj ET",
        "/F2 5 0 R /F3 6 0 R /F4 7 0 R",
        &[
            object(&font(8)),
            object(&font(9)),
            object(
                "<< /Type /Font /Subtype /Type1 /BaseFont /CMMI10 /Encoding << /Differences \
                 [97 /alpha /Omega /f_f_i /lessequal /arrowright /uniFB03] >> >>",
            ),
            stream(&format!("/Length1 {}", own.len()), own.as_bytes()),
            compressed(&format!("/Length1 {}", standard.len()), standard.as_bytes()),
        ],
    );
    assert_eq!(
        text_of(&file),
        "find \u{2013} \u{201c}quoted\u{201d}\nit\u{2019}s fine\n\u{3b1}\u{3a9}ffi\u{2264}\u{2192}ffi"
    );
}

#[test]
fn an_object_left_unclosed_does_not_swallow_the_ones_after_it() {
    let content = b"BT /F1 12 Tf 72 700 Td (Still here) Tj ET";
    let file = file(
        &[
            (1, object("<< /Type /Catalog /Pages 2 0 R >>")),
            (2, object("<< /Type /Pages /Kids [3 0 R] /Count 1 >>")),
            // The page's dictionary never closes.
            (
                3,
                object(
                    "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources \
                     << /Font << /F1 5 0 R >> >> /Annots [6 0 R",
                ),
            ),
            (4, stream("", content)),
            (
                5,
                object("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
            ),
        ],
        Some("<< /Root 1 0 R >>"),
    );
    assert_eq!(text_of(&file), "Still here");
}
