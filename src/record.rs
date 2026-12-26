//! Records part of the screen as an animated GIF or an MP4 video.

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use gif::{Encoder, Frame, Repeat};
use image::{RgbaImage, imageops};
use serde::{Deserialize, Serialize};

use crate::clip::Clip;
use crate::mp4::{LONG_SIDE, Mp4, SHORT_SIDE};
use crate::screen::{Region, Watch};
use crate::video::Track;

/// A picture that does not change is still written this often, so that players
/// can jump around in long quiet parts.
const LONGEST_STILL: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Format {
    Mp4,
    Gif,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Gif => "gif",
        }
    }

    pub fn of(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        [Self::Mp4, Self::Gif]
            .into_iter()
            .find(|f| f.extension() == extension)
    }

    /// GIF files grow quickly, so they get fewer pictures.
    fn fps(self) -> u32 {
        match self {
            Self::Mp4 => 30,
            Self::Gif => 10,
        }
    }
}

pub struct Recipe {
    pub monitor_id: u32,
    pub region: Region,
    pub format: Format,
    pub scale: f32,
    pub path: PathBuf,
}

/// Shared with the window while recording.
#[derive(Default)]
pub struct Progress {
    stop: AtomicBool,
    millis: AtomicU64,
}

impl Progress {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn time(&self) -> Duration {
        Duration::from_millis(self.millis.load(Ordering::Relaxed))
    }
}

/// Records until `progress` is told to stop. Blocks until the file is complete.
pub fn record(recipe: Recipe, progress: &Progress) -> Result<Clip, String> {
    let fps = recipe.format.fps();
    // Made first, so that the file goes away if anything fails.
    let mut clip = Clip::new(recipe.path, recipe.format, Duration::ZERO, None);
    let mut watch = Watch::start(recipe.monitor_id, recipe.region, fps)?;
    let mut screen = watch.first()?;
    let size = film_size(screen.dimensions(), recipe.scale, recipe.format);
    // Encoding runs beside grabbing, so that neither waits for the other.
    let (send, pictures) = sync_channel(2);
    let (path, format) = (clip.path(), recipe.format);
    let (length, track) = thread::scope(|scope| {
        let writer = scope.spawn(move || write(path, format, size, &pictures));
        let start = Instant::now();
        let tick = Duration::from_secs(1) / fps;
        let mut next = start;
        let mut pointer = watch.pointer();
        let mut changed = true;
        while !progress.stop.load(Ordering::Relaxed) {
            let picture = changed.then(|| {
                let mut picture = screen.clone();
                if let Some(at) = pointer {
                    draw_pointer(&mut picture, at, watch.pointer_scale());
                }
                fit(picture, size)
            });
            let now = start.elapsed();
            if send.send((picture, now)).is_err() {
                // The writer gave up; its result says why.
                break;
            }
            let millis = now.as_millis() as u64;
            progress.millis.store(millis, Ordering::Relaxed);

            next = (next + tick).max(Instant::now());
            thread::sleep(next.saturating_duration_since(Instant::now()));
            changed = false;
            match watch.newest() {
                Ok(picture) => {
                    screen = picture;
                    changed = true;
                }
                Err(TryRecvError::Empty) => {}
                // Keep what there is, for example when a monitor is unplugged.
                Err(TryRecvError::Disconnected) => break,
            }
            let moved = watch.pointer();
            changed |= moved != pointer;
            pointer = moved;
        }
        let _ = send.send((None, start.elapsed()));
        drop(send);
        writer
            .join()
            .unwrap_or_else(|_| Err("The recording could not be written.".into()))
    })?;
    (clip.length, clip.track) = (length, track);
    Ok(clip)
}

/// Takes pictures, or `None` where nothing changed, until the sender is gone.
fn write(
    path: &Path,
    format: Format,
    size: (u32, u32),
    pictures: &Receiver<(Option<RgbaImage>, Duration)>,
) -> Result<(Duration, Option<Track>), String> {
    let mut film = Film::new(open(path, format, size)?);
    let mut end = Duration::ZERO;
    for (picture, at) in pictures {
        match picture {
            Some(picture) => film.show(picture, at)?,
            None => film.wait(at)?,
        }
        end = at;
    }
    Ok((end, film.finish(end)?))
}

