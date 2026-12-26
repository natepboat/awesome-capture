//! Shapes, text, magnifiers and the watermark, and how they are painted onto
//! a capture. All coordinates are image pixels.

use image::{RgbaImage, imageops};
use tiny_skia::{
    FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapPaint, Stroke, Transform,
};

use crate::text::{Lettering, Typeface};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Area {
    pub fn between(a: Point, b: Point) -> Self {
        Self {
            left: a.x.min(b.x),
            top: a.y.min(b.y),
            right: a.x.max(b.x),
            bottom: a.y.max(b.y),
        }
    }
    pub fn width(&self) -> f32 {
        self.right - self.left
    }
    pub fn height(&self) -> f32 {
        self.bottom - self.top
    }
    fn grow(&self, by: f32) -> Self {
        Self {
            left: self.left - by,
            top: self.top - by,
            right: self.right + by,
            bottom: self.bottom + by,
        }
    }
    fn union(&self, other: &Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }
    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.left && p.x <= self.right && p.y >= self.top && p.y <= self.bottom
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Rectangle,
    Ellipse,
    Triangle,
    Line,
    /// Points at `b`.
    Arrow,
    /// Drawn by hand. The points are shares of the way from `a` to `b`, so
    /// moving and resizing the mark takes them along.
    Pencil(Vec<Point>),
    Highlighter(Vec<Point>),
    Text(String),
    /// Shows `source` enlarged inside the mark's own area.
    Magnifier {
        source: Area,
    },
    /// Hides what is on the picture there. Both are applied to the picture
    /// itself, below all other marks, so that no magnifier shows it again.
    Blur,
    Cover,
}

impl Shape {
    fn path(&self) -> Option<&[Point]> {
        match self {
            Shape::Pencil(path) | Shape::Highlighter(path) => Some(path),
            _ => None,
        }
    }

    pub fn by_hand(&self) -> bool {
        self.path().is_some()
    }

    /// Whether it goes straight from `a` to `b`.
    pub fn is_straight(&self) -> bool {
        matches!(self, Shape::Line | Shape::Arrow)
    }

    pub fn hides(&self) -> bool {
        matches!(self, Shape::Blur | Shape::Cover)
    }
}

/// The corners around a path on the picture, and the path as shares of the way
/// between them.
pub fn measure_path(path: &[Point]) -> (Point, Point, Vec<Point>) {
    let first = path.first().copied().unwrap_or_default();
    let (mut a, mut b) = (first, first);
    for p in path {
        a = Point::new(a.x.min(p.x), a.y.min(p.y));
        b = Point::new(b.x.max(p.x), b.y.max(p.y));
    }
    let share = |at: f32, from: f32, to: f32| {
        if to > from {
            (at - from) / (to - from)
        } else {
            0.0
        }
    };
    let shares = path
        .iter()
        .map(|p| Point::new(share(p.x, a.x, b.x), share(p.y, a.y, b.y)))
        .collect();
    (a, b, shares)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub shape: Shape,
    /// Where the drag started and ended. For text, `a` is the top left.
    pub a: Point,
    pub b: Point,
    pub color: [u8; 4],
    pub stroke: f32,
    pub filled: bool,
    pub text_size: f32,
    pub lettering: Lettering,
    /// From when until when it shows in a recording, in seconds. `None` is
    /// always.
    pub span: Option<(f32, f32)>,
}

impl Mark {
    pub fn area(&self) -> Area {
        Area::between(self.a, self.b)
    }

    /// The path of a mark that was drawn by hand, on the picture.
    fn path(&self) -> Option<Vec<Point>> {
        let (across, down) = (self.b.x - self.a.x, self.b.y - self.a.y);
        let place = |p: &Point| Point::new(self.a.x + p.x * across, self.a.y + p.y * down);
        Some(self.shape.path()?.iter().map(place).collect())
    }

    /// Everything the mark covers, with the thickness of its line.
    pub fn reach(&self) -> Area {
        let mut area = self.area();
        if self.shape == Shape::Arrow {
            for p in arrow(self.a, self.b, self.stroke) {
                area = area.union(&Area::between(p, p));
            }
        }
        area.grow(self.stroke / 2.0 + 1.0)
    }

    /// Text is as large as its letters, so its far corner has to follow them.
    pub fn fit_text(&mut self, typeface: &Typeface) {
        if let Shape::Text(text) = &self.shape {
            let (width, height) = typeface.measure(text, self.text_size, &self.lettering);
            self.b = Point::new(self.a.x + width as f32, self.a.y + height as f32);
        }
    }

    pub fn move_by(&mut self, dx: f32, dy: f32) {
        for p in [&mut self.a, &mut self.b] {
            p.x += dx;
            p.y += dy;
        }
    }

    pub fn shown_at(&self, seconds: f32) -> bool {
        self.span
            .is_none_or(|(start, end)| (start..end).contains(&seconds))
    }

    pub fn hit(&self, p: Point, slack: f32) -> bool {
        let reach = self.stroke / 2.0 + slack;
        if self.shape.is_straight() {
            return distance_to_segment(p, self.a, self.b) <= reach;
        }
        if let Some(path) = self.path() {
            let near = |from, to| distance_to_segment(p, from, to) <= reach;
            return path.first().is_some_and(|&only| near(only, only))
                || path.windows(2).any(|pair| near(pair[0], pair[1]));
        }
        self.area().grow(reach).contains(p)
    }
}

