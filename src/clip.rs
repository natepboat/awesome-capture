//! A finished recording: look at any moment, and add marks to it.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use image::{Rgba, RgbaImage};

use crate::export;
use crate::markup::{Mark, Overlay, Watermark};
use crate::mp4;
use crate::record::{Format, open};
use crate::text::Typeface;
use crate::video::{self, Track};

/// Marks may appear or go this much too early or late, which nobody sees.
const SLACK: Duration = Duration::from_millis(15);
/// Behind GIF files with see-through parts.
const WHITE: Rgba<u8> = Rgba([255; 4]);

/// Work on a whole recording, shared with the window meanwhile.
#[derive(Default)]
pub struct Work {
    percent: AtomicU32,
    cancelled: AtomicBool,
}

impl Work {
    pub fn percent(&self) -> u32 {
        self.percent.load(Ordering::Relaxed)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}

/// What came out of [`Clip::frames`].
pub struct Frames {
    pub folder: PathBuf,
    pub count: usize,
    /// False if it was cancelled.
    pub complete: bool,
}

/// A recording in a temporary file, which is deleted with this, or a video of
/// the user, which is never changed.
pub struct Clip {
    path: PathBuf,
    temporary: bool,
    format: Format,
    pub(crate) length: Duration,
    pub(crate) track: Option<Track>,
}

impl Drop for Clip {
    fn drop(&mut self) {
        if self.temporary {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

impl Clip {
    pub fn new(path: PathBuf, format: Format, length: Duration, track: Option<Track>) -> Self {
        Self {
            path,
            temporary: true,
            format,
            length,
            track,
        }
    }

    /// The kind of video this file has, judging by its name.
    pub fn kind(path: &Path) -> Option<Format> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        match extension.as_str() {
            "mp4" | "m4v" | "mov" => Some(Format::Mp4),
            "gif" => Some(Format::Gif),
            _ => None,
        }
    }

    /// A video of the user, which stays where it is.
    pub fn open(path: &Path, format: Format) -> Result<Self, String> {
        let (length, track) = match format {
            Format::Mp4 => {
                let track = Track::read(path)?;
                (track.length(), Some(track))
            }
            Format::Gif => (GifPlayer::length(path)?, None),
        };
        Ok(Self {
            path: path.into(),
            temporary: false,
            format,
            length,
            track,
        })
    }

    /// Whether saving there would write over what this reads from.
    pub fn is_at(&self, path: &Path) -> bool {
        let real = |path: &Path| std::fs::canonicalize(path).ok();
        real(path).is_some_and(|path| real(&self.path) == Some(path))
    }

    /// GIF files can also hold just a picture.
    pub fn is_still(&self) -> bool {
        self.format == Format::Gif
            && GifPlayer::open(&self.path).is_ok_and(|mut player| {
                let _ = player.next(Duration::ZERO);
                matches!(player.next(Duration::ZERO), Ok(None))
            })
    }

    /// A name to offer for saving, without the ending.
    pub fn new_name(&self) -> String {
        match self.path.file_stem() {
            Some(name) if !self.temporary => format!("{}-edited", name.to_string_lossy()),
            _ => "recording".into(),
        }
    }

    pub fn has_sound(&self) -> bool {
        self.track.as_ref().is_some_and(Track::has_sound)
    }

    /// A place for a recording that no other one uses.
    pub fn new_path(format: Format) -> PathBuf {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "awesome-capture-{}-{}.{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed),
            format.extension()
        );
        std::env::temp_dir().join(name)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn format(&self) -> Format {
        self.format
    }

    pub fn length(&self) -> Duration {
        self.length
    }

    pub fn picture_at(&self, time: Duration) -> Result<RgbaImage, String> {
        let time = time.min(self.length.saturating_sub(Duration::from_millis(20)));
        self.play(time)?
            .next(time)?
            .map(|(picture, _)| picture)
            .ok_or_else(|| "The recording has no picture there.".into())
    }

    /// Hands over every picture from `from` on, with the time it appears, until
    /// the end or until `show` returns false.
    pub fn each_picture(
        &self,
        from: Duration,
        mut show: impl FnMut(RgbaImage, Duration) -> bool,
    ) -> Result<(), String> {
        let mut player = self.play(from)?;
        let mut appears = from;
        while let Some((picture, until)) = player.next(from)? {
            if !show(picture, appears) {
                break;
            }
            appears = until;
        }
        Ok(())
    }

    /// A copy with each mark painted on while it should show, and the watermark
    /// on every picture.
    pub fn painted(
        &self,
        marks: &[Mark],
        watermark: Option<&Watermark>,
        typeface: &Typeface,
        work: &Work,
    ) -> Result<Self, String> {
        // Made before the reel, so that the file is closed when it is deleted
        // because something failed.
        let mut result = Self::new(
            Self::new_path(self.format),
            self.format,
            Duration::ZERO,
            None,
        );
        let mut reel = None;
        self.each_painted(marks, watermark, typeface, work, |picture, _, until| {
            let reel = match &mut reel {
                Some(reel) => reel,
                None => reel.insert(open(&result.path, self.format, picture.dimensions())?),
            };
            result.length = until;
            reel.add(picture, until)
        })?;
        if work.cancelled() {
            return Err("Stopped. Nothing was saved.".into());
        }
        result.track = reel.ok_or("The recording is empty.")?.finish()?;
        if self.has_sound() {
            mp4::add_sound(&result.path, &self.path)?;
            result.track = Some(Track::read(&result.path)?);
        }
        Ok(result)
    }

    /// Saves pictures, painted in the same way, into a new folder inside
    /// `parent`: one after each `gap`, or every single one without a gap. The
    /// names tell the order and the time.
    pub fn frames(
        &self,
        parent: &Path,
        gap: Option<Duration>,
        marks: &[Mark],
        watermark: Option<&Watermark>,
        typeface: &Typeface,
        work: &Work,
    ) -> Result<Frames, String> {
        let folder = new_folder(parent)?;
        let mut count = 0;
        let mut save = |picture: &RgbaImage, at: Duration| {
            count += 1;
            let name = format!("frame-{count:05}-at-{:.2}s.png", at.as_secs_f32());
            export::save_quickly(picture, &folder.join(name))
        };
        let mut due = Duration::ZERO;
        self.each_painted(marks, watermark, typeface, work, |picture, from, until| {
            let Some(gap) = gap else {
                return save(picture, from);
            };
            // A picture that stays for long is due more than once.
            while due < until && !work.cancelled() {
                save(picture, due)?;
                due += gap;
            }
            Ok(())
        })?;
        Ok(Frames {
            folder,
            count,
            complete: !work.cancelled(),
        })
    }

    /// Calls `take` with every picture, from when and until when it shows, until
    /// the end or until the work is cancelled.
    fn each_painted(
        &self,
        marks: &[Mark],
        watermark: Option<&Watermark>,
        typeface: &Typeface,
        work: &Work,
        mut take: impl FnMut(&RgbaImage, Duration, Duration) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut changes: Vec<Duration> = marks
            .iter()
            .filter_map(|mark| mark.span)
            .flat_map(|(start, end)| [start, end])
            .map(|seconds| Duration::from_secs_f32(seconds.max(0.0)))
            .collect();
        changes.sort();
        let mut overlay: Option<(Vec<&Mark>, Overlay)> = None;
        let mut player = self.play(Duration::ZERO)?;
        let mut from = Duration::ZERO;
        while let Some((picture, until)) = player.next(Duration::ZERO)? {
            // A picture can stay for seconds while marks come and go.
            while from < until {
                if work.cancelled() {
                    return Ok(());
                }
                let next = changes
                    .iter()
                    .find(|&&change| change > from + SLACK && change + SLACK < until);
                let to = next.copied().unwrap_or(until);
                let middle = (from + to).as_secs_f32() / 2.0;
                let shown: Vec<_> = marks.iter().filter(|m| m.shown_at(middle)).collect();
                let overlay = match &mut overlay {
                    Some((painted, overlay)) if *painted == shown => overlay,
                    other => {
                        let new = Overlay::new(picture.dimensions(), &shown, watermark, typeface);
                        &mut other.insert((shown, new)).1
                    }
                };
                let mut painted = picture.clone();
                overlay.paint(&mut painted);
                take(&painted, from, to)?;
                from = to;
            }
            let done = until.as_secs_f32() / self.length.as_secs_f32().max(0.001);
            work.percent
                .store((done * 100.0).min(100.0) as u32, Ordering::Relaxed);
        }
        Ok(())
    }

    fn play(&self, from: Duration) -> Result<Player<'_>, String> {
        Ok(match &self.track {
            Some(track) => Player::Mp4(Box::new(video::Player::open(&self.path, track, from)?)),
            None => Player::Gif(Box::new(GifPlayer::open(&self.path)?)),
        })
    }
}

/// Never one that exists, so that nothing is overwritten.
fn new_folder(parent: &Path) -> Result<PathBuf, String> {
    let mut number = 1;
    loop {
        let folder = parent.join(match number {
            1 => "recording-frames".to_string(),
            _ => format!("recording-frames-{number}"),
        });
        match std::fs::create_dir(&folder) {
            Ok(()) => return Ok(folder),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => number += 1,
            Err(e) => return Err(format!("Could not make {}: {e}", folder.display())),
        }
    }
}

enum Player<'a> {
    Mp4(Box<video::Player<'a>>),
    Gif(Box<GifPlayer>),
}

impl Player<'_> {
    /// The next picture that is still shown after `after`, and until when.
    fn next(&mut self, after: Duration) -> Result<Option<(RgbaImage, Duration)>, String> {
        match self {
            Self::Mp4(player) => player.next(after),
            Self::Gif(player) => player.next(after),
        }
    }
}

struct GifPlayer {
    decoder: gif::Decoder<BufReader<File>>,
    canvas: RgbaImage,
    time: Duration,
    /// What to do with the last frame before the next one is drawn.
    leaving: Option<Leaving>,
}

enum Leaving {
    Clear(gif::Frame<'static>),
    Restore(RgbaImage),
}

impl GifPlayer {
    fn decoder(path: &Path, skip: bool) -> Result<gif::Decoder<BufReader<File>>, String> {
        let file = File::open(path).map_err(|e| e.to_string())?;
        let mut options = gif::DecodeOptions::new();
        options.set_color_output(gif::ColorOutput::RGBA);
        options.skip_frame_decoding(skip);
        options
            .read_info(BufReader::new(file))
            .map_err(|e| format!("Could not read the GIF file: {e}"))
    }

