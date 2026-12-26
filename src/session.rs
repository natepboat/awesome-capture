//! Runs a scrolling capture: scroll, wait for the picture to settle, stitch,
//! repeat until the end.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use image::{Rgba, RgbaImage};

use crate::stitch::{Axis, Push, Stitcher, same_picture};

pub type Result<T> = std::result::Result<T, String>;

/// Stop before a never-ending page fills the memory.
const MAX_PIXELS: u64 = 150_000_000;
/// Share of the view to advance per step, leaving the rest as overlap.
const STEP: f32 = 0.6;
const MAX_NOTCHES: i32 = 20;
/// In hand-scrolled captures: share of the view that may glide past before a
/// picture is kept.
const MAX_GLIDE: f32 = 0.4;
/// In hand-scrolled captures: longest wait for a still picture. Longer would
/// miss the start if the user scrolls at once.
const HAND_SETTLE: Duration = Duration::from_millis(250);
/// Time without a match before the user is told.
const LOST_AFTER: Duration = Duration::from_millis(500);

/// Something that can be looked at and scrolled.
pub trait View {
    fn grab(&mut self) -> Result<RgbaImage>;
    /// Positive notches go down or right.
    fn scroll(&mut self, axis: Axis, notches: i32) -> Result<()>;
    /// Switches to another way of scrolling sideways. False if there is none.
    fn try_other_sideways_scroll(&mut self) -> bool {
        false
    }
    /// True once the user has taken the mouse back.
    fn interrupted(&mut self) -> bool {
        false
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    Down,
    Right,
    /// Row by row: right to the end, back, then down.
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// Nothing more to scroll.
    ReachedEnd,
    Stopped,
    TooLarge,
    /// Frames no longer matched, so the rest is missing.
    LostTrack,
}

#[derive(Debug)]
pub struct Capture {
    pub image: RgbaImage,
    pub end: End,
}

/// Shared with the window that shows progress and the Stop button.
#[derive(Default)]
pub struct Control {
    stop: AtomicBool,
    length: AtomicU32,
    lost: AtomicBool,
}

impl Control {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
    /// Pixels captured so far along the scroll direction.
    pub fn length(&self) -> u32 {
        self.length.load(Ordering::Relaxed)
    }
    /// In hand-scrolled captures: what is on screen does not connect to what
    /// was captured before.
    pub fn lost(&self) -> bool {
        self.lost.load(Ordering::Relaxed)
    }
}

#[derive(Clone, Copy)]
pub struct Timing {
    /// Wait after scrolling before the first look.
    pub react: Duration,
    /// Time between looks while waiting for movement to stop.
    pub poll: Duration,
    /// Give up waiting for a still picture, for example over a video.
    pub settle_limit: Duration,
    /// Extra wait before believing that the end was reached.
    pub end_wait: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            react: Duration::from_millis(90),
            poll: Duration::from_millis(50),
            settle_limit: Duration::from_millis(1500),
            end_wait: Duration::from_millis(350),
        }
    }
}

pub struct Session<'a, V: View> {
    pub view: &'a mut V,
    pub control: Arc<Control>,
    pub timing: Timing,
}

struct Pass {
    capture: Capture,
    /// Whether the view moved at all.
    moved: bool,
    /// The step that worked, to start the next pass with.
    notches: i32,
}

