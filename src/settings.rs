//! Choices that are remembered between runs.

use serde::{Deserialize, Serialize};

use crate::editor::{Style, WatermarkChoice};
use crate::export::Options;
use crate::record::Format;
use crate::session::Mode;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Extent {
    Part,
    Whole,
    /// More than fits the screen. Only for pictures.
    LongPage,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Record instead of taking a picture.
    pub record: bool,
    /// Draw on the screen first.
    pub draw: bool,
    /// After drawing, take only a part of the screen.
    pub draw_part: bool,
    pub extent: Extent,
    /// Which way a long page is scrolled.
    pub direction: Mode,
    pub by_hand: bool,
    /// Seconds before the screen is read. Not kept between runs:
    /// a wait is for one occasion, and later looks as if the app hangs.
    #[serde(skip)]
    pub delay: u64,
    pub style: Style,
    pub watermark: WatermarkChoice,
    pub scale: f32,
    pub jpeg_quality: u8,
    pub paged: bool,
    pub record_as: Format,
    pub record_scale: f32,
    /// Seconds between the frames that are saved as pictures.
    pub frame_gap: f32,
    pub every_frame: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let options = Options::default();
        Self {
            record: false,
            draw: false,
            draw_part: false,
            extent: Extent::Part,
            direction: Mode::Down,
            by_hand: false,
            delay: 0,
            style: Style::default(),
            watermark: WatermarkChoice::default(),
            scale: options.scale,
            jpeg_quality: options.jpeg_quality,
            paged: options.paged,
            record_as: Format::Mp4,
            record_scale: 1.0,
            frame_gap: 1.0,
            every_frame: false,
        }
    }
}

impl Settings {
    /// The app has to do the scrolling itself to go both ways.
    pub fn user_scrolls(&self) -> bool {
        self.by_hand && self.direction != Mode::Both
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_restart() {
        let settings = Settings {
            direction: Mode::Both,
            jpeg_quality: 60,
            ..Settings::default()
        };
        let text = ron::to_string(&settings).unwrap();
        let back: Settings = ron::from_str(&text).unwrap();
        assert!(back.direction == Mode::Both && back.jpeg_quality == 60);
        // An earlier version had other entries.
        let old: Settings = ron::from_str("(scroll:None,delay:3,jpeg_quality:50)").unwrap();
        assert!(old.direction == Mode::Down && old.delay == 0 && old.jpeg_quality == 50);
    }
}
