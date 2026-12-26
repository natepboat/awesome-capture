//! What programs and AI assistants can do. The command line and the AI server
//! both offer exactly what [`commands`] describes.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use image::RgbaImage;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::clip::{Clip, Work};
use crate::drawing::{self, Drawing};
use crate::export::{self, Options};
use crate::markup::{self, Anchor, Mark, Stamp, Watermark};
use crate::record::{Format, Progress, Recipe, record};
use crate::screen::{Job, Place, Region, capture_scrolling, shoot};
use crate::session::{Control, End, Mode};
use crate::text::Typeface;

/// Recordings that nobody stops end after this many seconds.
const LONGEST: f32 = 3600.0;
const PICTURES: &[&str] = &["png", "jpg", "jpeg", "pdf"];

pub struct Command {
    pub name: &'static str,
    pub about: &'static str,
    pub fields: Vec<Field>,
}

pub struct Field {
    pub name: &'static str,
    pub kind: Kind,
    pub needed: bool,
    pub about: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Text,
    Path,
    Number(f32, f32),
    Whole(u32, u32),
    Switch,
    Choice(&'static [&'static str]),
    /// X, Y, width and height.
    Region,
    Drawings,
}

const PLACES: &[&str] = &[
    "top-left",
    "top",
    "top-right",
    "left",
    "middle",
    "right",
    "bottom-left",
    "bottom",
    "bottom-right",
    "everywhere",
];

pub fn commands() -> Vec<Command> {
    let field = |name, kind, about| Field {
        name,
        kind,
        needed: false,
        about,
    };
    let needed = |name, kind, about| Field {
        needed: true,
        ..field(name, kind, about)
    };
    let screen = || {
        [
            field(
                "screen",
                Kind::Whole(0, u32::MAX),
                "Number of the screen, as \"info\" lists it. The main screen if left out.",
            ),
            field(
                "region",
                Kind::Region,
                "Only this part: X, Y, WIDTH, HEIGHT from the top left corner of the screen. The whole screen if left out.",
            ),
            field("delay", Kind::Number(0.0, 600.0), "Seconds to wait first."),
        ]
    };
    let paint = || {
        [
            field(
                "drawings",
                Kind::Drawings,
                "Shapes, lines and text to draw on it, in pixels of the full-size picture.",
            ),
            field("watermark", Kind::Text, "Text of a watermark."),
            field(
                "logo",
                Kind::Path,
                "Picture file to use as the watermark instead.",
            ),
            field(
                "watermark_at",
                Kind::Choice(PLACES),
                "Where the watermark goes. bottom-right if left out.",
            ),
            field(
                "watermark_size",
                Kind::Number(5.0, 100.0),
                "Width of the watermark in percent of the shorter side. 25 if left out.",
            ),
            field(
                "watermark_strength",
                Kind::Number(5.0, 100.0),
                "In percent. 40 if left out.",
            ),
        ]
    };
    let saving = || {
        [
            field(
                "size",
                Kind::Number(5.0, 100.0),
                "Size of the saved picture in percent. 100 if left out; less makes a smaller file.",
            ),
            field(
                "quality",
                Kind::Whole(1, 100),
                "Quality of a JPEG. 85 if left out.",
            ),
            field(
                "replace",
                Kind::Switch,
                "Write over a file that is already there.",
            ),
        ]
    };
    const OUT: &str = "File to save to, with its full path. Ends in .png, .jpg or .pdf.";
    vec![
        Command {
            name: "info",
            about: "Lists the screens with their numbers and sizes. With a file: tells the size of that picture or video, and how long the video is.",
            fields: vec![field("file", Kind::Path, "A picture or video.")],
        },
        Command {
            name: "capture",
            about: "Takes a picture of the screen, or of a page that is longer than the screen by scrolling it.",
            fields: [field("out", Kind::Path, OUT)]
                .into_iter()
                .chain(screen())
                .chain([field("scroll", Kind::Choice(&["down", "right", "both"]), "Scroll a long page to its end and join everything into one picture. This moves the mouse. Set region to the part that scrolls.")])
                .chain(paint())
                .chain(saving())
                .collect(),
        },
        Command {
            name: "record",
            about: "Records the screen, without sound, as MP4 or animated GIF.",
            fields: [
                needed("out", Kind::Path, "File to save to, with its full path. Ends in .mp4 or .gif."),
                field("seconds", Kind::Number(0.5, LONGEST), "How long to record. If left out, it records until it is told to stop, for an hour at most."),
            ]
            .into_iter()
            .chain(screen())
            .chain(paint())
            .chain([
                field("size", Kind::Number(5.0, 100.0), "Size of the recording in percent. 100 if left out; less makes a smaller file."),
                field("replace", Kind::Switch, "Write over a file that is already there."),
            ])
            .collect(),
        },
        Command {
            name: "edit",
            about: "Draws on a picture or video, adds a watermark, cuts out a part or converts a picture. Saves a new file and never changes the one it reads.",
            fields: [
                needed("file", Kind::Path, "The picture or video to start from."),
                field("out", Kind::Path, "File to save to, with its full path. Ends in .png, .jpg or .pdf for a picture. A video keeps its kind: .mp4 or .gif."),
                field("region", Kind::Region, "Only for pictures. Keep just this part: X, Y, WIDTH, HEIGHT in pixels. Drawings are placed on the full picture first."),
            ]
            .into_iter()
            .chain(paint())
            .chain(saving())
            .collect(),
        },
        Command {
            name: "frames",
            about: "Saves frames of a video as pictures: one after each second or other interval, every single one, or the one at a certain moment.",
            fields: vec![
                needed("file", Kind::Path, "The video."),
                field("out", Kind::Path, "Folder in which a new folder with the pictures is made. With \"at\", the file for the one picture."),
                field("every", Kind::Number(0.05, 3600.0), "Seconds between the frames. 1 if left out."),
                field("all", Kind::Switch, "Save every single frame."),
                field("at", Kind::Number(0.0, 1_000_000.0), "Only the frame at this second."),
                field("replace", Kind::Switch, "Write over a file that is already there."),
            ],
        },
    ]
}

