//! The real screen and mouse.

use enigo::{Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use image::RgbaImage;
use xcap::{FrameReceiver, Monitor, VideoRecorder};

use std::sync::Arc;
use std::sync::mpsc::TryRecvError;

use crate::session::{Capture, Control, Mode, Result, Session, Timing, View};
use crate::stitch::Axis;

/// Moving the mouse this far (in screen units) stops an automatic capture.
const TAKE_BACK_DISTANCE: i32 = 40;

/// Part of a monitor, in the monitor's own units from its top left corner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// A monitor on the desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub monitor_id: u32,
    /// Its top left corner.
    pub origin: (i32, i32),
    pub size: (u32, u32),
}

impl Place {
    fn of(monitor: &Monitor) -> Result<Self> {
        Ok(Self {
            monitor_id: monitor.id().map_err(explain)?,
            origin: (monitor.x().map_err(explain)?, monitor.y().map_err(explain)?),
            size: (
                monitor.width().map_err(explain)?,
                monitor.height().map_err(explain)?,
            ),
        })
    }

    /// Every monitor, and whether it is the main one.
    pub fn all() -> Result<Vec<(Self, bool)>> {
        Monitor::all()
            .map_err(explain)?
            .iter()
            .map(|monitor| Ok((Self::of(monitor)?, monitor.is_primary().unwrap_or(false))))
            .collect()
    }

    /// The monitor the mouse is on.
    pub fn under_mouse() -> Result<Self> {
        Self::of(&monitor_under_mouse()?)
    }

    /// All of the monitor.
    pub fn region(&self) -> Region {
        Region {
            x: 0,
            y: 0,
            width: self.size.0,
            height: self.size.1,
        }
    }
}

pub struct Shot {
    pub place: Place,
    pub image: RgbaImage,
}

impl Shot {
    /// The part of the picture inside `region`. The picture can have more
    /// pixels than the monitor has units, for example on Retina screens.
    pub fn crop(&self, region: Region) -> RgbaImage {
        let scale = |v: u32, pixels: u32, units: u32| {
            (u64::from(v) * u64::from(pixels) / u64::from(units.max(1))) as u32
        };
        let (width, height) = self.image.dimensions();
        let x = scale(region.x, width, self.place.size.0);
        let y = scale(region.y, height, self.place.size.1);
        let w = scale(region.width, width, self.place.size.0).max(1);
        let h = scale(region.height, height, self.place.size.1).max(1);
        image::imageops::crop_imm(&self.image, x, y, w, h).to_image()
    }
}

/// Takes a picture of a monitor, or of the one the mouse is on.
pub fn shoot(monitor_id: Option<u32>) -> Result<Shot> {
    check(Permission::SeeScreen)?;
    let monitor = match monitor_id {
        Some(id) => find_monitor(id)?,
        None => monitor_under_mouse()?,
    };
    let image = monitor.capture_image().map_err(explain)?;
    Ok(Shot {
        place: Place::of(&monitor)?,
        image,
    })
}

/// Tells where the mouse is, even over other windows.
pub struct Cursor(#[cfg(not(target_os = "macos"))] Enigo);

#[cfg(not(target_os = "macos"))]
impl Cursor {
    pub fn new() -> Option<Self> {
        let cursor = Self(mouse().ok()?);
        cursor.at().map(|_| cursor)
    }

    pub fn at(&self) -> Option<(i32, i32)> {
        self.0.location().ok()
    }
}

/// Controlling the mouse needs a permission on macOS, but this does not.
#[cfg(target_os = "macos")]
impl Cursor {
    pub fn new() -> Option<Self> {
        crate::mac::mouse_position().map(|_| Self())
    }

    pub fn at(&self) -> Option<(i32, i32)> {
        crate::mac::mouse_position()
    }
}

/// Something the user has to allow in the system's settings first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    SeeScreen,
    ControlMouse,
}

impl Permission {
    /// Asks the system, and through it the user the first time.
    pub fn granted(self) -> bool {
        #[cfg(target_os = "macos")]
        return match self {
            Self::SeeScreen => crate::mac::may_see_screen(),
            Self::ControlMouse => !matches!(
                Enigo::new(&Settings::default()),
                Err(enigo::NewConError::NoPermission)
            ),
        };
        #[cfg(not(target_os = "macos"))]
        true
    }

