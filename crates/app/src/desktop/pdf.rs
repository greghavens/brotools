//! Writes what was painted into a PDF: lines, filled shapes, and texts in the fonts of the
//! window, which go into the file. Nothing in it is made of dots.
use super::*;
use egui::{Color32, FontData, FontDefinitions, FontFamily, Pos2, Shape, epaint::ColorMode};
use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
};

/// What is needed of a font file to write with it.
struct Font {
    data: Arc<FontData>,
    name: String,
    /// From a character to its glyph.
    glyphs: BTreeMap<u32, u16>,
    /// How wide each glyph is, in thousandths of the size. The last one goes for the rest.
    wide: Vec<f32>,
    /// Box, ascent and descent, in the same measure.
    bounds: [f32; 6],
    /// The glyphs that are in use, each once for every character that it stands for, and
    /// what they are called in the file.
    used: BTreeMap<(u16, char), u16>,
}
fn short(data: &[u8], at: usize) -> Option<u16> {
    let two = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes(two.try_into().ok()?))
}
fn long(data: &[u8], at: usize) -> Option<usize> {
    let four = data.get(at..at.checked_add(4)?)?;
    usize::try_from(u32::from_be_bytes(four.try_into().ok()?)).ok()
}
impl Font {
    fn read(name: &str, font: Arc<FontData>) -> Option<Self> {
        let data = &font.font[..];
        // The outlines have to be those that a PDF takes as they are.
        let tables = (0..usize::from(short(data, 4)?)).filter_map(|n| {
            let at = 12 + 16 * n;
            Some((data.get(at..at + 4)?, long(data, at + 8)?))
        });
        let tables = tables.collect::<HashMap<_, _>>();
        let table = |name: &[u8]| tables.get(name).copied();
        table(b"glyf")?;
        let (head, hhea, hmtx) = (table(b"head")?, table(b"hhea")?, table(b"hmtx")?);
        let each = 1_000. / f32::from(short(data, head + 18)?.max(1));
        let signed = |at: usize| Some(f32::from(short(data, at)? as i16) * each);
        let edge = |n: usize| signed(head + 36 + 2 * n);
        let bounds = [
            edge(0)?,
            edge(1)?,
            edge(2)?,
            edge(3)?,
            signed(hhea + 4)?,
            signed(hhea + 6)?,
        ];
        let count = usize::from(short(data, hhea + 34)?);
        let wide = (0..count).map(|n| Some(f32::from(short(data, hmtx + 4 * n)?) * each));
        let wide = wide.collect::<Option<Vec<_>>>()?;
        let cmap = table(b"cmap")?;
        let mut glyphs = BTreeMap::new();
        for n in 0..usize::from(short(data, cmap + 2)?) {
            let own = cmap + long(data, cmap + 8 + 8 * n)?;
            read_glyphs(data, own, &mut glyphs);
        }
        Some(Self {
            name: name.replace(|c: char| !c.is_ascii_alphanumeric(), "-"),
            data: font,
            glyphs,
            wide,
            bounds,
            used: BTreeMap::new(),
        })
    }
    fn wide(&self, glyph: u16) -> f32 {
        let own = self.wide.get(usize::from(glyph)).or(self.wide.last());
        own.copied().unwrap_or(0.)
    }
}
/// The two kinds of lists that go from characters to glyphs in most fonts.
fn read_glyphs(data: &[u8], own: usize, out: &mut BTreeMap<u32, u16>) -> Option<()> {
    match short(data, own)? {
        4 => {
            let size = usize::from(short(data, own + 6)?);
            for at in (own + 14..own + 14 + size).step_by(2) {
                let (to, from) = (short(data, at)?, short(data, at + 2 + size)?);
                let by = short(data, at + 2 + 2 * size)?;
                let place = at + 2 + 3 * size;
                let off = usize::from(short(data, place)?);
                for c in from..=to {
                    let glyph = if off == 0 {
                        c.wrapping_add(by)
                    } else {
                        let found = short(data, place + off + 2 * usize::from(c - from));
                        match found.unwrap_or(0) {
                            0 => 0,
                            own => own.wrapping_add(by),
                        }
                    };
                    if glyph != 0 && c != u16::MAX {
                        out.insert(c.into(), glyph);
                    }
                }
            }
        }
        12 => {
            for at in (0..long(data, own + 12)?).map(|n| own + 16 + 12 * n) {
                let [from, to, glyph] = [0, 4, 8].map(|n| long(data, at + n));
                let (from, to, glyph) = (from?, to?.min(0x10_ffff), glyph?);
                for c in from..=to {
                    let glyph = u16::try_from(glyph + c - from).ok()?;
                    out.insert(u32::try_from(c).ok()?, glyph);
                }
            }
        }
        _ => {}
    }
    Some(())
}

