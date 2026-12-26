//! Drawings as programs describe them, in JSON.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::markup::{Area, Mark, Point, Shape, measure_path, place_magnifier};
use crate::text::{Lettering, Typeface};

const RED: [u8; 4] = [226, 35, 35, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];
const YELLOW: [u8; 4] = [255, 220, 0, 110];
/// Far outside any picture. Larger numbers are mistakes.
const FARTHEST: f32 = 1_000_000.0;
/// Letters are painted before they are cut to the picture.
const LARGEST_TEXT: u64 = 50_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Rectangle,
    Oval,
    Triangle,
    Line,
    Arrow,
    Pencil,
    Highlighter,
    Text,
    Magnifier,
    Blur,
    Cover,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Drawing {
    shape: Kind,
    from: Option<[f32; 2]>,
    to: Option<[f32; 2]>,
    #[serde(default)]
    points: Vec<[f32; 2]>,
    #[serde(default)]
    text: String,
    color: Option<String>,
    thickness: Option<f32>,
    #[serde(default)]
    filled: bool,
    size: Option<f32>,
    font: Option<String>,
    #[serde(default)]
    bold: bool,
    #[serde(default)]
    italic: bool,
    start: Option<f32>,
    end: Option<f32>,
}

/// Describes the fields for programs, as JSON Schema.
pub fn schema() -> Value {
    let point = |about: &str| {
        json!({
            "type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2,
            "description": about,
        })
    };
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["shape"],
        "properties": {
            "shape": {"type": "string", "enum": [
                "rectangle", "oval", "triangle", "line", "arrow", "pencil", "highlighter", "text",
                "magnifier", "blur", "cover",
            ], "description": "An arrow points at \"to\". Blur and cover hide private details on the picture, below all other drawings. Use cover, a solid box, for passwords and numbers: blurred ones can sometimes be guessed."},
            "from": point("[x, y] of one corner or end, in pixels of the full-size picture. For text, its top left corner. For a magnifier, a corner of the part to enlarge."),
            "to": point("[x, y] of the opposite corner or end. Not for text."),
            "points": {
                "type": "array", "items": point("[x, y]"),
                "description": "The path of a pencil or highlighter, instead of from and to.",
            },
            "text": {"type": "string", "description": "What a text says."},
            "color": {"type": "string", "description": "#RRGGBB or #RRGGBBAA. Red if left out, see-through yellow for a highlighter, and black for a cover, which is always solid."},
            "thickness": {"type": "number", "minimum": 0.5, "maximum": 500, "description": "Of the line, in pixels. 4 if left out, and 24 for a highlighter."},
            "filled": {"type": "boolean", "description": "Fill a rectangle, oval or triangle."},
            "size": {"type": "number", "minimum": 4, "maximum": 1000, "description": "Height of the letters of a text, in pixels. 32 if left out."},
            "font": {"type": "string", "description": "Name of an installed font for a text."},
            "bold": {"type": "boolean"},
            "italic": {"type": "boolean"},
            "start": {"type": "number", "minimum": 0, "description": "In a video: the second at which the drawing appears."},
            "end": {"type": "number", "minimum": 0, "description": "In a video: the second at which it goes away."},
        },
    })
}

/// Turns drawings into marks for a picture of this size.
pub fn marks(
    drawings: &[Drawing],
    size: (u32, u32),
    typeface: &Typeface,
) -> Result<Vec<Mark>, String> {
    (1..)
        .zip(drawings)
        .map(|(number, drawing)| {
            drawing
                .mark(size, typeface)
                .map_err(|problem| format!("Drawing {number}: {problem}"))
        })
        .collect()
}

