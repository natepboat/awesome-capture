//! Joins overlapping screenshots of a scrolling view into one image.
//!
//! The stitcher works downwards. Sideways scrolling uses the same code on
//! transposed frames (see [`Axis`]).
//!
//! Each row of a frame is cut into [`BANDS`] pieces. Equal pieces in two frames
//! vote for how far the content moved. This works while a page is gliding,
//! when browsers round the position of every line of text separately, and when
//! parts of the page are animated. If too few pieces are equal, for example
//! over a scaled photo, the average brightness of the rows is compared instead.
//!
//! Parts that stay in place at the top and bottom, such as page headers and
//! floating buttons, appear once in the result.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hasher};

use image::{RgbaImage, imageops};

const BANDS: usize = 8;
/// Equal pieces needed before a movement is trusted.
const MIN_VOTES: f32 = 12.0;
/// The same, as a share of all pieces that could have moved.
const MIN_VOTE_SHARE: f32 = 0.06;
/// Pieces found more often than this, such as table borders, tell nothing.
const MAX_REPEATS: usize = 6;
/// Share of the view, at the top and bottom, that may hold fixed parts.
const FIXED_ZONE: f32 = 0.4;

const BUCKETS: usize = 64;
/// Brightness difference (0-255) still treated as equal.
const TOLERANCE: f32 = 2.5;
/// Share of edge cells that must agree before a shift is accepted.
const MIN_SCORE: f32 = 0.8;
/// Edge cells needed before a shift is trusted.
const MIN_EDGES: u32 = 12;
/// Strip on the far side ignored while matching, because a moving scrollbar
/// usually sits there.
const SCROLLBAR_MARGIN: u32 = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Vertical,
    Horizontal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Push {
    /// First frame stored.
    First,
    /// The content moved by this many pixels and was added.
    Added(u32),
    /// The content moved back by this many pixels. Anything new was added.
    Back(u32),
    /// The frame shows the same thing as the previous one.
    Same,
    /// No reliable overlap with the previous frame. The frame was ignored.
    NoOverlap,
}

pub struct Stitcher {
    axis: Axis,
    width: u32,
    canvas: Vec<u8>,
    previous: Option<Frame>,
    /// Row of the result where the previous frame starts.
    at: usize,
    last_shift: Option<i64>,
    /// Pieces of the whole result, for finding the way back.
    map: Option<Vec<Row>>,
}

/// A frame, turned so that it scrolls downwards.
pub struct Frame {
    image: RgbaImage,
    rows: Vec<Row>,
    signature: OnceCell<Vec<[f32; BUCKETS]>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Piece {
    hash: u64,
    /// One plain color, which fits anywhere.
    plain: bool,
}

type Row = [Piece; BANDS];

impl Frame {
    fn signature(&self) -> &[[f32; BUCKETS]] {
        self.signature.get_or_init(|| signature(&self.image))
    }

    /// Pixels along the scroll direction.
    pub fn length(&self) -> usize {
        self.image.height() as usize
    }
}

impl Stitcher {
    pub fn new(axis: Axis) -> Self {
        Self {
            axis,
            width: 0,
            canvas: Vec::new(),
            previous: None,
            at: 0,
            last_shift: None,
            map: None,
        }
    }

    /// Length of the result so far, in pixels along the scroll direction.
    pub fn length(&self) -> u32 {
        if self.width == 0 {
            return 0;
        }
        (self.canvas.len() / self.row_bytes()) as u32
    }

    /// Hints how far the next frame has moved, for repeating content.
    pub fn expect_shift(&mut self, shift: i64) {
        self.last_shift = Some(shift);
    }

