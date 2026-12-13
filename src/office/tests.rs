use super::{Kind, column, column_name, kind, legacy, text};
use flate2::{Compression, write::DeflateEncoder};
use std::io::Write;

/// A ZIP archive of the entries, deflated except those named in `stored`. CRCs are
/// left at zero: the reader does not check them.
pub(crate) fn zip(entries: &[(&str, &str)], stored: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, content) in entries {
        let deflated = !stored.contains(name);
        let data = if deflated {
            let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(content.as_bytes()).unwrap();
            encoder.finish().unwrap()
        } else {
            content.as_bytes().to_vec()
        };
        let method: u16 = if deflated { 8 } else { 0 };
        let offset = out.len() as u32;
        out.extend(b"PK\x03\x04");
        out.extend(20u16.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out.extend(method.to_le_bytes());
        out.extend([0; 8]);
        out.extend((data.len() as u32).to_le_bytes());
        out.extend((content.len() as u32).to_le_bytes());
        out.extend((name.len() as u16).to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out.extend(name.as_bytes());
        out.extend(&data);

        central.extend(b"PK\x01\x02");
        central.extend(20u16.to_le_bytes());
        central.extend(20u16.to_le_bytes());
        central.extend(0u16.to_le_bytes());
        central.extend(method.to_le_bytes());
        central.extend([0; 8]);
        central.extend((data.len() as u32).to_le_bytes());
        central.extend((content.len() as u32).to_le_bytes());
        central.extend((name.len() as u16).to_le_bytes());
        central.extend([0; 12]);
        central.extend(offset.to_le_bytes());
        central.extend(name.as_bytes());
    }
    let start = out.len() as u32;
    out.extend(&central);
    out.extend(b"PK\x05\x06");
    out.extend([0; 4]);
    out.extend((entries.len() as u16).to_le_bytes());
    out.extend((entries.len() as u16).to_le_bytes());
    out.extend((central.len() as u32).to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out
}

const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;

#[test]
fn word_documents_keep_headings_lists_and_tables() {
    let styles = format!(
        r#"<?xml version="1.0"?><w:styles {W}>
        <w:style w:type="paragraph" w:styleId="1"><w:name w:val="heading 1"/></w:style>
        <w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/></w:style>
        <w:style w:type="paragraph" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
        </w:styles>"#
    );
    let document = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
        <w:document {W}><w:body>
        <w:p><w:pPr><w:pStyle w:val="Title"/></w:pPr><w:r><w:t>季度报告</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="1"/><w:tabs><w:tab w:val="left" w:pos="720"/></w:tabs></w:pPr>
          <w:r><w:t xml:space="preserve">概要 </w:t></w:r><w:r><w:t>&amp; 目标</w:t></w:r></w:p>
        <w:p><w:r><w:t>Revenue rose</w:t></w:r><w:r><w:tab/><w:t>12%</w:t></w:r>
          <w:del><w:r><w:delText>deleted</w:delText></w:r></w:del><w:r><w:br/><w:t>next line</w:t></w:r></w:p>
        <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>First point</w:t></w:r></w:p>
        <w:tbl><w:tr><w:tc><w:p><w:r><w:t>Region</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Sales</w:t></w:r></w:p></w:tc></w:tr>
        <w:tr><w:tc><w:p><w:r><w:t>East</w:t></w:r></w:p><w:p><w:r><w:t>coast</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>&#x31;&#50;0</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
        <w:p><w:r><w:t>The end</w:t></w:r></w:p>
        </w:body></w:document>"#
    );
    let file = zip(
        &[
            ("[Content_Types].xml", "<Types/>"),
            ("word/document.xml", &document),
            ("word/styles.xml", &styles),
        ],
        &["[Content_Types].xml"],
    );
    assert_eq!(
        text(Kind::Word, &file, usize::MAX).unwrap(),
        "# 季度报告\n## 概要 & 目标\nRevenue rose\t12%\nnext line\n- First point\n\
         | Region | Sales |\n| East coast | 120 |\n\nThe end"
    );
}

#[test]
fn workbooks_give_each_sheet_as_numbered_rows() {
    let workbook = r#"<workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
        <sheets><sheet name="Sales &amp; costs" sheetId="1" r:id="rId2"/><sheet name="Empty" sheetId="2" r:id="rId1"/></sheets></workbook>"#;
    let relationships = r#"<Relationships>
        <Relationship Id="rId1" Type="worksheet" Target="worksheets/sheet2.xml"/>
        <Relationship Id="rId2" Type="worksheet" Target="/xl/worksheets/sheet1.xml"/></Relationships>"#;
    let strings = r#"<sst><si><t>Region</t></si><si><r><t>Sa</t></r><r><t>les</t></r></si>
        <si><t>東京</t><rPh sb="0" eb="2"><t>トウキョウ</t></rPh></si><si><t>a, "b"</t></si></sst>"#;
    let sheet = r#"<worksheet><sheetData>
        <row r="1" spans="1:3"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row>
        <row r="3"><c r="A3" t="s"><v>2</v></c><c r="B3"><f>SUM(1,2)</f><v>3</v></c><c r="C3" t="b"><v>1</v></c><c r="D3" s="1"/></row>
        <row r="4"><c r="C4" t="inlineStr"><is><t>inline</t></is></c><c r="AA4" t="s"><v>3</v></c></row>
        <row r="5"><c r="A5" s="1"><v>45366</v></c><c r="B5" s="2"><v>0.5625</v></c><c r="C5" s="3"><v>45366.5625</v></c><c r="D5" s="4"><v>12.5</v></c></row>
        </sheetData></worksheet>"#;
    // Style 1 a date by its own format code, 2 a time and 3 a date and time by Excel's
    // built-in ones, 4 a plain number.
    let styles = r#"<styleSheet><numFmts count="1"><numFmt numFmtId="164" formatCode="yyyy&quot;年&quot;m&quot;月&quot;d&quot;日&quot;"/></numFmts>
        <cellStyleXfs count="1"><xf numFmtId="14"/></cellStyleXfs>
        <cellXfs count="5"><xf numFmtId="0"/><xf numFmtId="164" applyNumberFormat="1"/><xf numFmtId="20"><alignment/></xf><xf numFmtId="22"/><xf numFmtId="4"/></cellXfs></styleSheet>"#;
    let file = zip(
        &[
            ("xl/workbook.xml", workbook),
            ("xl/_rels/workbook.xml.rels", relationships),
            ("xl/sharedStrings.xml", strings),
            ("xl/styles.xml", styles),
            ("xl/worksheets/sheet1.xml", sheet),
            (
                "xl/worksheets/sheet2.xml",
                "<worksheet><sheetData/></worksheet>",
            ),
        ],
        &[],
    );
    let text = text(Kind::Excel, &file, usize::MAX).unwrap();
    let commas = ",".repeat(24);
    assert_eq!(
        text,
        format!(
            "## Sheet: Sales & costs\nRow,{}\n1,Region,Sales\n3,東京,3,TRUE\n4,,,inline{commas}\"a, \"\"b\"\"\"\n\
             5,2024-03-15,13:30,2024-03-15 13:30,12.5\n\n\
             ## Sheet: Empty\n(empty)",
            (0..27).map(column_name).collect::<Vec<_>>().join(",")
        )
    );
}

#[test]
fn presentations_give_each_slide_in_order() {
    let slide = |text: &str| {
        format!(
            r#"<p:sld xmlns:a="a" xmlns:p="p"><p:cSld><p:spTree><p:sp><p:txBody>
            <a:p><a:r><a:t>{text}</a:t></a:r></a:p><a:p><a:r><a:t>Line</a:t></a:r><a:br/><a:r><a:t>break</a:t></a:r></a:p>
            </p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#
        )
    };
    let (first, second, tenth) = (slide("Intro"), slide("Plan"), slide("End"));
    let file = zip(
        &[
            ("ppt/slides/slide10.xml", &tenth),
            ("ppt/slides/slide2.xml", &second),
            ("ppt/slides/slide1.xml", &first),
            ("ppt/slides/_rels/slide1.xml.rels", "<Relationships/>"),
        ],
        &[],
    );
    assert_eq!(
        text(Kind::PowerPoint, &file, usize::MAX).unwrap(),
        "## Slide 1\nIntro\nLine\nbreak\n\n## Slide 2\nPlan\nLine\nbreak\n\n## Slide 3\nEnd\nLine\nbreak"
    );
}

#[test]
fn presentations_follow_their_slide_list_and_keep_speaker_notes() {
    let slide = |show: &str, text: &str| {
        format!(
            r#"<?xml version="1.0"?><p:sld xmlns:a="a" xmlns:p="p"{show}><p:cSld><p:spTree>
            <p:sp><p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp>
            </p:spTree></p:cSld></p:sld>"#
        )
    };
    let notes = r#"<p:notes xmlns:a="a" xmlns:p="p"><p:cSld><p:spTree>
        <p:sp><p:nvSpPr><p:nvPr><p:ph type="sldImg"/></p:nvPr></p:nvSpPr></p:sp>
        <p:sp><p:nvSpPr><p:nvPr><p:ph type="body" idx="1"/></p:nvPr></p:nvSpPr><p:txBody>
          <a:p><a:r><a:t>Mention the &amp; budget</a:t></a:r></a:p><a:p><a:r><a:t>Ask for questions</a:t></a:r></a:p></p:txBody></p:sp>
        <p:sp><p:nvSpPr><p:nvPr><p:ph type="sldNum" idx="5"/></p:nvPr></p:nvSpPr><p:txBody>
          <a:p><a:fld type="slidenum"><a:t>2</a:t></a:fld></a:p></p:txBody></p:sp>
        </p:spTree></p:cSld></p:notes>"#;
    // Slide 3's file was made first and moved to the front; slide 1's is hidden.
    let presentation = r#"<p:presentation xmlns:p="p" xmlns:r="r"><p:sldIdLst>
        <p:sldId id="258" r:id="rId4"/><p:sldId id="256" r:id="rId2"/><p:sldId id="257" r:id="rId3"/>
        </p:sldIdLst></p:presentation>"#;
    let relationships = r#"<Relationships>
        <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" Target="slideMasters/slideMaster1.xml"/>
        <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>
        <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="/ppt/slides/slide2.xml"/>
        <Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide3.xml"/>
        </Relationships>"#;
    let slide_relationships = r#"<Relationships>
        <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>
        <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesSlide" Target="../notesSlides/notesSlide1.xml"/>
        </Relationships>"#;
    let (first, second, third) = (
        slide(r#" show="0""#, "Backup"),
        slide("", "Plan"),
        slide("", "Agenda"),
    );
    let file = zip(
        &[
            ("ppt/presentation.xml", presentation),
            ("ppt/_rels/presentation.xml.rels", relationships),
            ("ppt/slides/slide1.xml", &first),
            ("ppt/slides/slide2.xml", &second),
            ("ppt/slides/slide3.xml", &third),
            ("ppt/slides/_rels/slide2.xml.rels", slide_relationships),
            ("ppt/notesSlides/notesSlide1.xml", notes),
        ],
        &[],
    );
    assert_eq!(
        text(Kind::PowerPoint, &file, usize::MAX).unwrap(),
        "## Slide 1\nAgenda\n\n## Slide 2 (hidden)\nBackup\n\n## Slide 3\nPlan\n\
         Notes:\nMention the & budget\nAsk for questions"
    );
}

#[test]
fn word_notes_and_comments_follow_the_text_numbered_where_they_are_referred_to() {
    let document = format!(
        r#"<w:document {W}><w:body>
        <w:p><w:r><w:t>Sales rose</w:t></w:r><w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteReference w:id="2"/></w:r>
          <w:commentRangeStart w:id="0"/><w:r><w:t xml:space="preserve"> in spring</w:t></w:r><w:commentRangeEnd w:id="0"/>
          <w:r><w:commentReference w:id="0"/></w:r><w:r><w:endnoteReference w:id="1"/></w:r><w:r><w:t>.</w:t></w:r></w:p>
        </w:body></w:document>"#
    );
    let footnotes = format!(
        r#"<w:footnotes {W}>
        <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
        <w:footnote w:id="2"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> Unaudited figures.</w:t></w:r></w:p>
          <w:p><w:r><w:t>See the annex.</w:t></w:r></w:p></w:footnote>
        </w:footnotes>"#
    );
    let endnotes = format!(
        r#"<w:endnotes {W}><w:endnote w:id="1"><w:p><w:r><w:endnoteRef/></w:r><w:r><w:t>Source: survey</w:t></w:r></w:p></w:endnote></w:endnotes>"#
    );
    let comments = format!(
        r#"<w:comments {W}><w:comment w:id="0" w:author="Li &amp; Co" w:initials="L"><w:p><w:r><w:annotationRef/></w:r><w:r><w:t>Which spring?</w:t></w:r></w:p></w:comment></w:comments>"#
    );
    let file = zip(
        &[
            ("word/document.xml", &document),
            ("word/footnotes.xml", &footnotes),
            ("word/endnotes.xml", &endnotes),
            ("word/comments.xml", &comments),
        ],
        &[],
    );
    assert_eq!(
        text(Kind::Word, &file, usize::MAX).unwrap(),
        "Sales rose[1] in spring[C1][2].\n\n## Notes\n[1] Unaudited figures. See the annex.\n\
         [2] Source: survey\n\n## Comments\n[C1] Li & Co: Which spring?"
    );
}

#[test]
fn word_headers_and_footers_follow_once_without_page_numbers() {
    let document = format!(
        r#"<w:document {W}><w:body><w:p><w:r><w:t>Body text.</w:t></w:r></w:p>
        <w:sectPr><w:headerReference w:type="default" r:id="rId8"/><w:headerReference w:type="first" r:id="rId9"/>
        <w:footerReference w:type="default" r:id="rId10"/></w:sectPr></w:body></w:document>"#
    );
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
        <Relationship Id="rId8" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header1.xml"/>
        <Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header2.xml"/>
        <Relationship Id="rId10" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer" Target="footer1.xml"/>
        <Relationship Id="rId11" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
        </Relationships>"#;
    let header =
        |text: &str| format!(r#"<w:hdr {W}><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:hdr>"#);
    let footer = format!(
        r#"<w:ftr {W}><w:p><w:r><w:t>Page </w:t></w:r><w:fldSimple w:instr="PAGE"><w:r><w:t>3</w:t></w:r></w:fldSimple><w:r><w:t> of 9</w:t></w:r></w:p>
        <w:p><w:r><w:t>Acme Ltd — Confidential</w:t></w:r></w:p></w:ftr>"#
    );
    let file = zip(
        &[
            ("word/document.xml", &document),
            ("word/_rels/document.xml.rels", rels),
            ("word/header1.xml", &header("Quarterly report")),
            ("word/header2.xml", &header("Quarterly report")),
            ("word/footer1.xml", &footer),
        ],
        &[],
    );
    assert_eq!(
        text(Kind::Word, &file, usize::MAX).unwrap(),
        "Body text.\n\n## Headers and footers\nQuarterly report\nAcme Ltd — Confidential"
    );
}

#[test]
fn files_are_told_apart_and_damaged_ones_refused() {
    assert_eq!(kind("Report.DOCX"), Some(Kind::Word));
    assert_eq!(kind("budget.xlsm"), Some(Kind::Excel));
    assert_eq!(kind("deck.pptx"), Some(Kind::PowerPoint));
    assert_eq!(kind("notes.txt"), None);
    assert!(legacy("old.PPT") && legacy("old.xls") && !legacy("old.doc") && !legacy("new.docx"));
    assert!(text(Kind::Word, b"\xd0\xcf\x11\xe0 not a zip", usize::MAX).is_err());
    let file = zip(&[("word/document.xml", "<w:document/>")], &[]);
    assert!(text(Kind::Word, &file, usize::MAX).is_err(), "no text");
    for end in (0..file.len()).step_by(3) {
        let _ = text(Kind::Word, &file[..end], usize::MAX);
    }
    let long = format!(
        "<w:document><w:body><w:p><w:r><w:t>{}</w:t></w:r></w:p></w:body></w:document>",
        "字".repeat(100)
    );
    let cut = text(Kind::Word, &zip(&[("word/document.xml", &long)], &[]), 100).unwrap();
    assert!(cut.starts_with(&"字".repeat(33)), "{cut}");
    assert!(cut.ends_with("the rest of the file is left out.]"), "{cut}");
    assert_eq!(
        (column("A1"), column("AB12"), column("12")),
        (Some(0), Some(27), None)
    );
    assert_eq!(
        (column_name(0), column_name(27), column_name(701)),
        ("A".into(), "AB".into(), "ZZ".into())
    );
}

#[test]
fn an_empty_shared_string_keeps_its_place_and_wide_sheets_keep_their_far_columns() {
    let strings = "<sst><si/><si><t>second</t></si></sst>";
    let sheet = r#"<worksheet><sheetData>
        <row r="1"><c r="A1" t="s"><v>1</v></c><c r="IW1"><v>257</v></c></row>
        </sheetData></worksheet>"#;
    let book = zip(
        &[
            ("xl/sharedStrings.xml", strings),
            ("xl/worksheets/sheet1.xml", sheet),
        ],
        &[],
    );
    let text = text(Kind::Excel, &book, usize::MAX).unwrap();
    let row = text.lines().find(|line| line.starts_with("1,")).unwrap();
    assert!(row.starts_with("1,second,"), "{row}");
    assert!(row.ends_with(",257"), "{row}");
    assert_eq!(row.matches(',').count(), 257);
}

#[test]
fn many_note_references_are_numbered_without_slowing_down() {
    let started = std::time::Instant::now();
    let references = r#"<w:r><w:footnoteReference w:id="1"/></w:r>"#.repeat(40_000);
    let document = format!("<w:document><w:body><w:p>{references}</w:p></w:body></w:document>");
    let text = text(
        Kind::Word,
        &zip(&[("word/document.xml", &document)], &[]),
        1 << 20,
    )
    .unwrap();
    assert!(text.contains("[40000]"), "{}", &text[..200.min(text.len())]);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn small_files_that_expand_to_a_lot_stop_at_the_limit() {
    let started = std::time::Instant::now();
    // One long shared string in every cell.
    let strings = format!("<sst><si><t>{}</t></si></sst>", "x".repeat(1 << 20));
    let cells: String = (0..600)
        .map(|row| {
            format!(
                "<row r=\"{}\"><c r=\"A{}\" t=\"s\"><v>0</v></c></row>",
                row + 1,
                row + 1
            )
        })
        .collect();
    let sheet = format!("<worksheet><sheetData>{cells}</sheetData></worksheet>");
    let book = zip(
        &[
            ("xl/sharedStrings.xml", &strings),
            ("xl/worksheets/sheet1.xml", &sheet),
        ],
        &[],
    );
    let sheets = text(Kind::Excel, &book, 64 << 10).unwrap();
    assert!(sheets.len() < 70 << 10, "{}", sheets.len());
    assert!(sheets.ends_with("left out.]"));
    // Hundreds of thousands of `&` in one text.
    let document = format!(
        "<w:document><w:body><w:p><w:r><w:t>{}</w:t></w:r></w:p></w:body></w:document>",
        "&".repeat(400_000)
    );
    let ampersands = text(
        Kind::Word,
        &zip(&[("word/document.xml", &document)], &[]),
        1 << 20,
    );
    assert_eq!(ampersands.unwrap().len(), 400_000);
    assert!(started.elapsed() < std::time::Duration::from_secs(3));
}

#[test]
fn text_boxes_are_read_once() {
    let document = concat!(
        "<w:document><w:body><w:p><w:r><mc:AlternateContent>",
        "<mc:Choice Requires=\"wps\"><w:drawing><w:txbxContent><w:p><w:r><w:t>Boxed</w:t></w:r></w:p></w:txbxContent></w:drawing></mc:Choice>",
        "<mc:Fallback><w:pict><v:textbox><w:txbxContent><w:p><w:r><w:t>Boxed</w:t></w:r></w:p></w:txbxContent></v:textbox></w:pict></mc:Fallback>",
        "</mc:AlternateContent></w:r></w:p><w:p><w:r><w:t>After</w:t></w:r></w:p></w:body></w:document>"
    );
    let read = text(
        Kind::Word,
        &zip(&[("word/document.xml", document)], &[]),
        usize::MAX,
    )
    .unwrap();
    assert_eq!(read, "Boxed\n\nAfter");
}

#[test]
fn smartart_text_is_read_from_its_drawing_or_its_data() {
    let frame = |id: &str| {
        format!(
            r#"<p:graphicFrame><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/diagram">
            <dgm:relIds xmlns:dgm="d" r:dm="{id}" r:lo="rId9" r:qs="rId9" r:cs="rId9"/></a:graphicData></a:graphic></p:graphicFrame>"#
        )
    };
    let slide = format!(
        r#"<p:sld xmlns:a="a" xmlns:p="p" xmlns:r="r"><p:cSld><p:spTree>
        <p:sp><p:txBody><a:p><a:r><a:t>Roadmap</a:t></a:r></a:p></p:txBody></p:sp>{}{}{}
        </p:spTree></p:cSld></p:sld>"#,
        frame("rId2"),
        frame("rId3"),
        frame("rId2")
    );
    let relationships = r#"<Relationships>
        <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/diagramData" Target="../diagrams/data1.xml"/>
        <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/diagramData" Target="../diagrams/data2.xml"/>
        <Relationship Id="rId5" Type="http://schemas.microsoft.com/office/2007/relationships/diagramDrawing" Target="../diagrams/drawing1.xml"/>
        </Relationships>"#;
    // Data in the order the nodes were made; the drawing in the order they are shown.
    let point = |kind: &str, text: &str| {
        format!(
            r#"<dgm:pt modelId="1"{kind}><dgm:t>
              <a:bodyPr/><a:p><a:r><a:t>{text}</a:t></a:r></a:p></dgm:t></dgm:pt>"#
        )
    };
    let data = |points: &str, drawing: &str| {
        format!(
            r#"<dgm:dataModel xmlns:dgm="d" xmlns:a="a"><dgm:ptLst>{points}</dgm:ptLst>
            <dgm:extLst><a:ext uri="x"><dsp:dataModelExt xmlns:dsp="s" relId="{drawing}" minVer="x"/></a:ext></dgm:extLst>
            </dgm:dataModel>"#
        )
    };
    let first = data(
        &[
            point(r#" type="doc""#, ""),
            point("", "Ship"),
            point("", "Plan"),
        ]
        .concat(),
        "rId5",
    );
    let second = data(
        &[
            point("", "Alpha"),
            point(r#" type="sibTrans""#, ""),
            point("", "Beta"),
        ]
        .concat(),
        "rId7",
    );
    let drawing = r#"<dsp:drawing xmlns:dsp="s" xmlns:a="a"><dsp:spTree>
        <dsp:sp><dsp:txBody><a:p><a:r><a:t>Plan</a:t></a:r></a:p></dsp:txBody></dsp:sp>
        <dsp:sp/>
        <dsp:sp><dsp:txBody><a:p><a:r><a:t>Ship</a:t></a:r></a:p></dsp:txBody></dsp:sp>
        </dsp:spTree></dsp:drawing>"#;
    let file = zip(
        &[
            ("ppt/slides/slide1.xml", &slide),
            ("ppt/slides/_rels/slide1.xml.rels", relationships),
            ("ppt/diagrams/data1.xml", &first),
            ("ppt/diagrams/data2.xml", &second),
            ("ppt/diagrams/drawing1.xml", drawing),
        ],
        &[],
    );
    assert_eq!(
        text(Kind::PowerPoint, &file, usize::MAX).unwrap(),
        "## Slide 1\nRoadmap\nPlan\nShip\nAlpha\nBeta"
    );

    let document = format!(
        r#"<w:document {W} xmlns:a="a" xmlns:r="r"><w:body><w:p><w:r><w:t>Steps</w:t></w:r></w:p>
        <w:p><w:r><w:drawing><a:graphic><a:graphicData>
        <dgm:relIds xmlns:dgm="d" r:dm="rId8"/></a:graphicData></a:graphic></w:drawing></w:r></w:p></w:body></w:document>"#
    );
    let file = zip(
        &[
            ("word/document.xml", &document),
            (
                "word/_rels/document.xml.rels",
                r#"<Relationships><Relationship Id="rId8" Type="x/diagramData" Target="diagrams/data1.xml"/></Relationships>"#,
            ),
            ("word/diagrams/data1.xml", &second),
        ],
        &[],
    );
    assert_eq!(
        text(Kind::Word, &file, usize::MAX).unwrap(),
        "Steps\n\n## Diagrams\nAlpha\nBeta"
    );
}

const ODF: &str = r#"xmlns:office="o" xmlns:text="t" xmlns:table="tb" xmlns:draw="d" xmlns:presentation="p" xmlns:svg="s" xmlns:dc="dc""#;

#[test]
fn opendocument_text_keeps_headings_lists_tables_and_footnotes() {
    let content = format!(
        r#"<office:document-content {ODF}><office:body><office:text>
        <text:sequence-decls><text:sequence-decl text:name="Table"/></text:sequence-decls>
        <text:tracked-changes><text:changed-region><text:deletion><text:p>Removed</text:p></text:deletion></text:changed-region></text:tracked-changes>
        <text:h text:outline-level="1">Plan</text:h>
        <text:p>Two<text:s text:c="2"/>spaces,<text:tab/>a tab and a note<text:note text:note-class="footnote"><text:note-citation>1</text:note-citation><text:note-body><text:p>See the
          appendix.</text:p></text:note-body></text:note>.<office:annotation><dc:creator>Ann</dc:creator><text:p>Fix this</text:p></office:annotation></text:p>
        <text:list><text:list-item><text:p>First</text:p></text:list-item><text:list-item><text:p>Second</text:p></text:list-item></text:list>
        <table:table table:name="T"><table:table-row><table:table-cell><text:p>a</text:p></table:table-cell><table:table-cell/><table:table-cell><text:p>c</text:p></table:table-cell></table:table-row></table:table>
        <text:p><draw:frame><svg:title>Logo</svg:title></draw:frame>中文</text:p>
        </office:text></office:body></office:document-content>"#
    );
    let file = zip(
        &[
            ("mimetype", "application/vnd.oasis.opendocument.text"),
            ("content.xml", &content),
        ],
        &["mimetype"],
    );
    assert_eq!(
        text(kind("报告.odt").unwrap(), &file, usize::MAX).unwrap(),
        "# Plan\nTwo  spaces,\ta tab and a note[1].\n- First\n- Second\n| a |  | c |\n\n中文\n\n## Notes\n[1] See the appendix."
    );
}

#[test]
fn opendocument_spreadsheets_and_presentations_read_like_excel_and_powerpoint() {
    let content = format!(
        r#"<office:document-content {ODF}><office:body><office:spreadsheet>
        <table:table table:name="Q1 &amp; Q2"><table:table-column table:number-columns-repeated="3"/>
        <table:table-row><table:table-cell office:value-type="string"><text:p>Name</text:p></table:table-cell><table:table-cell table:number-columns-repeated="2" office:value-type="float" office:value="1"><text:p>1</text:p></table:table-cell></table:table-row>
        <table:table-row table:number-rows-repeated="2"><table:table-cell table:number-columns-repeated="1024"/></table:table-row>
        <table:table-row><table:table-cell table:number-columns-repeated="2"/><table:table-cell><text:p>a, b</text:p><office:annotation><text:p>note</text:p></office:annotation></table:table-cell></table:table-row>
        <table:table-row table:number-rows-repeated="1048570"><table:table-cell table:number-columns-repeated="1024"/></table:table-row>
        </table:table><table:table table:name="Empty"/>
        </office:spreadsheet></office:body></office:document-content>"#
    );
    let file = zip(&[("content.xml", &content)], &[]);
    assert_eq!(
        text(kind("data.ods").unwrap(), &file, usize::MAX).unwrap(),
        "## Sheet: Q1 & Q2\nRow,A,B,C\n1,Name,1,1\n4,,,\"a, b\"\n\n## Sheet: Empty\n(empty)"
    );
    let content = format!(
        r#"<office:document-content {ODF}><office:body><office:presentation>
        <draw:page draw:name="page1"><draw:frame presentation:class="title"><draw:text-box><text:p>Welcome</text:p></draw:text-box></draw:frame>
        <draw:frame><draw:text-box><text:list><text:list-item><text:p>Point one</text:p></text:list-item></text:list></draw:text-box></draw:frame>
        <presentation:notes><draw:page-thumbnail/><draw:frame><draw:text-box><text:p>Say hello</text:p></draw:text-box></draw:frame></presentation:notes></draw:page>
        <draw:page draw:name="page2"><draw:frame><draw:text-box><text:p>Thanks</text:p></draw:text-box></draw:frame></draw:page>
        </office:presentation></office:body></office:document-content>"#
    );
    let file = zip(&[("content.xml", &content)], &[]);
    assert_eq!(
        text(kind("talk.odp").unwrap(), &file, usize::MAX).unwrap(),
        "## Slide 1\nWelcome\nPoint one\nNotes:\nSay hello\n\n## Slide 2\nThanks"
    );
}

#[test]
fn epub_books_give_their_chapters_in_reading_order() {
    let container = r#"<?xml version="1.0"?><container xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
        <rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
    let package = r#"<package xmlns="http://www.idpf.org/2007/opf" xmlns:dc="http://purl.org/dc/elements/1.1/">
        <metadata><dc:title>三体</dc:title></metadata>
        <manifest>
          <item id="c2" href="Text/chapter%202.xhtml#top" media-type="application/xhtml+xml"/>
          <item id="c1" href="Text/chapter1.xhtml" media-type="application/xhtml+xml"/>
          <item id="css" href="style.css" media-type="text/css"/>
          <item id="cover" href="../cover.xhtml" media-type="application/xhtml+xml"/>
        </manifest>
        <spine><itemref idref="cover"/><itemref idref="c1"/><itemref idref="css"/><itemref idref="c2"/><itemref idref="c1"/></spine></package>"#;
    let chapter = |heading: &str, body: &str| {
        format!(
            r#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>x</title><style>p {{ color: red }}</style></head>
            <body><h1>{heading}</h1><p>{body} <a href="https://example.com/">site</a> <a href="chapter1.xhtml#n1">1</a></p></body></html>"#
        )
    };
    let (first, second) = (
        chapter("第一章", "科学边界"),
        chapter("第二章", "射手和农场主"),
    );
    let file = zip(
        &[
            ("mimetype", "application/epub+zip"),
            ("META-INF/container.xml", container),
            ("OEBPS/content.opf", package),
            ("OEBPS/Text/chapter1.xhtml", &first),
            ("OEBPS/Text/chapter 2.xhtml", &second),
            (
                "cover.xhtml",
                "<html><body><img src='c.jpg'/></body></html>",
            ),
        ],
        &["mimetype"],
    );
    assert_eq!(
        text(kind("book.EPUB").unwrap(), &file, usize::MAX).unwrap(),
        "# 三体\n\n# 第一章\n\n科学边界 [site](https://example.com/) 1\n\n# 第二章\n\n射手和农场主 [site](https://example.com/) 1"
    );
}

#[test]
fn spreadsheets_of_many_wide_empty_rows_read_quickly() {
    let started = std::time::Instant::now();
    let rows = r#"<table:table-row><table:table-cell table:number-columns-repeated="16384"/><table:table-cell table:number-columns-repeated="16384"><text:p/></table:table-cell></table:table-row>"#
        .repeat(50_000);
    let content = format!(
        r#"<office:document-content {ODF}><office:body><office:spreadsheet><table:table table:name="S">{rows}
        <table:table-row><table:table-cell><text:p>end</text:p></table:table-cell></table:table-row></table:table></office:spreadsheet></office:body></office:document-content>"#
    );
    let file = zip(&[("content.xml", &content)], &[]);
    assert_eq!(
        text(kind("wide.ods").unwrap(), &file, usize::MAX).unwrap(),
        "## Sheet: S\nRow,A\n50001,end"
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn rtf_files_give_their_text_in_each_font_s_code_page() {
    // As TextEdit saves Chinese: Unicode escapes, and curly quotes in Windows-1252
    // although the document names GBK.
    let textedit = r"{\rtf1\ansi\ansicpg936\cocoartf2908
\cocoatextscaling0\cocoaplatform0{\fonttbl\f0\fswiss\fcharset0 Helvetica-Light;}
{\colortbl;\red255\green255\blue255;}
{\*\expandedcolortbl;;}
\pard\tx560\tx1120\pardirnatural\partightenfactor0

\f0\fs24 \cf0 \uc0\u20013 \u25991 \u27573 \u33853 \
\uc0\u31532 \u20108 \u34892  \'93\u24341 \u21495 \'94 \'96 \u30772 \u25240 \
}";
    let read = |bytes: &[u8]| text(kind("note.rtf").unwrap(), bytes, usize::MAX).unwrap();
    assert_eq!(
        read(textedit.as_bytes()),
        "中文段落\n第二行 \u{201c}引号\u{201d} \u{2013} 破折"
    );
    // As WordPad saves it: GBK bytes in a font that names the Chinese character set,
    // a picture, a link, a table and a character with a fallback for old readers.
    let wordpad = b"{\\rtf1\\ansi\\ansicpg936\\deff0{\\fonttbl{\\f0\\fnil\\fcharset134 \\'cb\\'ce\\'cc\\'e5;}{\\f1\\fnil\\fcharset0 Calibri;}}\r\n\
{\\*\\generator Riched20 10.0.19041}\\viewkind4\\uc1\\pard\\f0\\fs22\\lang2052 \\'d6\\'d0\\'ce\\'c4\\f1  ok\\par\r\n\
{\\pict\\wmetafile8\\picw10 0102abcd\\bin4 }{}\\}}\\par\r\n\
{\\field{\\*\\fldinst HYPERLINK \"https://example.com\"}{\\fldrslt link}}\\par\r\n\
\\trowd\\cellx1000\\cellx2000 a\\cell b\\cell\\row\r\n\
\\u8364?x\\par\r\n}";
    assert_eq!(read(wordpad), "中文 ok\n\nlink\na | b |\n€x");
    assert!(text(kind("plain.rtf").unwrap(), b"just text", usize::MAX).is_err());
}

#[test]
fn word_97_documents_give_their_text() {
    // Saved by macOS TextEdit: Chinese text in Unicode pieces, English in one-byte ones.
    let chinese = include_bytes!("fixtures/textedit-chinese.doc");
    let english = include_bytes!("fixtures/textedit-english.doc");
    let read = |bytes: &[u8]| text(kind("报告.doc").unwrap(), bytes, usize::MAX);
    assert_eq!(
        read(chinese).unwrap(),
        "季度报告\n第一段：收入增长 12%。\n\t•\t要点一\n\t•\t要点二\n名称 | 数值 |\nA | 1 |"
    );
    assert_eq!(
        read(english).unwrap(),
        "Plain English line.\nSecond line with \u{201c}quotes\u{201d} and café."
    );
    // A document saved with a password says so.
    let mut locked = chinese.to_vec();
    let fib = (0..locked.len())
        .step_by(64)
        .find(|&at| locked[at..].starts_with(&[0xec, 0xa5]))
        .unwrap();
    locked[fib + 0x0b] |= 0x01;
    assert!(read(&locked).unwrap_err().contains("密码"));
    // RTF saved under the name `.doc` is read as RTF.
    assert_eq!(read(b"{\\rtf1\\ansi Hello\\par}").unwrap(), "Hello");
    // So is a newer Word document renamed `.doc`.
    let renamed = zip(
        &[(
            "word/document.xml",
            "<w:document><w:body><w:p><w:r><w:t>Renamed</w:t></w:r></w:p></w:body></w:document>",
        )],
        &[],
    );
    assert_eq!(read(&renamed).unwrap(), "Renamed");
    // And so are the web pages and plain text Word saves under that name.
    let page =
        b"<html xmlns:w=\"urn:schemas-microsoft-com:office:word\"><head><style>p {}</style></head>\
        <body><h1>Minutes</h1><p>First point</p></body></html>";
    let read_page = read(page).unwrap();
    assert!(read_page.contains("Minutes") && read_page.contains("First point"));
    assert!(!read_page.contains("<") && !read_page.contains("p {}"));
    assert_eq!(read("会议纪要".as_bytes()).unwrap(), "会议纪要");
    // Damaged files never panic.
    for cut in (0..chinese.len()).step_by(97) {
        let _ = read(&chinese[..cut]);
    }
    let mut seed = 1u32;
    for _ in 0..300 {
        let mut damaged = chinese.to_vec();
        for _ in 0..8 {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let at = (seed >> 8) as usize % damaged.len();
            damaged[at] = (seed >> 3) as u8;
        }
        let _ = read(&damaged);
    }
}