impl Drawing {
    fn mark(&self, picture: (u32, u32), typeface: &Typeface) -> Result<Mark, String> {
        let point = |[x, y]: [f32; 2]| {
            let near = x.abs() <= FARTHEST && y.abs() <= FARTHEST;
            near.then(|| Point::new(x, y))
                .ok_or("a position is far outside the picture.")
        };
        let from = || point(self.from.ok_or("\"from\" is missing.")?);
        let to = || point(self.to.ok_or("\"to\" is missing.")?);
        let (a, b);
        let shape = match self.shape {
            Kind::Pencil | Kind::Highlighter => {
                let path = if self.points.is_empty() {
                    vec![from()?, to()?]
                } else {
                    self.points
                        .iter()
                        .map(|&at| point(at))
                        .collect::<Result<_, _>>()?
                };
                let shares;
                (a, b, shares) = measure_path(&path);
                if self.shape == Kind::Pencil {
                    Shape::Pencil(shares)
                } else {
                    Shape::Highlighter(shares)
                }
            }
            Kind::Text => {
                if self.text.trim().is_empty() {
                    return Err("\"text\" is missing.".into());
                }
                (a, b) = (from()?, from()?);
                Shape::Text(self.text.clone())
            }
            Kind::Magnifier => {
                let (width, height) = (picture.0 as f32, picture.1 as f32);
                let part = Area::between(from()?, to()?);
                let source = Area {
                    left: part.left.clamp(0.0, width),
                    top: part.top.clamp(0.0, height),
                    right: part.right.clamp(0.0, width),
                    bottom: part.bottom.clamp(0.0, height),
                };
                if source.width() < 4.0 || source.height() < 4.0 {
                    return Err("the part to enlarge is too small or outside the picture.".into());
                }
                let lens = place_magnifier(source, width, height);
                a = Point::new(lens.left, lens.top);
                b = Point::new(lens.right, lens.bottom);
                Shape::Magnifier { source }
            }
            simple => {
                (a, b) = (from()?, to()?);
                match simple {
                    Kind::Oval => Shape::Ellipse,
                    Kind::Triangle => Shape::Triangle,
                    Kind::Line => Shape::Line,
                    Kind::Arrow => Shape::Arrow,
                    Kind::Blur => Shape::Blur,
                    Kind::Cover => Shape::Cover,
                    _ => Shape::Rectangle,
                }
            }
        };
        let (color, stroke) = match self.shape {
            Kind::Highlighter => (YELLOW, 24.0),
            Kind::Cover => (BLACK, 4.0),
            _ => (RED, 4.0),
        };
        let mut mark = Mark {
            shape,
            a,
            b,
            color: match &self.color {
                Some(text) => color_of(text)?,
                None => color,
            },
            stroke: within(self.thickness, stroke, 0.5, 500.0, "thickness")?,
            filled: self.filled,
            text_size: within(self.size, 32.0, 4.0, 1000.0, "size")?,
            lettering: Lettering {
                family: self.family(typeface)?,
                bold: self.bold,
                italic: self.italic,
            },
            span: self.span()?,
        };
        if let Shape::Text(text) = &mark.shape {
            let (width, height) = typeface.measure(text, mark.text_size, &mark.lettering);
            if u64::from(width) * u64::from(height) > LARGEST_TEXT {
                return Err("the text is too large.".into());
            }
        }
        mark.fit_text(typeface);
        Ok(mark)
    }

    fn family(&self, typeface: &Typeface) -> Result<Option<String>, String> {
        let Some(name) = &self.font else {
            return Ok(None);
        };
        typeface
            .families()
            .iter()
            .find(|family| family.eq_ignore_ascii_case(name))
            .cloned()
            .map(Some)
            .ok_or_else(|| format!("the font \"{name}\" is not installed."))
    }

    fn span(&self) -> Result<Option<(f32, f32)>, String> {
        if self.start.is_none() && self.end.is_none() {
            return Ok(None);
        }
        // Later than any video lasts.
        const NEVER: f32 = 1_000_000.0;
        let (start, end) = (self.start.unwrap_or(0.0), self.end.unwrap_or(NEVER));
        if (0.0..end).contains(&start) && end <= NEVER {
            Ok(Some((start, end)))
        } else {
            Err("\"end\" has to be later than \"start\".".into())
        }
    }
}