    pub fn push(&mut self, image: &RgbaImage) -> Push {
        let frame = self.frame(image);
        if self.previous.is_none() {
            self.width = frame.image.width();
            self.canvas = frame.image.as_raw().clone();
            self.previous = Some(frame);
            return Push::First;
        }
        if self.unchanged(&frame) {
            return Push::Same;
        }
        match self.shift(&frame).or_else(|| self.careful_shift(&frame)) {
            Some(shift) => self.place(frame, shift),
            None if self.at_rest(&frame) => Push::Same,
            None => Push::NoOverlap,
        }
    }

    pub fn frame(&self, image: &RgbaImage) -> Frame {
        let image = match self.axis {
            Axis::Vertical => image.clone(),
            Axis::Horizontal => transpose(image),
        };
        Frame {
            rows: pieces(image.as_raw(), image.width()),
            image,
            signature: OnceCell::new(),
        }
    }

    /// Whether the frame shows the same as the last one that was placed.
    pub fn unchanged(&self, frame: &Frame) -> bool {
        self.previous
            .as_ref()
            .is_some_and(|previous| same_picture(&previous.image, &frame.image))
    }

    /// Whether the page stayed where it was while something on it, such as an
    /// animation, changed.
    pub fn at_rest(&self, frame: &Frame) -> bool {
        let Some(previous) = self.comparable(frame) else {
            return false;
        };
        let pairs = previous.rows.iter().zip(&frame.rows);
        let (mut all, mut same) = (0, 0);
        for (before, now) in pairs.flat_map(|(a, b)| a.iter().zip(b)) {
            if !now.plain {
                all += 1;
                same += u32::from(before == now);
            }
        }
        same * 10 > all * 6
    }

    /// How far the content moved since the last placed frame. Quick, and also
    /// works on a page that is still gliding.
    pub fn shift(&self, frame: &Frame) -> Option<i64> {
        let previous = self.comparable(frame)?;
        vote(&previous.rows, &frame.rows, true, self.last_shift)
    }

    /// Slower than [`Self::shift`], for content without equal pieces.
    pub fn careful_shift(&self, frame: &Frame) -> Option<i64> {
        let previous = self.comparable(frame)?;
        let (before, now) = (previous.signature(), frame.signature());
        let forwards = self.last_shift.and_then(|s| u32::try_from(s).ok());
        find_shift(before, now, forwards)
            .map(|shift| shift as i64)
            .or_else(|| find_shift(now, before, None).map(|shift| -(shift as i64)))
    }

    /// Finds a frame anywhere in the result so far, as a shift from the last
    /// placed frame.
    pub fn find_again(&mut self, frame: &Frame) -> Option<i64> {
        self.comparable(frame)?;
        let map = self
            .map
            .get_or_insert_with(|| pieces(&self.canvas, self.width));
        vote(map, &frame.rows, false, None).map(|row| row - self.at as i64)
    }

    fn comparable(&self, frame: &Frame) -> Option<&Frame> {
        self.previous
            .as_ref()
            .filter(|p| p.image.dimensions() == frame.image.dimensions())
    }

    /// Adds what is new in a frame that moved by `shift`.
    pub fn place(&mut self, frame: Frame, shift: i64) -> Push {
        let Some(previous) = &self.previous else {
            return Push::NoOverlap;
        };
        let (top, bottom) = fixed_parts(&previous.rows, &frame.rows);
        let row = self.row_bytes();
        let (height, length) = (frame.length(), self.length() as usize);
        let pixels = frame.image.as_raw();
        let at = self.at as i64 + shift;
        let end = at + height as i64;

        // Fixed parts are cut off the old edge and come back with the new one.
        if end > length as i64 {
            let new = ((end - length as i64) as usize).min(height);
            let bottom = bottom.min(height - new);
            self.canvas.truncate((length - bottom) * row);
            let more = (new + bottom) * row;
            if self.canvas.capacity() < self.canvas.len() + more {
                // Doubling, as usual, would waste hundreds of megabytes on a
                // long page.
                self.canvas.reserve_exact(more + self.canvas.len() / 8);
            }
            self.canvas
                .extend_from_slice(&pixels[(height - new - bottom) * row..]);
        }
        if at < 0 {
            let new = (-at as usize).min(height);
            let top = top.min(height - new);
            self.canvas
                .splice(..top * row, pixels[..(new + top) * row].iter().copied());
        }
        if end > length as i64 || at < 0 {
            self.map = None;
        }
        self.at = at.max(0) as usize;
        self.last_shift = Some(shift);
        self.previous = Some(frame);
        let distance = shift.unsigned_abs() as u32;
        if shift < 0 {
            Push::Back(distance)
        } else {
            Push::Added(distance)
        }
    }