impl Command {
    /// Explains the first mistake in what was asked for.
    fn check(&self, given: &Map<String, Value>) -> Result<(), String> {
        for (name, value) in given {
            let field = self
                .fields
                .iter()
                .find(|field| field.name == name)
                .ok_or_else(|| format!("\"{}\" has no \"{name}\".", self.name))?;
            let good = match field.kind {
                Kind::Text | Kind::Path => value.as_str().is_some_and(|text| !text.is_empty()),
                Kind::Number(from, to) => value
                    .as_f64()
                    .is_some_and(|v| (f64::from(from)..=f64::from(to)).contains(&v)),
                Kind::Whole(from, to) => value
                    .as_u64()
                    .is_some_and(|v| (u64::from(from)..=u64::from(to)).contains(&v)),
                Kind::Switch => value.is_boolean(),
                Kind::Choice(names) => value.as_str().is_some_and(|text| names.contains(&text)),
                Kind::Region => value.as_array().is_some_and(|parts| {
                    parts.len() == 4
                        && parts
                            .iter()
                            .all(|v| v.as_u64().is_some_and(|v| v <= u32::MAX.into()))
                }),
                Kind::Drawings => value.is_array(),
            };
            if !good {
                return Err(format!("\"{name}\" has to be {}.", field.kind.expected()));
            }
        }
        match self
            .fields
            .iter()
            .find(|f| f.needed && !given.contains_key(f.name))
        {
            Some(field) => Err(format!("\"{}\" needs \"{}\".", self.name, field.name)),
            None => Ok(()),
        }
    }
}

