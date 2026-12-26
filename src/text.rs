//! Turns text into pixels with the computer's own fonts, so that marks look
//! the same in the editor and in the saved file, in any script the computer
//! has a font for.

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use ab_glyph::{Font, FontRef, FontVec, GlyphId, OutlineCurve, PxScale, ScaleFont, point};
use image::{Rgba, RgbaImage};
use serde::{Deserialize, Serialize};

const PREFERRED: &[&str] = &[
    "Segoe UI",
    "Helvetica Neue",
    "Arial",
    "Noto Sans",
    "DejaVu Sans",
    "Liberation Sans",
];
/// Tried in order when the main font lacks a character.
const FALLBACK: &[&str] = &[
    "Leelawadee UI",
    "Tahoma",
    "Yu Gothic UI",
    "Microsoft YaHei UI",
    "Malgun Gothic",
    "Segoe UI Symbol",
    "Thonburi",
    "Hiragino Sans",
    "PingFang SC",
    "Apple SD Gothic Neo",
    "Noto Sans Thai",
    "Noto Sans CJK SC",
];

/// How far slanted letters lean, as a share of their height.
const LEAN: f32 = 0.2;
/// How much wider thickened strokes are, as a share of the text size.
const THICKEN: f32 = 0.035;

/// The look of a text, apart from its size and color.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Lettering {
    /// `None` is the computer's standard font.
    pub family: Option<String>,
    pub bold: bool,
    pub italic: bool,
}

struct Face {
    font: FontVec,
    /// The same font for the library that places the letters.
    shaper: harfrust::Font,
    bold: bool,
    italic: bool,
}

impl Face {
    fn new(data: Vec<u8>, index: u32, bold: bool, italic: bool) -> Option<Self> {
        let shared: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(data.clone());
        Some(Self {
            font: FontVec::try_from_vec_and_index(data, index).ok()?,
            shaper: harfrust::Font::new(harfrust::font::Blob::from(shared), index)?,
            bold,
            italic,
        })
    }

    fn covers(&self, c: char) -> bool {
        self.font.glyph_id(c).0 != 0
    }
}

pub struct Typeface {
    system: fontdb::Database,
    /// The standard font, if one of the preferred ones is there.
    standard: Option<&'static str>,
    /// The first one comes with the app.
    loaded: RefCell<Vec<Face>>,
    loaded_ids: RefCell<HashMap<fontdb::ID, usize>>,
    face_of: RefCell<HashMap<Lettering, HashMap<char, usize>>>,
    families: OnceCell<Vec<String>>,
}

struct Placed {
    face: usize,
    glyph: GlyphId,
    x: f32,
    y: f32,
}

impl Typeface {
    pub fn load() -> Self {
        let mut system = fontdb::Database::new();
        system.load_system_fonts();
        let bundled = Face::new(epaint_default_fonts::UBUNTU_LIGHT.to_vec(), 0, false, false)
            .expect("the bundled font is valid");
        let mut typeface = Self {
            system,
            standard: None,
            loaded: RefCell::new(vec![bundled]),
            loaded_ids: RefCell::default(),
            face_of: RefCell::default(),
            families: OnceCell::new(),
        };
        let plain = Lettering::default();
        typeface.standard = PREFERRED
            .iter()
            .copied()
            .find(|family| typeface.family(family, &plain).is_some());
        typeface
    }

    /// Names of the installed fonts that have ordinary letters.
    pub fn families(&self) -> &[String] {
        self.families.get_or_init(|| {
            let mut seen = BTreeSet::new();
            let mut names = Vec::new();
            for face in self.system.faces() {
                let Some((name, _)) = face.families.first() else {
                    continue;
                };
                // Names that start with a dot are not meant to be chosen.
                if !name.starts_with(['.', '@']) && seen.insert(name) && self.has(face.id, 'a') {
                    names.push(name.clone());
                }
            }
            names.sort_by_key(|name| name.to_lowercase());
            names
        })
    }