    pub fn explanation(self) -> &'static str {
        match self {
            Self::SeeScreen => {
                "macOS does not let this app see the screen yet. In System Settings > Privacy & \
                 Security > Screen Recording, switch it on, then quit the app and open it again."
            }
            Self::ControlMouse => {
                "macOS does not let this app scroll for you yet. In System Settings > Privacy & \
                 Security > Accessibility, switch it on. Or choose \"I scroll\"."
            }
        }
    }

    pub fn open_settings(self) {
        #[cfg(target_os = "macos")]
        crate::mac::open_settings(match self {
            Self::SeeScreen => "Privacy_ScreenCapture",
            Self::ControlMouse => "Privacy_Accessibility",
        });
    }
}

fn check(permission: Permission) -> Result<()> {
    if permission.granted() {
        Ok(())
    } else {
        Err(permission.explanation().into())
    }
}

fn monitor_under_mouse() -> Result<Monitor> {
    if let Some((x, y)) = Cursor::new().and_then(|cursor| cursor.at())
        && let Ok(monitor) = Monitor::from_point(x, y)
    {
        return Ok(monitor);
    }
    let monitors = Monitor::all().map_err(explain)?;
    let primary = monitors
        .iter()
        .position(|m| m.is_primary().unwrap_or(false));
    monitors
        .into_iter()
        .nth(primary.unwrap_or(0))
        .ok_or_else(|| "No monitor was found.".into())
}

fn find_monitor(id: u32) -> Result<Monitor> {
    Monitor::all()
        .map_err(explain)?
        .into_iter()
        .find(|m| m.id().is_ok_and(|other| other == id))
        .ok_or_else(|| "The monitor is no longer connected.".into())
}

fn mouse() -> Result<Enigo> {
    Enigo::new(&Settings::default()).map_err(|e| e.to_string())
}

fn explain(error: xcap::XCapError) -> String {
    format!("Could not capture the screen: {error}.")
}

#[derive(Clone, Copy)]
pub struct Job {
    pub monitor_id: u32,
    pub region: Region,
    pub mode: Mode,
    /// The user scrolls instead of the app.
    pub by_hand: bool,
}

/// Runs a whole scrolling capture. Blocks until it ends.
pub fn capture_scrolling(job: Job, control: Arc<Control>) -> Result<Capture> {
    check(Permission::SeeScreen)?;
    if !job.by_hand {
        check(Permission::ControlMouse)?;
    }
    let monitor = find_monitor(job.monitor_id)?;
    let mut view = if job.by_hand {
        LiveView::watching(monitor, job.region)
    } else {
        LiveView::scrolling(monitor, job.region)?
    };
    let mut session = Session {
        view: &mut view,
        control,
        timing: Timing::default(),
    };
    match job.mode {
        Mode::Right if job.by_hand => session.by_hand(Axis::Horizontal),
        _ if job.by_hand => session.by_hand(Axis::Vertical),
        mode => session.automatic(mode),
    }
}

/// A region of the screen that is being recorded.
pub struct Watch {
    monitor: Monitor,
    region: Region,
    origin: (i32, i32),
    size: (u32, u32),
    recorder: VideoRecorder,
    frames: FrameReceiver,
    cursor: Option<Cursor>,
    /// Pixels per screen unit in the pictures.
    density: f32,
}

impl Watch {
    pub fn start(monitor_id: u32, region: Region, fps: u32) -> Result<Self> {
        check(Permission::SeeScreen)?;
        let monitor = find_monitor(monitor_id)?;
        #[cfg(any(windows, target_os = "macos"))]
        let (recorder, frames) = monitor
            .video_recorder_with_options(xcap::VideoRecorderOptions::default().fps(fps).region(
                xcap::CaptureRegion {
                    x: region.x,
                    y: region.y,
                    width: region.width,
                    height: region.height,
                },
            ))
            .map_err(explain)?;
        #[cfg(not(any(windows, target_os = "macos")))]
        let (recorder, frames) = {
            let _ = fps;
            monitor.video_recorder().map_err(explain)?
        };
        recorder.start().map_err(explain)?;
        Ok(Self {
            origin: (monitor.x().map_err(explain)?, monitor.y().map_err(explain)?),
            size: (
                monitor.width().map_err(explain)?,
                monitor.height().map_err(explain)?,
            ),
            monitor,
            region,
            recorder,
            frames,
            // macOS draws the pointer itself.
            cursor: if cfg!(target_os = "macos") {
                None
            } else {
                Cursor::new()
            },
            density: 1.0,
        })
    }

