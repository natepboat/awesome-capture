//! Helpers shared by unit tests.

use image::{Rgba, RgbaImage, imageops};

/// A page of repeatable pseudo-random "text": dark blocks on white lines.
pub fn noise_page(width: u32, height: u32) -> RgbaImage {
    let mut page = RgbaImage::from_pixel(width, height, Rgba([255, 255, 255, 255]));
    let mut state = 0x9E37_79B9_u32 ^ width.wrapping_mul(31) ^ height;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state
    };
    for y in (2..height).step_by(7) {
        let mut x = next() % 12;
        while x < width {
            let length = 3 + next() % 20;
            let shade = (next() % 160) as u8;
            paint_rect(
                &mut page,
                x,
                y,
                length,
                4,
                Rgba([shade, shade / 2, shade, 255]),
            );
            x += length + 2 + next() % 14;
        }
    }
    page
}

pub fn paint_rect(image: &mut RgbaImage, x: u32, y: u32, w: u32, h: u32, color: Rgba<u8>) {
    for py in y..(y + h).min(image.height()) {
        for px in x..(x + w).min(image.width()) {
            image.put_pixel(px, py, color);
        }
    }
}

pub fn view(page: &RgbaImage, x: u32, y: u32, w: u32, h: u32) -> RgbaImage {
    imageops::crop_imm(page, x, y, w, h).to_image()
}