    /// Size of the image [`Self::draw`] would return.
    pub fn measure(&self, text: &str, size: f32, lettering: &Lettering) -> (u32, u32) {
        let (_, width, height) = self.layout(text, size, lettering);
        (width.ceil().max(1.0) as u32, height.ceil().max(1.0) as u32)
    }

    /// Draws text on a transparent background. `size` is in pixels.
    pub fn draw(&self, text: &str, size: f32, color: [u8; 4], lettering: &Lettering) -> RgbaImage {
        let (glyphs, width, height) = self.layout(text, size, lettering);
        let mut image = RgbaImage::from_pixel(
            width.ceil().max(1.0) as u32,
            height.ceil().max(1.0) as u32,
            Rgba([color[0], color[1], color[2], 0]),
        );
        let loaded = self.loaded.borrow();
        for placed in glyphs {
            let face = &loaded[placed.face];
            let Some(mut outline) = face.font.outline(placed.glyph) else {
                continue;
            };
            if lettering.italic && !face.italic {
                slant(&mut outline);
            }
            let scale = em_scale(&face.font, size);
            let factor = face.font.as_scaled(scale).scale_factor();
            // Drawn again slightly to the right, to thicken it.
            let more = if lettering.bold && !face.bold {
                size * THICKEN
            } else {
                0.0
            };
            let steps = more.ceil() as u32;
            for step in 0..=steps {
                let x = placed.x + more * step as f32 / steps.max(1) as f32;
                let glyph = placed
                    .glyph
                    .with_scale_and_position(scale, point(x, placed.y));
                let outlined = ab_glyph::OutlinedGlyph::new(glyph, outline.clone(), factor);
                let bounds = outlined.px_bounds();
                outlined.draw(|x, y, coverage| {
                    let px = bounds.min.x as i32 + x as i32;
                    let py = bounds.min.y as i32 + y as i32;
                    if px >= 0 && py >= 0 && px < image.width() as i32 && py < image.height() as i32
                    {
                        let pixel = image.get_pixel_mut(px as u32, py as u32);
                        let alpha = coverage.min(1.0) * f32::from(color[3]);
                        pixel[3] = pixel[3].max(alpha as u8);
                    }
                });
            }
        }
        image
    }

    fn layout(&self, text: &str, size: f32, lettering: &Lettering) -> (Vec<Placed>, f32, f32) {
        // Room at the sides for letters that lean out of their box.
        let margin = size * 0.12;
        let line_height = size * 1.4;
        let mut glyphs = Vec::new();
        let mut width = 0f32;
        let mut lines = 0;
        for line in text.split('\n') {
            let mut x = margin;
            let baseline = lines as f32 * line_height + size * 1.05;
            for (face, run) in self.runs(line, lettering) {
                let loaded = self.loaded.borrow();
                let Face {
                    font, shaper, bold, ..
                } = &loaded[face];
                let unit = size / font.units_per_em().unwrap_or(1000.0);
                let mut buffer = harfrust::Buffer::new();
                buffer.push_str(&run);
                buffer.guess_segment_properties();
                let shaper = harfrust::ShaperFont::new(shaper);
                // Places marks above and below their letters, as Thai needs.
                if harfrust::shape(&shaper, &mut buffer, harfrust::ShapeOptions::new()).is_err() {
                    continue;
                }
                for (info, at) in buffer.glyph_infos().iter().zip(buffer.glyph_positions()) {
                    glyphs.push(Placed {
                        face,
                        glyph: GlyphId(info.glyph_id as u16),
                        x: x + at.x_offset as f32 * unit,
                        y: baseline - at.y_offset as f32 * unit,
                    });
                    x += at.x_advance as f32 * unit;
                    if lettering.bold && !bold && at.x_advance > 0 {
                        x += size * THICKEN;
                    }
                }
            }
            let lean = if lettering.italic {
                size * LEAN / 2.0
            } else {
                0.0
            };
            width = width.max(x + margin + lean);
            lines += 1;
        }
        (glyphs, width, lines as f32 * line_height)
    }