impl<V: View> Session<'_, V> {
    /// Scrolls by itself until the end.
    pub fn automatic(&mut self, mode: Mode) -> Result<Capture> {
        match mode {
            Mode::Down => Ok(self.pass(Axis::Vertical, 1, None)?.capture),
            Mode::Right => Ok(self.pass(Axis::Horizontal, 1, None)?.capture),
            Mode::Both => self.grid(),
        }
    }

    /// The user scrolls, in any direction and at any pace, until `stop`.
    pub fn by_hand(&mut self, axis: Axis) -> Result<Capture> {
        let mut stitcher = Stitcher::new(axis);
        // The window that was used to choose the area may still be fading.
        let mut last = self.settled_within(HAND_SETTLE)?;
        stitcher.push(&last);
        let area = u64::from(last.width()) * u64::from(last.height());
        let mut rested = true;
        let mut lost_since = None;
        let end = loop {
            self.report(&stitcher);
            let stopping = self.control.stopped();
            let image = if stopping {
                self.settled_within(HAND_SETTLE)?
            } else {
                sleep(self.timing.poll / 10);
                self.view.grab()?
            };
            let resting = stopping || same_picture(&last, &image);
            if !resting || !rested || stopping {
                if follow(&mut stitcher, &image, resting) {
                    lost_since = None;
                } else {
                    lost_since.get_or_insert_with(Instant::now);
                }
                // One unclear picture on the way is nothing to worry about.
                let lost = lost_since.is_some_and(|since| resting || since.elapsed() > LOST_AFTER);
                self.control.lost.store(lost, Ordering::Relaxed);
            }
            (last, rested) = (image, resting);
            if stopping {
                break End::Stopped;
            }
            if self.too_large(&stitcher, &last, axis, area) {
                break End::TooLarge;
            }
        };
        self.report(&stitcher);
        finish(stitcher, end)
    }

    /// Scrolls along one axis to the end. `notches` is the first step to try.
    /// Once `known_length` is reached, the first unmoved picture is the end,
    /// without waiting to see if more content loads.
    fn pass(&mut self, axis: Axis, notches: i32, known_length: Option<u32>) -> Result<Pass> {
        let mut stitcher = Stitcher::new(axis);
        let first = self.settled()?;
        let extent = match axis {
            Axis::Vertical => first.height(),
            Axis::Horizontal => first.width(),
        } as f32;
        let area = u64::from(first.width()) * u64::from(first.height());
        stitcher.push(&first);
        self.report(&stitcher);

        let mut notches = notches;
        let mut moved = false;
        let mut still = 0;
        let mut failures = 0;
        let end = loop {
            if self.should_stop() {
                break End::Stopped;
            }
            if self.too_large(&stitcher, &first, axis, area) {
                break End::TooLarge;
            }
            self.view.scroll(axis, notches)?;
            let mut push = stitcher.push(&self.settled()?);
            if known_length.is_some_and(|length| stitcher.length() >= length) {
                break End::ReachedEnd;
            }
            if push == Push::Same {
                // Slow apps and pages that load more content need a moment.
                sleep(self.timing.end_wait);
                push = stitcher.push(&self.settled()?);
            }
            match push {
                Push::Added(shift) => {
                    moved = true;
                    still = 0;
                    failures = 0;
                    self.report(&stitcher);
                    let per_notch = (shift as f32 / notches as f32).max(1.0);
                    notches = ((extent * STEP / per_notch) as i32).clamp(1, MAX_NOTCHES);
                }
                Push::Same | Push::First | Push::Back(_) => {
                    if !moved && axis == Axis::Horizontal && self.view.try_other_sideways_scroll() {
                        continue;
                    }
                    still += 1;
                    if still == 2 {
                        break End::ReachedEnd;
                    }
                }
                Push::NoOverlap => {
                    failures += 1;
                    if failures == 4 {
                        break End::LostTrack;
                    }
                    // Went too far: go back and take a smaller step.
                    self.view.scroll(axis, -notches)?;
                    self.settled()?;
                    notches = (notches / 2).max(1);
                }
            }
        };
        Ok(Pass {
            capture: finish(stitcher, end)?,
            moved,
            notches,
        })
    }

    fn grid(&mut self) -> Result<Capture> {
        let mut rows = Stitcher::new(Axis::Vertical);
        let mut width = None;
        let mut pixels = 0u64;
        // Learned from the first row to make the others quicker.
        let (mut across, mut down) = (1, 1);
        let end = loop {
            let row_start = self.settled()?;
            let row = self.pass(Axis::Horizontal, across, width)?;
            across = row.notches;
            let strip = fit_width(row.capture.image, *width.get_or_insert(0));
            width = Some(strip.width());
            pixels += u64::from(strip.width()) * u64::from(strip.height());
            if rows.push(&strip) == Push::NoOverlap {
                break End::LostTrack;
            }
            if row.capture.end != End::ReachedEnd {
                break row.capture.end;
            }
            if pixels > MAX_PIXELS {
                break End::TooLarge;
            }
            if row.moved {
                self.return_to_left()?;
            }

            // Move down, measuring on the left-most view, which is much quicker
            // than capturing a whole row to find out.
            let mut probe = Stitcher::new(Axis::Vertical);
            probe.push(&row_start);
            let target = (row_start.height() as f32 * STEP) as u32;
            let mut advanced = 0;
            let mut still = 0;
            let mut notches = down;
            let mut total = 0;
            while advanced < target && still < 2 {
                if self.should_stop() {
                    break;
                }
                self.view.scroll(Axis::Vertical, notches)?;
                let mut push = probe.push(&self.settled()?);
                if push == Push::Same {
                    sleep(self.timing.end_wait);
                    push = probe.push(&self.settled()?);
                }
                match push {
                    Push::Added(shift) => {
                        advanced += shift;
                        total += notches;
                        still = 0;
                        let missing = target.saturating_sub(advanced) as f32;
                        let per_notch = (advanced as f32 / total as f32).max(1.0);
                        notches = ((missing / per_notch) as i32).clamp(1, MAX_NOTCHES);
                    }
                    Push::Same | Push::First | Push::Back(_) => still += 1,
                    Push::NoOverlap => break,
                }
            }
            if self.should_stop() {
                break End::Stopped;
            }
            if advanced == 0 {
                break if still > 0 {
                    End::ReachedEnd
                } else {
                    End::LostTrack
                };
            }
            down = total.clamp(1, MAX_NOTCHES);
            rows.expect_shift(advanced.into());
        };
        finish(rows, end)
    }

    fn return_to_left(&mut self) -> Result<()> {
        let mut before = self.view.grab()?;
        // Bounded so that a page that keeps changing cannot trap us here.
        for _ in 0..60 {
            self.view.scroll(Axis::Horizontal, -MAX_NOTCHES)?;
            let after = self.settled()?;
            if same_picture(&before, &after) {
                break;
            }
            before = after;
        }
        Ok(())
    }

    /// Waits until two looks in a row show the same picture.
    fn settled(&mut self) -> Result<RgbaImage> {
        self.settled_within(self.timing.settle_limit)
    }

    fn settled_within(&mut self, limit: Duration) -> Result<RgbaImage> {
        sleep(self.timing.react);
        let started = Instant::now();
        let mut last = self.view.grab()?;
        loop {
            sleep(self.timing.poll);
            let next = self.view.grab()?;
            if same_picture(&last, &next) || started.elapsed() > limit {
                return Ok(next);
            }
            last = next;
        }
    }

    fn should_stop(&mut self) -> bool {
        if self.view.interrupted() {
            self.control.stop();
        }
        self.control.stopped()
    }

    fn report(&self, stitcher: &Stitcher) {
        self.control
            .length
            .store(stitcher.length(), Ordering::Relaxed);
    }

    fn too_large(&self, stitcher: &Stitcher, frame: &RgbaImage, axis: Axis, area: u64) -> bool {
        let across = match axis {
            Axis::Vertical => frame.width(),
            Axis::Horizontal => frame.height(),
        };
        u64::from(stitcher.length()) * u64::from(across) + area > MAX_PIXELS
    }
}