impl Kind {
    fn expected(self) -> String {
        match self {
            Kind::Text => "a text".into(),
            Kind::Path => "a path".into(),
            Kind::Number(from, to) => format!("a number from {from} to {to}"),
            Kind::Whole(_, u32::MAX) => "a whole number".into(),
            Kind::Whole(from, to) => format!("a whole number from {from} to {to}"),
            Kind::Switch => "true or false".into(),
            Kind::Choice(names) => format!("one of {}", names.join(", ")),
            Kind::Region => "four whole numbers: X, Y, WIDTH, HEIGHT".into(),
            Kind::Drawings => "a list of drawings".into(),
        }
    }
}

/// What can be asked for, for all commands together.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Request {
    file: Option<PathBuf>,
    out: Option<PathBuf>,
    replace: bool,
    screen: Option<u32>,
    region: Option<[u32; 4]>,
    delay: f32,
    scroll: Option<String>,
    drawings: Vec<Drawing>,
    watermark: Option<String>,
    logo: Option<PathBuf>,
    watermark_at: Option<String>,
    watermark_size: Option<f32>,
    watermark_strength: Option<f32>,
    size: Option<f32>,
    quality: Option<u8>,
    seconds: Option<f32>,
    every: Option<f32>,
    all: bool,
    at: Option<f32>,
}

/// What came of a command.
#[derive(Debug)]
pub struct Answer {
    pub facts: Map<String, Value>,
    /// The picture, for those who want to look at it.
    pub picture: Option<RgbaImage>,
}

/// Ends whatever is running, from another thread.
#[derive(Default)]
pub struct Stop {
    asked: AtomicBool,
    calls: Mutex<Vec<Box<dyn Fn() + Send>>>,
}

impl Stop {
    pub fn stop(&self) {
        self.asked.store(true, Ordering::SeqCst);
        for call in &*self.calls.lock().unwrap_or_else(PoisonError::into_inner) {
            call();
        }
    }

    pub fn asked(&self) -> bool {
        self.asked.load(Ordering::SeqCst)
    }

    fn then(&self, call: impl Fn() + Send + 'static) {
        let mut calls = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
        if self.asked() {
            call();
        }
        calls.push(Box::new(call));
    }

    fn wait(&self, time: Duration) -> Result<(), String> {
        let end = Instant::now() + time;
        loop {
            if self.asked() {
                return Err("Stopped.".into());
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            thread::sleep(left.min(Duration::from_millis(50)));
        }
    }
}

/// Runs a command to its end.
pub fn run(name: &str, given: Map<String, Value>, stop: &Stop) -> Result<Answer, String> {
    let request = Request::read(name, given)?;
    match name {
        "info" => request.info(),
        "capture" => request.capture(stop),
        "record" => {
            let filming = request.film(stop)?;
            let progress = filming.progress.clone();
            stop.then(move || progress.stop());
            filming.finish()
        }
        "edit" => request.edit(stop),
        _ => request.frames(stop),
    }
}

/// Starts a recording and returns once it runs.
pub fn start_recording(given: Map<String, Value>, stop: &Stop) -> Result<Filming, String> {
    Request::read("record", given)?.film(stop)
}

/// A recording that runs beside other work.
pub struct Filming {
    progress: Arc<Progress>,
    thread: JoinHandle<Result<Clip, String>>,
    request: Request,
}

impl Filming {
    pub fn stop(&self) {
        self.progress.stop();
    }

    /// Waits for the end and saves the file.
    pub fn finish(self) -> Result<Answer, String> {
        let clip = self
            .thread
            .join()
            .unwrap_or_else(|_| Err("The recording broke off.".into()))?;
        // Being told to stop is how most recordings end, and no reason to
        // throw them away.
        self.request.save_video(&clip, &Stop::default())
    }
}

impl Request {
    fn read(name: &str, given: Map<String, Value>) -> Result<Self, String> {
        let command = commands()
            .into_iter()
            .find(|command| command.name == name)
            .ok_or_else(|| format!("There is no command \"{name}\"."))?;
        command.check(&given)?;
        let request: Self = serde_json::from_value(given.into())
            .map_err(|e| format!("The drawings are not right: {e}."))?;
        if let Some([_, _, width, height]) = request.region
            && (width == 0 || height == 0)
        {
            return Err("The region is empty.".into());
        }
        Ok(request)
    }