/// The size of the finished recording for a screen area of `size`.
fn film_size((width, height): (u32, u32), scale: f32, format: Format) -> (u32, u32) {
    let (long, short) = (width.max(height) as f32, width.min(height) as f32);
    let scale = match format {
        Format::Mp4 => scale
            .min(LONG_SIDE as f32 / long)
            .min(SHORT_SIDE as f32 / short),
        Format::Gif => scale.min(f32::from(u16::MAX) / long),
    };
    let side = |length: u32| {
        let length = (length as f32 * scale).round() as u32;
        match format {
            // Video needs even sides, and players dislike tiny pictures.
            Format::Mp4 => (length & !1).max(16),
            Format::Gif => length.max(1),
        }
    };
    (side(width), side(height))
}

fn fit(picture: RgbaImage, (width, height): (u32, u32)) -> RgbaImage {
    let (w, h) = picture.dimensions();
    if (w, h) == (width, height) {
        picture
    } else if (width..=width + 1).contains(&w) && (height..=height + 1).contains(&h) {
        // One pixel over: cutting it off keeps everything sharp.
        imageops::crop_imm(&picture, 0, 0, width, height).to_image()
    } else {
        imageops::thumbnail(&picture, width, height)
    }
}

/// An arrow with its tip at `(x, y)`, for systems that leave it out.
fn draw_pointer(picture: &mut RgbaImage, (x, y): (f32, f32), scale: f32) {
    use tiny_skia::{FillRule, Paint, PathBuilder, PixmapMut, Stroke, Transform};

    let (width, height) = picture.dimensions();
    let Some(mut canvas) = PixmapMut::from_bytes(picture, width, height) else {
        return;
    };
    let mut arrow = PathBuilder::new();
    arrow.move_to(0.0, 0.0);
    for (x, y) in [
        (0.0, 17.0),
        (4.0, 13.2),
        (6.6, 19.2),
        (9.2, 18.0),
        (6.6, 12.2),
        (12.0, 12.2),
    ] {
        arrow.line_to(x, y);
    }
    arrow.close();
    let Some(arrow) = arrow.finish() else {
        return;
    };
    let place = Transform::from_scale(scale, scale).post_translate(x, y);
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color_rgba8(255, 255, 255, 255);
    canvas.fill_path(&arrow, &paint, FillRule::Winding, place, None);
    paint.set_color_rgba8(0, 0, 0, 255);
    canvas.stroke_path(&arrow, &paint, &Stroke::default(), place, None);
}

/// A file that takes pictures one after the other.
pub trait Reel {
    /// Adds a picture that stays on screen until `until`, counted from the start.
    fn add(&mut self, picture: &RgbaImage, until: Duration) -> Result<(), String>;
    /// Videos come with a list of where everything is.
    fn finish(self: Box<Self>) -> Result<Option<Track>, String>;
}

pub fn open(path: &Path, format: Format, size: (u32, u32)) -> Result<Box<dyn Reel>, String> {
    Ok(match format {
        Format::Mp4 => Box::new(Mp4::create(path, size, format.fps())?),
        Format::Gif => Box::new(Gif::create(path, size)?),
    })
}

/// Writes a picture once it is known how long it stayed on screen.
struct Film {
    reel: Box<dyn Reel>,
    current: Option<(RgbaImage, Duration)>,
}

impl Film {
    fn new(reel: Box<dyn Reel>) -> Self {
        Self {
            reel,
            current: None,
        }
    }

    fn show(&mut self, picture: RgbaImage, at: Duration) -> Result<(), String> {
        if let Some((current, _)) = &self.current {
            if *current == picture {
                return self.wait(at);
            }
            self.reel.add(current, at)?;
        }
        self.current = Some((picture, at));
        Ok(())
    }

    /// Nothing changed.
    fn wait(&mut self, at: Duration) -> Result<(), String> {
        if let Some((current, since)) = &mut self.current
            && at.saturating_sub(*since) >= LONGEST_STILL
        {
            self.reel.add(current, at)?;
            *since = at;
        }
        Ok(())
    }

    fn finish(mut self, at: Duration) -> Result<Option<Track>, String> {
        let (current, _) = self.current.take().ok_or("Nothing was recorded.")?;
        self.reel.add(&current, at)?;
        self.reel.finish()
    }
}

