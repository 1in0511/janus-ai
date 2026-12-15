//! Running a page's content for the text it shows, in the order it is drawn.

use super::{
    document::{Document, Page},
    fonts::Font,
    objects::{Dict, Object, Parser},
};
use std::{collections::HashMap, rc::Rc};

type Matrix = [f64; 6];

const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
/// Objects read from content streams for the whole document, forms included, so a
/// crafted file cannot run for ever; real documents use a small part of it.
const MAX_OBJECTS: usize = 50_000_000;
const MAX_FORM_DEPTH: usize = 8;
/// Forms drawn in the whole document: enough for a logo on every page, not for a form
/// that draws itself again and again.
const MAX_FORM_CALLS: usize = 100_000;
/// Bytes of content streams read for the whole document, forms counted each time they
/// are drawn: objects alone leave out the white space and comments between them, so a
/// small file drawing a large empty form many times would read for minutes.
const MAX_CONTENT_BYTES: usize = if cfg!(test) { 8 << 20 } else { 512 << 20 };

fn multiply(a: &Matrix, b: &Matrix) -> Matrix {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

#[derive(Clone)]
struct Graphics {
    ctm: Matrix,
    font: Option<Rc<Font>>,
    size: f64,
    char_space: f64,
    word_space: f64,
    scale: f64,
    leading: f64,
}

/// Where the last glyph ended on the page, how tall it was and which way it ran.
struct Pen {
    x: f64,
    y: f64,
    height: f64,
    direction: (f64, f64),
}

struct Run {
    out: String,
    state: Graphics,
    saved: Vec<Graphics>,
    tm: Matrix,
    tlm: Matrix,
    last: Option<Pen>,
    unmapped: usize,
    /// How much text the page may give; reading stops past it.
    limit: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum FontKey {
    Object(u32),
    Inline(usize),
}

pub(super) struct Reader<'d> {
    document: &'d Document,
    fonts: HashMap<FontKey, Rc<Font>>,
    /// Codes the fonts' maps may still name in this document.
    map_entries: usize,
    /// Forms decoded once however often pages draw them.
    forms: HashMap<u32, Rc<Vec<u8>>>,
    /// Objects still to be read in this document.
    work: usize,
    /// Forms still to be drawn in this document.
    calls: usize,
    /// Bytes of content still to be read in this document, of `allowed`.
    bytes: usize,
    allowed: usize,
    /// Codes shown with no text to give, as with a font that has no ToUnicode map.
    pub unmapped: usize,
    /// Whether a limit above stopped the reading, so what follows is not read.
    pub stopped: bool,
}

impl<'d> Reader<'d> {
    pub(super) fn new(document: &'d Document) -> Self {
        Self {
            document,
            fonts: HashMap::new(),
            map_entries: super::fonts::MAX_DOCUMENT_MAP_ENTRIES,
            forms: HashMap::new(),
            work: MAX_OBJECTS,
            calls: MAX_FORM_CALLS,
            bytes: MAX_CONTENT_BYTES,
            allowed: MAX_CONTENT_BYTES,
            unmapped: 0,
            stopped: false,
        }
    }

    /// Reads at most `bytes` of content, as for a PDF inside another file.
    pub(super) fn within(mut self, bytes: usize) -> Self {
        self.bytes = self.bytes.min(bytes);
        self.allowed = self.bytes;
        self
    }

    /// Bytes of content read so far.
    pub(super) fn read(&self) -> usize {
        self.allowed - self.bytes
    }

    /// The text of `page`, about `limit` bytes at most.
    pub(super) fn page(&mut self, page: &Page<'_>, limit: usize) -> String {
        let mut run = Run {
            out: String::new(),
            state: Graphics {
                ctm: IDENTITY,
                font: None,
                size: 0.0,
                char_space: 0.0,
                word_space: 0.0,
                scale: 1.0,
                leading: 0.0,
            },
            saved: Vec::new(),
            tm: IDENTITY,
            tlm: IDENTITY,
            last: None,
            unmapped: 0,
            limit,
        };
        let data = self.document.content(page.contents);
        let empty = Dict::default();
        self.run(&mut run, &data, page.resources.unwrap_or(&empty), 0);
        self.unmapped += run.unmapped;
        tidy(&run.out)
    }

    fn run(&mut self, run: &mut Run, data: &[u8], resources: &Dict, depth: usize) {
        self.stopped |= data.len() > self.bytes;
        let data = &data[..data.len().min(self.bytes)];
        self.bytes -= data.len();
        let mut parser = Parser::new(data, 0);
        let mut operands: Vec<Object> = Vec::new();
        while let Some(object) = parser.object() {
            if self.work == 0 {
                self.stopped = true;
                return;
            }
            if run.out.len() > run.limit {
                return;
            }
            self.work -= 1;
            let Object::Operator(operator) = object else {
                if operands.len() >= 64 {
                    operands.clear();
                }
                operands.push(object);
                continue;
            };
            let number = |index: usize| operands.get(index).and_then(Object::number).unwrap_or(0.0);
            let matrix = || std::array::from_fn::<f64, 6, _>(number);
            match operator.as_slice() {
                b"BT" => {
                    run.tm = IDENTITY;
                    run.tlm = IDENTITY;
                }
                b"Tf" => {
                    run.state.size = number(1);
                    run.state.font = operands
                        .first()
                        .and_then(Object::name)
                        .and_then(|name| self.font(resources, name));
                }
                b"Tc" => run.state.char_space = number(0),
                b"Tw" => run.state.word_space = number(0),
                b"Tz" => run.state.scale = number(0) / 100.0,
                b"TL" => run.state.leading = number(0),
                b"Td" => run.next_line(number(0), number(1)),
                b"TD" => {
                    run.state.leading = -number(1);
                    run.next_line(number(0), number(1));
                }
                b"Tm" => {
                    run.tm = matrix();
                    run.tlm = run.tm;
                }
                b"T*" => run.next_line(0.0, -run.state.leading),
                b"Tj" => run.show_operand(operands.first()),
                b"'" => {
                    run.next_line(0.0, -run.state.leading);
                    run.show_operand(operands.first());
                }
                b"\"" => {
                    run.state.word_space = number(0);
                    run.state.char_space = number(1);
                    run.next_line(0.0, -run.state.leading);
                    run.show_operand(operands.get(2));
                }
                b"TJ" => {
                    for item in operands.first().and_then(Object::array).unwrap_or_default() {
                        match item {
                            Object::String(bytes) => run.show(bytes),
                            Object::Number(adjust) => {
                                run.shift(-adjust / 1000.0 * run.state.size * run.state.scale);
                            }
                            _ => {}
                        }
                    }
                }
                b"cm" => run.state.ctm = multiply(&matrix(), &run.state.ctm),
                b"q" if run.saved.len() < 64 => run.saved.push(run.state.clone()),
                b"Q" => {
                    if let Some(state) = run.saved.pop() {
                        run.state = state;
                    }
                }
                b"Do" if depth < MAX_FORM_DEPTH => {
                    if let Some(name) = operands.first().and_then(Object::name) {
                        self.form(run, resources, name, depth);
                    }
                }
                b"ID" => parser.skip_inline_image(),
                _ => {}
            }
            operands.clear();
        }
    }

    fn form(&mut self, run: &mut Run, resources: &Dict, name: &[u8], depth: usize) {
        let document = self.document;
        let Some(xobjects) = document.get(resources, b"XObject").dict() else {
            return;
        };
        let Some(entry) = xobjects.get(name) else {
            return;
        };
        let Object::Stream(dict, raw) = document.resolve(entry) else {
            return;
        };
        if document.get(dict, b"Subtype").name() != Some(b"Form") {
            return;
        }
        // Pictures drawn are not counted: only forms hold text to read again. Past the
        // limit forms are left out and the pages go on: drawn over and over, as the
        // markers of a chart are, they seldom hold text.
        if self.calls == 0 {
            return;
        }
        self.calls -= 1;
        let data = match entry {
            Object::Ref(number) => match self.forms.get(number) {
                Some(data) => data.clone(),
                None => {
                    let data = Rc::new(document.decode(dict, raw).unwrap_or_default());
                    self.forms.insert(*number, data.clone());
                    data
                }
            },
            _ => Rc::new(document.decode(dict, raw).unwrap_or_default()),
        };
        let matrix = document
            .get(dict, b"Matrix")
            .array()
            .filter(|items| items.len() == 6)
            .map_or(IDENTITY, |items| {
                std::array::from_fn(|index| document.resolve(&items[index]).number().unwrap_or(0.0))
            });
        let inner = document.get(dict, b"Resources").dict().unwrap_or(resources);
        let (state, tm, tlm) = (run.state.clone(), run.tm, run.tlm);
        run.state.ctm = multiply(&matrix, &run.state.ctm);
        self.run(run, &data, inner, depth + 1);
        (run.state, run.tm, run.tlm) = (state, tm, tlm);
    }

    fn font(&mut self, resources: &Dict, name: &[u8]) -> Option<Rc<Font>> {
        let document = self.document;
        let fonts = document.get(resources, b"Font").dict()?;
        let entry = fonts.get(name)?;
        let dict = document.resolve(entry).dict()?;
        // Each font is read once, by its object or, written out in a page's resources,
        // by where its dictionary is.
        let key = match entry {
            Object::Ref(number) => FontKey::Object(*number),
            _ => FontKey::Inline(std::ptr::from_ref(dict) as usize),
        };
        Some(
            self.fonts
                .entry(key)
                .or_insert_with(|| Rc::new(Font::load(document, dict, &mut self.map_entries)))
                .clone(),
        )
    }
}

impl Run {
    fn next_line(&mut self, x: f64, y: f64) {
        self.tlm = multiply(&[1.0, 0.0, 0.0, 1.0, x, y], &self.tlm);
        self.tm = self.tlm;
    }

    fn shift(&mut self, distance: f64) {
        self.tm[4] += distance * self.tm[0];
        self.tm[5] += distance * self.tm[1];
    }

    fn show_operand(&mut self, operand: Option<&Object>) {
        if let Some(Object::String(bytes)) = operand {
            self.show(bytes);
        }
    }

    fn show(&mut self, bytes: &[u8]) {
        let Some(font) = self.state.font.clone() else {
            return;
        };
        let size = self.state.size;
        for (code, length) in font.codes(bytes) {
            if self.out.len() > self.limit {
                return;
            }
            let place = multiply(&self.tm, &self.state.ctm);
            let height = place[2].hypot(place[3]) * size.abs();
            let run = place[0].hypot(place[1]);
            let direction = if run > 0.0 {
                (place[0] / run, place[1] / run)
            } else {
                (1.0, 0.0)
            };
            self.separate(place[4], place[5], height);
            if !font.push_text(code, &mut self.out) {
                self.unmapped += 1;
            }
            let mut advance = font.width(code) * size + self.state.char_space;
            if length == 1 && code == 32 {
                advance += self.state.word_space;
            }
            self.shift(advance * self.state.scale);
            let end = multiply(&self.tm, &self.state.ctm);
            self.last = Some(Pen {
                x: end[4],
                y: end[5],
                height,
                direction,
            });
        }
    }

    /// Starts a new line when this glyph sits off the last one's line, and puts a
    /// space between it and a glyph that ended well before it.
    fn separate(&mut self, x: f64, y: f64, height: f64) {
        let Some(last) = &self.last else {
            return;
        };
        let size = height.max(last.height);
        if size <= 0.0 || !size.is_finite() {
            return;
        }
        let (dx, dy) = (x - last.x, y - last.y);
        let (ux, uy) = last.direction;
        let along = dx * ux + dy * uy;
        let across = (dx * uy - dy * ux).abs();
        if across > size * 0.5 || along < -size * 4.0 {
            let kept = self.out.trim_end_matches(' ').len();
            self.out.truncate(kept);
            if !self.out.is_empty() && !self.out.ends_with('\n') {
                self.out.push('\n');
            }
        } else if along > size * 0.15 && !self.out.is_empty() && !self.out.ends_with([' ', '\n']) {
            self.out.push(' ');
        }
    }
}

/// Lines without trailing spaces or control characters, and no more than one blank
/// line in a row.
fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut blank = 0;
    for line in text.lines() {
        let mut letters = String::with_capacity(line.len());
        for c in line.chars() {
            // Ligatures as their letters, so that "overflow" is found as typed.
            match c {
                '\u{fb00}' => letters.push_str("ff"),
                '\u{fb01}' => letters.push_str("fi"),
                '\u{fb02}' => letters.push_str("fl"),
                '\u{fb03}' => letters.push_str("ffi"),
                '\u{fb04}' => letters.push_str("ffl"),
                '\u{fb05}' | '\u{fb06}' => letters.push_str("st"),
                '\t' => letters.push(' '),
                c if c.is_control() => {}
                c => letters.push(unify(c)),
            }
        }
        let line = letters;
        let line = line.trim_end();
        if line.is_empty() {
            blank += 1;
            if blank > 1 || out.is_empty() {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.trim_end().to_owned()
}

/// The Kangxi radicals from U+2F00, as the ideographs they look like.
const KANGXI: &str = "一丨丶丿乙亅二亠人儿入八冂冖冫几凵刀力勹匕匚匸十卜卩厂厶又口囗土士夂夊夕大女子宀寸小尢尸屮山巛工己巾干幺广廴廾弋弓彐彡彳心戈戶手支攴文斗斤方无日曰月木欠止歹殳毋比毛氏气水火爪父爻爿片牙牛犬玄玉瓜瓦甘生用田疋疒癶白皮皿目矛矢石示禸禾穴立竹米糸缶网羊羽老而耒耳聿肉臣自至臼舌舛舟艮色艸虍虫血行衣襾見角言谷豆豕豸貝赤走足身車辛辰辵邑酉釆里金長門阜隶隹雨靑非面革韋韭音頁風飛食首香馬骨高髟鬥鬯鬲鬼魚鳥鹵鹿麥麻黃黍黑黹黽鼎鼓鼠鼻齊齒龍龜龠";

/// Radicals from the supplement that are characters of their own, mostly simplified.
const SUPPLEMENT: [(char, char); 37] = [
    ('\u{2e9f}', '母'),
    ('\u{2ea6}', '丬'),
    ('\u{2eb0}', '纟'),
    ('\u{2ec4}', '西'),
    ('\u{2ec5}', '见'),
    ('\u{2ec6}', '角'),
    ('\u{2ec8}', '讠'),
    ('\u{2ec9}', '贝'),
    ('\u{2ecb}', '车'),
    ('\u{2ecc}', '辶'),
    ('\u{2ed0}', '钅'),
    ('\u{2ed1}', '長'),
    ('\u{2ed3}', '长'),
    ('\u{2ed4}', '门'),
    ('\u{2ed8}', '青'),
    ('\u{2ed9}', '韦'),
    ('\u{2eda}', '页'),
    ('\u{2edb}', '风'),
    ('\u{2edc}', '飞'),
    ('\u{2edd}', '食'),
    ('\u{2ee0}', '饣'),
    ('\u{2ee2}', '马'),
    ('\u{2ee3}', '骨'),
    ('\u{2ee4}', '鬼'),
    ('\u{2ee5}', '鱼'),
    ('\u{2ee6}', '鸟'),
    ('\u{2ee7}', '卤'),
    ('\u{2ee8}', '麦'),
    ('\u{2ee9}', '黄'),
    ('\u{2eea}', '黾'),
    ('\u{2eeb}', '斉'),
    ('\u{2eec}', '齐'),
    ('\u{2eed}', '歯'),
    ('\u{2eee}', '齿'),
    ('\u{2eef}', '竜'),
    ('\u{2ef0}', '龙'),
    ('\u{2ef3}', '龟'),
];

/// Fonts on macOS and elsewhere often map common characters such as 一, 方 and 页 to
/// the radicals that look the same; the text has the characters.
pub(super) fn unify(c: char) -> char {
    match c {
        '\u{2f00}'..='\u{2fd5}' => KANGXI.chars().nth(c as usize - 0x2f00).unwrap_or(c),
        '\u{2e80}'..='\u{2ef3}' => SUPPLEMENT
            .iter()
            .find(|(radical, _)| *radical == c)
            .map_or(c, |(_, character)| *character),
        _ => c,
    }
}