    /// Cuts a line where another font or another direction is needed.
    fn runs(&self, line: &str, lettering: &Lettering) -> Vec<(usize, String)> {
        let mut runs: Vec<(usize, String)> = Vec::new();
        let mut leftward = false;
        for c in line.chars().filter(|c| !c.is_control()) {
            let face = self.face_for(c, lettering);
            let turns = c.is_alphabetic() && from_right(c) != leftward;
            if turns {
                leftward = !leftward;
            }
            match runs.last_mut() {
                Some((last, run)) if *last == face && !turns => run.push(c),
                _ => runs.push((face, c.into())),
            }
        }
        runs
    }

    fn face_for(&self, c: char, lettering: &Lettering) -> usize {
        let known = self
            .face_of
            .borrow()
            .get(lettering)
            .and_then(|of| of.get(&c).copied());
        known.unwrap_or_else(|| {
            let face = self.find_face(c, lettering);
            let mut face_of = self.face_of.borrow_mut();
            face_of
                .entry(lettering.clone())
                .or_default()
                .insert(c, face);
            face
        })
    }

    fn find_face(&self, c: char, lettering: &Lettering) -> usize {
        let chosen = lettering.family.as_deref();
        let mut first = None;
        for family in chosen
            .into_iter()
            .chain(self.standard)
            .chain(FALLBACK.iter().copied())
        {
            let Some(face) = self.family(family, lettering) else {
                continue;
            };
            if self.loaded.borrow()[face].covers(c) {
                return face;
            }
            first = first.or(Some(face));
        }
        if self.loaded.borrow()[0].covers(c) {
            return 0;
        }
        // Last resort: any installed font that has the character.
        let any = self
            .system
            .faces()
            .map(|face| face.id)
            .find(|&id| self.has(id, c));
        any.and_then(|id| self.load_id(id)).or(first).unwrap_or(0)
    }

    /// Whether a font has a character, without loading it for good.
    fn has(&self, id: fontdb::ID, c: char) -> bool {
        self.system
            .with_face_data(id, |data, index| {
                FontRef::try_from_slice_and_index(data, index)
                    .is_ok_and(|font| font.glyph_id(c).0 != 0)
            })
            .unwrap_or(false)
    }

    /// The font of this name that comes closest to the wanted look.
    fn family(&self, name: &str, lettering: &Lettering) -> Option<usize> {
        let id = self.system.query(&fontdb::Query {
            families: &[fontdb::Family::Name(name)],
            weight: if lettering.bold {
                fontdb::Weight::BOLD
            } else {
                fontdb::Weight::NORMAL
            },
            style: if lettering.italic {
                fontdb::Style::Italic
            } else {
                fontdb::Style::Normal
            },
            ..fontdb::Query::default()
        })?;
        self.load_id(id)
    }

    fn load_id(&self, id: fontdb::ID) -> Option<usize> {
        if let Some(&face) = self.loaded_ids.borrow().get(&id) {
            return Some(face);
        }
        let about = self.system.face(id)?;
        let bold = about.weight >= fontdb::Weight::SEMIBOLD;
        let italic = about.style != fontdb::Style::Normal;
        let face = self.system.with_face_data(id, |data, index| {
            Face::new(data.to_vec(), index, bold, italic)
        })??;
        let mut loaded = self.loaded.borrow_mut();
        loaded.push(face);
        self.loaded_ids.borrow_mut().insert(id, loaded.len() - 1);
        Some(loaded.len() - 1)
    }
}

/// Whether the character belongs to a script that is written from the right.
fn from_right(c: char) -> bool {
    matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}')
}

/// Leans the letter to the right, for fonts without an italic version.
fn slant(outline: &mut ab_glyph::Outline) {
    let lean = |p: &mut ab_glyph::Point| p.x += p.y * LEAN;
    for curve in &mut outline.curves {
        match curve {
            OutlineCurve::Line(a, b) => [a, b].into_iter().for_each(lean),
            OutlineCurve::Quad(a, b, c) => [a, b, c].into_iter().for_each(lean),
            OutlineCurve::Cubic(a, b, c, d) => [a, b, c, d].into_iter().for_each(lean),
        }
    }
    let bounds = &mut outline.bounds;
    let (low, high) = (
        bounds.min.y.min(bounds.max.y),
        bounds.min.y.max(bounds.max.y),
    );
    bounds.min.x += low * LEAN;
    bounds.max.x += high * LEAN;
}