    /// Returns the joined image, or `None` if no frame was pushed.
    pub fn finish(mut self) -> Option<RgbaImage> {
        self.previous.take()?;
        self.canvas.shrink_to_fit();
        let height = self.length();
        let image = RgbaImage::from_raw(self.width, height, self.canvas)?;
        Some(match self.axis {
            Axis::Vertical => image,
            Axis::Horizontal => transpose(&image),
        })
    }

    fn row_bytes(&self) -> usize {
        self.width as usize * 4
    }
}

/// True when two frames show the same content. A blinking text cursor or a
/// similarly tiny change does not count as a difference.
pub fn same_picture(a: &RgbaImage, b: &RgbaImage) -> bool {
    if a.dimensions() != b.dimensions() {
        return false;
    }
    let pixels = u64::from(a.width()) * u64::from(a.height());
    let allowed = (pixels / 20_000).min(80);
    let mut different = 0;
    for (p, q) in a
        .as_raw()
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_raw().as_chunks::<4>().0)
    {
        if p != q && (0..3).any(|i| p[i].abs_diff(q[i]) > 6) {
            different += 1;
            if different > allowed {
                return false;
            }
        }
    }
    true
}

/// Swaps rows and columns.
pub fn transpose(image: &RgbaImage) -> RgbaImage {
    imageops::flip_horizontal(&imageops::rotate90(image))
}

fn signature(image: &RgbaImage) -> Vec<[f32; BUCKETS]> {
    let full = image.width();
    let width = without_scrollbar(full) as usize;
    let mut bucket_of = vec![0usize; width];
    let mut counts = [0f32; BUCKETS];
    for (x, bucket) in bucket_of.iter_mut().enumerate() {
        *bucket = x * BUCKETS / width;
        counts[*bucket] += 1.0;
    }
    image
        .as_raw()
        .chunks_exact(full as usize * 4)
        .map(|row| {
            let mut sums = [0u32; BUCKETS];
            for (pixel, &bucket) in row.as_chunks::<4>().0.iter().zip(&bucket_of) {
                sums[bucket] +=
                    (u32::from(pixel[0]) * 3 + u32::from(pixel[1]) * 6 + u32::from(pixel[2])) / 10;
            }
            let mut means = [0f32; BUCKETS];
            for i in 0..BUCKETS {
                if counts[i] > 0.0 {
                    means[i] = sums[i] as f32 / counts[i];
                }
            }
            means
        })
        .collect()
}

fn pieces(pixels: &[u8], width: u32) -> Vec<Row> {
    let used = without_scrollbar(width) as usize;
    let edge = |band: usize| band * used / BANDS * 4;
    pixels
        .chunks_exact(width as usize * 4)
        .map(|row| {
            std::array::from_fn(|band| {
                let part = &row[edge(band)..edge(band + 1)];
                let mut hasher = DefaultHasher::new();
                hasher.write(part);
                Piece {
                    hash: hasher.finish(),
                    plain: part.len() < 8 || part[4..] == part[..part.len() - 4],
                }
            })
        })
        .collect()
}