    // ----- Commands -----

    fn info(&self) -> Result<Answer, String> {
        let Some(file) = &self.file else {
            let screens: Vec<_> = Place::all()?
                .into_iter()
                .map(|(place, main)| {
                    json!({
                        "screen": place.monitor_id, "main": main,
                        "x": place.origin.0, "y": place.origin.1,
                        "width": place.size.0, "height": place.size.1,
                    })
                })
                .collect();
            return Ok(answer(json!({"screens": screens}), None));
        };
        if let Some(format) = Clip::kind(file) {
            let clip = Clip::open(file, format)?;
            let size = clip.picture_at(Duration::ZERO)?.dimensions();
            return Ok(answer(video_facts(file, &clip, size)?, None));
        }
        let (width, height) = image::image_dimensions(file).map_err(|e| unopened(file, e))?;
        let mut facts = file_facts(file)?;
        facts["width"] = width.into();
        facts["height"] = height.into();
        Ok(answer(facts, None))
    }

    fn capture(&self, stop: &Stop) -> Result<Answer, String> {
        self.check_out(PICTURES)?;
        let (place, region) = self.place()?;
        stop.wait(Duration::from_secs_f32(self.delay))?;
        let (image, end) = if let Some(way) = &self.scroll {
            let control = Arc::new(Control::default());
            let other = control.clone();
            stop.then(move || other.stop());
            let job = Job {
                monitor_id: place.monitor_id,
                region,
                mode: match way.as_str() {
                    "right" => Mode::Right,
                    "both" => Mode::Both,
                    _ => Mode::Down,
                },
                by_hand: false,
            };
            let capture = capture_scrolling(job, control)?;
            let end = match capture.end {
                End::ReachedEnd => "reached the end",
                End::Stopped => "stopped before the end",
                End::TooLarge => "stopped because the picture became too large",
                End::LostTrack => {
                    "lost the place because the page changed too much, so the rest is missing"
                }
            };
            (capture.image, Some(end))
        } else {
            (shoot(Some(place.monitor_id))?.crop(region), None)
        };
        let mut answer = self.finish_picture(&image)?;
        if let Some(end) = end {
            answer.facts.insert("scrolling".into(), end.into());
        }
        Ok(answer)
    }

    fn film(self, stop: &Stop) -> Result<Filming, String> {
        let out = self
            .check_out(&["mp4", "gif"])?
            .ok_or("Nothing to save to.")?;
        let format = Format::of(out).ok_or("Recordings are saved as .mp4 or .gif.")?;
        let (place, region) = self.place()?;
        stop.wait(Duration::from_secs_f32(self.delay))?;
        let recipe = Recipe {
            monitor_id: place.monitor_id,
            region,
            format,
            scale: self.size.unwrap_or(100.0) / 100.0,
            path: Clip::new_path(format),
        };
        let length = Duration::from_secs_f32(self.seconds.unwrap_or(LONGEST));
        let progress = Arc::new(Progress::default());
        let shared = progress.clone();
        let thread = thread::spawn(move || {
            let done = AtomicBool::new(false);
            thread::scope(|scope| {
                scope.spawn(|| {
                    // Counts from the first picture on.
                    while !done.load(Ordering::Relaxed) && shared.time() < length {
                        thread::sleep(Duration::from_millis(10));
                    }
                    shared.stop();
                });
                let clip = record(recipe, &shared);
                done.store(true, Ordering::Relaxed);
                clip
            })
        });
        // Whoever starts it counts on being seen from now on.
        while progress.time().is_zero() && !thread.is_finished() {
            thread::sleep(Duration::from_millis(10));
        }
        if thread.is_finished() && progress.time().is_zero() {
            return match thread.join() {
                Ok(Err(problem)) => Err(problem),
                _ => Err("The recording broke off.".into()),
            };
        }
        Ok(Filming {
            progress,
            thread,
            request: self,
        })
    }