impl Reel for Mp4 {
    fn add(&mut self, picture: &RgbaImage, until: Duration) -> Result<(), String> {
        Mp4::add(self, picture, until)
    }

    fn finish(self: Box<Self>) -> Result<Option<Track>, String> {
        Mp4::finish(*self).map(Some)
    }
}

struct Gif {
    encoder: Encoder<BufWriter<File>>,
    before: Option<RgbaImage>,
    /// Hundredths of a second written so far.
    ended: u64,
}

impl Gif {
    fn create(path: &Path, (width, height): (u32, u32)) -> Result<Self, String> {
        let file = BufWriter::new(File::create(path).map_err(|e| e.to_string())?);
        let mut encoder =
            Encoder::new(file, width as u16, height as u16, &[]).map_err(|e| e.to_string())?;
        encoder
            .set_repeat(Repeat::Infinite)
            .map_err(|e| e.to_string())?;
        Ok(Self {
            encoder,
            before: None,
            ended: 0,
        })
    }
}

impl Reel for Gif {
    fn add(&mut self, picture: &RgbaImage, until: Duration) -> Result<(), String> {
        let end = (until.as_millis() as u64 + 5) / 10;
        let delay = end.saturating_sub(self.ended).clamp(1, u16::MAX.into()) as u16;
        // Only the part that changed is stored, with unchanged pixels left out.
        let (left, top, mut part) = match &self.before {
            Some(before) => {
                let (left, top, width, height) = changed_area(before, picture);
                let mut part = imageops::crop_imm(picture, left, top, width, height).to_image();
                for (x, y, pixel) in part.enumerate_pixels_mut() {
                    if before.get_pixel(left + x, top + y) == pixel {
                        pixel.0 = [0; 4];
                    }
                }
                (left, top, part)
            }
            None => (0, 0, picture.clone()),
        };
        let (width, height) = part.dimensions();
        let mut frame = Frame::from_rgba_speed(width as u16, height as u16, &mut part, 10);
        (frame.left, frame.top, frame.delay) = (left as u16, top as u16, delay);
        self.encoder
            .write_frame(&frame)
            .map_err(|e| e.to_string())?;
        self.ended += u64::from(delay);
        self.before = Some(picture.clone());
        Ok(())
    }

    fn finish(self: Box<Self>) -> Result<Option<Track>, String> {
        use std::io::Write;
        self.encoder
            .into_inner()
            .map_err(|e| e.to_string())?
            .flush()
            .map_err(|e| e.to_string())?;
        Ok(None)
    }
}