/// ab_glyph measures fonts by line height; people expect the em size.
fn em_scale(font: &impl Font, size: f32) -> PxScale {
    let units = font.units_per_em().unwrap_or(1000.0);
    PxScale::from(size * font.height_unscaled() / units)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLACK: [u8; 4] = [0, 0, 0, 255];

    fn plain() -> Lettering {
        Lettering::default()
    }

    fn ink(image: &RgbaImage) -> usize {
        image.pixels().filter(|p| p[3] > 128).count()
    }

    #[test]
    fn draws_visible_text_in_the_given_color() {
        let image = Typeface::load().draw("Hello", 40.0, [200, 10, 20, 255], &plain());
        let solid = image.pixels().filter(|p| p[3] > 200).count();
        assert!(solid > 200, "only {solid} solid pixels");
        assert!(image.pixels().all(|p| p.0[..3] == [200, 10, 20]));
    }

    #[test]
    fn longer_text_and_more_lines_need_more_room() {
        let typeface = Typeface::load();
        let measure = |text| typeface.measure(text, 30.0, &plain());
        let one = measure("Hi");
        assert!(measure("Hi there").0 > one.0);
        assert!(measure("Hi\nthere").1 > one.1);
        assert_eq!(measure("").1, one.1);
    }

    #[test]
    fn bold_is_thicker_and_italic_is_different_in_every_font() {
        let typeface = Typeface::load();
        // The font that comes with the app has neither version of its own.
        let fonts = [
            None,
            Some("Tahoma".to_string()),
            Some("Not installed".into()),
        ];
        for family in fonts {
            let of = |bold, italic| {
                let family = family.clone();
                typeface.draw(
                    "Ilk",
                    60.0,
                    BLACK,
                    &Lettering {
                        family,
                        bold,
                        italic,
                    },
                )
            };
            let normal = of(false, false);
            assert!(ink(&of(true, false)) * 10 > ink(&normal) * 11, "{family:?}");
            assert!(of(false, true) != normal, "{family:?}");
            assert!(ink(&of(true, true)) > ink(&of(false, true)), "{family:?}");
        }
    }

    #[test]
    fn lists_fonts_once_each() {
        let typeface = Typeface::load();
        let names = typeface.families();
        let different: std::collections::HashSet<_> = names.iter().collect();
        assert_eq!(different.len(), names.len());
        assert!(names.iter().all(|name| !name.is_empty()));
    }

    #[test]
    #[cfg(windows)]
    fn finds_a_font_for_other_scripts() {
        let typeface = Typeface::load();
        for c in ['ก', '中', '한'] {
            let face = typeface.face_for(c, &plain());
            assert!(typeface.loaded.borrow()[face].covers(c), "no font for {c}");
        }
    }

    #[test]
    #[cfg(windows)]
    fn fonts_look_different_and_symbols_are_not_offered() {
        let typeface = Typeface::load();
        let names = typeface.families();
        assert!(names.iter().any(|name| name == "Arial"));
        assert!(names.iter().all(|name| name != "Wingdings"));
        let of = |name: &str| {
            let family = Some(name.to_string());
            typeface.draw("Rag", 40.0, BLACK, &Lettering { family, ..plain() })
        };
        assert!(of("Times New Roman") != of("Courier New"));
    }

    #[test]
    #[cfg(windows)]
    fn thai_tone_marks_stand_above_the_vowel() {
        let typeface = Typeface::load();
        for bold in [false, true] {
            let lettering = Lettering { bold, ..plain() };
            let top = |text| {
                let image = typeface.draw(text, 80.0, BLACK, &lettering);
                image
                    .enumerate_pixels()
                    .filter(|(_, _, p)| p[3] > 128)
                    .map(|(_, y, _)| y)
                    .min()
            };
            // The mark would vanish inside the vowel if both were as high.
            assert!(top("ที่").unwrap() + 3 < top("ที").unwrap());
        }
    }
}
