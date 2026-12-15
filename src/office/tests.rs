use super::{Kind, column, column_name, kind, text};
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
          <w:del><w:r><w:delText>deleted</w:delText></w:r></w:del><w:r><w:br/><w:t>next line</w:t></w:r>
          <w:moveFrom w:id="1"><w:r><w:t>moved away</w:t></w:r></w:moveFrom></w:p>
        <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>First point</w:t></w:r></w:p>
        <w:tbl><w:tr><w:tc><w:p><w:r><w:t>Region</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Sales</w:t></w:r></w:p></w:tc></w:tr>
        <w:tr><w:tc><w:p><w:r><w:t>East</w:t></w:r></w:p><w:p><w:r><w:t>coast</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>&#x31;&#50;0</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
        <w:p><w:r><w:rPr><w:moveFrom w:id="2"/></w:rPr><w:t>The end</w:t></w:r>
          <w:moveTo w:id="1"><w:r><w:t>, moved away</w:t></w:r></w:moveTo></w:p>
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
         | Region | Sales |\n| East coast | 120 |\n\nThe end, moved away"
    );
}

#[test]
fn parts_named_with_other_letter_case_or_backslashes_are_found() {
    let document = format!(
        r#"<w:document {W}><w:body><w:p><w:r><w:t>Found</w:t></w:r></w:p></w:body></w:document>"#
    );
    let file = zip(&[("Word\\Document.xml", &document)], &[]);
    assert_eq!(text(Kind::Word, &file, usize::MAX).unwrap(), "Found");
    let file = zip(
        &[
            (
                "xl/workbook.xml",
                r#"<workbook><sheets><sheet name="One" sheetId="1"/></sheets></workbook>"#,
            ),
            ("xl/SharedStrings.xml", "<sst><si><t>Shared</t></si></sst>"),
            (
                "xl\\worksheets\\sheet1.xml",
                r#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c></row></sheetData></worksheet>"#,
            ),
        ],
        &[],
    );
    let text = text(Kind::Excel, &file, usize::MAX).unwrap();
    assert!(text.ends_with("1,Shared"), "{text}");
}