/// Left, top, width and height of everything that differs; one pixel if
/// nothing does, because a GIF picture cannot be empty.
fn changed_area(before: &RgbaImage, after: &RgbaImage) -> (u32, u32, u32, u32) {
    let row_length = after.width() as usize * 4;
    let mut rows = before
        .as_raw()
        .chunks_exact(row_length)
        .zip(after.as_raw().chunks_exact(row_length))
        .zip(0u32..)
        .filter(|((a, b), _)| a != b)
        .peekable();
    let Some(&(_, top)) = rows.peek() else {
        return (0, 0, 1, 1);
    };
    let (mut left, mut right, mut bottom) = (after.width(), 0, top);
    for ((a, b), y) in rows {
        let differs = |x: &u32| {
            let at = *x as usize * 4;
            a[at..at + 4] != b[at..at + 4]
        };
        left = (0..left).find(differs).unwrap_or(left);
        right = (right..after.width()).rev().find(differs).unwrap_or(right);
        bottom = y;
    }
    (left, top, right + 1 - left, bottom + 1 - top)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use image::Rgba;

    use super::*;

    const RED: Rgba<u8> = Rgba([220, 20, 20, 255]);
    const WHITE: Rgba<u8> = Rgba([255; 4]);

    fn seconds(s: f32) -> Duration {
        Duration::from_secs_f32(s)
    }

    #[derive(Clone, Default)]
    struct Notes(Rc<RefCell<Vec<(u8, u128)>>>);

    impl Reel for Notes {
        fn add(&mut self, picture: &RgbaImage, until: Duration) -> Result<(), String> {
            let note = (picture.get_pixel(0, 0)[0], until.as_millis());
            self.0.borrow_mut().push(note);
            Ok(())
        }
        fn finish(self: Box<Self>) -> Result<Option<Track>, String> {
            Ok(None)
        }
    }

    #[test]
    fn equal_pictures_are_written_once() {
        let notes = Notes::default();
        let mut film = Film::new(Box::new(notes.clone()));
        for (shade, at) in [(1, 0.0), (1, 0.1), (2, 0.2), (1, 0.5)] {
            let picture = RgbaImage::from_pixel(2, 2, Rgba([shade, 0, 0, 255]));
            film.show(picture, seconds(at)).unwrap();
        }
        film.wait(seconds(9.0)).unwrap();
        film.wait(seconds(11.0)).unwrap();
        film.finish(seconds(12.0)).unwrap();
        assert_eq!(
            *notes.0.borrow(),
            [(1, 200), (2, 500), (1, 11_000), (1, 12_000)]
        );
    }

    #[test]
    fn a_gif_plays_back_what_was_shown() {
        let path = std::env::temp_dir().join(format!("awesome-test-{}.gif", std::process::id()));
        let first = RgbaImage::from_pixel(40, 30, WHITE);
        let mut second = first.clone();
        for (x, y) in [(10, 5), (12, 5), (20, 9)] {
            second.put_pixel(x, y, RED);
        }
        let shown = [&first, &second, &second, &first];
        let mut gif = Box::new(Gif::create(&path, (40, 30)).unwrap());
        for (picture, until) in shown.iter().zip([0.5, 0.75, 1.0, 1.35]) {
            gif.add(picture, seconds(until)).unwrap();
        }
        gif.finish().unwrap();

        let mut options = gif::DecodeOptions::new();
        options.set_color_output(gif::ColorOutput::RGBA);
        let mut decoder = options.read_info(File::open(&path).unwrap()).unwrap();
        let mut canvas = RgbaImage::new(40, 30);
        let mut delays = Vec::new();
        let mut sizes = Vec::new();
        for expected in shown {
            let frame = decoder.read_next_frame().unwrap().unwrap();
            delays.push(frame.delay);
            sizes.push((frame.width, frame.height));
            for (i, pixel) in frame.buffer.chunks(4).enumerate() {
                let (x, y) = (
                    i as u32 % u32::from(frame.width),
                    i as u32 / u32::from(frame.width),
                );
                if pixel[3] > 0 {
                    let place = (u32::from(frame.left) + x, u32::from(frame.top) + y);
                    canvas.put_pixel(place.0, place.1, Rgba(pixel.try_into().unwrap()));
                }
            }
            assert!(canvas == *expected);
        }
        std::fs::remove_file(&path).unwrap();
        assert_eq!(delays, [50, 25, 25, 35]);
        assert_eq!(sizes, [(40, 30), (11, 5), (1, 1), (11, 5)]);
    }

    #[test]
    fn sizes_suit_the_format() {
        assert_eq!(film_size((801, 601), 1.0, Format::Mp4), (800, 600));
        assert_eq!(film_size((801, 601), 1.0, Format::Gif), (801, 601));
        assert_eq!(film_size((800, 600), 0.5, Format::Gif), (400, 300));
        assert_eq!(film_size((5120, 2880), 1.0, Format::Mp4), (3840, 2160));
        assert_eq!(film_size((1440, 2560), 1.0, Format::Mp4), (1440, 2560));
        assert_eq!(film_size((9, 300), 1.0, Format::Mp4), (16, 300));
    }

    #[test]
    fn cutting_one_pixel_keeps_the_rest_as_it_was() {
        let mut picture = RgbaImage::from_pixel(21, 11, WHITE);
        picture.put_pixel(7, 3, RED);
        let cut = fit(picture, (20, 10));
        assert_eq!(cut.dimensions(), (20, 10));
        assert_eq!(*cut.get_pixel(7, 3), RED);
        assert_eq!(*cut.get_pixel(8, 3), WHITE);
    }

    #[test]
    fn the_pointer_is_drawn_and_may_hang_over_the_edge() {
        let mut picture = RgbaImage::from_pixel(40, 40, RED);
        draw_pointer(&mut picture, (10.0, 10.0), 1.0);
        assert_eq!(*picture.get_pixel(13, 20), WHITE);
        assert_eq!(*picture.get_pixel(5, 5), RED);
        draw_pointer(&mut picture, (-8.0, -8.0), 1.0);
        draw_pointer(&mut picture, (39.0, 39.0), 2.0);
    }
}