/// The movement most pieces agree on: `offset` where row `y` of `now` equals
/// row `y + offset` of `before`. With `in_place`, both show the same part of
/// the screen, so pieces that stayed where they were are left out.
fn vote(before: &[Row], now: &[Row], in_place: bool, expected: Option<i64>) -> Option<i64> {
    let mut places: HashMap<(usize, u64), Vec<usize>> = HashMap::new();
    for (y, row) in before.iter().enumerate() {
        for (band, piece) in row.iter().enumerate() {
            if !piece.plain {
                places.entry((band, piece.hash)).or_default().push(y);
            }
        }
    }
    // Offsets run from -now.len() to before.len().
    let base = now.len() as i64;
    let mut votes = vec![0f32; before.len() + now.len() + 1];
    let mut asked = 0;
    for (y, row) in now.iter().enumerate() {
        for (band, piece) in row.iter().enumerate() {
            if piece.plain || (in_place && before[y][band] == *piece) {
                continue;
            }
            asked += 1;
            let Some(found) = places.get(&(band, piece.hash)) else {
                continue;
            };
            if found.len() <= MAX_REPEATS {
                for &place in found {
                    votes[(place as i64 - y as i64 + base) as usize] += 1.0 / found.len() as f32;
                }
            }
        }
    }
    if in_place {
        votes[base as usize] = 0.0;
    }
    // Lines of a gliding page can be one pixel apart from each other.
    let score = |i: usize| {
        let near = |i: Option<usize>| i.and_then(|i| votes.get(i)).copied().unwrap_or(0.0);
        votes[i] + (near(i.checked_sub(1)) + near(i.checked_add(1))) / 2.0
    };
    let best = (0..votes.len()).map(score).fold(0.0, f32::max);
    if best < MIN_VOTES.max(asked as f32 * MIN_VOTE_SHARE) {
        return None;
    }
    // Repeating content matches in several places. Prefer the usual step.
    let near = (0..votes.len())
        .filter(|&i| score(i) >= best * 0.9)
        .map(|i| (i as i64 - base, score(i)))
        .min_by(|a, b| match expected {
            Some(step) => (a.0 - step).abs().cmp(&(b.0 - step).abs()),
            None => b.1.total_cmp(&a.1),
        })?
        .0;
    // Settle the last pixels by counting which pieces are really equal.
    let equal = |offset: i64| {
        let rows = now.iter().enumerate().filter_map(|(y, row)| {
            let other = usize::try_from(y as i64 + offset).ok()?;
            Some((y, row, before.get(other)?))
        });
        rows.map(|(y, row, other)| {
            (0..BANDS)
                .filter(|&b| !row[b].plain && row[b] == other[b])
                .filter(|&b| !in_place || before[y][b] != row[b])
                .count()
        })
        .sum::<usize>()
    };
    (near - 2..=near + 2)
        .filter(|&offset| !in_place || offset != 0)
        .max_by_key(|&offset| (equal(offset), -(offset - near).abs()))
}

/// Heights at the top and bottom to take from the newest frame, so that
/// anything fixed there, such as headers and floating buttons, appears once.
fn fixed_parts(before: &[Row], now: &[Row]) -> (usize, usize) {
    let zone = (now.len() as f32 * FIXED_ZONE) as usize;
    let still = |(a, b): &(&Row, &Row)| a == b;
    let pairs = || before.iter().zip(now);
    let top = pairs().take_while(still).count();
    let bottom = pairs().rev().take_while(still).count();
    (top.max(zone), bottom.max(zone))
}

fn without_scrollbar(width: u32) -> u32 {
    if width > SCROLLBAR_MARGIN * 8 {
        width - SCROLLBAR_MARGIN
    } else {
        width
    }
}

struct Candidate {
    shift: usize,
    score: f32,
    edges: u32,
}

