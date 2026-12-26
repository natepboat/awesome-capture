//! Screenshots with scrolling capture and markup, and screen recording.

pub mod app;
pub mod cli;
pub mod clip;
mod command;
mod drawing;
pub mod editor;
pub mod export;
mod icons;
pub mod instance;
#[cfg(target_os = "macos")]
mod mac;
pub mod markup;
mod mcp;
pub mod menu;
pub mod mp4;
pub mod record;
pub mod screen;
pub mod session;
pub mod settings;
mod sketch;
pub mod stitch;
#[cfg(test)]
mod testing;
pub mod text;
pub mod video;