fn within(
    value: Option<f32>,
    otherwise: f32,
    from: f32,
    to: f32,
    name: &str,
) -> Result<f32, String> {
    let value = value.unwrap_or(otherwise);
    if (from..=to).contains(&value) {
        Ok(value)
    } else {
        Err(format!("\"{name}\" has to be from {from} to {to}."))
    }
}

fn color_of(text: &str) -> Result<[u8; 4], String> {
    let digits = text.strip_prefix('#').unwrap_or(text);
    let hex = digits.bytes().all(|b| b.is_ascii_hexdigit());
    match (hex, digits.len()) {
        (true, 6) => u32::from_str_radix(&format!("{digits}ff"), 16),
        (true, 8) => u32::from_str_radix(digits, 16),
        _ => return Err(format!("the color \"{text}\" is not like #RRGGBB.")),
    }
    .map(u32::to_be_bytes)
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(value: Value) -> Result<Mark, String> {
        let drawing: Drawing = serde_json::from_value(value).map_err(|e| e.to_string())?;
        marks(&[drawing], (400, 300), &Typeface::load()).map(|mut marks| marks.remove(0))
    }

    #[test]
    fn every_shape_can_be_described() {
        for shape in [
            "rectangle",
            "oval",
            "triangle",
            "line",
            "arrow",
            "pencil",
            "highlighter",
            "magnifier",
            "blur",
            "cover",
        ] {
            let mark = read(json!({"shape": shape, "from": [10, 20], "to": [60, 50]})).unwrap();
            if shape != "magnifier" {
                assert_eq!(
                    (mark.a, mark.b),
                    (Point::new(10.0, 20.0), Point::new(60.0, 50.0))
                );
            }
        }
        let text =
            read(json!({"shape": "text", "from": [5, 6], "text": "Hi", "size": 40, "bold": true}));
        let text = text.unwrap();
        assert!(text.b.x > 20.0 && text.b.y > 30.0 && text.lettering.bold);
        let path = read(
            json!({"shape": "pencil", "points": [[1, 1], [9, 5], [3, 7]], "color": "#01020380"}),
        );
        let path = path.unwrap();
        assert_eq!((path.b, path.color), (Point::new(9.0, 7.0), [1, 2, 3, 128]));
        let timed =
            read(json!({"shape": "line", "from": [0, 0], "to": [9, 9], "start": 1.5, "end": 3}));
        assert_eq!(timed.unwrap().span, Some((1.5, 3.0)));
    }

    #[test]
    fn mistakes_are_explained() {
        for (value, part) in [
            (json!({"shape": "star"}), "star"),
            (
                json!({"shape": "line", "from": [0, 0]}),
                "\"to\" is missing",
            ),
            (json!({"shape": "line", "form": [0, 0]}), "form"),
            (
                json!({"shape": "text", "from": [0, 0]}),
                "\"text\" is missing",
            ),
            (
                json!({"shape": "line", "from": [0, 0], "to": [1e30, 0]}),
                "far outside",
            ),
            (
                json!({"shape": "line", "from": [0, 0], "to": [9, 0], "color": "red"}),
                "#RRGGBB",
            ),
            (
                json!({"shape": "line", "from": [0, 0], "to": [9, 0], "thickness": 0}),
                "thickness",
            ),
            (
                json!({"shape": "line", "from": [0, 0], "to": [9, 0], "start": 3, "end": 2}),
                "later",
            ),
            (
                json!({"shape": "text", "from": [0, 0], "text": "a", "font": "No Such"}),
                "not installed",
            ),
            (
                json!({"shape": "text", "from": [0, 0], "text": "W".repeat(9000), "size": 1000}),
                "too large",
            ),
            (
                json!({"shape": "magnifier", "from": [900, 0], "to": [990, 50]}),
                "outside",
            ),
        ] {
            let problem = read(value).unwrap_err();
            assert!(problem.contains(part), "{problem}");
        }
    }
}