    fn edit(&self, stop: &Stop) -> Result<Answer, String> {
        let file = self.source()?;
        if let Some(format) = Clip::kind(file) {
            if self.region.is_some() || self.size.is_some() || self.quality.is_some() {
                return Err("\"region\", \"size\" and \"quality\" are only for pictures.".into());
            }
            if self.out.is_none() {
                return Err("A video needs \"out\", the file to save to.".into());
            }
            self.check_out(&[format.extension()])?;
            return self.save_video(&Clip::open(file, format)?, stop);
        }
        self.check_out(PICTURES)?;
        let image = image::open(file).map_err(|e| unopened(file, e))?.to_rgba8();
        self.finish_picture(&image)
    }

    fn frames(&self, stop: &Stop) -> Result<Answer, String> {
        let file = self.source()?;
        let format = Clip::kind(file).ok_or("Frames can only be taken from a video or GIF.")?;
        let one_way = [self.every.is_some(), self.all, self.at.is_some()];
        if one_way.into_iter().filter(|&given| given).count() > 1 {
            return Err("Choose one of \"every\", \"all\" and \"at\".".into());
        }
        if self.at.is_some() {
            self.check_out(PICTURES)?;
        }
        let clip = Clip::open(file, format)?;
        if let Some(at) = self.at {
            let at = Duration::from_secs_f32(at);
            if at > clip.length() {
                let length = clip.length().as_secs_f32();
                return Err(format!("The video is only {length:.2} seconds long."));
            }
            return self.finish_picture(&clip.picture_at(at)?);
        }
        let Some(parent) = &self.out else {
            return Err("Many frames need \"out\", the folder to save them in.".into());
        };
        let gap = (!self.all).then(|| Duration::from_secs_f32(self.every.unwrap_or(1.0)));
        let work = Arc::new(Work::default());
        let other = work.clone();
        stop.then(move || other.cancel());
        let frames = clip.frames(parent, gap, &[], None, &Typeface::load(), &work)?;
        let facts = json!({
            "folder": full(&frames.folder)?,
            "frames": frames.count,
            "complete": frames.complete,
        });
        Ok(answer(facts, None))
    }

    // ----- Parts of commands -----

    fn source(&self) -> Result<&Path, String> {
        self.file.as_deref().ok_or_else(|| "No file.".into())
    }

    fn place(&self) -> Result<(Place, Region), String> {
        let screens = Place::all()?;
        let (place, _) = match self.screen {
            Some(id) => screens.iter().find(|(place, _)| place.monitor_id == id),
            None => screens.iter().find(|(_, main)| *main).or(screens.first()),
        }
        .ok_or("There is no such screen. \"info\" lists them.")?;
        let Some(region) = self.region.map(region_of) else {
            return Ok((*place, place.region()));
        };
        inside(region, place.size, "screen").map(|()| (*place, region))
    }

    /// Finds out before the work whether its result can be saved.
    fn check_out(&self, endings: &[&str]) -> Result<Option<&Path>, String> {
        let Some(out) = &self.out else {
            return Ok(None);
        };
        let ending = out
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if !endings.contains(&ending.as_str()) {
            let names: Vec<_> = endings.iter().map(|e| format!(".{e}")).collect();
            return Err(format!("\"out\" has to end in {}.", names.join(" or ")));
        }
        let real = |path: &Path| std::fs::canonicalize(path).ok();
        if let Some(file) = &self.file
            && real(out).is_some()
            && real(out) == real(file)
        {
            return Err("\"out\" is the file it reads from. Choose another name.".into());
        }
        if out.exists() && !self.replace {
            return Err(format!(
                "{} is already there. Choose another name, or set \"replace\" to write over it.",
                out.display()
            ));
        }
        let folder = full(out)?;
        if !Path::new(&folder).parent().is_some_and(Path::is_dir) {
            return Err(format!("There is no folder for {}.", out.display()));
        }
        Ok(Some(out))
    }