fn find_shift(
    previous: &[[f32; BUCKETS]],
    current: &[[f32; BUCKETS]],
    expected: Option<u32>,
) -> Option<usize> {
    let height = previous.len();
    let equal = |a: f32, b: f32| (a - b).abs() <= TOLERANCE;
    let row_static = |y: &usize| (0..BUCKETS).all(|b| equal(previous[*y][b], current[*y][b]));

    let header = (0..height).take_while(row_static).count();
    if header == height {
        return None;
    }
    let footer = (0..height).rev().take_while(row_static).count();
    let end = height - footer;

    // Columns that did not change at all, such as a fixed sidebar, say nothing
    // about the movement.
    let moving: Vec<usize> = (0..BUCKETS)
        .filter(|&b| (header..end).any(|y| !equal(previous[y][b], current[y][b])))
        .collect();

    let edges = |rows: &[[f32; BUCKETS]]| -> Vec<[bool; BUCKETS]> {
        (0..height)
            .map(|y| {
                let mut row = [false; BUCKETS];
                if y > header {
                    for &b in &moving {
                        row[b] = !equal(rows[y][b], rows[y - 1][b]);
                    }
                }
                row
            })
            .collect()
    };
    let previous_edges = edges(previous);
    let current_edges = edges(current);

    let content = end - header;
    let min_overlap = (content / 12).max(8);
    if content <= min_overlap {
        return None;
    }
    let mut candidates = Vec::new();
    for shift in 1..=(content - min_overlap) {
        let mut total = 0u32;
        let mut matched = 0u32;
        // The first row's edges depend on what is above it, so skip it.
        for y in (header + 1)..(end - shift) {
            let (p, c) = (&previous[y + shift], &current[y]);
            let (pe, ce) = (&previous_edges[y + shift], &current_edges[y]);
            for &b in &moving {
                if pe[b] || ce[b] {
                    total += 1;
                    matched += u32::from(equal(p[b], c[b]));
                }
            }
        }
        if total >= MIN_EDGES {
            let score = matched as f32 / total as f32;
            if score >= MIN_SCORE {
                candidates.push(Candidate {
                    shift,
                    score,
                    edges: total,
                });
            }
        }
    }

    let best = candidates.iter().map(|c| c.score).fold(0.0, f32::max);
    // Repeating content, such as table rows, can match at several shifts.
    // Prefer the one closest to the last scroll step.
    candidates
        .into_iter()
        .filter(|c| c.score >= best - 0.02)
        .min_by_key(|c| match expected {
            Some(expected) => (c.shift.abs_diff(expected as usize) as u32, 0),
            None => (0, u32::MAX - c.edges),
        })
        .map(|c| c.shift)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{noise_page, paint_rect, view};
    use image::Rgba;

    fn stitch(axis: Axis, frames: &[RgbaImage]) -> (RgbaImage, Vec<Push>) {
        let mut stitcher = Stitcher::new(axis);
        let results = frames.iter().map(|f| stitcher.push(f)).collect();
        (stitcher.finish().unwrap(), results)
    }

    #[test]
    fn joins_vertical_frames_exactly() {
        let page = noise_page(400, 1500);
        let frames: Vec<_> = [0, 170, 390, 640, 900, 1200]
            .map(|y| view(&page, 0, y, 400, 300))
            .to_vec();
        let (result, pushes) = stitch(Axis::Vertical, &frames[..5]);
        assert_eq!(pushes[1..], [170, 220, 250, 260].map(Push::Added));
        assert!(result == view(&page, 0, 0, 400, 1200));
    }

    #[test]
    fn joins_horizontal_frames_exactly() {
        let page = noise_page(1600, 300);
        let frames: Vec<_> = [0, 210, 400, 777]
            .map(|x| view(&page, x, 0, 500, 300))
            .to_vec();
        let (result, pushes) = stitch(Axis::Horizontal, &frames);
        assert_eq!(pushes[1..], [210, 190, 377].map(Push::Added));
        assert!(result == view(&page, 0, 0, 1277, 300));
    }

    #[test]
    fn keeps_fixed_header_and_footer_once() {
        let page = noise_page(400, 1200);
        let decorate = |y| {
            let mut frame = view(&page, 0, y, 400, 400);
            paint_rect(&mut frame, 0, 0, 400, 50, Rgba([20, 40, 90, 255]));
            paint_rect(&mut frame, 0, 370, 400, 30, Rgba([90, 10, 10, 255]));
            frame
        };
        let frames = [0, 150, 300, 420].map(decorate);
        let (result, _) = stitch(Axis::Vertical, &frames);
        let mut expected = view(&page, 0, 0, 400, 820);
        paint_rect(&mut expected, 0, 0, 400, 50, Rgba([20, 40, 90, 255]));
        paint_rect(&mut expected, 0, 790, 400, 30, Rgba([90, 10, 10, 255]));
        assert!(result == expected);
    }

    #[test]
    fn a_fixed_sidebar_does_not_stop_matching() {
        let page = noise_page(600, 1200);
        let sidebar = noise_page(200, 400);
        let frames = [0, 140, 290].map(|y| {
            let mut frame = view(&page, 0, y, 600, 400);
            image::imageops::replace(&mut frame, &sidebar, 0, 0);
            frame
        });
        let (result, pushes) = stitch(Axis::Vertical, &frames);
        assert_eq!(pushes[1..], [140, 150].map(Push::Added));
        assert_eq!(result.height(), 690);
    }

    #[test]
    fn a_moving_scrollbar_does_not_stop_matching() {
        let page = noise_page(600, 1200);
        let frames = [0u32, 140, 290].map(|y| {
            let mut frame = view(&page, 0, y, 600, 400);
            paint_rect(&mut frame, 584, 0, 16, 400, Rgba([240, 240, 240, 255]));
            paint_rect(&mut frame, 586, y / 3, 12, 130, Rgba([90, 90, 90, 255]));
            frame
        });
        let (_, pushes) = stitch(Axis::Vertical, &frames);
        assert_eq!(pushes[1..], [140, 150].map(Push::Added));
    }

    #[test]
    fn reports_an_unmoved_frame_even_with_a_blinking_cursor() {
        let page = noise_page(800, 600);
        let mut second = page.clone();
        paint_rect(&mut second, 100, 100, 1, 18, Rgba([0, 0, 0, 255]));
        let (result, pushes) = stitch(Axis::Vertical, &[page.clone(), second]);
        assert_eq!(pushes[1], Push::Same);
        assert!(result == page);
    }

    #[test]
    fn ignores_a_frame_that_does_not_overlap_and_recovers() {
        let page = noise_page(400, 2000);
        let frames = [0, 900, 180].map(|y| view(&page, 0, y, 400, 300));
        let (result, pushes) = stitch(Axis::Vertical, &frames);
        assert_eq!(pushes[1..], [Push::NoOverlap, Push::Added(180)]);
        assert!(result == view(&page, 0, 0, 400, 480));
    }

    #[test]
    fn scrolling_back_and_forth_changes_nothing_but_adds_what_is_new() {
        let page = noise_page(400, 1500);
        let frames = [300, 400, 250, 100, 330, 520].map(|y| view(&page, 0, y, 400, 300));
        let (result, pushes) = stitch(Axis::Vertical, &frames);
        assert_eq!(
            pushes[1..],
            [
                Push::Added(100),
                Push::Back(150),
                Push::Back(150),
                Push::Added(230),
                Push::Added(190)
            ]
        );
        assert!(result == view(&page, 0, 100, 400, 720));
    }

    /// Lines of text, each drawn where `place` puts it, like a gliding page.
    fn lines(texts: &RgbaImage, place: impl Fn(u32) -> i64) -> RgbaImage {
        let mut frame = RgbaImage::from_pixel(400, 300, Rgba([255; 4]));
        for line in 0..texts.height() / 12 {
            let text = view(texts, 0, line * 12, 400, 12);
            image::imageops::replace(&mut frame, &text, 0, place(line));
        }
        frame
    }

    #[test]
    fn a_gliding_page_with_uneven_lines_is_followed() {
        let texts = noise_page(400, 600);
        let still = lines(&texts, |line| i64::from(line) * 26);
        // Half the lines have moved 57 pixels already, the others 56.
        let gliding = lines(&texts, |line| {
            i64::from(line) * 26 - 57 + i64::from(line % 2)
        });
        let mut stitcher = Stitcher::new(Axis::Vertical);
        stitcher.push(&still);
        let shift = stitcher.shift(&stitcher.frame(&gliding)).unwrap();
        assert!((56..=57).contains(&shift), "{shift}");
    }

    #[test]
    fn an_animation_beside_the_text_does_not_stop_matching() {
        let page = noise_page(600, 1200);
        let frames = [0u32, 140, 290].map(|y| {
            let mut frame = view(&page, 0, y, 600, 400);
            let advert = noise_page(260, 700);
            image::imageops::replace(&mut frame, &view(&advert, 0, y, 250, 300), 300, 40);
            // Every picture of the animation differs.
            for (x, _, pixel) in frame.enumerate_pixels_mut() {
                if (300..550).contains(&x) {
                    pixel.0[1] = pixel.0[1].wrapping_mul(y as u8 | 1).wrapping_add(x as u8);
                }
            }
            frame
        });
        let (result, pushes) = stitch(Axis::Vertical, &frames);
        assert_eq!(pushes[1..], [140, 150].map(Push::Added));
        assert_eq!(result.height(), 690);
    }

    #[test]
    fn a_floating_button_appears_once() {
        let page = noise_page(400, 1200);
        let button = noise_page(60, 40);
        let frames = [0, 25, 190, 300].map(|y| {
            let mut frame = view(&page, 0, y, 400, 400);
            image::imageops::replace(&mut frame, &button, 300, 340);
            frame
        });
        let (result, _) = stitch(Axis::Vertical, &frames);
        let mut expected = view(&page, 0, 0, 400, 700);
        image::imageops::replace(&mut expected, &button, 300, 640);
        assert!(result == expected);
    }

    #[test]
    fn a_lost_frame_is_found_anywhere_in_the_result() {
        let page = noise_page(400, 3000);
        let mut stitcher = Stitcher::new(Axis::Vertical);
        for y in (0..=1500).step_by(200) {
            stitcher.push(&view(&page, 0, y, 400, 300));
        }
        let far = stitcher.frame(&view(&page, 0, 2600, 400, 300));
        assert!(stitcher.shift(&far).is_none() && stitcher.find_again(&far).is_none());
        let known = stitcher.frame(&view(&page, 0, 330, 400, 300));
        assert!(stitcher.shift(&known).is_none());
        let shift = stitcher.find_again(&known).unwrap();
        assert_eq!(shift, 330 - 1400);
        stitcher.place(known, shift);
        assert_eq!(stitcher.length(), 1700);
        stitcher.push(&view(&page, 0, 500, 400, 300));
        assert!(stitcher.finish().unwrap() == view(&page, 0, 0, 400, 1700));
    }

    #[test]
    fn repeating_rows_follow_the_last_step() {
        // A unique top followed by identical 40 px table rows.
        let mut page = noise_page(400, 2000);
        let row = noise_page(400, 40);
        for y in (200..2000).step_by(40) {
            image::imageops::replace(&mut page, &row, 0, y);
        }
        let frames = [0, 130, 260, 390].map(|y| view(&page, 0, y, 400, 400));
        let (result, _) = stitch(Axis::Vertical, &frames);
        assert!(result == view(&page, 0, 0, 400, 790));
    }

    #[test]
    fn transposing_twice_changes_nothing() {
        let page = noise_page(70, 30);
        let once = transpose(&page);
        assert_eq!(once.get_pixel(3, 40), page.get_pixel(40, 3));
        assert!(transpose(&once) == page);
    }
}