/// Moves `b` so the shape is as wide as it is tall, or a line is level,
/// upright or at 45 degrees.
pub fn constrain(shape: &Shape, a: Point, b: Point) -> Point {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    if shape.is_straight() {
        let step = std::f32::consts::FRAC_PI_4;
        let angle = (dy.atan2(dx) / step).round() * step;
        let length = dx.hypot(dy);
        return Point::new(a.x + length * angle.cos(), a.y + length * angle.sin());
    }
    let side = dx.abs().max(dy.abs());
    Point::new(a.x + side.copysign(dx), a.y + side.copysign(dy))
}

fn distance_to_segment(p: Point, a: Point, b: Point) -> f32 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let length2 = dx * dx + dy * dy;
    let t = if length2 == 0.0 {
        0.0
    } else {
        (((p.x - a.x) * dx + (p.y - a.y) * dy) / length2).clamp(0.0, 1.0)
    };
    (p.x - a.x - t * dx).hypot(p.y - a.y - t * dy)
}

pub fn triangle(area: &Area) -> [Point; 3] {
    [
        Point::new((area.left + area.right) / 2.0, area.top),
        Point::new(area.right, area.bottom),
        Point::new(area.left, area.bottom),
    ]
}

/// The outline of an arrow: along one side of its shaft, around the head and
/// back. The tip is the fourth point.
pub fn arrow(a: Point, b: Point, stroke: f32) -> [Point; 7] {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let length = dx.hypot(dy);
    if length < 0.01 {
        return [a; 7];
    }
    let (x, y) = (dx / length, dy / length);
    // Short arrows keep a bit of shaft.
    let head = (stroke * 4.0 + 6.0).min(length * 0.8);
    let wide = head / 2.0;
    let thin = (stroke / 2.0).min(wide * 0.6);
    let at = |along: f32, aside: f32| {
        Point::new(a.x + x * along - y * aside, a.y + y * along + x * aside)
    };
    let neck = length - head;
    [
        at(0.0, thin),
        at(neck, thin),
        at(neck, wide),
        b,
        at(neck, -wide),
        at(neck, -thin),
        at(0.0, -thin),
    ]
}

/// The whole pixels that an area touches: left, top, width and height.
fn pixels_of(area: &Area, (width, height): (u32, u32)) -> Option<(u32, u32, u32, u32)> {
    let (left, top) = (area.left.max(0.0) as u32, area.top.max(0.0) as u32);
    let right = (area.right.max(0.0).ceil() as u32).min(width);
    let bottom = (area.bottom.max(0.0).ceil() as u32).min(height);
    (right > left && bottom > top).then(|| (left, top, right - left, bottom - top))
}

/// The area in whole pixels, as far as it is on a picture of this size.
pub fn snap(area: &Area, size: (u32, u32)) -> Option<Area> {
    let (x, y, w, h) = pixels_of(area, size)?;
    Some(Area {
        left: x as f32,
        top: y as f32,
        right: (x + w) as f32,
        bottom: (y + h) as f32,
    })
}

/// What a blur leaves of an area: a few average colors, to be spread over it
/// again. They are so far apart that a line of text as tall as the area is
/// only two or three of them high.
pub fn blurred(picture: &RgbaImage, area: &Area) -> Option<RgbaImage> {
    const SMALLEST: f32 = 16.0;
    let (x, y, w, h) = pixels_of(area, picture.dimensions())?;
    let cell = (w.min(h) as f32 * 0.4).max(SMALLEST);
    let count = |length: u32| (length as f32 / cell).ceil().max(1.0) as u32;
    let (columns, rows) = (count(w), count(h));
    let edge =
        |i: u32, of: u32, length: u32| (u64::from(i) * u64::from(length) / u64::from(of)) as u32;
    Some(RgbaImage::from_fn(columns, rows, |column, row| {
        let (left, right) = (edge(column, columns, w), edge(column + 1, columns, w));
        let (top, bottom) = (edge(row, rows, h), edge(row + 1, rows, h));
        let mut sum = [0u64; 4];
        for py in y + top..y + bottom {
            for px in x + left..x + right {
                for (sum, value) in sum.iter_mut().zip(picture.get_pixel(px, py).0) {
                    *sum += u64::from(value);
                }
            }
        }
        let pixels = u64::from(right - left) * u64::from(bottom - top);
        image::Rgba(sum.map(|sum| (sum / pixels.max(1)) as u8))
    }))
}

/// Applies a mark that hides something to the picture.
fn hide(picture: &mut RgbaImage, mark: &Mark) {
    let area = mark.area();
    let Some((x, y, w, h)) = pixels_of(&area, picture.dimensions()) else {
        return;
    };
    let patch = if mark.shape == Shape::Blur {
        let Some(colors) = blurred(picture, &area) else {
            return;
        };
        imageops::resize(&colors, w, h, imageops::FilterType::Triangle)
    } else {
        let [r, g, b, _] = mark.color;
        RgbaImage::from_pixel(w, h, image::Rgba([r, g, b, 255]))
    };
    imageops::replace(picture, &patch, x.into(), y.into());
}