    fn paint(&self, size: (u32, u32), typeface: &Typeface) -> Result<Paint, String> {
        let stamp = match (&self.watermark, &self.logo) {
            (Some(_), Some(_)) => return Err("Choose one of \"watermark\" and \"logo\".".into()),
            (Some(text), None) => Some(Stamp::Text {
                text: text.clone(),
                color: [90, 90, 90],
            }),
            (None, Some(path)) => {
                let logo = image::open(path).map_err(|e| unopened(path, e))?;
                Some(Stamp::Logo(logo.to_rgba8()))
            }
            (None, None) => None,
        };
        let place = self.watermark_at.as_deref().unwrap_or("bottom-right");
        let along = |start: &str, end: &str| {
            if place.contains(start) {
                Anchor::Start
            } else if place.contains(end) {
                Anchor::End
            } else {
                Anchor::Middle
            }
        };
        Ok(Paint {
            marks: drawing::marks(&self.drawings, size, typeface)?,
            watermark: stamp.map(|stamp| Watermark {
                stamp,
                across: along("left", "right"),
                down: along("top", "bottom"),
                size: self.watermark_size.unwrap_or(25.0) / 100.0,
                opacity: self.watermark_strength.unwrap_or(40.0) / 100.0,
                repeat: place == "everywhere",
            }),
        })
    }

    fn finish_picture(&self, image: &RgbaImage) -> Result<Answer, String> {
        let typeface = Typeface::load();
        let paint = self.paint(image.dimensions(), &typeface)?;
        let mut image = markup::render(image, &paint.marks, paint.watermark.as_ref(), &typeface);
        // For screens, the region was used when the picture was taken.
        if let (Some(_), Some(region)) = (&self.file, self.region.map(region_of)) {
            inside(region, image.dimensions(), "picture")?;
            let Region {
                x,
                y,
                width,
                height,
            } = region;
            image = image::imageops::crop_imm(&image, x, y, width, height).to_image();
        }
        let image = export::shrink(&image, self.size.unwrap_or(100.0) / 100.0).into_owned();
        let mut facts = json!({});
        if let Some(out) = &self.out {
            let options = Options::default();
            let options = Options {
                jpeg_quality: self.quality.unwrap_or(options.jpeg_quality),
                ..options
            };
            export::save(&image, out, options)?;
            facts = file_facts(out)?;
        }
        facts["width"] = image.width().into();
        facts["height"] = image.height().into();
        Ok(answer(facts, Some(image)))
    }