    /// The region as it is now. A recorder may stay silent until something
    /// on the screen changes.
    pub fn first(&mut self) -> Result<RgbaImage> {
        let Region {
            x,
            y,
            width,
            height,
        } = self.region;
        let picture = self
            .monitor
            .capture_region(x, y, width, height)
            .map_err(explain)?;
        self.density = picture.width() as f32 / width.max(1) as f32;
        Ok(picture)
    }

    /// The newest picture, if the screen changed.
    pub fn newest(&mut self) -> std::result::Result<RgbaImage, TryRecvError> {
        let frame = self.frames.try_recv()?;
        let picture = RgbaImage::from_raw(frame.width, frame.height, frame.raw)
            .ok_or(TryRecvError::Disconnected)?;
        if cfg!(any(windows, target_os = "macos")) {
            return Ok(picture);
        }
        // Elsewhere the recorder delivers the whole monitor.
        let shot = Shot {
            place: Place {
                monitor_id: 0,
                origin: self.origin,
                size: self.size,
            },
            image: picture,
        };
        Ok(shot.crop(self.region))
    }

    /// Where the mouse is in the pictures, if it has to be drawn.
    pub fn pointer(&self) -> Option<(f32, f32)> {
        let (x, y) = self.cursor.as_ref()?.at()?;
        let inside =
            |at: i32, origin: i32, start: u32| (at - origin - start as i32) as f32 * self.density;
        Some((
            inside(x, self.origin.0, self.region.x),
            inside(y, self.origin.1, self.region.y),
        ))
    }

    pub fn pointer_scale(&self) -> f32 {
        self.monitor.scale_factor().unwrap_or(1.0).max(1.0)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.recorder.stop();
    }
}

/// A region of the screen that can be scrolled.
struct LiveView {
    monitor: Monitor,
    region: Region,
    pointer: Option<Pointer>,
}

struct Pointer {
    enigo: Enigo,
    /// Middle of the region on the desktop, where scrolling happens.
    home: (i32, i32),
    shift_sideways: bool,
}

impl LiveView {
    /// Only looks; the user does the scrolling.
    fn watching(monitor: Monitor, region: Region) -> Self {
        Self {
            monitor,
            region,
            pointer: None,
        }
    }

    /// Puts the mouse in the middle of the region and scrolls there.
    fn scrolling(monitor: Monitor, region: Region) -> Result<Self> {
        let mut enigo = mouse().map_err(|e| {
            format!("Could not control the mouse: {e}. Choose \"I scroll\" instead.")
        })?;
        let home = (
            monitor.x().map_err(explain)? + (region.x + region.width / 2) as i32,
            monitor.y().map_err(explain)? + (region.y + region.height / 2) as i32,
        );
        enigo
            .move_mouse(home.0, home.1, Coordinate::Abs)
            .map_err(|e| format!("Could not move the mouse: {e}"))?;
        Ok(Self {
            monitor,
            region,
            pointer: Some(Pointer {
                enigo,
                home,
                shift_sideways: false,
            }),
        })
    }
}

impl View for LiveView {
    fn grab(&mut self) -> Result<RgbaImage> {
        let Region {
            x,
            y,
            width,
            height,
        } = self.region;
        self.monitor
            .capture_region(x, y, width, height)
            .map_err(explain)
    }

    fn scroll(&mut self, axis: Axis, notches: i32) -> Result<()> {
        let Some(pointer) = &mut self.pointer else {
            return Ok(());
        };
        let enigo = &mut pointer.enigo;
        let result = match axis {
            Axis::Vertical => enigo.scroll(notches, enigo::Axis::Vertical),
            Axis::Horizontal if !pointer.shift_sideways => {
                enigo.scroll(notches, enigo::Axis::Horizontal)
            }
            Axis::Horizontal => enigo.key(Key::Shift, Direction::Press).and_then(|()| {
                let scrolled = enigo.scroll(notches, enigo::Axis::Vertical);
                // Release Shift even if scrolling failed.
                enigo.key(Key::Shift, Direction::Release).and(scrolled)
            }),
        };
        result.map_err(|e| format!("Could not scroll: {e}"))
    }

    fn try_other_sideways_scroll(&mut self) -> bool {
        self.pointer
            .as_mut()
            .is_some_and(|p| !std::mem::replace(&mut p.shift_sideways, true))
    }

    fn interrupted(&mut self) -> bool {
        self.pointer.as_ref().is_some_and(|p| {
            p.enigo.location().is_ok_and(|(x, y)| {
                (x - p.home.0).abs().max((y - p.home.1).abs()) > TAKE_BACK_DISTANCE
            })
        })
    }
}