/// Adds what a picture shows, if needed. False if it connects to nothing.
fn follow(stitcher: &mut Stitcher, image: &RgbaImage, resting: bool) -> bool {
    let frame = stitcher.frame(image);
    if stitcher.unchanged(&frame) {
        return true;
    }
    let mut shift = stitcher.shift(&frame);
    if shift.is_none() && resting {
        shift = stitcher.careful_shift(&frame);
    }
    if let Some(shift) = shift {
        // The lines of a gliding page are slightly uneven, so wait until it
        // rests, unless it is about to leave the last picture behind.
        if resting || shift.unsigned_abs() as f32 > frame.length() as f32 * MAX_GLIDE {
            stitcher.place(frame, shift);
            stitcher.expect_shift(0);
        } else {
            stitcher.expect_shift(shift);
        }
        return true;
    }
    if stitcher.at_rest(&frame) {
        return true;
    }
    let found = stitcher.find_again(&frame);
    if let Some(shift) = found {
        stitcher.place(frame, shift);
        stitcher.expect_shift(0);
    }
    found.is_some()
}

fn finish(stitcher: Stitcher, end: End) -> Result<Capture> {
    let image = stitcher.finish().ok_or("Nothing was captured.")?;
    Ok(Capture { image, end })
}

/// Crops or pads on the right. A width of 0 keeps the image as it is.
fn fit_width(image: RgbaImage, width: u32) -> RgbaImage {
    if width == 0 || image.width() == width {
        return image;
    }
    let mut fitted = RgbaImage::from_pixel(width, image.height(), Rgba([255, 255, 255, 255]));
    image::imageops::replace(&mut fitted, &image, 0, 0);
    fitted
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{noise_page, view};

    struct FakeView {
        page: RgbaImage,
        size: (u32, u32),
        x: i64,
        y: i64,
        notch: i64,
        sideways_needs_shift: bool,
        shift: bool,
        interrupt_after: Option<usize>,
        scrolls: usize,
    }

    impl FakeView {
        fn new(page: RgbaImage, size: (u32, u32)) -> Self {
            Self {
                page,
                size,
                x: 0,
                y: 0,
                notch: 37,
                sideways_needs_shift: false,
                shift: false,
                interrupt_after: None,
                scrolls: 0,
            }
        }
    }

    impl View for FakeView {
        fn grab(&mut self) -> Result<RgbaImage> {
            let (w, h) = self.size;
            Ok(view(&self.page, self.x as u32, self.y as u32, w, h))
        }
        fn scroll(&mut self, axis: Axis, notches: i32) -> Result<()> {
            self.scrolls += 1;
            let step = i64::from(notches) * self.notch;
            match axis {
                Axis::Vertical => {
                    let limit = i64::from(self.page.height() - self.size.1);
                    self.y = (self.y + step).clamp(0, limit);
                }
                Axis::Horizontal if self.sideways_needs_shift && !self.shift => {}
                Axis::Horizontal => {
                    let limit = i64::from(self.page.width() - self.size.0);
                    self.x = (self.x + step).clamp(0, limit);
                }
            }
            Ok(())
        }
        fn try_other_sideways_scroll(&mut self) -> bool {
            !std::mem::replace(&mut self.shift, true)
        }
        fn interrupted(&mut self) -> bool {
            self.interrupt_after.is_some_and(|n| self.scrolls >= n)
        }
    }

    fn run(view: &mut FakeView, mode: Mode) -> Capture {
        Session {
            view,
            control: Arc::default(),
            timing: Timing {
                react: Duration::ZERO,
                poll: Duration::ZERO,
                settle_limit: Duration::from_millis(200),
                end_wait: Duration::ZERO,
            },
        }
        .automatic(mode)
        .unwrap()
    }

    #[test]
    fn captures_a_long_page() {
        let page = noise_page(300, 1500);
        let capture = run(&mut FakeView::new(page.clone(), (300, 260)), Mode::Down);
        assert_eq!(capture.end, End::ReachedEnd);
        assert!(capture.image == page);
    }

    #[test]
    fn captures_a_wide_page_and_falls_back_to_shift_scrolling() {
        let page = noise_page(1500, 260);
        let mut view = FakeView::new(page.clone(), (300, 260));
        view.sideways_needs_shift = true;
        let capture = run(&mut view, Mode::Right);
        assert_eq!(capture.end, End::ReachedEnd);
        assert!(capture.image == page);
    }

    #[test]
    fn captures_a_page_that_is_long_and_wide() {
        let page = noise_page(900, 800);
        let capture = run(&mut FakeView::new(page.clone(), (300, 260)), Mode::Both);
        assert_eq!(capture.end, End::ReachedEnd);
        assert_eq!(capture.image.dimensions(), page.dimensions());
        assert!(capture.image == page);
    }

    #[test]
    fn a_page_that_fits_is_captured_as_is() {
        let page = noise_page(300, 260);
        for mode in [Mode::Down, Mode::Right, Mode::Both] {
            let capture = run(&mut FakeView::new(page.clone(), (300, 260)), mode);
            assert_eq!(capture.end, End::ReachedEnd);
            assert!(capture.image == page);
        }
    }

    #[test]
    fn keeps_what_it_has_when_the_user_interrupts() {
        let page = noise_page(300, 3000);
        let mut fake = FakeView::new(page.clone(), (300, 260));
        fake.interrupt_after = Some(4);
        let capture = run(&mut fake, Mode::Down);
        assert_eq!(capture.end, End::Stopped);
        let height = capture.image.height();
        assert!(height > 260 && height < 3000);
        assert!(capture.image == view(&page, 0, 0, 300, height));
    }

    #[test]
    fn takes_smaller_steps_when_a_notch_overshoots() {
        // The first notch is small, then the app speeds up.
        struct Accelerating(FakeView);
        impl View for Accelerating {
            fn grab(&mut self) -> Result<RgbaImage> {
                self.0.grab()
            }
            fn scroll(&mut self, axis: Axis, notches: i32) -> Result<()> {
                let boost = if notches.abs() > 2 { 3 } else { 1 };
                self.0.scroll(axis, notches * boost)
            }
        }
        let page = noise_page(300, 1500);
        let mut view = Accelerating(FakeView::new(page.clone(), (300, 260)));
        let capture = Session {
            view: &mut view,
            control: Arc::default(),
            timing: Timing {
                react: Duration::ZERO,
                poll: Duration::ZERO,
                settle_limit: Duration::from_millis(200),
                end_wait: Duration::ZERO,
            },
        }
        .automatic(Mode::Down)
        .unwrap();
        assert_eq!(capture.end, End::ReachedEnd);
        assert!(capture.image == page);
    }

    /// Shows the page at one place after the other, then presses Done.
    struct ByHand {
        page: RgbaImage,
        places: Vec<u32>,
        looks: usize,
        control: Arc<Control>,
        lost: Vec<bool>,
    }

    impl View for ByHand {
        fn grab(&mut self) -> Result<RgbaImage> {
            let last = self.places.len() - 1;
            let y = self.places[self.looks.min(last)];
            if self.looks == last {
                self.control.stop();
            }
            self.looks += 1;
            self.lost.push(self.control.lost());
            Ok(view(&self.page, 0, y, 300, 260))
        }
        fn scroll(&mut self, _: Axis, _: i32) -> Result<()> {
            panic!("must not scroll by itself");
        }
    }

    fn scroll_by_hand(page: &RgbaImage, places: Vec<u32>) -> (RgbaImage, Vec<bool>) {
        let control = Arc::<Control>::default();
        let mut by_hand = ByHand {
            page: page.clone(),
            places,
            looks: 0,
            control: control.clone(),
            lost: Vec::new(),
        };
        let capture = Session {
            view: &mut by_hand,
            control,
            timing: Timing {
                react: Duration::ZERO,
                poll: Duration::ZERO,
                ..Timing::default()
            },
        }
        .by_hand(Axis::Vertical)
        .unwrap();
        assert_eq!(capture.end, End::Stopped);
        (capture.image, by_hand.lost)
    }

    #[test]
    fn follows_the_user_down_with_pauses() {
        let page = noise_page(300, 2000);
        let mut places = vec![0, 0];
        for rest in [130, 400, 900] {
            let from = *places.last().unwrap();
            places.extend((from..=rest).step_by(23));
            places.extend([rest, rest]);
        }
        let (image, lost) = scroll_by_hand(&page, places);
        assert!(image == view(&page, 0, 0, 300, 900 + 260));
        assert!(!lost.contains(&true));
    }

    #[test]
    fn scrolling_back_up_is_fine() {
        let page = noise_page(300, 2000);
        let mut places: Vec<u32> = vec![0, 0];
        places.extend((0..500).step_by(31));
        places.extend((90..500).rev().step_by(40));
        places.extend([90, 90]);
        places.extend((90..700).step_by(50));
        places.extend([700, 700]);
        let (image, lost) = scroll_by_hand(&page, places);
        assert!(image == view(&page, 0, 0, 300, 700 + 260));
        assert!(!lost.contains(&true));
    }

    #[test]
    fn a_jump_too_far_is_reported_until_the_user_returns() {
        let page = noise_page(300, 3000);
        let places = vec![
            0, 0, 100, 200, 200, 200, 1800, 1800, 1800, 150, 150, 150, 300, 420, 420, 420,
        ];
        let (image, lost) = scroll_by_hand(&page, places);
        assert!(image == view(&page, 0, 0, 300, 420 + 260));
        assert!(lost.contains(&true));
        assert_eq!(lost.last(), Some(&false));
    }
}