#[test]
fn a_word_heading_numbered_past_every_level_is_the_smallest_heading() {
    // One past the largest number overflowed and panicked the thread reading it.
    let styles = format!(
        r#"<?xml version="1.0"?><w:styles {W}>
        <w:style w:type="paragraph" w:styleId="H"><w:name w:val="heading 18446744073709551615"/></w:style>
        </w:styles>"#
    );
    let document = format!(
        r#"<?xml version="1.0"?><w:document {W}><w:body>
        <w:p><w:pPr><w:pStyle w:val="H"/></w:pPr><w:r><w:t>Deep</w:t></w:r></w:p>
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
    assert_eq!(text(Kind::Word, &file, usize::MAX).unwrap(), "###### Deep");
}

#[test]
fn workbooks_give_each_sheet_as_numbered_rows() {
    let workbook = r#"<workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
        <sheets><sheet name="Sales &amp; costs" sheetId="1" r:id="rId2"/><sheet name="Empty" sheetId="2" r:id="rId1"/></sheets></workbook>"#;
    let relationships = r#"<Relationships>
        <Relationship Id="rId1" Type="worksheet" Target="worksheets/sheet2.xml"/>
        <Relationship Id="rId2" Type="worksheet" Target="/xl/worksheets/sheet1.xml"/></Relationships>"#;
    let strings = r#"<sst><si><t>Region</t></si><si><r><t>Sa</t></r><r><t>les</t></r></si>
        <si><t>東京</t><rPh sb="0" eb="2"><t>トウキョウ</t></rPh></si><si><t>a, "b"</t></si><si><t>A_x0042_C _x005F_x0041_ _x12</t></si></sst>"#;
    let sheet = r#"<worksheet><sheetData>
        <row r="1" spans="1:3"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row>
        <row r="3"><c r="A3" t="s"><v>2</v></c><c r="B3"><f>SUM(1,2)</f><v>3</v></c><c r="C3" t="b"><v>1</v></c><c r="D3" s="1"/></row>
        <row r="4"><c r="C4" t="inlineStr"><is><t>inline</t></is></c><c r="AA4" t="s"><v>3</v></c></row>
        <row r="5"><c r="A5" s="1"><v>45366</v></c><c r="B5" s="2"><v>0.5625</v></c><c r="C5" s="3"><v>45366.5625</v></c><c r="D5" s="4"><v>12.5</v></c><c r="E5"><v>0.30000000000000004</v></c><c r="F5" t="s"><v>4</v></c><c r="G5"><v>110105199001011234</v></c><c r="H5"><v>6.02214076E+23</v></c></row>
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
             5,2024-03-15,13:30,2024-03-15 13:30,12.5,0.3,ABC _x0041_ _x12,110105199001011234,6.02214076E+23\n\n\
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
fn a_note_is_held_only_so_far_while_it_is_read() {
    let document = format!(
        r#"<w:document {W}><w:body><w:p><w:r><w:t>Body</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p></w:body></w:document>"#
    );
    // Left open, a note would hold every token after it until the part ends.
    let footnotes = format!(
        r#"<w:footnotes {W}><w:footnote w:id="1">{}</w:footnote></w:footnotes>"#,
        "<w:p><w:r><w:t>x</w:t></w:r></w:p>".repeat(40_000)
    );
    let file = zip(
        &[
            ("word/document.xml", &document),
            ("word/footnotes.xml", &footnotes),
        ],
        &[],
    );
    let read = text(Kind::Word, &file, usize::MAX).unwrap();
    assert!(read.starts_with("Body[1]"), "{}", &read[..40]);
    let kept = read.matches('x').count();
    assert!(kept > 20_000 && kept < 40_000, "{kept}");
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
    assert_eq!(kind("old.PPT"), Some(Kind::Ppt));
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
fn a_cell_naming_a_late_shared_string_is_not_left_blank() {
    let mut strings = String::from("<sst>");
    for index in 0..2_000 {
        strings.push_str(&format!("<si><t>{index:04}{}</t></si>", "x".repeat(1_000)));
    }
    strings.push_str("<si><t>最后一个</t></si></sst>");
    let sheet = r#"<worksheet><sheetData>
        <row r="1"><c r="A1"><v>1</v></c><c r="B1" t="s"><v>2000</v></c><c r="C1"><v>5</v></c></row>
        </sheetData></worksheet>"#;
    let book = zip(
        &[
            ("xl/sharedStrings.xml", &strings),
            ("xl/worksheets/sheet1.xml", sheet),
        ],
        &[],
    );
    let text = text(Kind::Excel, &book, 100_000).unwrap();
    assert!(text.contains("1,1,最后一个,5"), "{text}");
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
fn a_footnote_citation_left_open_into_its_body_reads_without_failing() {
    let content = format!(
        r#"<office:document-content {ODF}><office:body><office:text><text:p>a<text:note-citation><text:note-body><text:p>中</text:p></text:note-citation></text:note-body></text:p><text:p>after</text:p></office:text></office:body></office:document-content>"#
    );
    let file = zip(&[("content.xml", &content)], &[]);
    let read = text(kind("broken.odt").unwrap(), &file, usize::MAX).unwrap();
    assert!(read.starts_with('a') && read.contains("after"), "{read}");
}

#[test]
fn a_long_value_repeated_across_a_row_is_copied_only_as_far_as_the_budget_goes() {
    let started = std::time::Instant::now();
    let value = "长".repeat(4_000);
    let content = format!(
        r#"<office:document-content {ODF}><office:body><office:spreadsheet><table:table table:name="S"><table:table-row><table:table-cell table:number-columns-repeated="16384"><text:p>{value}</text:p></table:table-cell></table:table-row></table:table></office:spreadsheet></office:body></office:document-content>"#
    );
    let file = zip(&[("content.xml", &content)], &[]);
    let read = text(kind("repeated.ods").unwrap(), &file, 100_000).unwrap();
    assert!(
        read.contains(&value) && read.len() < 200_000,
        "{}",
        read.len()
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "{:?}",
        started.elapsed()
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
    // Characters beyond U+FFFF come in two halves, as Word and TextEdit write them.
    let emoji = b"{\\rtf1\\ansi\\uc1 a\\u-10179?\\u-8704?b \\uc0\\u55362 \\u57271 c}";
    assert_eq!(read(emoji), "a\u{1F600}b \u{20BB7}c");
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
    // Rows end where Word's paragraph properties say, so empty cells keep their place.
    let table = include_bytes!("fixtures/textedit-table.doc");
    assert_eq!(
        read(table).unwrap(),
        "Before\nA |  | B |\nC | D |  |\n | E | F |\nAfter"
    );
    // A document saved with a password says so.
    let mut locked = chinese.to_vec();
    let fib = (0..locked.len())
        .step_by(64)
        .find(|&at| locked[at..].starts_with(&[0xec, 0xa5]))
        .unwrap();
    let mut obfuscated = locked.clone();
    locked[fib + 0x0b] |= 0x01;
    assert!(read(&locked).unwrap_err().contains("密码"));
    // fObfuscated means nothing without fEncrypted.
    obfuscated[fib + 0x0b] |= 0x80;
    assert!(read(&obfuscated).unwrap().starts_with("季度报告"));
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

/// A compound file holding `streams`, all kept in full-size sectors.
pub(crate) fn compound_file(streams: &[(&str, Vec<u8>)]) -> Vec<u8> {
    const END: u32 = 0xffff_fffe;
    const NONE: u32 = 0xffff_ffff;
    // The directory: the root, then each storage and stream a `/` in their paths names,
    // each with its kind, its stream and the entries in it.
    let mut nodes: Vec<(String, u8, Option<usize>, Vec<usize>)> =
        vec![("Root Entry".into(), 5, None, Vec::new())];
    for (index, (path, _)) in streams.iter().enumerate() {
        let parts: Vec<&str> = path.split('/').collect();
        let mut parent = 0;
        for (depth, part) in parts.iter().enumerate() {
            let last = depth + 1 == parts.len();
            let found = nodes[parent]
                .3
                .iter()
                .copied()
                .find(|&child| nodes[child].0 == *part);
            parent = found.unwrap_or_else(|| {
                nodes.push((
                    (*part).into(),
                    if last { 2 } else { 1 },
                    last.then_some(index),
                    Vec::new(),
                ));
                let id = nodes.len() - 1;
                nodes[parent].3.push(id);
                id
            });
        }
    }
    let directory_sectors = nodes.len().div_ceil(4);
    let used = directory_sectors
        + streams
            .iter()
            .map(|(_, data)| data.len().div_ceil(512))
            .sum::<usize>();
    let fat_sectors = (used + 1).div_ceil(127);
    assert!(
        fat_sectors <= 109,
        "allocation sectors all named in the header"
    );
    let mut fat = vec![0xffff_fffd; fat_sectors];
    let mut next = fat_sectors;
    let directory_start = next;
    for index in 0..directory_sectors {
        fat.push(if index + 1 == directory_sectors {
            END
        } else {
            next as u32 + 1
        });
        next += 1;
    }
    let mut starts = Vec::new();
    for (_, data) in streams {
        let count = data.len().div_ceil(512);
        starts.push(if count == 0 { END } else { next as u32 });
        for index in 0..count {
            fat.push(if index + 1 == count {
                END
            } else {
                next as u32 + 1
            });
            next += 1;
        }
    }
    fat.resize(fat_sectors * 128, NONE);
    let mut file = vec![0u8; 512];
    file[..8].copy_from_slice(&[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]);
    let put = |file: &mut Vec<u8>, at: usize, value: u32| {
        file[at..at + 4].copy_from_slice(&value.to_le_bytes());
    };
    file[0x18..0x1c].copy_from_slice(&[0x3e, 0, 3, 0]);
    file[0x1c..0x22].copy_from_slice(&[0xfe, 0xff, 9, 0, 6, 0]);
    put(&mut file, 0x2c, fat_sectors as u32);
    put(&mut file, 0x30, directory_start as u32);
    put(&mut file, 0x38, 0);
    put(&mut file, 0x3c, END);
    put(&mut file, 0x44, END);
    for index in 0..109 {
        put(
            &mut file,
            0x4c + index * 4,
            if index < fat_sectors {
                index as u32
            } else {
                NONE
            },
        );
    }
    for entry in &fat {
        file.extend_from_slice(&entry.to_le_bytes());
    }
    let mut right = vec![NONE; nodes.len()];
    for (_, _, _, children) in &nodes {
        for pair in children.windows(2) {
            right[pair[0]] = pair[1] as u32;
        }
    }
    let mut directory = Vec::new();
    for (index, (name, kind, stream, children)) in nodes.iter().enumerate() {
        let mut entry = vec![0u8; 128];
        let units: Vec<u16> = name.encode_utf16().chain([0]).collect();
        for (at, unit) in units.iter().enumerate() {
            entry[at * 2..at * 2 + 2].copy_from_slice(&unit.to_le_bytes());
        }
        entry[0x40..0x42].copy_from_slice(&((units.len() * 2) as u16).to_le_bytes());
        entry[0x42] = *kind;
        entry[0x43] = 1;
        let child = children.first().map_or(NONE, |&child| child as u32);
        entry[0x44..0x48].copy_from_slice(&NONE.to_le_bytes());
        entry[0x48..0x4c].copy_from_slice(&right[index].to_le_bytes());
        entry[0x4c..0x50].copy_from_slice(&child.to_le_bytes());
        let (start, size) = match stream {
            Some(stream) => (starts[*stream], streams[*stream].1.len() as u32),
            None => (END, 0),
        };
        entry[0x74..0x78].copy_from_slice(&start.to_le_bytes());
        entry[0x78..0x7c].copy_from_slice(&size.to_le_bytes());
        directory.extend_from_slice(&entry);
    }
    directory.resize(directory_sectors * 512, 0);
    file.extend_from_slice(&directory);
    for (_, data) in streams {
        let mut data = data.clone();
        data.resize(data.len().div_ceil(512) * 512, 0);
        file.extend_from_slice(&data);
    }
    file
}

/// A BIFF record.
fn record(kind: u16, data: &[u8]) -> Vec<u8> {
    let mut out = kind.to_le_bytes().to_vec();
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

/// An Excel 97 string: its length, then a flags byte and two bytes a character.
fn biff_string(text: &str, long: bool) -> Vec<u8> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut out = if long {
        (units.len() as u16).to_le_bytes().to_vec()
    } else {
        vec![units.len() as u8]
    };
    out.push(1);
    for unit in units {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

/// A cell record's row, column and style, then `rest`.
fn cell(kind: u16, row: u16, column: u16, style: u16, rest: &[u8]) -> Vec<u8> {
    let mut data = Vec::new();
    for word in [row, column, style] {
        data.extend_from_slice(&word.to_le_bytes());
    }
    data.extend_from_slice(rest);
    record(kind, &data)
}

/// A workbook stream: its global records around the sheets' places, then each sheet.
fn workbook_stream(globals: impl Fn(&[u32]) -> Vec<u8>, sheets: &[Vec<u8>]) -> Vec<u8> {
    let length = globals(&vec![0; sheets.len()]).len();
    let mut places = Vec::new();
    let mut at = length;
    for sheet in sheets {
        places.push(at as u32);
        at += sheet.len();
    }
    let mut stream = globals(&places);
    for sheet in sheets {
        stream.extend_from_slice(sheet);
    }
    stream
}

fn bof(version: u16, kind: u16) -> Vec<u8> {
    let mut data = vec![0u8; 16];
    data[..2].copy_from_slice(&version.to_le_bytes());
    data[2..4].copy_from_slice(&kind.to_le_bytes());
    record(0x0809, &data)
}

fn boundsheet(place: u32, kind: u8, name: &str) -> Vec<u8> {
    let mut data = place.to_le_bytes().to_vec();
    data.extend_from_slice(&[0, kind]);
    data.extend_from_slice(&biff_string(name, false));
    record(0x0085, &data)
}

/// An Excel 97 workbook with each kind of cell, shared strings that run across a
/// CONTINUE record, dates, a chart on the sheet, a chart sheet and an empty sheet.
fn excel_97(encrypted: bool) -> Vec<u8> {
    let rk_integer = |value: i32| ((value << 2) | 2) as u32;
    let sales = [
        bof(0x0600, 0x10),
        cell(0x00fd, 0, 0, 0, &0u32.to_le_bytes()),
        cell(0x00fd, 0, 1, 0, &1u32.to_le_bytes()),
        cell(0x0204, 1, 0, 0, &biff_string("苹果", true)),
        cell(0x027e, 1, 1, 0, &rk_integer(12).to_le_bytes()),
        cell(0x0203, 2, 1, 0, &3.5f64.to_le_bytes()),
        // MULRK: 100 hundredths, then 7, in A4 and B4.
        {
            let mut data = Vec::new();
            for word in [3u16, 0] {
                data.extend_from_slice(&word.to_le_bytes());
            }
            for value in [(100 << 2) | 3, rk_integer(7)] {
                data.extend_from_slice(&0u16.to_le_bytes());
                data.extend_from_slice(&value.to_le_bytes());
            }
            data.extend_from_slice(&1u16.to_le_bytes());
            record(0x00bd, &data)
        },
        cell(
            0x0006,
            4,
            0,
            0,
            &[0, 0, 0, 0, 0, 0, 0xff, 0xff, 0, 0, 0, 0, 0, 0],
        ),
        record(0x0207, &biff_string("合计", true)),
        cell(
            0x0006,
            4,
            1,
            0,
            &[&15.5f64.to_le_bytes()[..], &[0; 6]].concat(),
        ),
        cell(0x0205, 5, 0, 0, &[1, 0]),
        cell(0x0205, 5, 1, 0, &[0x07, 1]),
        cell(0x027e, 6, 0, 1, &rk_integer(45366).to_le_bytes()),
        cell(0x0203, 6, 1, 2, &45366.5f64.to_le_bytes()),
        cell(0x00fd, 7, 3, 0, &2u32.to_le_bytes()),
        // A chart placed on the sheet, whose own records are not the sheet's cells.
        bof(0x0600, 0x20),
        cell(0x0204, 0, 0, 0, &biff_string("图表标题", true)),
        record(0x000a, &[]),
        cell(0x00fd, 8, 0, 0, &3u32.to_le_bytes()),
        record(0x000a, &[]),
    ]
    .concat();
    let chart = [bof(0x0600, 0x20), record(0x000a, &[])].concat();
    let empty = [bof(0x0600, 0x10), record(0x000a, &[])].concat();
    // The shared strings: two plain ones, one whose first four characters are one
    // byte each and whose rest, after a CONTINUE, are two, and one with formatting
    // runs that run on into the next CONTINUE record.
    let mut sst = Vec::new();
    sst.extend_from_slice(&4u32.to_le_bytes());
    sst.extend_from_slice(&4u32.to_le_bytes());
    sst.extend_from_slice(&biff_string("产品", true));
    sst.extend_from_slice(&biff_string("数量", true));
    sst.extend_from_slice(&8u16.to_le_bytes());
    sst.push(0);
    sst.extend_from_slice(b"Q1: ");
    let mut first_continue = vec![1u8];
    for unit in "华东销售".encode_utf16() {
        first_continue.extend_from_slice(&unit.to_le_bytes());
    }
    first_continue.extend_from_slice(&2u16.to_le_bytes());
    first_continue.push(0x09);
    first_continue.extend_from_slice(&2u16.to_le_bytes());
    for unit in "备注".encode_utf16() {
        first_continue.extend_from_slice(&unit.to_le_bytes());
    }
    first_continue.extend_from_slice(&[0, 0, 1, 0]);
    let second_continue = vec![2, 0, 0, 0];
    let globals = |places: &[u32]| {
        [
            bof(0x0600, 0x05),
            if encrypted {
                record(0x002f, &[0; 6])
            } else {
                Vec::new()
            },
            record(0x0042, &1200u16.to_le_bytes()),
            {
                let mut data = 164u16.to_le_bytes().to_vec();
                data.extend_from_slice(&biff_string("yyyy\"年\"m\"月\"d\"日\"", true));
                record(0x041e, &data)
            },
            [0u16, 14, 164]
                .iter()
                .flat_map(|format| {
                    let mut data = vec![0u8; 20];
                    data[2..4].copy_from_slice(&format.to_le_bytes());
                    record(0x00e0, &data)
                })
                .collect(),
            boundsheet(places[0], 0, "销售"),
            boundsheet(places[1], 2, "图表"),
            boundsheet(places[2], 0, "空表"),
            record(0x00fc, &sst),
            record(0x003c, &first_continue),
            record(0x003c, &second_continue),
            record(0x000a, &[]),
        ]
        .concat()
    };
    let stream = workbook_stream(globals, &[sales, chart, empty]);
    compound_file(&[("Workbook", stream)])
}

#[test]
fn excel_97_workbooks_give_their_sheets() {
    let read = |bytes: &[u8]| text(kind("报表.XLS").unwrap(), bytes, usize::MAX);
    let workbook = excel_97(false);
    assert_eq!(
        read(&workbook).unwrap(),
        "## Sheet: 销售\nRow,A,B,C,D\n1,产品,数量\n2,苹果,12\n3,,3.5\n4,1,7\n5,合计,15.5\n\
         6,TRUE,#DIV/0!\n7,2024-03-15,2024-03-15\n8,,,,Q1: 华东销售\n9,备注\n\n\
         ## Sheet: 空表\n(empty)"
    );
    // A workbook saved with a password says so.
    assert!(read(&excel_97(true)).unwrap_err().contains("密码"));
    // Given the newer name, it is read all the same; a newer file saved with a password
    // comes in the older kind of file, and says so.
    let renamed = text(kind("报表.xlsx").unwrap(), &workbook, usize::MAX);
    assert_eq!(renamed, read(&workbook));
    assert!(kind("报表.xlsx").unwrap().holds(&workbook));
    let locked = compound_file(&[
        ("EncryptionInfo", vec![4, 0, 4, 0]),
        ("EncryptedPackage", vec![0; 64]),
    ]);
    for name in ["a.docx", "a.xlsx", "a.pptx"] {
        let error = text(kind(name).unwrap(), &locked, usize::MAX).unwrap_err();
        assert!(error.contains("密码"), "{name}: {error}");
    }
    // Damaged ones never panic.
    for cut in (0..workbook.len()).step_by(61) {
        let _ = read(&workbook[..cut]);
    }
    let mut seed = 7u32;
    for _ in 0..400 {
        let mut damaged = workbook.clone();
        for _ in 0..6 {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let at = 512 + (seed >> 8) as usize % (damaged.len() - 512);
            damaged[at] = (seed >> 3) as u8;
        }
        let _ = read(&damaged);
    }
    // Sheets named again and again at the same records are not read again and again.
    let mut sheet = bof(0x0600, 0x10);
    for _ in 0..20_000 {
        sheet.extend_from_slice(&record(0x0001, &[0; 40]));
    }
    let globals = |places: &[u32]| {
        let mut records = bof(0x0600, 0x05);
        for _ in 0..20_000 {
            records.extend_from_slice(&boundsheet(places[0], 0, "S"));
        }
        records.extend_from_slice(&record(0x000a, &[]));
        records
    };
    let started = std::time::Instant::now();
    let _ = text(
        Kind::Xls,
        &compound_file(&[("Workbook", workbook_stream(globals, &[sheet]))]),
        1 << 20,
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    // Shared string tables that end inside a string never panic.
    for (sst, more) in [
        (&[1, 0, 0, 0, 1, 0, 0, 0, 5, 0, 0, b'a', b'b'][..], &[][..]),
        (&[1, 0, 0, 0, 1, 0, 0, 0, 5, 0, 0x08][..], &[][..]),
        (&[1, 0, 0, 0, 1, 0, 0, 0, 5, 0, 0x0c, 1][..], &[1][..]),
    ] {
        let globals = |places: &[u32]| {
            [
                bof(0x0600, 0x05),
                boundsheet(places[0], 0, "S"),
                record(0x00fc, sst),
                record(0x003c, more),
                record(0x000a, &[]),
            ]
            .concat()
        };
        let sheet = [bof(0x0600, 0x10), record(0x000a, &[])].concat();
        let _ = text(
            Kind::Xls,
            &compound_file(&[("Workbook", workbook_stream(globals, &[sheet]))]),
            1 << 20,
        );
    }
    // Values far to the right count the empty cells before them, and columns past
    // Excel's last are left out.
    let mut far = bof(0x0600, 0x10);
    for row in 0..300u16 {
        far.extend_from_slice(&cell(
            0x027e,
            row,
            16_383,
            0,
            &((1 << 2) | 2u32).to_le_bytes(),
        ));
        far.extend_from_slice(&cell(
            0x027e,
            row,
            65_535,
            0,
            &((1 << 2) | 2u32).to_le_bytes(),
        ));
    }
    far.extend_from_slice(&record(0x000a, &[]));
    let globals = |places: &[u32]| {
        [
            bof(0x0600, 0x05),
            boundsheet(places[0], 0, "S"),
            record(0x000a, &[]),
        ]
        .concat()
    };
    let started = std::time::Instant::now();
    let wide = text(
        Kind::Xls,
        &compound_file(&[("Workbook", workbook_stream(globals, &[far]))]),
        100_000,
    )
    .unwrap();
    assert!(wide.len() < 300_000 && started.elapsed() < std::time::Duration::from_secs(2));
    // A long workbook stops near the limit with a note.
    let limited = text(Kind::Xls, &workbook, 40).unwrap();
    assert!(limited.contains("The text stops here"), "{limited}");
}

#[test]
fn excel_95_workbooks_read_in_their_code_page() {
    // 预算 and 办公用品 in GBK.
    let name = [0xd4, 0xa4, 0xcb, 0xe3];
    let label = [0xb0, 0xec, 0xb9, 0xab, 0xd3, 0xc3, 0xc6, 0xb7];
    let sheet = [
        bof(0x0500, 0x10),
        {
            let mut rest = (label.len() as u16).to_le_bytes().to_vec();
            rest.extend_from_slice(&label);
            cell(0x0204, 0, 0, 0, &rest)
        },
        cell(0x0203, 0, 1, 0, &1250.75f64.to_le_bytes()),
        record(0x000a, &[]),
    ]
    .concat();
    let globals = |places: &[u32]| {
        let mut boundsheet = places[0].to_le_bytes().to_vec();
        boundsheet.extend_from_slice(&[0, 0, name.len() as u8]);
        boundsheet.extend_from_slice(&name);
        [
            bof(0x0500, 0x05),
            record(0x0042, &936u16.to_le_bytes()),
            record(0x0085, &boundsheet),
            record(0x000a, &[]),
        ]
        .concat()
    };
    let file = compound_file(&[("Book", workbook_stream(globals, &[sheet]))]);
    assert_eq!(
        text(Kind::Xls, &file, usize::MAX).unwrap(),
        "## Sheet: 预算\nRow,A,B\n1,办公用品,1250.75"
    );
}

#[test]
fn xls_files_that_are_web_pages_or_xml_are_read_as_such() {
    let read = |bytes: &[u8]| text(Kind::Xls, bytes, usize::MAX);
    // Excel 2003 XML, as many systems export it.
    let xml = r#"<?xml version="1.0"?>
<?mso-application progid="Excel.Sheet"?>
<Workbook xmlns="urn:schemas-microsoft-com:office:spreadsheet"
 xmlns:ss="urn:schemas-microsoft-com:office:spreadsheet">
 <Worksheet ss:Name="明细">
  <Table>
   <Row><Cell><Data ss:Type="String">日期</Data></Cell><Cell><Data ss:Type="String">金额</Data></Cell></Row>
   <Row><Cell><Data ss:Type="DateTime">2024-03-15T00:00:00.000</Data></Cell><Cell><Data ss:Type="Number">88.5</Data></Cell></Row>
   <Row ss:Index="5"><Cell ss:Index="3"><Data ss:Type="String">A &amp; B</Data><Comment><Data>a note</Data></Comment></Cell></Row>
   <Row><Cell><Data ss:Type="DateTime">1899-12-31T13:30:00.000</Data></Cell><Cell><Data ss:Type="Boolean">1</Data></Cell></Row>
   <Row><Cell ss:MergeAcross="2"><Data ss:Type="String">Title</Data></Cell><Cell><Data ss:Type="String">D</Data></Cell></Row>
  </Table>
 </Worksheet>
 <Worksheet ss:Name="Empty"/>
</Workbook>"#;
    assert_eq!(
        read(xml.as_bytes()).unwrap(),
        "## Sheet: 明细\nRow,A,B,C,D\n1,日期,金额\n2,2024-03-15,88.5\n5,,,A & B\n6,13:30,TRUE\n7,Title,,,D\n\n\
         ## Sheet: Empty\n(empty)"
    );
    // Places past any number never overflow.
    let huge = r#"<Workbook xmlns="urn:schemas-microsoft-com:office:spreadsheet"><Worksheet ss:Name="S"><Table>
        <Row ss:Index="18446744073709551615"><Cell ss:Index="18446744073709551615"/><Cell><Data>x</Data></Cell></Row>
        <Row><Cell><Data>y</Data></Cell></Row></Table></Worksheet></Workbook>"#;
    assert!(read(huge.as_bytes()).unwrap().contains('y'));
    // An HTML table, as bank and ERP systems export them.
    let page = "\u{feff}<table><tr><td>户名</td><td>余额</td></tr><tr><td>张三</td><td>100</td></tr></table>";
    let read_page = read(page.as_bytes()).unwrap();
    assert!(
        read_page.contains("户名") && read_page.contains("张三"),
        "{read_page}"
    );
    assert!(!read_page.contains('<'), "{read_page}");
    // Tab-separated text, in UTF-8 or as Excel saves Unicode text, but not binary data.
    assert_eq!(read("a\tb\n1\t2".as_bytes()).unwrap(), "a\tb\n1\t2");
    let utf16: Vec<u8> = [0xfeff]
        .into_iter()
        .chain("名称\t数量".encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    assert_eq!(read(&utf16).unwrap(), "名称\t数量");
    assert!(read(b"\x09\x08\x06\x00\x00\x00\x10\x00").is_err());
    // A newer workbook under the old name.
    let renamed = zip(
        &[
            (
                "xl/workbook.xml",
                r#"<workbook><sheets><sheet name="S" r:id="rId1"/></sheets></workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#,
            ),
            (
                "xl/worksheets/sheet1.xml",
                r#"<worksheet><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>x</t></is></c></row></sheetData></worksheet>"#,
            ),
        ],
        &[],
    );
    assert!(read(&renamed).unwrap().contains("1,x"));
}

/// A PowerPoint record holding `data`, or other records when `container`.
fn ppt_record(kind: u16, instance: u16, container: bool, data: &[u8]) -> Vec<u8> {
    let options = instance << 4 | if container { 0x0f } else { 0 };
    let mut out = options.to_le_bytes().to_vec();
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn ppt_container(kind: u16, instance: u16, children: &[Vec<u8>]) -> Vec<u8> {
    ppt_record(kind, instance, true, &children.concat())
}

fn ppt_chars(text: &str) -> Vec<u8> {
    let data: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    ppt_record(0x0fa0, 0, false, &data)
}

fn ppt_text_header(kind: u32) -> Vec<u8> {
    ppt_record(0x0f9f, 0, false, &kind.to_le_bytes())
}

fn ppt_persist(persist: u32, id: u32) -> Vec<u8> {
    let data = [persist, 0, 0, id, 0].map(u32::to_le_bytes).concat();
    ppt_record(0x03f3, 0, false, &data)
}

/// A slide's drawing: a shape for each text box, each holding `boxes`' records.
fn ppt_drawing(boxes: &[Vec<u8>]) -> Vec<u8> {
    let shapes: Vec<Vec<u8>> = boxes
        .iter()
        .map(|records| ppt_container(0xf004, 0, &[ppt_record(0xf00d, 0, true, records)]))
        .collect();
    ppt_container(
        0x040c,
        0,
        &[ppt_container(
            0xf002,
            0,
            &[ppt_container(0xf003, 0, &shapes)],
        )],
    )
}

fn ppt_slide(notes: u32, hidden: bool, boxes: &[Vec<u8>]) -> Vec<u8> {
    let mut atom = vec![0u8; 24];
    atom[16..20].copy_from_slice(&notes.to_le_bytes());
    let mut show = vec![0u8; 16];
    show[10] = if hidden { 4 } else { 0 };
    ppt_container(
        0x03ee,
        0,
        &[
            ppt_record(0x03ef, 2, false, &atom),
            ppt_record(0x03f9, 0, false, &show),
            ppt_drawing(boxes),
        ],
    )
}

fn ppt_user_edit(last: u32, directory: u32, encrypted: bool) -> Vec<u8> {
    let mut data = [0, 0, last, directory, 1, 5, 0]
        .map(u32::to_le_bytes)
        .concat();
    if encrypted {
        data.extend_from_slice(&5u32.to_le_bytes());
    }
    ppt_record(0x0ff5, 0, false, &data)
}

fn ppt_directory(first: u32, places: &[u32]) -> Vec<u8> {
    let mut data = (first | (places.len() as u32) << 20).to_le_bytes().to_vec();
    for place in places {
        data.extend_from_slice(&place.to_le_bytes());
    }
    ppt_record(0x1772, 0, false, &data)
}

/// A presentation saved twice: the first save wrote every slide, the second a new
/// version of the first slide. Its slide list keeps the first slide's title and body,
/// to which its drawing refers, and a text it does not; the second slide is hidden and
/// keeps its text in its drawing, and the first has speaker notes.
fn powerpoint_97(token: u32, encrypted_edit: bool) -> Vec<u8> {
    powerpoint_97_saved(token, encrypted_edit, false)
}

fn powerpoint_97_saved(token: u32, encrypted_edit: bool, older_broken: bool) -> Vec<u8> {
    let slide_bytes = |text: &[u8]| ppt_record(0x0fa8, 0, false, text);
    let document = ppt_container(
        0x03e8,
        0,
        &[
            ppt_container(
                0x0ff0,
                0,
                &[
                    ppt_persist(2, 256),
                    ppt_text_header(0),
                    ppt_chars("季度回顾"),
                    ppt_text_header(1),
                    slide_bytes(b"Revenue up\rCosts down"),
                    ppt_text_header(4),
                    ppt_chars("Unplaced"),
                    ppt_persist(3, 257),
                ],
            ),
            ppt_container(0x0ff0, 2, &[ppt_persist(4, 258)]),
        ],
    );
    let reference = |index: u32| ppt_record(0x0f9e, 0, false, &index.to_le_bytes());
    let old_slide = ppt_slide(
        258,
        false,
        &[[ppt_text_header(0), ppt_chars("Old title")].concat()],
    );
    let backup = ppt_slide(
        0,
        true,
        &[[ppt_text_header(4), ppt_chars("Backup slide")].concat()],
    );
    let notes = ppt_container(
        0x03f0,
        0,
        &[ppt_drawing(&[[
            ppt_text_header(2),
            ppt_chars("讲稿第一行\r第二行"),
        ]
        .concat()])],
    );
    let new_slide = ppt_slide(
        258,
        false,
        &[
            [ppt_text_header(0), reference(0)].concat(),
            [ppt_text_header(4), ppt_chars("备注：见附件")].concat(),
            [ppt_text_header(1), reference(1)].concat(),
            [ppt_text_header(4), ppt_chars("*")].concat(),
        ],
    );
    let mut stream = Vec::new();
    let mut place = |bytes: Vec<u8>| {
        let at = stream.len() as u32;
        stream.extend_from_slice(&bytes);
        at
    };
    let document = place(document);
    let old_slide = place(old_slide);
    let backup = place(backup);
    let notes = place(notes);
    let old_directory = place(ppt_directory(1, &[document, old_slide, backup, notes]));
    let old_edit = place(ppt_user_edit(
        0,
        if older_broken {
            0xffff_ff00
        } else {
            old_directory
        },
        false,
    ));
    let new_slide = place(new_slide);
    let new_directory = place(ppt_directory(2, &[new_slide]));
    let new_edit = place(ppt_user_edit(old_edit, new_directory, encrypted_edit));
    let user = [0x14, token, new_edit, 0x03f4_0000, 3]
        .map(u32::to_le_bytes)
        .concat();
    compound_file(&[
        ("Current User", ppt_record(0x0ff6, 0, false, &user)),
        ("PowerPoint Document", stream),
    ])
}

#[test]
fn powerpoint_97_presentations_give_their_slides_in_order_with_notes() {
    let read = |bytes: &[u8]| text(kind("汇报.ppt").unwrap(), bytes, usize::MAX);
    let presentation = powerpoint_97(0xe391_c05f, false);
    assert_eq!(
        read(&presentation).unwrap(),
        "## Slide 1\n季度回顾\n备注：见附件\nRevenue up\nCosts down\nUnplaced\nNotes:\n讲稿第一行\n第二行\n\n\
         ## Slide 2 (hidden)\nBackup slide"
    );
    // Presentations saved with a password say so, by either sign.
    for locked in [
        powerpoint_97(0xf3d1_c4df, false),
        powerpoint_97(0xe391_c05f, true),
    ] {
        assert!(read(&locked).unwrap_err().contains("密码"));
    }
    // A damaged earlier save is not mistaken for a password.
    let broken = read(&powerpoint_97_saved(0xe391_c05f, false, true)).unwrap_err();
    assert!(!broken.contains("密码"), "{broken}");
    // A slide listed again and again, holding a long text, is not read again and again.
    let long = ppt_record(0x0fa8, 0, false, &vec![b' '; 1 << 20]);
    let slide = ppt_slide(0, false, &[[ppt_text_header(4), long].concat()]);
    let listed: Vec<Vec<u8>> = (0..1000).map(|id| ppt_persist(2, 256 + id)).collect();
    let document = ppt_container(0x03e8, 0, &[ppt_container(0x0ff0, 0, &listed)]);
    let mut stream = document;
    let slide_at = stream.len() as u32;
    stream.extend_from_slice(&slide);
    let directory_at = stream.len() as u32;
    stream.extend_from_slice(&ppt_directory(1, &[0, slide_at]));
    let edit_at = stream.len() as u32;
    stream.extend_from_slice(&ppt_user_edit(0, directory_at, false));
    let user = [0x14, 0xe391_c05f, edit_at, 0x03f4_0000, 3]
        .map(u32::to_le_bytes)
        .concat();
    let repeated = compound_file(&[
        ("Current User", ppt_record(0x0ff6, 0, false, &user)),
        ("PowerPoint Document", stream),
    ]);
    let started = std::time::Instant::now();
    let _ = read(&repeated);
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    // A newer presentation under the old name.
    let renamed = zip(
        &[
            (
                "ppt/presentation.xml",
                r#"<p:presentation><p:sldIdLst><p:sldId r:id="rId1"/></p:sldIdLst></p:presentation>"#,
            ),
            (
                "ppt/_rels/presentation.xml.rels",
                r#"<Relationships><Relationship Id="rId1" Target="slides/slide1.xml"/></Relationships>"#,
            ),
            ("ppt/slides/slide1.xml", "<p:sld><a:t>New</a:t></p:sld>"),
        ],
        &[],
    );
    assert!(read(&renamed).unwrap().contains("New"));
    // Damaged ones never panic.
    for cut in (0..presentation.len()).step_by(53) {
        let _ = read(&presentation[..cut]);
    }
    let mut seed = 3u32;
    for _ in 0..400 {
        let mut damaged = presentation.clone();
        for _ in 0..6 {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let at = 512 + (seed >> 8) as usize % (damaged.len() - 512);
            damaged[at] = (seed >> 3) as u8;
        }
        let _ = read(&damaged);
    }
}

#[test]
fn a_header_of_many_encoded_words_that_never_close_reads_quickly() {
    let started = std::time::Instant::now();
    let message = format!(
        "From: a@example.com\r\nSubject: {}\r\nTo: =?UTF-8?B?5byg5LiJ?= <b@example.com>\r\n\r\nbody\r\n",
        "=?a?B?x ".repeat(100_000)
    );
    let read = text(kind("long.eml").unwrap(), message.as_bytes(), usize::MAX).unwrap();
    assert!(
        read.contains("张三") && read.contains("body"),
        "{}",
        &read[..200]
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn emails_give_their_headers_text_and_attachments() {
    use base64::Engine;
    let docx = zip(
        &[(
            "word/document.xml",
            "<w:document><w:body><w:p><w:r><w:t>附件正文</w:t></w:r></w:p></w:body></w:document>",
        )],
        &[],
    );
    let docx = base64::engine::general_purpose::STANDARD.encode(docx);
    let docx: Vec<&str> = docx
        .as_bytes()
        .chunks(76)
        .map(|line| std::str::from_utf8(line).unwrap())
        .collect();
    let message = format!(
        "Return-Path: <zhang@example.com>\r\n\
         Subject: =?UTF-8?B?5a2j5bqm5oql5Lu3?=\r\n =?gb2312?Q?=C8=B7=C8=CF?=\r\n\
         From: =?UTF-8?B?5byg5LiJ?= <zhang@example.com>\r\n\
         To: li@example.com,\r\n\twang@example.com\r\n\
         Date: Fri, 15 Mar 2024 13:30:00 +0800\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"outer\"\r\n\
         \r\n\
         This is a multi-part message in MIME format.\r\n\
         --outer\r\n\
         Content-Type: multipart/alternative; boundary=alt\r\n\
         \r\n\
         --alt\r\n\
         Content-Type: text/plain; charset=gbk\r\n\
         Content-Transfer-Encoding: base64\r\n\
         \r\n\
         xPq6w6OsDQrH67LpytWxqLzbtaWhow==\r\n\
         --alt\r\n\
         Content-Type: text/html; charset=utf-8\r\n\
         Content-Transfer-Encoding: quoted-printable\r\n\
         \r\n\
         <p>HTML version</p>\r\n\
         --alt--\r\n\
         --outer\r\n\
         Content-Type: text/csv; name=\"prices.csv\"\r\n\
         Content-Disposition: attachment;\r\n filename*=UTF-8''%E6%8A%A5%E4%BB%B7.csv\r\n\
         Content-Transfer-Encoding: quoted-printable\r\n\
         \r\n\
         item,pri=\r\nce\r\nA,=3D10\r\n\
         --outer\r\n\
         Content-Type: application/vnd.openxmlformats-officedocument.wordprocessingml.document\r\n\
         Content-Disposition: attachment; filename=\"附件.docx\"\r\n\
         Content-Transfer-Encoding: base64\r\n\
         \r\n\
         {}\r\n\
         --outer\r\n\
         Content-Type: image/png\r\n\
         Content-Disposition: inline; filename=\"logo.png\"\r\n\
         Content-Transfer-Encoding: base64\r\n\
         \r\n\
         iVBORw0KGgo=\r\n\
         --outer\r\n\
         Content-Type: message/rfc822\r\n\
         \r\n\
         Subject: Earlier\r\n\
         From: a@b.c\r\n\
         \r\n\
         Old text\r\n\
         --outer--\r\n",
        docx.join("\r\n")
    );
    let read = |bytes: &[u8]| text(kind("报价.EML").unwrap(), bytes, usize::MAX);
    assert_eq!(
        read(message.as_bytes()).unwrap(),
        "Subject: 季度报价确认\nFrom: 张三 <zhang@example.com>\nTo: li@example.com, wang@example.com\n\
         Date: Fri, 15 Mar 2024 13:30:00 +0800\n\n您好，\n请查收报价单。\n\n\
         ## Attachment: 报价.csv\nitem,price\nA,=10\n\n## Attachment: 附件.docx\n附件正文\n\n\
         ## Attachment: logo.png\n(not read)\n\n\
         ## Attachment: Earlier.eml\nSubject: Earlier\nFrom: a@b.c\n\nOld text"
    );
    // A message in HTML only, cut short before its closing boundary.
    let html = "From: a@b.c\nSubject: Hi\nContent-Type: multipart/related; boundary=b\n\n--b\n\
                Content-Type: text/html\n\n<html><body><h1>Title</h1><p>Body &amp; more</p></body></html>";
    let read_html = read(html.as_bytes()).unwrap();
    assert!(
        read_html.starts_with("Subject: Hi\nFrom: a@b.c\n\n"),
        "{read_html}"
    );
    assert!(
        read_html.contains("Title") && read_html.contains("Body & more"),
        "{read_html}"
    );
    assert!(!read_html.contains('<'), "{read_html}");
    // A mailbox file's first line comes before the headers.
    let mbox = "From zhang@example.com Fri Mar 15 13:30:00 2024\nFrom: zhang@example.com\nSubject: Box\n\nHello";
    assert!(kind("box.eml").unwrap().holds(mbox.as_bytes()));
    assert_eq!(
        read(mbox.as_bytes()).unwrap(),
        "Subject: Box\nFrom: zhang@example.com\n\nHello"
    );
    // A body that follows the headers without an empty line.
    let unseparated = "From: a@b.c\nSubject: Run on\nthis line is the body";
    assert_eq!(
        read(unseparated.as_bytes()).unwrap(),
        "Subject: Run on\nFrom: a@b.c\n\nthis line is the body"
    );
    // Text that is not a message is read as it is.
    assert_eq!(
        read("Just some notes".as_bytes()).unwrap(),
        "Just some notes"
    );
    // Damaged and deeply nested messages never panic.
    for cut in (0..message.len()).step_by(37) {
        let _ = read(&message.as_bytes()[..cut]);
    }
    let nested = "Content-Type: message/rfc822\n\n".repeat(5000) + "Subject: x\n\nend";
    let _ = read(format!("Subject: top\n{nested}").as_bytes());
}

#[test]
fn outlook_messages_give_their_headers_text_and_attachments() {
    let wide = |text: &str| -> Vec<u8> { text.encode_utf16().flat_map(u16::to_le_bytes).collect() };
    let mut properties = vec![0u8; 32];
    for (tag, value) in [
        (0x0039_0040u32, 133_549_542_000_000_000u64),
        (0x3ffd_0003, 950),
    ] {
        properties.extend_from_slice(&tag.to_le_bytes());
        properties.extend_from_slice(&[6, 0, 0, 0]);
        properties.extend_from_slice(&value.to_le_bytes());
    }
    let embedded = "__attach_version1.0_#00000001/__substg1.0_3701000D";
    let file = compound_file(&[
        ("__substg1.0_0037001F", wide("周会纪要")),
        ("__substg1.0_0C1A001F", wide("王五")),
        ("__substg1.0_5D01001F", wide("wang@example.com")),
        // 張毓倫 in Big5, the message's code page.
        (
            "__substg1.0_0E04001E",
            vec![0xb1, 0x69, 0xb7, 0xb6, 0xad, 0xdb, 0],
        ),
        ("__substg1.0_1000001F", wide("会议决定：\r\n下周发布。\0")),
        ("__properties_version1.0", properties),
        (
            "__attach_version1.0_#00000000/__substg1.0_3707001F",
            wide("notes.txt"),
        ),
        (
            "__attach_version1.0_#00000000/__substg1.0_37010102",
            b"plain notes".to_vec(),
        ),
        (
            "__attach_version1.0_#00000001/__substg1.0_3707001F",
            wide("Fwd.msg"),
        ),
        (&format!("{embedded}/__substg1.0_0037001F"), wide("Inner")),
        (
            &format!("{embedded}/__substg1.0_1000001F"),
            wide("Inner body"),
        ),
        (&format!("{embedded}/__properties_version1.0"), vec![0; 24]),
        (
            "__attach_version1.0_#00000002/__substg1.0_3707001F",
            wide("pic.png"),
        ),
        (
            "__attach_version1.0_#00000002/__substg1.0_37010102",
            b"\x89PNG\r\n".to_vec(),
        ),
    ]);
    let read = |bytes: &[u8]| text(kind("周会.msg").unwrap(), bytes, usize::MAX);
    assert_eq!(
        read(&file).unwrap(),
        "Subject: 周会纪要\nFrom: 王五 <wang@example.com>\nTo: 張毓倫\nDate: 2024-03-15 05:30 UTC\n\n\
         会议决定：\n下周发布。\n\n## Attachment: notes.txt\nplain notes\n\n\
         ## Attachment: Fwd.msg\nSubject: Inner\n\nInner body\n\n## Attachment: pic.png\n(not read)"
    );
    for cut in (0..file.len()).step_by(97) {
        let _ = read(&file[..cut]);
    }
}

#[test]
fn an_outlook_message_s_attachments_share_one_budget() {
    let wide = |text: &str| -> Vec<u8> { text.encode_utf16().flat_map(u16::to_le_bytes).collect() };
    let mut streams = vec![("__substg1.0_0037001F".to_owned(), wide("附件很多"))];
    for index in 0..10 {
        let folder = format!("__attach_version1.0_#{index:08X}");
        streams.push((
            format!("{folder}/__substg1.0_3707001F"),
            wide(&format!("{index}.txt")),
        ));
        streams.push((
            format!("{folder}/__substg1.0_37010102"),
            format!("attachment {index} {}", "x".repeat(300_000)).into_bytes(),
        ));
    }
    let streams: Vec<(&str, Vec<u8>)> = streams
        .iter()
        .map(|(name, data)| (name.as_str(), data.clone()))
        .collect();
    let file = compound_file(&streams);
    super::limit_work(1 << 20);
    let read = text(kind("附件.msg").unwrap(), &file, usize::MAX).unwrap();
    super::limit_work(256 << 20);
    assert!(read.contains("attachment 0 "), "{}", &read[..200]);
    assert!(!read.contains("attachment 9 "));
}

/// A ZIP archive of stored entries, each with its name as bytes and its flags.
fn zip_files(entries: &[(&[u8], &[u8], u16)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, content, flags) in entries {
        let offset = out.len() as u32;
        out.extend(b"PK\x03\x04");
        out.extend(20u16.to_le_bytes());
        out.extend(flags.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out.extend([0; 8]);
        out.extend((content.len() as u32).to_le_bytes());
        out.extend((content.len() as u32).to_le_bytes());
        out.extend((name.len() as u16).to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out.extend(*name);
        out.extend(*content);
        central.extend(b"PK\x01\x02");
        central.extend(20u16.to_le_bytes());
        central.extend(20u16.to_le_bytes());
        central.extend(flags.to_le_bytes());
        central.extend(0u16.to_le_bytes());
        central.extend([0; 8]);
        central.extend((content.len() as u32).to_le_bytes());
        central.extend((content.len() as u32).to_le_bytes());
        central.extend((name.len() as u16).to_le_bytes());
        central.extend([0; 12]);
        central.extend(offset.to_le_bytes());
        central.extend(*name);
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

#[test]
fn zip_archives_list_their_files_and_give_the_text_of_those_janus_reads() {
    let docx = zip(
        &[(
            "word/document.xml",
            "<w:document><w:body><w:p><w:r><w:t>报告正文</w:t></w:r></w:p></w:body></w:document>",
        )],
        &[],
    );
    let inner = zip_files(&[(b"inner.txt", b"deep text", 0)]);
    // 名单.txt in GBK, as Windows in Chinese names files in archives.
    let gbk_name = [0xc3, 0xfb, 0xb5, 0xa5, b'.', b't', b'x', b't'];
    let archive = zip_files(&[
        (b"docs/", b"", 0),
        (b"docs/readme.md", "# 说明\n第一行".as_bytes(), 0),
        ("docs/报告.docx".as_bytes(), &docx, 0x0800),
        (&gbk_name, b"zhang\nli", 0),
        (b"__MACOSX/docs/._readme.md", b"\0\x05\x16\x07", 0),
        (b"logo.png", b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR", 0),
        (b"secret.txt", b"\x12\x34garbled", 1),
        (b"nested.zip", &inner, 0),
    ]);
    let read = |bytes: &[u8]| text(kind("资料.ZIP").unwrap(), bytes, usize::MAX);
    assert_eq!(
        read(&archive).unwrap(),
        "# Files (6)\n- docs/readme.md (18 B)\n- docs/报告.docx (205 B)\n- 名单.txt (8 B)\n\
         - logo.png (16 B)\n- secret.txt (9 B, encrypted)\n- nested.zip (125 B)\n\n\
         ## docs/readme.md\n# 说明\n第一行\n\n## docs/报告.docx\n报告正文\n\n## 名单.txt\nzhang\nli\n\n\
         ## nested.zip\n# Files (1)\n- inner.txt (9 B)\n\n## inner.txt\ndeep text"
    );
    // Archives inside archives are read a few levels deep, no further.
    let mut nested = zip_files(&[(b"core.txt", b"the core", 0)]);
    for _ in 0..6 {
        nested = zip_files(&[(b"next.zip", &nested, 0)]);
    }
    let deep = read(&nested).unwrap();
    assert_eq!(deep.matches("## next.zip").count(), 2, "{deep}");
    assert!(!deep.contains("the core"));
    // Past the limit, the files left are counted.
    let many: Vec<(Vec<u8>, Vec<u8>)> = (0..50)
        .map(|index| (format!("file{index}.txt").into_bytes(), vec![b'x'; 100]))
        .collect();
    let entries: Vec<(&[u8], &[u8], u16)> = many
        .iter()
        .map(|(name, content)| (name.as_slice(), content.as_slice(), 0))
        .collect();
    let archive = zip_files(&entries);
    let limited = super::bundle::zip(&archive, 2000).unwrap();
    assert!(
        limited.contains("[41 more files are not shown"),
        "{limited}"
    );
    assert!(
        text(Kind::Zip, &archive, 2000)
            .unwrap()
            .contains("The text stops here")
    );
}

/// A tar header for a file of that name and size field, with its checksum.
fn tar_header(name: &[u8], size: [u8; 12], kind: u8, prefix: &[u8]) -> Vec<u8> {
    let mut header = vec![0u8; 512];
    header[..name.len().min(100)].copy_from_slice(&name[..name.len().min(100)]);
    header[100..108].copy_from_slice(b"0000644\0");
    header[124..136].copy_from_slice(&size);
    header[156] = kind;
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    header[345..345 + prefix.len()].copy_from_slice(prefix);
    header[148..156].copy_from_slice(b"        ");
    let sum: u32 = header.iter().map(|&byte| u32::from(byte)).sum();
    header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    header
}

fn octal_size(size: usize) -> [u8; 12] {
    format!("{size:011o}\0").into_bytes().try_into().unwrap()
}

/// A tar archive of `(name, content, kind)` entries, each after its header and padded to
/// whole blocks.
fn tar_entries(entries: &[(&[u8], &[u8], u8)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, content, kind) in entries {
        out.extend(tar_header(name, octal_size(content.len()), *kind, b""));
        out.extend(*content);
        out.resize(out.len().div_ceil(512) * 512, 0);
    }
    out.extend([0; 1024]);
    out
}

fn gzipped(bytes: &[u8], name: Option<&str>) -> Vec<u8> {
    use std::io::Write;
    let mut builder = flate2::GzBuilder::new();
    if let Some(name) = name {
        builder = builder.filename(name);
    }
    let mut encoder = builder.write(Vec::new(), flate2::Compression::default());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

#[test]
fn tar_and_gzip_archives_list_their_files_and_give_the_text_of_those_janus_reads() {
    let docx = zip(
        &[(
            "word/document.xml",
            "<w:document><w:body><w:p><w:r><w:t>报告正文</w:t></w:r></w:p></w:body></w:document>",
        )],
        &[],
    );
    let long = format!("{}deep.txt", "a/".repeat(60));
    let mut long_body = long.clone().into_bytes();
    long_body.push(0);
    let record = "path=资料/计划.md\n";
    let pax = format!("{} {record}", record.len() + 3);
    let mut archive = tar_entries(&[
        (b"./", b"", b'5'),
        (b"./notes.txt", "会议纪要\n第二行".as_bytes(), b'0'),
        (b"./._notes.txt", b"\0\x05\x16\x07", b'0'),
        (b"././@LongLink", &long_body, b'L'),
        (long.as_bytes(), b"long file", b'0'),
        (b"PaxHeader/x", pax.as_bytes(), b'x'),
        (b"x", "# 计划".as_bytes(), b'0'),
        (b"link", b"", b'2'),
        (b"dup.txt", b"old", b'0'),
        (b"dup.txt", b"new", b'0'),
        (b"data/report.docx", &docx, b'0'),
    ]);
    // A POSIX name too long for its field keeps its start in the prefix.
    let end = archive.len() - 1024;
    let mut prefixed = tar_header(b"file.txt", octal_size(8), b'0', b"very/long/prefix");
    prefixed.extend(b"prefixed");
    prefixed.resize(1024, 0);
    archive.splice(end..end, prefixed);
    let expected = format!(
        "# Files (6)\n- notes.txt (22 B)\n- {long} (9 B)\n- 资料/计划.md (8 B)\n- dup.txt (3 B)\n\
         - data/report.docx (205 B)\n- very/long/prefix/file.txt (8 B)\n\n\
         ## notes.txt\n会议纪要\n第二行\n\n## {long}\nlong file\n\n## 资料/计划.md\n# 计划\n\n\
         ## dup.txt\nnew\n\n## data/report.docx\n报告正文\n\n## very/long/prefix/file.txt\nprefixed"
    );
    assert_eq!(kind("源码.TAR"), Some(Kind::Tar));
    assert_eq!(text(Kind::Tar, &archive, usize::MAX).unwrap(), expected);
    // Compressed, as `tar -z` writes `.tar.gz` and `.tgz` files.
    assert_eq!(kind("源码.tar.gz"), Some(Kind::Gzip));
    assert_eq!(kind("源码.tgz"), Some(Kind::Gzip));
    let tgz = gzipped(&archive, Some("源码.tar"));
    assert!(Kind::Gzip.holds(&tgz));
    assert_eq!(text(Kind::Gzip, &tgz, usize::MAX).unwrap(), expected);
    // One compressed file, by the name gzip keeps of it.
    let log = gzipped("启动完成\nready".as_bytes(), Some("server.log"));
    assert_eq!(
        text(Kind::Gzip, &log, usize::MAX).unwrap(),
        "# server.log\n\n启动完成\nready"
    );
    let unnamed = gzipped(b"plain words", None);
    assert_eq!(
        text(Kind::Gzip, &unnamed, usize::MAX).unwrap(),
        "plain words"
    );
    // A cut-off file gives what is there.
    let lines: String = (0..5000)
        .map(|line| format!("line {line} of the log\n"))
        .collect();
    let whole = gzipped(lines.as_bytes(), Some("app.log"));
    let cut = &whole[..whole.len() / 2];
    let partial = text(Kind::Gzip, cut, usize::MAX).unwrap();
    assert!(
        partial.starts_with("# app.log\n\nline 0 of the log"),
        "{partial}"
    );
    // A long one is read no further than the limit.
    let big = gzipped(&lines.repeat(40).into_bytes(), Some("big.log"));
    let start = text(Kind::Gzip, &big, 1000).unwrap();
    assert!(
        start.starts_with("# big.log\n\nline 0 of the log"),
        "{start}"
    );
    assert!(start.len() < 1200 && start.contains("left out"), "{start}");
    // A size past 8 GB is in binary; a cut-off archive gives the files before the cut.
    let mut binary = [0u8; 12];
    binary[0] = 0x80;
    binary[11] = 5;
    let mut sized = tar_header(b"five.txt", binary, b'0', b"");
    sized.extend(b"12345");
    sized.resize(1024, 0);
    sized.extend(tar_header(b"cut.txt", octal_size(4000), b'0', b""));
    sized.extend(b"the start");
    assert_eq!(
        text(Kind::Tar, &sized, usize::MAX).unwrap(),
        "# Files (2)\n- five.txt (5 B)\n- cut.txt (9 B)\n\n## five.txt\n12345\n\n## cut.txt\nthe start"
    );
    // A size near the end of memory does not wrap around.
    let mut huge = [0u8; 12];
    huge[0] = 0x80;
    huge[4..].copy_from_slice(&(u64::MAX - 1099).to_be_bytes());
    let mut wrapping = tar_header(b"huge.bin", huge, b'0', b"");
    wrapping.extend([0; 1024]);
    assert!(
        text(Kind::Tar, &wrapping, usize::MAX)
            .unwrap()
            .contains("huge.bin")
    );
    // Other files are not taken for archives, and binary data is not text.
    assert!(!Kind::Tar.holds(&[b'x'; 600]));
    assert!(text(Kind::Tar, &[b'x'; 600], usize::MAX).is_err());
    assert!(!Kind::Gzip.holds(b"plain words"));
    let noise: Vec<u8> = (0..1024).map(|at| (at * 7 % 256) as u8).collect();
    assert!(text(Kind::Gzip, &gzipped(&noise, None), usize::MAX).is_err());
    // Inside a ZIP archive.
    let outer = zip_files(&[(b"src.tgz", &tgz, 0)]);
    let nested = text(Kind::Zip, &outer, usize::MAX).unwrap();
    assert!(nested.contains("## src.tgz\n# Files (6)"), "{nested}");
    assert!(
        nested.contains("## very/long/prefix/file.txt\nprefixed"),
        "{nested}"
    );
}

/// A notebook with one plotted cell, as Jupyter saves it.
pub(crate) fn notebook_with_plot(base64: &str) -> String {
    format!(
        r#"{{
 "cells": [
  {{
   "cell_type": "code",
   "execution_count": 1,
   "metadata": {{}},
   "outputs": [
    {{
     "data": {{
      "image/png": "{base64}\n",
      "text/plain": [
       "<Figure size 640x480 with 1 Axes>"
      ]
     }},
     "metadata": {{}},
     "output_type": "display_data"
    }}
   ],
   "source": [
    "plt.plot([1, 2, 3])  # 画图"
   ]
  }}
 ],
 "metadata": {{}},
 "nbformat": 4,
 "nbformat_minor": 5
}}
"#
    )
}

#[test]
fn notebooks_leave_out_base64_and_cut_very_long_outputs_line_for_line() {
    use super::notebook::compact;
    let plot = "iVBORw0KGgo".repeat(400);
    let notebook = notebook_with_plot(&plot);
    let (view, changed) = compact(&notebook);
    assert_eq!(changed, 1);
    assert_eq!(view.lines().count(), notebook.lines().count());
    assert!(
        view.contains(r#""image/png": "[5 KB of base64 left out]","#),
        "{view}"
    );
    assert!(view.contains("plt.plot([1, 2, 3])  # 画图"));
    // Short strings and text stay; a long one is cut, outside its escapes.
    let small = notebook_with_plot("iVBORw0KGgo=");
    assert_eq!(compact(&small), (small.clone(), 0));
    let script = format!(
        r#"{{"text/html": "{}"}}"#,
        "<b>\\\"x\\\"</b> 图".repeat(4000)
    );
    let (cut, changed) = compact(&script);
    assert_eq!(changed, 1);
    assert!(
        cut.len() < 1200 && cut.ends_with(" more left out]\"}"),
        "{cut}"
    );
    let kept = cut.split(" …[").next().unwrap();
    let backslashes = kept.bytes().rev().take_while(|&byte| byte == b'\\').count();
    assert_eq!(backslashes % 2, 0, "{kept}");
    // A damaged file, with a string never closed or a stray escape, is read as it is.
    for damaged in ["{\"a\": \"open", "{\"a\": \"\\", "\"\\中\"", "\""] {
        assert_eq!(compact(damaged).0, damaged);
    }
    // Only pictures and files are base64: a long line of signs or letters stays.
    let rule = format!(
        r#"{{"source": ["{}", "{}"]}}"#,
        "=".repeat(800),
        "ACGT".repeat(200)
    );
    assert_eq!(compact(&rule), (rule.clone(), 0));
    let old = format!(r#"{{"png": "{plot}", "jpeg": "/9j/{}"}}"#, "A".repeat(600));
    assert_eq!(compact(&old).1, 2);
    // A backslash at the end of a line does not join the next line to the string.
    let stray = format!("{{\"a\": \"x\\\n\"image/png\": \"{}\"}}", "A".repeat(600));
    assert!(
        compact(&stray)
            .0
            .contains("\"image/png\": \"[1 KB of base64 left out]\"")
    );
    let unclosed = format!("{{\"a\": \"{plot}\n\"b\": 1}}");
    assert!(
        compact(&unclosed)
            .0
            .contains("[5 KB of base64 left out]\n\"b\": 1")
    );
}

#[test]
fn pdfs_inside_an_archive_share_its_budget() {
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write;
    // Ten PDFs whose page is 600 KB of white space before its text, against 2 MB.
    let documents: Vec<Vec<u8>> = (0..10)
        .map(|index| {
            let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(&vec![b' '; 600_000]).unwrap();
            encoder
                .write_all(format!("BT /F1 10 Tf 72 700 Td (page {index}) Tj ET").as_bytes())
                .unwrap();
            let content = encoder.finish().unwrap();
            let mut pdf = b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n\
                2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n\
                3 0 obj\n<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> >>\nendobj\n"
                .to_vec();
            pdf.extend(
                format!(
                    "4 0 obj\n<< /Length {} /Filter /FlateDecode >>\nstream\n",
                    content.len()
                )
                .as_bytes(),
            );
            pdf.extend(content);
            pdf.extend(b"\nendstream\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF\n");
            pdf
        })
        .collect();
    let names: Vec<String> = (0..10).map(|index| format!("{index}.pdf")).collect();
    let entries: Vec<(&[u8], &[u8], u16)> = names
        .iter()
        .zip(&documents)
        .map(|(name, document)| (name.as_bytes(), document.as_slice(), 0))
        .collect();
    let archive = zip_files(&entries);
    super::limit_work(2 << 20);
    let read = text(Kind::Zip, &archive, usize::MAX).unwrap();
    super::limit_work(256 << 20);
    assert!(read.contains("page 0"), "{read}");
    assert!(!read.contains("page 9"), "{read}");
    let again = text(Kind::Zip, &archive, usize::MAX).unwrap();
    assert!(again.contains("page 9"), "{again}");
    // One that alone would read past the budget stops where it runs out.
    let one = zip_files(&[(b"0.pdf", &documents[0], 0)]);
    super::limit_work(400_000);
    let read = text(Kind::Zip, &one, usize::MAX).unwrap();
    super::limit_work(256 << 20);
    assert!(!read.contains("page 0"), "{read}");
}

#[test]
fn archives_inside_archives_share_one_budget_and_shared_data_is_read_once() {
    // Ten documents of 600 KB of paragraphs each, in a ZIP archive, against a budget of
    // 2 MB: the first ones are read, and reading stops there.
    let documents: Vec<Vec<u8>> = (0..10)
        .map(|index| {
            zip(
                &[(
                    "word/document.xml",
                    &format!(
                        "<w:document><w:body><w:p><w:r><w:t>document {index}</w:t></w:r></w:p>{}</w:body></w:document>",
                        "<w:p/>".repeat(100_000)
                    ),
                )],
                &[],
            )
        })
        .collect();
    let names: Vec<String> = (0..10).map(|index| format!("{index}.docx")).collect();
    let entries: Vec<(&[u8], &[u8], u16)> = names
        .iter()
        .zip(&documents)
        .map(|(name, document)| (name.as_bytes(), document.as_slice(), 0))
        .collect();
    let archive = zip_files(&entries);
    super::limit_work(2 << 20);
    let read = text(Kind::Zip, &archive, usize::MAX).unwrap();
    super::limit_work(256 << 20);
    assert!(read.contains("## 0.docx\ndocument 0"), "{read}");
    assert!(!read.contains("document 9"), "{read}");
    // A new file starts with the whole budget again.
    let again = text(Kind::Zip, &archive, usize::MAX).unwrap();
    assert!(again.contains("document 9"), "{again}");
    // Many names for the same data are one file.
    let one = zip_files(&[(b"report.txt", b"the report", 0)]);
    let central = one.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    let end = one.windows(4).position(|w| w == b"PK\x05\x06").unwrap();
    let record = one[central..end].to_vec();
    let mut copies = one[..central].to_vec();
    let start = copies.len() as u32;
    for index in 0..3u8 {
        let mut copy = record.clone();
        let last = copy.len() - 1;
        copy[last] = b'0' + index;
        copies.extend(copy);
    }
    let size = copies.len() as u32 - start;
    copies.extend(b"PK\x05\x06\0\0\0\0\x03\0\x03\0");
    copies.extend(size.to_le_bytes());
    copies.extend(start.to_le_bytes());
    copies.extend([0, 0]);
    let read = text(Kind::Zip, &copies, usize::MAX).unwrap();
    assert_eq!(
        read,
        "# Files (1)\n- report.tx0 (10 B)\n\n## report.tx0\nthe report"
    );
}

/// A one-page PDF that says `content`.
pub(crate) fn pdf_saying(content: &str) -> String {
    let stream = format!("BT /F1 12 Tf 72 700 Td ({content}) Tj ET");
    format!(
        "%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
         2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
         3 0 obj << /Type /Page /Parent 2 0 R /Contents 4 0 R \
         /Resources << /Font << /F1 << /Subtype /Type1 /BaseFont /Helvetica >> >> >> >> endobj\n\
         4 0 obj << /Length {} >> stream\n{stream}\nendstream endobj\n\
         trailer << /Root 1 0 R >>\n%%EOF",
        stream.len()
    )
}

#[test]
fn long_files_and_names_in_archives_are_given_in_part_and_pdfs_are_known_by_their_start() {
    // A long log gives its start, not nothing.
    let log: String = (0..200_000).map(|line| format!("line {line}\n")).collect();
    let archive = zip_files(&[(b"server.log", log.as_bytes(), 0)]);
    let read = text(Kind::Zip, &archive, 4000).unwrap();
    assert!(read.contains("## server.log\nline 0\nline 1\n"), "{read}");
    assert!(read.len() < 4200, "{}", read.len());
    // Long names are cut, and the list leaves room for the text.
    let long = "长".repeat(1000);
    let names: Vec<String> = (0..400).map(|index| format!("{long}{index}.txt")).collect();
    let entries: Vec<(&[u8], &[u8], u16)> = names
        .iter()
        .map(|name| (name.as_bytes(), b"words".as_slice(), 0))
        .collect();
    let archive = zip_files(&entries);
    let read = text(Kind::Zip, &archive, 100_000).unwrap();
    assert!(read.len() < 110_000, "{}", read.len());
    assert!(read.contains(&format!("- {}… (5 B)\n", "长".repeat(300))));
    assert!(read.contains("more\n"), "{}", &read[..200]);
    assert!(!read.contains(&"长".repeat(301)));
    // A gzip file with no name that holds a PDF.
    let pdf = pdf_saying("Gzipped report");
    let read = text(Kind::Gzip, &gzipped(pdf.as_bytes(), None), usize::MAX).unwrap();
    assert!(
        read.contains("Gzipped report") && !read.contains("endobj"),
        "{read}"
    );
}

/// Changes a few bytes, cuts, repeats or drops a stretch, or writes a large number in,
/// the same way on every run.
fn damage(data: &mut Vec<u8>, seed: &mut u64) {
    let mut next = || {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    };
    for _ in 0..1 + next() % 3 {
        if data.is_empty() {
            data.push(b'<');
        }
        let at = (next() as usize) % data.len();
        match next() % 6 {
            0 => data[at] ^= 1 << (next() % 8),
            1 => data.truncate(at.max(1)),
            2 => {
                let end = (at + (next() % 64) as usize).min(data.len());
                let repeated = data[at..end].repeat(1 + (next() % 50) as usize);
                data.splice(at..at, repeated);
            }
            3 => {
                let end = (at + (next() % 32) as usize).min(data.len());
                data.drain(at..end);
            }
            4 => {
                let number = [0xffff_ffff_u32, 0x7fff_ffff, 0x8000_0000, 0][(next() % 4) as usize];
                for (offset, byte) in number.to_le_bytes().into_iter().enumerate() {
                    if let Some(place) = data.get_mut(at + offset) {
                        *place = byte;
                    }
                }
            }
            _ => data[at] = (next() & 0xff) as u8,
        }
    }
}

#[test]
fn damaged_files_of_every_kind_never_panic() {
    let word = [(
        "word/document.xml",
        format!(
            r#"<w:document {W}><w:body><w:p><w:pPr><w:pStyle w:val="Heading1"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>
            <w:r><w:t>Hello</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p>
            <w:tbl><w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:body></w:document>"#
        ),
    )];
    let excel = [
        (
            "xl/workbook.xml",
            r#"<workbook xmlns:r="r"><sheets><sheet name="S" sheetId="1" r:id="rId1"/></sheets></workbook>"#.to_owned(),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            r#"<Relationships><Relationship Id="rId1" Type="worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#.to_owned(),
        ),
        ("xl/sharedStrings.xml", "<sst><si><t>Region</t></si><si><r><t>Sa</t></r></si></sst>".to_owned()),
        (
            "xl/worksheets/sheet1.xml",
            r#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="XFD1" t="s"><v>1</v></c></row>
            <row r="1048576"><c r="B2" s="1"><v>45366.5</v></c><c r="C2" t="inlineStr"><is><t>x</t></is></c></row></sheetData></worksheet>"#.to_owned(),
        ),
    ];
    let slides = [(
        "ppt/slides/slide1.xml",
        r#"<p:sld xmlns:a="a" xmlns:p="p"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Intro</a:t></a:r><a:br/></a:p></p:txBody></p:sp>
        <p:graphicFrame><a:tbl><a:tr><a:tc><a:txBody><a:p><a:r><a:t>t</a:t></a:r></a:p></a:txBody></a:tc></a:tr></a:tbl></p:graphicFrame></p:spTree></p:cSld></p:sld>"#.to_owned(),
    )];
    let open = [
        (
            "mimetype",
            "application/vnd.oasis.opendocument.text".to_owned(),
        ),
        (
            "content.xml",
            format!(
                r#"<office:document-content {ODF}><office:body><office:text><text:h text:outline-level="2">Plan</text:h>
                <text:p>Two<text:s text:c="2"/>spaces<text:note><text:note-body><text:p>note</text:p></text:note-body></text:note></text:p>
                <text:list><text:list-item><text:p>First</text:p></text:list-item></text:list>
                <table:table><table:table-row table:number-rows-repeated="3"><table:table-cell table:number-columns-repeated="4"><text:p>a</text:p></table:table-cell></table:table-row></table:table>
                </office:text></office:body></office:document-content>"#
            ),
        ),
    ];
    let zipped = |entries: &[(&str, String)]| {
        let entries: Vec<(&str, &str)> = entries
            .iter()
            .map(|(name, text)| (*name, text.as_str()))
            .collect();
        let names: Vec<&str> = entries.iter().map(|(name, _)| *name).collect();
        zip(&entries, &names)
    };
    let mut seed = 0x9E37_79B9_7F4A_7C15;
    // The XML inside is damaged as well as the archive around it.
    for (name, entries) in [
        ("a.docx", &word[..]),
        ("a.xlsx", &excel[..]),
        ("a.pptx", &slides[..]),
        ("a.odt", &open[..]),
    ] {
        let kind = kind(name).unwrap();
        assert!(text(kind, &zipped(entries), 1 << 20).is_ok(), "{name}");
        for _ in 0..60 {
            let mut entries = entries.to_vec();
            let index = (seed as usize) % entries.len();
            let mut xml = entries[index].1.clone().into_bytes();
            damage(&mut xml, &mut seed);
            entries[index].1 = String::from_utf8_lossy(&xml).into_owned();
            let _ = text(kind, &zipped(&entries), 1 << 20);
        }
    }
    let rtf = br"{\rtf1\ansi\ansicpg936{\fonttbl\f0\fcharset134 SimSun;}\f0 \'d6\'d0 \u20013? {\*\ignored x}\par\cell\row}".to_vec();
    let email = b"From: a@example.com\r\nSubject: =?utf-8?B?5Lit5paH?=\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain; charset=gbk\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\nhi=20there\r\n--b\r\nContent-Type: text/html\r\n\r\n<p>x</p>\r\n--b--\r\n".to_vec();
    for (name, file) in [
        ("a.docx", zipped(&word)),
        ("a.xlsx", zipped(&excel)),
        ("a.pptx", zipped(&slides)),
        ("a.odt", zipped(&open)),
        ("a.rtf", rtf),
        ("a.eml", email),
        (
            "a.doc",
            include_bytes!("fixtures/textedit-table.doc").to_vec(),
        ),
        ("a.xls", excel_97(false)),
        ("a.ppt", powerpoint_97(0, false)),
        (
            "a.zip",
            zip(&[("inner/a.txt", "text"), ("b.docx", "PK")], &[]),
        ),
    ] {
        let kind = kind(name).unwrap();
        assert!(text(kind, &file, 1 << 20).is_ok(), "{name}");
        for _ in 0..80 {
            let mut broken = file.clone();
            damage(&mut broken, &mut seed);
            let _ = text(kind, &broken, 1 << 20);
        }
    }
}