pub(super) struct Pdf {
    size: egui::Vec2,
    /// Dots of what was painted to a point.
    fine: f32,
    /// What these colors of the window become.
    inks: [(Color32, Color32); 2],
    fonts: Vec<(Font, f32)>,
    pages: Vec<String>,
}
impl Pdf {
    pub fn new(size: egui::Vec2, fine: f32, inks: [(Color32, Color32); 2]) -> Self {
        let all = FontDefinitions::default();
        // In the order in which the window looks for a character.
        let names = all.families.get(&FontFamily::Proportional);
        let fonts = names.into_iter().flatten().filter_map(|name| {
            let data = all.font_data.get(name)?;
            Some((Font::read(name, data.clone())?, data.tweak.scale))
        });
        Self {
            size,
            fine,
            inks,
            fonts: fonts.collect(),
            pages: vec![],
        }
    }
    fn at(&self, at: Pos2) -> (f32, f32) {
        (at.x / self.fine, self.size.y - at.y / self.fine)
    }
    /// Chooses a color, for lines or for areas. None if nothing would show.
    fn ink(&self, color: Color32, way: &str) -> Option<String> {
        let own = self.inks.iter().find(|i| i.0 == color);
        let color = own.map_or(color, |i| i.1);
        let [r, g, b, a] = color.to_array();
        let [r, g, b] = [r, g, b].map(|x| f32::from(x) / 255.);
        (a > 0).then(|| format!("{r:.3} {g:.3} {b:.3} {way} "))
    }
    pub fn page<'a>(&mut self, shapes: impl Iterator<Item = &'a Shape>) {
        // Lines meet in round corners.
        let mut out = String::from("1 j\n");
        shapes.for_each(|s| self.shape(s, &mut out));
        self.pages.push(out);
    }
    fn shape(&mut self, shape: &Shape, out: &mut String) {
        match shape {
            Shape::Vec(all) => all.iter().for_each(|s| self.shape(s, out)),
            Shape::LineSegment { points, stroke } => {
                self.path(points, false, None, Some((stroke.width, stroke.color)), out);
            }
            Shape::Path(path) => {
                let line = match path.stroke.color {
                    ColorMode::Solid(color) => Some((path.stroke.width, color)),
                    ColorMode::UV(_) => None,
                };
                self.path(&path.points, path.closed, Some(path.fill), line, out);
            }
            Shape::Rect(rect) => {
                let r = rect.rect;
                let all = [
                    r.left_top(),
                    r.right_top(),
                    r.right_bottom(),
                    r.left_bottom(),
                ];
                let line = Some((rect.stroke.width, rect.stroke.color));
                self.path(&all, true, Some(rect.fill), line, out);
            }
            Shape::Circle(own) => {
                let Some(ink) = self.ink(own.fill, "rg") else {
                    return;
                };
                let ((x, y), r) = (self.at(own.center), own.radius / self.fine);
                // Four bows that are a circle to the eye.
                let k = r * 0.5523;
                let _ = write!(out, "{ink}{:.3} {y:.3} m ", x + r);
                for [a, b, c, d, e, f] in [
                    [r, k, k, r, 0., r],
                    [-k, r, -r, k, -r, 0.],
                    [-r, -k, -k, -r, 0., -r],
                    [k, -r, r, -k, r, 0.],
                ] {
                    let [a, c, e] = [a, c, e].map(|own| x + own);
                    let [b, d, f] = [b, d, f].map(|own| y + own);
                    let _ = write!(out, "{a:.3} {b:.3} {c:.3} {d:.3} {e:.3} {f:.3} c ");
                }
                out.push_str("f\n");
            }
            Shape::Text(own) => self.text(own, out),
            _ => {}
        }
    }
    fn path(
        &self,
        points: &[Pos2],
        closed: bool,
        fill: Option<Color32>,
        line: Option<(f32, Color32)>,
        out: &mut String,
    ) {
        let fill = fill.and_then(|c| self.ink(c, "rg"));
        let line = line.filter(|l| l.0 > 0.);
        let line = line.and_then(|(wide, c)| Some((wide, self.ink(c, "RG")?)));
        if points.len() < 2 || fill.is_none() && line.is_none() {
            return;
        }
        out.push_str(fill.as_deref().unwrap_or_default());
        if let Some((wide, ink)) = &line {
            let _ = write!(out, "{ink}{:.3} w ", wide / self.fine);
        }
        for (n, point) in points.iter().enumerate() {
            let (x, y) = self.at(*point);
            let _ = write!(out, "{x:.3} {y:.3} {} ", if n == 0 { "m" } else { "l" });
        }
        if closed {
            out.push_str("h ");
        }
        out.push_str(match (fill.is_some(), line.is_some()) {
            (true, true) => "B\n",
            (true, false) => "f\n",
            _ => "S\n",
        });
    }
    fn text(&mut self, own: &egui::epaint::TextShape, out: &mut String) {
        let Some(format) = own.galley.job.sections.first().map(|s| &s.format) else {
            return;
        };
        let color = own.override_text_color.unwrap_or(format.color);
        let Some(ink) = self.ink(color, "rg") else {
            return;
        };
        let size = format.font_id.size / self.fine;
        for row in &own.galley.rows {
            let mut last = None;
            for glyph in &row.glyphs {
                let fonts = self.fonts.iter().map(|f| &f.0.glyphs);
                let found = |c: char| fonts.clone().position(|f| f.contains_key(&c.into()));
                // What no font has shows as it does in the window.
                let chosen = [glyph.chr, '◻', '?'].into_iter();
                let Some((n, c)) = chosen.filter_map(|c| Some((found(c)?, c))).next() else {
                    continue;
                };
                let (font, scale) = &mut self.fonts[n];
                let id = font.glyphs[&u32::from(c)];
                let next = u16::try_from(font.used.len() + 1).unwrap_or(0);
                let id = *font.used.entry((id, glyph.chr)).or_insert(next);
                // One font goes on by itself.
                if last != Some(n) {
                    let at = own.pos + row.pos.to_vec2() + glyph.pos.to_vec2();
                    let (x, y) = (at.x / self.fine, self.size.y - at.y / self.fine);
                    let size = size * *scale;
                    if last.is_some() {
                        out.push_str("> Tj ET\n");
                    }
                    let _ = write!(out, "{ink}BT /F{n} {size:.3} Tf {x:.3} {y:.3} Td <");
                    last = Some(n);
                }
                let _ = write!(out, "{id:04X}");
            }
            if last.is_some() {
                out.push_str("> Tj ET\n");
            }
        }
    }
    /// The whole file.
    pub fn finish(self, title: &str, author: &str) -> Vec<u8> {
        let utf16 = |text: &str| {
            let all = text.encode_utf16().map(|u| format!("{u:04X}"));
            all.collect::<String>()
        };
        let fonts = self.fonts.iter().enumerate();
        let fonts = fonts.filter(|f| !f.1.0.used.is_empty()).collect::<Vec<_>>();
        let first = 4 + 6 * fonts.len();
        let mut file = File {
            out: b"%PDF-1.5\n%\xe2\xe3\xcf\xd3\n".to_vec(),
            places: vec![],
        };
        file.add("<< /Type /Catalog /Pages 2 0 R >>", None);
        let kids = (0..self.pages.len()).map(|n| format!("{} 0 R", first + 2 * n));
        let [wide, high] = [self.size.x, self.size.y];
        let own =
            (fonts.iter().enumerate()).map(|(at, (n, _))| format!("/F{n} {} 0 R", 4 + 6 * at));
        let tree = format!(
            "<< /Type /Pages /Count {} /Kids [{}] /MediaBox [0 0 {wide:.3} {high:.3}] /Resources << /Font << {} >> >> >>",
            self.pages.len(),
            kids.collect::<Vec<_>>().join(" "),
            own.collect::<Vec<_>>().join(" "),
        );
        file.add(&tree, None);
        let about = format!(
            "<< /Title <FEFF{}> /Author <FEFF{}> /Producer (Bro Tools) >>",
            utf16(title),
            utf16(author)
        );
        file.add(&about, None);
        for (at, (_, (font, _))) in fonts.iter().enumerate() {
            let (at, name) = (4 + 6 * at, &font.name);
            let mut all = font
                .used
                .iter()
                .map(|((g, c), id)| (*id, *g, *c))
                .collect::<Vec<_>>();
            all.sort_unstable();
            file.add(&format!("<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /Identity-H /DescendantFonts [{} 0 R] /ToUnicode {} 0 R >>", at + 1, at + 4), None);
            let wide = all
                .iter()
                .map(|(id, g, _)| format!("{id} [{:.1}]", font.wide(*g)));
            let wide = wide.collect::<Vec<_>>().join(" ");
            file.add(&format!("<< /Type /Font /Subtype /CIDFontType2 /BaseFont /{name} /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {} 0 R /CIDToGIDMap {} 0 R /W [{wide}] >>", at + 2, at + 5), None);
            let [a, b, c, d, up, down] = font.bounds;
            file.add(&format!("<< /Type /FontDescriptor /FontName /{name} /Flags 4 /FontBBox [{a:.0} {b:.0} {c:.0} {d:.0}] /ItalicAngle 0 /Ascent {up:.0} /Descent {down:.0} /CapHeight {up:.0} /StemV 80 /FontFile2 {} 0 R >>", at + 3), None);
            let data = &font.data.font[..];
            file.add(&format!("/Length1 {}", data.len()), Some(data));
            let mut map = String::from(
                "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /Adobe-Identity-UCS def /CMapType 2 def\n1 begincodespacerange <0000> <FFFF> endcodespacerange\n",
            );
            for some in all.chunks(100) {
                let _ = writeln!(map, "{} beginbfchar", some.len());
                for (id, _, c) in some {
                    let _ = writeln!(map, "<{id:04X}> <{}>", utf16(&c.to_string()));
                }
                map.push_str("endbfchar\n");
            }
            map.push_str("endcmap CMapName currentdict /CMap defineresource pop end end\n");
            file.add("", Some(map.as_bytes()));
            // The glyph of each, from 0 on.
            let mut glyphs = vec![0; 2 * (all.len() + 1)];
            for (id, glyph, _) in &all {
                let at = 2 * usize::from(*id);
                glyphs[at..at + 2].copy_from_slice(&glyph.to_be_bytes());
            }
            file.add("", Some(&glyphs));
        }
        for (n, page) in self.pages.iter().enumerate() {
            let own = first + 2 * n + 1;
            file.add(
                &format!("<< /Type /Page /Parent 2 0 R /Contents {own} 0 R >>"),
                None,
            );
            file.add("", Some(page.as_bytes()));
        }
        file.close()
    }
}
/// Its objects are counted from 1 in the order in which they are added.
struct File {
    out: Vec<u8>,
    places: Vec<usize>,
}
impl File {
    /// An object, or the entries of one that is followed by these bytes.
    fn add(&mut self, what: &str, stream: Option<&[u8]>) {
        self.places.push(self.out.len());
        let n = self.places.len();
        let head = match stream {
            Some(data) => format!("{n} 0 obj\n<< {what} /Length {} >>\nstream\n", data.len()),
            None => format!("{n} 0 obj\n{what}"),
        };
        self.out.extend(head.as_bytes());
        if let Some(data) = stream {
            self.out.extend(data);
            self.out.extend(b"\nendstream");
        }
        self.out.extend(b"\nendobj\n");
    }
    fn close(mut self) -> Vec<u8> {
        let (at, count) = (self.out.len(), self.places.len() + 1);
        let mut end = format!("xref\n0 {count}\n0000000000 65535 f \n");
        for place in &self.places {
            let _ = writeln!(end, "{place:010} 00000 n ");
        }
        let _ = write!(
            end,
            "trailer\n<< /Size {count} /Root 1 0 R /Info 3 0 R >>\nstartxref\n{at}\n%%EOF\n"
        );
        self.out.extend(end.as_bytes());
        self.out
    }
}