    fn open(path: &Path) -> Result<Self, String> {
        let decoder = Self::decoder(path, false)?;
        let size = (decoder.width().into(), decoder.height().into());
        Ok(Self {
            canvas: RgbaImage::from_pixel(size.0, size.1, WHITE),
            decoder,
            time: Duration::ZERO,
            leaving: None,
        })
    }

    fn length(path: &Path) -> Result<Duration, String> {
        let mut decoder = Self::decoder(path, true)?;
        let mut length = Duration::ZERO;
        while let Some(frame) = decoder.next_frame_info().map_err(|e| e.to_string())? {
            length += stay(frame);
        }
        Ok(length)
    }

    fn next(&mut self, after: Duration) -> Result<Option<(RgbaImage, Duration)>, String> {
        while let Some(frame) = self.decoder.read_next_frame().map_err(|e| e.to_string())? {
            match self.leaving.take() {
                Some(Leaving::Clear(last)) => fill(&mut self.canvas, &last, |_| Some(WHITE)),
                Some(Leaving::Restore(before)) => self.canvas = before,
                None => {}
            }
            self.leaving = match frame.dispose {
                gif::DisposalMethod::Background => Some(Leaving::Clear(gif::Frame {
                    buffer: Default::default(),
                    ..frame.clone()
                })),
                gif::DisposalMethod::Previous => Some(Leaving::Restore(self.canvas.clone())),
                _ => None,
            };
            let pixels = frame.buffer.as_chunks::<4>().0;
            // See-through means unchanged.
            fill(&mut self.canvas, frame, |i| {
                pixels.get(i).filter(|p| p[3] > 0).map(|p| Rgba(*p))
            });
            self.time += stay(frame);
            if self.time > after {
                return Ok(Some((self.canvas.clone(), self.time)));
            }
        }
        Ok(None)
    }
}

/// Browsers show frames without a time for this long.
fn stay(frame: &gif::Frame) -> Duration {
    let hundredths = if frame.delay == 0 { 10 } else { frame.delay };
    Duration::from_millis(u64::from(hundredths) * 10)
}

/// Sets the pixels in the area of a frame, as far as it is inside the canvas.
fn fill(canvas: &mut RgbaImage, frame: &gif::Frame, color: impl Fn(usize) -> Option<Rgba<u8>>) {
    let (left, top) = (u32::from(frame.left), u32::from(frame.top));
    let mut i = 0;
    for y in 0..u32::from(frame.height) {
        for x in 0..u32::from(frame.width) {
            if let Some(color) = color(i)
                && let Some(pixel) = canvas.get_pixel_mut_checked(left + x, top + y)
            {
                *pixel = color;
            }
            i += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markup::{Point, Shape};

    const COLORS: [[u8; 4]; 3] = [[200, 30, 30, 255], [30, 200, 30, 255], [30, 30, 200, 255]];

    fn clip(format: Format) -> Clip {
        let path = Clip::new_path(format);
        let mut reel = open(&path, format, (64, 48)).unwrap();
        for (color, until) in COLORS.iter().zip([1000, 1500, 3000]) {
            let picture = RgbaImage::from_pixel(64, 48, Rgba(*color));
            reel.add(&picture, Duration::from_millis(until)).unwrap();
        }
        let track = reel.finish().unwrap();
        Clip::new(path, format, Duration::from_secs(3), track)
    }

    fn close(pixel: &Rgba<u8>, color: [u8; 4]) -> bool {
        pixel.0.iter().zip(color).all(|(a, b)| a.abs_diff(b) < 14)
    }

    #[test]
    fn any_moment_can_be_looked_at() {
        for format in [Format::Mp4, Format::Gif] {
            let clip = clip(format);
            for (millis, color) in [(0, 0), (990, 0), (1010, 1), (1499, 1), (2000, 2), (9000, 2)] {
                let picture = clip.picture_at(Duration::from_millis(millis)).unwrap();
                let pixel = picture.get_pixel(30, 20);
                assert!(close(pixel, COLORS[color]), "{format:?} {millis} {pixel:?}");
            }
        }
    }

    #[test]
    fn playing_shows_every_picture_when_it_is_due() {
        for format in [Format::Mp4, Format::Gif] {
            let mut seen = Vec::new();
            let from = Duration::from_millis(1200);
            clip(format)
                .each_picture(from, |picture, at| {
                    seen.push((at.as_millis(), *picture.get_pixel(30, 20)));
                    true
                })
                .unwrap();
            assert_eq!(seen.iter().map(|s| s.0).collect::<Vec<_>>(), [1200, 1500]);
            assert!(close(&seen[0].1, COLORS[1]) && close(&seen[1].1, COLORS[2]));
        }
    }

    fn square(at: f32, span: Option<(f32, f32)>) -> Mark {
        Mark {
            shape: Shape::Rectangle,
            a: Point::new(at, 4.0),
            b: Point::new(at + 24.0, 28.0),
            color: [250, 250, 250, 255],
            stroke: 2.0,
            filled: true,
            text_size: 20.0,
            lettering: Default::default(),
            span,
        }
    }

    #[test]
    fn marks_show_only_in_their_own_time_and_the_timing_is_kept() {
        // The second one comes and goes while the last picture stands still.
        let marks = [square(4.0, None), square(36.0, Some((1.7, 2.4)))];
        for format in [Format::Mp4, Format::Gif] {
            let clip = clip(format);
            let work = Work::default();
            let painted = clip
                .painted(&marks, None, &Typeface::load(), &work)
                .unwrap();
            assert_eq!(work.percent(), 100);
            assert_eq!(painted.length(), clip.length());
            for (millis, color, second) in [
                (500, 0, false),
                (1200, 1, false),
                (1660, 2, false),
                (1740, 2, true),
                (2350, 2, true),
                (2450, 2, false),
                (2900, 2, false),
            ] {
                let picture = painted.picture_at(Duration::from_millis(millis)).unwrap();
                let white = [250, 250, 250, 255];
                let name = format!("{format:?} at {millis}");
                assert!(close(picture.get_pixel(16, 16), white), "{name}");
                assert!(close(picture.get_pixel(10, 42), COLORS[color]), "{name}");
                let there = if second { white } else { COLORS[color] };
                assert!(close(picture.get_pixel(48, 16), there), "{name}");
            }
        }
    }

    #[test]
    fn every_frame_becomes_a_picture_in_a_folder_of_its_own() {
        let parent = std::env::temp_dir().join(format!("awesome-frames-{}", std::process::id()));
        std::fs::create_dir_all(&parent).unwrap();
        let marks = [square(36.0, Some((1.7, 2.4)))];
        for (format, folder) in [
            (Format::Mp4, "recording-frames"),
            (Format::Gif, "recording-frames-2"),
        ] {
            let frames = clip(format)
                .frames(
                    &parent,
                    None,
                    &marks,
                    None,
                    &Typeface::load(),
                    &Work::default(),
                )
                .unwrap();
            assert!(frames.complete && frames.folder == parent.join(folder));
            let mut names: Vec<_> = std::fs::read_dir(&frames.folder)
                .unwrap()
                .map(|file| file.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            // Three pictures, and the last one with and without the mark.
            let times = ["0.00", "1.00", "1.50", "1.70", "2.40"];
            let expected: Vec<_> = (1..)
                .zip(times)
                .map(|(i, time)| format!("frame-{i:05}-at-{time}s.png"))
                .collect();
            assert_eq!(names, expected);
            assert_eq!(frames.count, 5);
            let marked = image::open(frames.folder.join(&names[3]))
                .unwrap()
                .to_rgba8();
            assert!(close(marked.get_pixel(48, 16), [250, 250, 250, 255]));
            assert!(close(marked.get_pixel(10, 42), COLORS[2]));
        }
        let work = Work::default();
        work.cancel();
        let typeface = Typeface::load();
        let clip = clip(Format::Gif);
        let frames = clip
            .frames(&parent, None, &marks, None, &typeface, &work)
            .unwrap();
        assert!(!frames.complete && frames.count == 0);
        assert!(clip.painted(&marks, None, &typeface, &work).is_err());
        std::fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn frames_can_be_saved_at_even_times() {
        let parent = std::env::temp_dir().join(format!("awesome-gaps-{}", std::process::id()));
        std::fs::create_dir_all(&parent).unwrap();
        let typeface = Typeface::load();
        let clip = clip(Format::Gif);
        let save = |seconds| {
            let gap = Some(Duration::from_secs_f32(seconds));
            let frames = clip
                .frames(&parent, gap, &[], None, &typeface, &Work::default())
                .unwrap();
            let mut names: Vec<_> = std::fs::read_dir(&frames.folder)
                .unwrap()
                .map(|file| file.unwrap().path())
                .collect();
            names.sort();
            names
        };
        // The pictures change at 1 and 1.5 seconds, and the last one stays.
        let names = save(0.75);
        let length = clip.length().as_secs_f32();
        assert_eq!(names.len(), (length / 0.75).ceil() as usize);
        for (name, (time, color)) in names.iter().zip([("0.00", 0), ("0.75", 0), ("1.50", 2)]) {
            assert!(
                name.to_string_lossy()
                    .ends_with(&format!("-at-{time}s.png"))
            );
            let picture = image::open(name).unwrap().to_rgba8();
            assert!(close(picture.get_pixel(10, 42), COLORS[color]), "{time}");
        }
        assert_eq!(save(5.0).len(), 1);
        std::fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn a_video_of_the_user_is_never_changed() {
        for format in [Format::Mp4, Format::Gif] {
            let made = clip(format);
            let path = made
                .path()
                .with_extension(format!("user.{}", format.extension()));
            std::fs::copy(made.path(), &path).unwrap();
            let before = std::fs::read(&path).unwrap();
            assert_eq!(Clip::kind(&path), Some(format));

            let opened = Clip::open(&path, format).unwrap();
            assert_eq!(opened.length(), Duration::from_secs(3));
            assert!(!opened.is_still() && opened.is_at(&path) && !opened.is_at(made.path()));
            assert!(opened.new_name().ends_with(".user-edited"));
            let picture = opened.picture_at(Duration::from_millis(1200)).unwrap();
            assert!(close(picture.get_pixel(30, 20), COLORS[1]));
            let marks = [square(36.0, None)];
            let painted = opened
                .painted(&marks, None, &Typeface::load(), &Work::default())
                .unwrap();
            assert!(painted.path() != path);
            drop((painted, opened));
            assert_eq!(std::fs::read(&path).unwrap(), before);
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn gif_files_from_elsewhere_look_right() {
        use gif::DisposalMethod::{Background, Keep, Previous};
        let path = Clip::new_path(Format::Gif);
        let file = File::create(&path).unwrap();
        let mut encoder = gif::Encoder::new(file, 20, 10, &[]).unwrap();
        // A frame that stays, one that goes back, one that clears its place, and
        // one that is partly outside. The first is see-through on the right.
        for (left, width, color, dispose, delay) in [
            (0, 10, 0, Keep, 0),
            (5, 10, 1, Previous, 20),
            (0, 5, 2, Background, 20),
            (15, 10, 1, Keep, 20),
        ] {
            let mut pixels = COLORS[color].repeat(width * 10);
            let mut frame = gif::Frame::from_rgba(width as u16, 10, &mut pixels);
            (frame.left, frame.dispose, frame.delay) = (left, dispose, delay);
            encoder.write_frame(&frame).unwrap();
        }
        drop(encoder);
        let clip = Clip::open(&path, Format::Gif).unwrap();
        // A frame without a time stays for 0.1 seconds.
        assert_eq!(clip.length(), Duration::from_millis(700));
        let white = [255; 4];
        for (millis, colors) in [
            (50, [COLORS[0], COLORS[0], white, white]),
            (200, [COLORS[0], COLORS[1], COLORS[1], white]),
            (400, [COLORS[2], COLORS[0], white, white]),
            (600, [white, COLORS[0], white, COLORS[1]]),
        ] {
            let picture = clip.picture_at(Duration::from_millis(millis)).unwrap();
            for (x, color) in [2, 7, 12, 17].into_iter().zip(colors) {
                assert_eq!(picture.get_pixel(x, 5).0, color, "{millis} {x}");
            }
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn the_file_goes_away_with_the_clip() {
        let clip = clip(Format::Gif);
        let path = clip.path().to_path_buf();
        assert!(path.exists());
        drop(clip);
        assert!(!path.exists());
    }
}