    fn save_video(&self, clip: &Clip, stop: &Stop) -> Result<Answer, String> {
        let out = self.out.as_deref().ok_or("Nothing to save to.")?;
        let typeface = Typeface::load();
        let size = clip.picture_at(Duration::ZERO)?.dimensions();
        let paint = self.paint(size, &typeface)?;
        let work = Arc::new(Work::default());
        let other = work.clone();
        stop.then(move || other.cancel());
        let painted;
        let clip = if paint.marks.is_empty() && paint.watermark.is_none() {
            clip
        } else {
            painted = clip.painted(&paint.marks, paint.watermark.as_ref(), &typeface, &work)?;
            &painted
        };
        std::fs::copy(clip.path(), out)
            .map_err(|e| format!("Could not save {}: {e}", out.display()))?;
        Ok(answer(video_facts(out, clip, size)?, None))
    }
}

struct Paint {
    marks: Vec<Mark>,
    watermark: Option<Watermark>,
}

fn answer(facts: Value, picture: Option<RgbaImage>) -> Answer {
    Answer {
        facts: facts.as_object().cloned().unwrap_or_default(),
        picture,
    }
}

fn region_of([x, y, width, height]: [u32; 4]) -> Region {
    Region {
        x,
        y,
        width,
        height,
    }
}

fn inside(region: Region, (width, height): (u32, u32), what: &str) -> Result<(), String> {
    let fits =
        |from: u32, length: u32, all: u32| from.checked_add(length).is_some_and(|e| e <= all);
    if fits(region.x, region.width, width) && fits(region.y, region.height, height) {
        Ok(())
    } else {
        Err(format!(
            "The region reaches outside the {what}, which is {width} x {height}."
        ))
    }
}

fn full(path: &Path) -> Result<String, String> {
    std::path::absolute(path)
        .map(|path| path.to_string_lossy().into_owned())
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn file_facts(path: &Path) -> Result<Value, String> {
    let bytes = std::fs::metadata(path)
        .map_err(|e| unopened(path, e))?
        .len();
    Ok(json!({"file": full(path)?, "bytes": bytes}))
}

fn video_facts(path: &Path, clip: &Clip, (width, height): (u32, u32)) -> Result<Value, String> {
    let mut facts = file_facts(path)?;
    facts["width"] = width.into();
    facts["height"] = height.into();
    facts["seconds"] = (clip.length().as_millis() as f64 / 1000.0).into();
    facts["sound"] = clip.has_sound().into();
    Ok(facts)
}

fn unopened(path: &Path, problem: impl std::fmt::Display) -> String {
    format!("Could not open {}: {problem}", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::open;
    use image::Rgba;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let name = format!("awesome-command-{name}-{}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir(&folder).unwrap();
            Self(folder)
        }

        fn file(&self, name: &str) -> String {
            self.0.join(name).to_string_lossy().into_owned()
        }

        fn picture(&self) -> String {
            let path = self.file("white.png");
            let white = RgbaImage::from_pixel(200, 100, Rgba([255; 4]));
            white.save(&path).unwrap();
            path
        }

        fn video(&self) -> String {
            let path = self.file("grey.gif");
            let mut reel = open(Path::new(&path), Format::Gif, (60, 40)).unwrap();
            for shade in 1..=4 {
                let picture = RgbaImage::from_pixel(60, 40, Rgba([shade * 40; 4]));
                let end = Duration::from_millis(500) * u32::from(shade);
                reel.add(&picture, end).unwrap();
            }
            reel.finish().unwrap();
            path
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn ask(name: &str, given: Value) -> Result<Answer, String> {
        run(name, given.as_object().unwrap().clone(), &Stop::default())
    }

    #[test]
    fn a_picture_is_drawn_on_cut_and_saved() {
        let folder = Folder::new("picture");
        let (white, out) = (folder.picture(), folder.file("out.png"));
        let red = json!([{"shape": "rectangle", "from": [50, 20], "to": [90, 60], "filled": true, "color": "#ff0000"}]);
        let given = json!({"file": white, "out": out, "drawings": red, "region": [40, 10, 100, 80], "size": 50});
        let facts = ask("edit", given.clone()).unwrap().facts;
        assert_eq!(
            (&facts["width"], &facts["height"]),
            (&json!(50), &json!(40))
        );
        let saved = image::open(&out).unwrap().to_rgba8();
        assert_eq!(saved.get_pixel(15, 15).0, [255, 0, 0, 255]);
        assert_eq!(saved.get_pixel(45, 35).0, [255; 4]);
        // The second time, the file is in the way.
        assert!(
            ask("edit", given.clone())
                .unwrap_err()
                .contains("already there")
        );
        let mut again = given;
        again["replace"] = true.into();
        assert!(ask("edit", again).is_ok());
        // Without a file, the picture is only shown.
        let shown = ask("edit", json!({"file": white, "watermark": "Mine"})).unwrap();
        assert!(shown.picture.unwrap().pixels().any(|p| p.0 != [255; 4]));
        assert!(!shown.facts.contains_key("file"));
    }

    #[test]
    fn a_video_gives_frames_and_takes_drawings() {
        let folder = Folder::new("video");
        let (video, out) = (folder.video(), folder.file("out.gif"));
        let facts = ask("info", json!({"file": video})).unwrap().facts;
        assert_eq!(
            (&facts["seconds"], &facts["width"]),
            (&json!(2.0), &json!(60))
        );
        let red = json!([{"shape": "rectangle", "from": [0, 0], "to": [60, 40], "filled": true, "color": "#ff0000", "start": 1}]);
        ask("edit", json!({"file": video, "out": out, "drawings": red})).unwrap();
        for (at, red) in [(0.7, false), (1.2, true)] {
            let shown = ask("frames", json!({"file": out, "at": at})).unwrap();
            let [r, g, ..] = shown.picture.unwrap().get_pixel(30, 20).0;
            assert_eq!(r > 200 && g < 60, red, "at {at}");
        }
        for (given, count) in [
            (json!({"file": video, "out": folder.0}), 2),
            (json!({"file": video, "out": folder.0, "every": 0.5}), 4),
            (json!({"file": video, "out": folder.0, "all": true}), 4),
        ] {
            assert_eq!(ask("frames", given).unwrap().facts["frames"], count);
        }
    }

    #[test]
    fn mistakes_are_explained_before_anything_happens() {
        let folder = Folder::new("mistakes");
        let (white, video) = (folder.picture(), folder.video());
        for (name, given, part) in [
            ("fly", json!({}), "no command"),
            ("capture", json!({"colour": 1}), "colour"),
            (
                "capture",
                json!({"region": [1, 2, 3]}),
                "four whole numbers",
            ),
            ("capture", json!({"region": [1, 2, 0, 3]}), "empty"),
            ("capture", json!({"scroll": "up"}), "down, right, both"),
            (
                "capture",
                json!({"out": folder.file("a.bmp")}),
                ".png or .jpg",
            ),
            (
                "capture",
                json!({"out": folder.file("no/a.png")}),
                "no folder",
            ),
            ("record", json!({"seconds": 2}), "needs \"out\""),
            (
                "record",
                json!({"out": folder.file("a.mp4"), "seconds": 0}),
                "from 0.5",
            ),
            (
                "record",
                json!({"out": folder.file("a.avi")}),
                ".mp4 or .gif",
            ),
            (
                "edit",
                json!({"file": white, "out": white, "replace": true}),
                "reads from",
            ),
            (
                "edit",
                json!({"file": white, "region": [150, 0, 100, 50]}),
                "200 x 100",
            ),
            (
                "edit",
                json!({"file": white, "drawings": [{"shape": "star"}]}),
                "star",
            ),
            (
                "edit",
                json!({"file": folder.file("none.png")}),
                "Could not open",
            ),
            (
                "edit",
                json!({"file": video, "out": folder.file("a.mp4")}),
                ".gif",
            ),
            ("edit", json!({"file": video}), "needs \"out\""),
            ("frames", json!({"file": white}), "video"),
            (
                "frames",
                json!({"file": video, "all": true, "at": 1}),
                "one of",
            ),
            ("frames", json!({"file": video, "at": 9}), "2.00 seconds"),
        ] {
            let problem = ask(name, given).unwrap_err();
            assert!(problem.contains(part), "{problem}");
        }
        let files = std::fs::read_dir(&folder.0).unwrap().count();
        assert_eq!(files, 2, "nothing was left behind");
    }

    #[test]
    fn stopping_works_before_and_after_the_start() {
        let stop = Stop::default();
        let calls = Arc::new(Mutex::new(0));
        let count = || {
            let calls = calls.clone();
            move || *calls.lock().unwrap() += 1
        };
        stop.then(count());
        stop.stop();
        stop.then(count());
        assert_eq!(*calls.lock().unwrap(), 2);
        assert!(stop.wait(Duration::from_secs(60)).is_err());
    }
}