/// A magnifier for `source`: twice its size, beside it where there is room.
pub fn place_magnifier(source: Area, width: f32, height: f32) -> Area {
    let zoom = 2.0f32
        .min(width * 0.9 / source.width())
        .min(height * 0.9 / source.height())
        .max(1.0);
    let (w, h) = (source.width() * zoom, source.height() * zoom);
    let gap = 24.0;
    let left = if source.right + gap + w <= width {
        source.right + gap
    } else if source.left - gap - w >= 0.0 {
        source.left - gap - w
    } else {
        ((source.left + source.right - w) / 2.0).clamp(0.0, (width - w).max(0.0))
    };
    let beside = left >= source.right || left + w <= source.left;
    let top = if beside {
        (source.top + source.bottom - h) / 2.0
    } else if source.bottom + gap + h <= height {
        source.bottom + gap
    } else {
        source.top - gap - h
    }
    .clamp(0.0, (height - h).max(0.0));
    Area {
        left,
        top,
        right: left + w,
        bottom: top + h,
    }
}

/// The two lines that tie a magnifier to the part it enlarges.
pub fn connectors(source: &Area, lens: &Area) -> [(Point, Point); 2] {
    let p = Point::new;
    if lens.left >= source.right {
        [
            (p(source.right, source.top), p(lens.left, lens.top)),
            (p(source.right, source.bottom), p(lens.left, lens.bottom)),
        ]
    } else if lens.right <= source.left {
        [
            (p(source.left, source.top), p(lens.right, lens.top)),
            (p(source.left, source.bottom), p(lens.right, lens.bottom)),
        ]
    } else if lens.top >= source.bottom {
        [
            (p(source.left, source.bottom), p(lens.left, lens.top)),
            (p(source.right, source.bottom), p(lens.right, lens.top)),
        ]
    } else {
        [
            (p(source.left, source.top), p(lens.left, lens.bottom)),
            (p(source.right, source.top), p(lens.right, lens.bottom)),
        ]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stamp {
    Text { text: String, color: [u8; 3] },
    Logo(RgbaImage),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    Start,
    Middle,
    End,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Watermark {
    pub stamp: Stamp,
    pub across: Anchor,
    pub down: Anchor,
    /// Width of the stamp as a share of the capture's shorter side.
    pub size: f32,
    /// 0 is invisible, 1 is solid.
    pub opacity: f32,
    /// Repeats the stamp, slanted, over the whole capture.
    pub repeat: bool,
}

impl Watermark {
    /// The stamp at its final size and opacity, or `None` if there is nothing
    /// to show.
    pub fn image(&self, width: u32, height: u32, typeface: &Typeface) -> Option<RgbaImage> {
        let target = (width.min(height) as f32 * self.size).max(8.0);
        let mut stamp = match &self.stamp {
            Stamp::Text { text, color } => {
                if text.trim().is_empty() {
                    return None;
                }
                let plain = Lettering::default();
                let natural = typeface.measure(text, 100.0, &plain).0 as f32;
                let [r, g, b] = *color;
                typeface.draw(text, 100.0 * target / natural, [r, g, b, 255], &plain)
            }
            Stamp::Logo(logo) => {
                let ratio = target / logo.width() as f32;
                let tall = (logo.height() as f32 * ratio).round().max(1.0) as u32;
                imageops::resize(logo, target as u32, tall, imageops::FilterType::Lanczos3)
            }
        };
        if self.repeat {
            stamp = slant(&stamp);
        }
        for pixel in stamp.pixels_mut() {
            pixel[3] = (f32::from(pixel[3]) * self.opacity.clamp(0.0, 1.0)) as u8;
        }
        Some(stamp)
    }

    /// Top left corners where the stamp goes.
    pub fn positions(&self, width: u32, height: u32, stamp: (u32, u32)) -> Vec<(i64, i64)> {
        let (width, height) = (i64::from(width), i64::from(height));
        let (w, h) = (i64::from(stamp.0), i64::from(stamp.1));
        if !self.repeat {
            let margin = width.min(height) / 40;
            let place = |anchor, room: i64, size: i64| match anchor {
                Anchor::Start => margin,
                Anchor::Middle => (room - size) / 2,
                Anchor::End => room - size - margin,
            };
            return vec![(place(self.across, width, w), place(self.down, height, h))];
        }
        let (step_x, step_y) = (w + w / 3 + 1, h + h / 3 + 1);
        let mut positions = Vec::new();
        for (row, y) in (-h / 2..height).step_by(step_y as usize).enumerate() {
            let offset = if row % 2 == 0 { 0 } else { step_x / 2 };
            for x in (-offset..width).step_by(step_x as usize) {
                positions.push((x, y));
            }
        }
        positions
    }
}

fn slant(stamp: &RgbaImage) -> RgbaImage {
    let angle = 30f32.to_radians();
    let (w, h) = (stamp.width() as f32, stamp.height() as f32);
    let width = w * angle.cos() + h * angle.sin();
    let height = w * angle.sin() + h * angle.cos();
    let (Some(mut canvas), Some(source)) = (
        Pixmap::new(width.ceil() as u32, height.ceil() as u32),
        to_pixmap(stamp),
    ) else {
        return stamp.clone();
    };
    let paint = PixmapPaint {
        quality: tiny_skia::FilterQuality::Bicubic,
        ..PixmapPaint::default()
    };
    let transform = Transform::from_translate(-w / 2.0, -h / 2.0)
        .post_rotate(-30.0)
        .post_translate(width / 2.0, height / 2.0);
    canvas.draw_pixmap(0, 0, source.as_ref(), &paint, transform, None);
    from_pixmap(&canvas)
}

/// The finished picture: capture, what hides parts of it, the other marks in
/// order, watermark on top.
pub fn render(
    base: &RgbaImage,
    marks: &[Mark],
    watermark: Option<&Watermark>,
    typeface: &Typeface,
) -> RgbaImage {
    let mut image = base.clone();
    let mut hiding = marks.iter().filter(|mark| mark.shape.hides()).peekable();
    let hidden;
    let base = if hiding.peek().is_some() {
        hiding.for_each(|mark| hide(&mut image, mark));
        hidden = image.clone();
        &hidden
    } else {
        base
    };
    for mark in marks {
        paint_mark(&mut image, Some(base), mark, typeface);
    }
    paint_watermark(&mut image, watermark, typeface);
    // Blending rounds down, which would leave painted pixels slightly
    // see-through.
    for (pixel, before) in image.pixels_mut().zip(base.pixels()) {
        pixel[3] = pixel[3].max(before[3]);
    }
    image
}

/// The same marks and watermark for many pictures of one size. Everything that
/// does not depend on the picture is painted only once.
pub struct Overlay {
    /// Marks that hide a part of the picture.
    hiding: Vec<Mark>,
    /// Source and lens of every magnifier.
    lenses: Vec<(Area, Area)>,
    /// Where to paint what on top of them.
    pixels: Vec<(u32, [u8; 4])>,
}

impl Overlay {
    pub fn new(
        (width, height): (u32, u32),
        marks: &[&Mark],
        watermark: Option<&Watermark>,
        typeface: &Typeface,
    ) -> Self {
        let mut layer = RgbaImage::new(width, height);
        let mut lenses = Vec::new();
        for mark in marks {
            if let Shape::Magnifier { source } = mark.shape {
                lenses.push((source, mark.area()));
            }
            paint_mark(&mut layer, None, mark, typeface);
        }
        paint_watermark(&mut layer, watermark, typeface);
        let pixels = (0u32..).zip(layer.pixels());
        let hiding = marks.iter().filter(|mark| mark.shape.hides());
        Self {
            hiding: hiding.map(|&mark| mark.clone()).collect(),
            lenses,
            pixels: pixels
                .filter(|(_, pixel)| pixel[3] > 0)
                .map(|(i, pixel)| (i, pixel.0))
                .collect(),
        }
    }

    pub fn paint(&self, picture: &mut RgbaImage) {
        for mark in &self.hiding {
            hide(picture, mark);
        }
        let enlarged: Vec<_> = self
            .lenses
            .iter()
            .map(|(source, lens)| (magnify(picture, source, lens), lens))
            .collect();
        for (part, lens) in enlarged {
            if let Some(part) = part {
                imageops::overlay(picture, &part, lens.left as i64, lens.top as i64);
            }
        }
        let bytes: &mut [u8] = picture;
        for &(at, [r, g, b, alpha]) in &self.pixels {
            let at = at as usize * 4;
            let alpha = u32::from(alpha);
            for (below, above) in bytes[at..at + 3].iter_mut().zip([r, g, b]) {
                let mixed = u32::from(above) * alpha + u32::from(*below) * (255 - alpha);
                *below = ((mixed + 127) / 255) as u8;
            }
        }
    }
}

fn paint_watermark(image: &mut RgbaImage, watermark: Option<&Watermark>, typeface: &Typeface) {
    let (width, height) = image.dimensions();
    if let Some(watermark) = watermark
        && let Some(stamp) = watermark.image(width, height, typeface)
    {
        for (x, y) in watermark.positions(width, height, stamp.dimensions()) {
            imageops::overlay(image, &stamp, x, y);
        }
    }
}

/// Without a `base` to enlarge, the lens of a magnifier is left see-through.
fn paint_mark(image: &mut RgbaImage, base: Option<&RgbaImage>, mark: &Mark, typeface: &Typeface) {
    let area = mark.area();
    match &mark.shape {
        // Already done, to the picture itself.
        Shape::Blur | Shape::Cover => {}
        Shape::Arrow => {
            let solid = Mark {
                filled: true,
                ..mark.clone()
            };
            draw_vectors(image, &mark.reach(), &solid, |b| {
                let [first, rest @ ..] = arrow(mark.a, mark.b, mark.stroke);
                b.move_to(first.x, first.y);
                for p in rest {
                    b.line_to(p.x, p.y);
                }
                b.close();
            });
        }
        Shape::Text(text) => {
            let letters = typeface.draw(text, mark.text_size, mark.color, &mark.lettering);
            imageops::overlay(image, &letters, mark.a.x as i64, mark.a.y as i64);
        }
        Shape::Magnifier { source } => {
            draw_vectors(
                image,
                &source.union(&area).grow(mark.stroke + 1.0),
                mark,
                |b| {
                    push_rect(b, source);
                    for (from, to) in connectors(source, &area) {
                        b.move_to(from.x, from.y);
                        b.line_to(to.x, to.y);
                    }
                },
            );
            if let Some(base) = base {
                if let Some(lens) = magnify(base, source, &area) {
                    imageops::overlay(image, &lens, area.left as i64, area.top as i64);
                }
            } else {
                let clear =
                    RgbaImage::new(area.width().round() as u32, area.height().round() as u32);
                imageops::replace(image, &clear, area.left as i64, area.top as i64);
            }
            draw_vectors(image, &area.grow(mark.stroke + 1.0), mark, |b| {
                push_rect(b, &area);
            });
        }
        shape => draw_vectors(
            image,
            &area.grow(mark.stroke + 1.0),
            mark,
            |b| match shape {
                Shape::Ellipse => {
                    if let Some(rect) =
                        tiny_skia::Rect::from_ltrb(area.left, area.top, area.right, area.bottom)
                    {
                        b.push_oval(rect);
                    }
                }
                Shape::Triangle => {
                    let [top, right, left] = triangle(&area);
                    b.move_to(top.x, top.y);
                    b.line_to(right.x, right.y);
                    b.line_to(left.x, left.y);
                    b.close();
                }
                Shape::Line => {
                    b.move_to(mark.a.x, mark.a.y);
                    b.line_to(mark.b.x, mark.b.y);
                }
                Shape::Pencil(_) | Shape::Highlighter(_) => {
                    push_path(b, &mark.path().unwrap_or_default());
                }
                _ => push_rect(b, &area),
            },
        ),
    }
}

/// The part of the capture under `source`, resized to fill `lens`.
pub fn magnify(base: &RgbaImage, source: &Area, lens: &Area) -> Option<RgbaImage> {
    let x = source.left.max(0.0) as u32;
    let y = source.top.max(0.0) as u32;
    let w = (source.width().round() as u32).min(base.width().saturating_sub(x));
    let h = (source.height().round() as u32).min(base.height().saturating_sub(y));
    let (to_w, to_h) = (lens.width().round() as u32, lens.height().round() as u32);
    if w == 0 || h == 0 || to_w == 0 || to_h == 0 {
        return None;
    }
    let part = imageops::crop_imm(base, x, y, w, h).to_image();
    Some(imageops::resize(
        &part,
        to_w,
        to_h,
        imageops::FilterType::CatmullRom,
    ))
}

fn push_rect(builder: &mut PathBuilder, area: &Area) {
    if let Some(rect) = tiny_skia::Rect::from_ltrb(area.left, area.top, area.right, area.bottom) {
        builder.push_rect(rect);
    }
}

/// A smooth line: it bends at the points and passes through the middle between
/// each two.
fn push_path(builder: &mut PathBuilder, path: &[Point]) {
    let (Some(first), Some(last)) = (path.first(), path.last()) else {
        return;
    };
    builder.move_to(first.x, first.y);
    for pair in path.windows(2).skip(1) {
        let (p, next) = (pair[0], pair[1]);
        builder.quad_to(p.x, p.y, (p.x + next.x) / 2.0, (p.y + next.y) / 2.0);
    }
    // A dot has no length of its own, and would not be painted.
    builder.line_to(last.x + 0.01, last.y);
}

/// A mark drawn by hand as it will be saved, covering its [`Mark::reach`]. It is
/// made smaller if a side would be longer than `limit`.
pub fn preview(mark: &Mark, limit: f32) -> Option<RgbaImage> {
    let reach = mark.reach();
    let scale = (limit / reach.width().max(reach.height())).min(1.0);
    let side = |length: f32| ((length * scale).round() as u32).max(1);
    let mut canvas = Pixmap::new(side(reach.width()), side(reach.height()))?;
    let mut builder = PathBuilder::new();
    push_path(&mut builder, &mark.path()?);
    let transform = Transform::from_translate(-reach.left, -reach.top).post_scale(scale, scale);
    paint_path(&mut canvas, &builder.finish()?, mark, transform);
    Some(from_pixmap(&canvas))
}

/// Paints a path on a small canvas that covers only `bounds`, then lays it
/// over the image. Captures can be far too large for a second full canvas.
fn draw_vectors(
    image: &mut RgbaImage,
    bounds: &Area,
    mark: &Mark,
    build: impl FnOnce(&mut PathBuilder),
) {
    let left = bounds.left.max(0.0).floor();
    let top = bounds.top.max(0.0).floor();
    let right = bounds.right.min(image.width() as f32).ceil();
    let bottom = bounds.bottom.min(image.height() as f32).ceil();
    if right <= left || bottom <= top {
        return;
    }
    let mut builder = PathBuilder::new();
    build(&mut builder);
    let (Some(path), Some(mut canvas)) = (
        builder.finish(),
        Pixmap::new((right - left) as u32, (bottom - top) as u32),
    ) else {
        return;
    };
    paint_path(
        &mut canvas,
        &path,
        mark,
        Transform::from_translate(-left, -top),
    );
    imageops::overlay(image, &from_pixmap(&canvas), left as i64, top as i64);
}

fn paint_path(canvas: &mut Pixmap, path: &tiny_skia::Path, mark: &Mark, transform: Transform) {
    let mut paint = Paint::default();
    let [r, g, b, a] = mark.color;
    paint.set_color_rgba8(r, g, b, a);
    let by_hand = mark.shape.by_hand();
    if mark.filled && !by_hand && !matches!(mark.shape, Shape::Line | Shape::Magnifier { .. }) {
        canvas.fill_path(path, &paint, FillRule::Winding, transform, None);
        return;
    }
    let mut stroke = Stroke {
        width: mark.stroke,
        line_cap: LineCap::Round,
        ..Stroke::default()
    };
    if by_hand {
        stroke.line_join = LineJoin::Round;
    }
    canvas.stroke_path(path, &paint, &stroke, transform, None);
}

fn to_pixmap(image: &RgbaImage) -> Option<Pixmap> {
    let mut pixmap = Pixmap::new(image.width(), image.height())?;
    for (to, from) in pixmap.pixels_mut().iter_mut().zip(image.pixels()) {
        let [r, g, b, a] = from.0;
        *to = tiny_skia::ColorU8::from_rgba(r, g, b, a).premultiply();
    }
    Some(pixmap)
}

fn from_pixmap(pixmap: &Pixmap) -> RgbaImage {
    let mut image = RgbaImage::new(pixmap.width(), pixmap.height());
    for (to, from) in image.pixels_mut().zip(pixmap.pixels()) {
        let color = from.demultiply();
        to.0 = [color.red(), color.green(), color.blue(), color.alpha()];
    }
    image
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{noise_page, paint_rect};
    use image::Rgba;

    const RED: [u8; 4] = [255, 0, 0, 255];
    const WHITE: Rgba<u8> = Rgba([255, 255, 255, 255]);

    fn mark(shape: Shape, a: (f32, f32), b: (f32, f32)) -> Mark {
        Mark {
            shape,
            a: Point::new(a.0, a.1),
            b: Point::new(b.0, b.1),
            color: RED,
            stroke: 4.0,
            filled: false,
            text_size: 30.0,
            lettering: Lettering::default(),
            span: None,
        }
    }

    fn painted(mark: Mark) -> RgbaImage {
        let base = RgbaImage::from_pixel(200, 200, WHITE);
        render(&base, &[mark], None, &Typeface::load())
    }

    fn is_red(image: &RgbaImage, x: u32, y: u32) -> bool {
        image.get_pixel(x, y).0 == RED
    }

    #[test]
    fn outlines_shapes_and_leaves_the_middle_alone() {
        let edges = [
            (Shape::Rectangle, (50, 100)),
            (Shape::Ellipse, (50, 100)),
            (Shape::Triangle, (100, 150)),
        ];
        for (shape, (x, y)) in edges {
            let image = painted(mark(shape.clone(), (50.0, 50.0), (150.0, 150.0)));
            assert!(is_red(&image, x, y), "{shape:?} edge");
            assert_eq!(*image.get_pixel(100, 110), WHITE, "{shape:?} middle");
        }
        let round = painted(mark(Shape::Ellipse, (50.0, 50.0), (150.0, 150.0)));
        assert_eq!(*round.get_pixel(51, 51), WHITE);
    }

    #[test]
    fn fills_shapes_and_draws_backwards_drags() {
        let mut filled = mark(Shape::Rectangle, (150.0, 150.0), (50.0, 50.0));
        filled.filled = true;
        assert!(is_red(&painted(filled), 100, 100));
    }

    #[test]
    fn draws_lines_and_shapes_that_leave_the_image() {
        let image = painted(mark(Shape::Line, (-50.0, -50.0), (300.0, 300.0)));
        assert!(is_red(&image, 0, 0) && is_red(&image, 100, 100) && is_red(&image, 199, 199));
    }

    #[test]
    fn an_arrow_points_at_its_end() {
        let image = painted(mark(Shape::Arrow, (20.0, 100.0), (180.0, 100.0)));
        assert!(is_red(&image, 24, 100) && is_red(&image, 176, 100));
        // Wide only near the tip.
        assert!(is_red(&image, 160, 107) && !is_red(&image, 40, 107));
        assert_eq!(*image.get_pixel(185, 100), WHITE);
        // A see-through one is even: shaft and head do not overlap.
        let mut pale = mark(Shape::Arrow, (20.0, 100.0), (180.0, 100.0));
        pale.color[3] = 100;
        let image = painted(pale);
        let color = *image.get_pixel(60, 100);
        assert!((150..172).all(|x| *image.get_pixel(x, 100) == color));
        for (a, b) in [((9.0, 9.0), (9.0, 9.0)), ((50.0, 50.0), (53.0, 50.0))] {
            painted(mark(Shape::Arrow, a, b));
        }
    }

    /// Black text on white, tall enough to read.
    fn secret() -> RgbaImage {
        let page = RgbaImage::from_pixel(300, 120, WHITE);
        let mut text = mark(Shape::Text("4921 8830".into()), (20.0, 30.0), (0.0, 0.0));
        text.color = [0, 0, 0, 255];
        render(&page, &[text], None, &Typeface::load())
    }

    #[test]
    fn a_blur_leaves_no_edges_to_read() {
        let page = secret();
        let typeface = Typeface::load();
        let sharpest = |image: &RgbaImage| {
            (20..69)
                .flat_map(|y| (15..220).map(move |x| (x, y)))
                .map(|(x, y)| {
                    let [a, b] = [x, x + 1].map(|x| image.get_pixel(x, y)[0]);
                    a.abs_diff(b)
                })
                .max()
        };
        assert!(sharpest(&page) > Some(150));
        let blur = mark(Shape::Blur, (10.5, 20.0), (230.0, 70.0));
        let image = render(&page, &[blur], None, &typeface);
        assert!(sharpest(&image) < Some(12), "{:?}", sharpest(&image));
        // The rest stays as it was, up to the very edge.
        for (x, y, before) in page.enumerate_pixels() {
            if !(10..230).contains(&x) || !(20..70).contains(&y) {
                assert_eq!(image.get_pixel(x, y), before);
            }
        }
    }

    #[test]
    fn a_cover_is_solid_whatever_its_color_says() {
        let mut cover = mark(Shape::Cover, (-20.0, 20.0), (230.5, 70.0));
        cover.color = [10, 20, 30, 0];
        let image = render(&secret(), &[cover], None, &Typeface::load());
        for (x, y) in [(0, 20), (100, 45), (230, 69)] {
            assert_eq!(image.get_pixel(x, y).0, [10, 20, 30, 255]);
        }
    }

    #[test]
    fn hidden_parts_do_not_leak_through_magnifiers_or_transparency() {
        let source = Area::between(Point::new(20.0, 25.0), Point::new(120.0, 65.0));
        let lens = mark(Shape::Magnifier { source }, (150.0, 72.0), (250.0, 112.0));
        let cover = mark(Shape::Cover, (10.0, 20.0), (230.0, 70.0));
        // The magnifier comes first, and still shows only the cover.
        let marks = [lens, cover];
        let typeface = Typeface::load();
        let image = render(&secret(), &marks, None, &typeface);
        assert!((160..240).all(|x| image.get_pixel(x, 92).0 == RED));
        let mut painted = secret();
        let shown: Vec<_> = marks.iter().collect();
        Overlay::new(painted.dimensions(), &shown, None, &typeface).paint(&mut painted);
        assert!((160..240).all(|x| painted.get_pixel(x, 92).0 == RED));

        // Letters can also be told from how see-through they are.
        let mut page = secret();
        for pixel in page.pixels_mut() {
            pixel[3] = 255 - pixel[0];
        }
        for shape in [Shape::Blur, Shape::Cover] {
            let hidden = mark(shape, (10.0, 20.0), (230.0, 70.0));
            let image = render(&page, &[hidden], None, &typeface);
            let steps = (15..220).map(|x| {
                let [a, b] = [x, x + 1].map(|x| image.get_pixel(x, 45)[3]);
                a.abs_diff(b)
            });
            assert!(steps.max() < Some(12));
        }
    }

    #[test]
    fn see_through_color_blends() {
        let mut half = mark(Shape::Rectangle, (50.0, 50.0), (150.0, 150.0));
        half.filled = true;
        half.color = [255, 0, 0, 128];
        let [r, g, _, a] = painted(half).get_pixel(100, 100).0;
        assert_eq!((r, a), (255, 255));
        assert!((120..=135).contains(&g), "green was {g}");
    }

    #[test]
    fn an_overlay_looks_like_marks_painted_directly() {
        let typeface = Typeface::load();
        let base = crate::testing::noise_page(200, 150);
        let mut see_through = mark(Shape::Ellipse, (20.0, 20.0), (90.0, 100.0));
        see_through.color[3] = 120;
        see_through.filled = true;
        let text = mark(Shape::Text("Hi".into()), (100.0, 60.0), (100.0, 60.0));
        let lens = Shape::Magnifier {
            source: Area::between(Point::new(5.0, 5.0), Point::new(25.0, 25.0)),
        };
        let lens = mark(lens, (120.0, 20.0), (180.0, 80.0));
        let watermark = watermark(true);
        for marks in [
            vec![see_through.clone(), text.clone()],
            vec![
                mark(Shape::Arrow, (10.0, 140.0), (190.0, 100.0)),
                mark(Shape::Blur, (0.0, 0.0), (60.0, 30.0)),
                see_through,
                text,
                lens,
            ],
        ] {
            let expected = render(&base, &marks, Some(&watermark), &typeface);
            let mut picture = base.clone();
            Overlay::new(
                (200, 150),
                &marks.iter().collect::<Vec<_>>(),
                Some(&watermark),
                &typeface,
            )
            .paint(&mut picture);
            assert!(picture != base);
            for (a, b) in picture.as_raw().iter().zip(expected.as_raw()) {
                assert!(a.abs_diff(*b) <= 6, "{a} instead of {b}");
            }
        }
    }

    #[test]
    fn magnifier_enlarges_the_chosen_part() {
        let mut base = RgbaImage::from_pixel(300, 200, WHITE);
        paint_rect(&mut base, 20, 20, 10, 20, Rgba([0, 0, 255, 255]));
        let source = Area::between(Point::new(20.0, 20.0), Point::new(40.0, 40.0));
        let mut lens = mark(Shape::Magnifier { source }, (100.0, 60.0), (180.0, 140.0));
        lens.stroke = 2.0;
        let image = render(&base, &[lens], None, &Typeface::load());
        assert_eq!(image.get_pixel(120, 100).0, [0, 0, 255, 255]);
        assert_eq!(*image.get_pixel(165, 100), WHITE);
        assert!(is_red(&image, 100, 100));
    }

    #[test]
    fn new_magnifiers_stay_inside_and_off_their_source() {
        for (x, y) in [(10.0, 10.0), (330.0, 10.0), (180.0, 250.0), (330.0, 250.0)] {
            let source = Area::between(Point::new(x, y), Point::new(x + 60.0, y + 40.0));
            let lens = place_magnifier(source, 400.0, 300.0);
            assert_eq!((lens.width(), lens.height()), (120.0, 80.0));
            assert!(lens.left >= 0.0 && lens.top >= 0.0);
            assert!(lens.right <= 400.0 && lens.bottom <= 300.0);
            let apart = lens.left >= source.right
                || lens.right <= source.left
                || lens.top >= source.bottom
                || lens.bottom <= source.top;
            assert!(apart, "{lens:?} covers {source:?}");
        }
    }

    fn by_hand(shape: fn(Vec<Point>) -> Shape, path: &[(f32, f32)]) -> Mark {
        let path: Vec<_> = path.iter().map(|&(x, y)| Point::new(x, y)).collect();
        let (a, b, shares) = measure_path(&path);
        Mark {
            a,
            b,
            ..mark(shape(shares), (0.0, 0.0), (0.0, 0.0))
        }
    }

    #[test]
    fn a_pencil_follows_the_hand() {
        let corner = [
            (50.0, 50.0),
            (50.0, 100.0),
            (50.0, 150.0),
            (100.0, 150.0),
            (150.0, 150.0),
        ];
        let mut drawn = by_hand(Shape::Pencil, &corner);
        // Only outlines can be filled.
        drawn.filled = true;
        let image = painted(drawn.clone());
        assert!(is_red(&image, 50, 80) && is_red(&image, 120, 150));
        assert_eq!(*image.get_pixel(110, 90), WHITE);
        assert!(drawn.hit(Point::new(52.0, 90.0), 3.0));
        assert!(!drawn.hit(Point::new(110.0, 90.0), 3.0));

        drawn.move_by(20.0, 10.0);
        assert!(is_red(&painted(drawn.clone()), 70, 90));
        drawn.b.x += 25.0;
        assert!(is_red(&painted(drawn), 193, 160));
    }

    #[test]
    fn a_level_line_and_a_dot_by_hand_can_be_seen() {
        let level = by_hand(Shape::Pencil, &[(20.0, 60.0), (90.0, 60.0), (150.0, 60.0)]);
        assert!(is_red(&painted(level), 100, 60));
        let dot = by_hand(Shape::Pencil, &[(100.0, 100.0)]);
        assert!(is_red(&painted(dot), 100, 100));
    }

    #[test]
    fn a_highlighter_is_as_strong_where_it_crosses_itself() {
        let path = [(20.0, 100.0), (180.0, 100.0), (100.0, 20.0), (100.0, 180.0)];
        let mut drawn = by_hand(Shape::Highlighter, &path);
        drawn.color = [255, 220, 0, 110];
        drawn.stroke = 20.0;
        let image = painted(drawn.clone());
        assert_eq!(image.get_pixel(100, 100), image.get_pixel(40, 100));
        assert!(*image.get_pixel(40, 100) != WHITE);

        let shown = preview(&drawn, 5000.0).unwrap();
        let reach = drawn.reach();
        assert_eq!(shown.width(), reach.width().round() as u32);
        let at = ((40.0 - reach.left) as u32, (100.0 - reach.top) as u32);
        assert!(shown.get_pixel(at.0, at.1)[3].abs_diff(110) <= 1);
        assert_eq!(preview(&drawn, 91.0).unwrap().width(), 91);
    }

    #[test]
    fn shift_makes_squares_and_straight_lines() {
        let origin = Point::new(10.0, 10.0);
        let corner = constrain(&Shape::Rectangle, origin, Point::new(60.0, -20.0));
        assert_eq!(corner, Point::new(60.0, -40.0));
        let end = constrain(&Shape::Line, origin, Point::new(110.0, 14.0));
        assert!((end.y - 10.0).abs() < 0.01 && end.x > 109.0);
    }

    #[test]
    fn clicks_find_lines_only_near_the_line() {
        let line = mark(Shape::Line, (0.0, 0.0), (100.0, 100.0));
        assert!(line.hit(Point::new(50.0, 53.0), 3.0));
        assert!(!line.hit(Point::new(90.0, 10.0), 3.0));
    }

    fn watermark(repeat: bool) -> Watermark {
        Watermark {
            stamp: Stamp::Logo(RgbaImage::from_pixel(10, 5, Rgba([0, 0, 0, 255]))),
            across: Anchor::End,
            down: Anchor::End,
            size: 0.2,
            opacity: 0.5,
            repeat,
        }
    }

    #[test]
    fn watermark_sits_in_its_corner_and_is_see_through() {
        let base = RgbaImage::from_pixel(400, 200, WHITE);
        let image = render(&base, &[], Some(&watermark(false)), &Typeface::load());
        // 40 x 20 px, 5 px from the bottom right corner.
        assert!((120..=135).contains(&image.get_pixel(375, 185)[0]));
        assert_eq!(*image.get_pixel(397, 197), WHITE);
        assert_eq!(*image.get_pixel(100, 100), WHITE);
    }

    #[test]
    fn repeated_watermark_reaches_every_part_of_a_long_capture() {
        let base = RgbaImage::from_pixel(200, 1000, WHITE);
        let image = render(&base, &[], Some(&watermark(true)), &Typeface::load());
        for top in (0..1000).step_by(100) {
            let part = imageops::crop_imm(&image, 0, top, 200, 100).to_image();
            assert!(part.pixels().any(|p| *p != WHITE), "nothing at {top}");
        }
    }

    #[test]
    fn empty_watermark_text_changes_nothing() {
        let base = noise_page(100, 100);
        let mut empty = watermark(false);
        empty.stamp = Stamp::Text {
            text: " ".into(),
            color: [0, 0, 0],
        };
        assert!(render(&base, &[], Some(&empty), &Typeface::load()) == base);
    }
}
