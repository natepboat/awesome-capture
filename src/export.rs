//! Saves a finished picture as PNG, JPEG or PDF.

use std::borrow::Cow;
use std::fs;
use std::io::Write;
use std::path::Path;

use flate2::{Compression, write::ZlibEncoder};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{DynamicImage, ExtendedColorType, ImageEncoder, RgbImage, RgbaImage, imageops};
use pdf_writer::{Content, Filter, Finish, Name, Pdf, Rect, Ref};

/// A4 in PDF points.
const PAGE_WIDTH: f32 = 595.0;
const PAGE_HEIGHT: f32 = 842.0;
/// JPEG cannot store longer sides.
const JPEG_LIMIT: u32 = 65_535;

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// 1.0 keeps the captured size; 0.5 halves the width and height.
    pub scale: f32,
    pub jpeg_quality: u8,
    /// Splits a tall PDF into A4 pages. Otherwise it is one page of the
    /// capture's shape.
    pub paged: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            scale: 1.0,
            jpeg_quality: 85,
            paged: true,
        }
    }
}

/// Saves in the format given by the file name's ending.
pub fn save(image: &RgbaImage, path: &Path, options: Options) -> Result<(), String> {
    let extension = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let failed = |e: String| format!("Could not save {}: {e}", path.display());
    let image = &*shrink(image, options.scale);
    match extension.as_str() {
        "png" => png(image)
            .and_then(|bytes| fs::write(path, bytes).map_err(|e| e.to_string()))
            .map_err(failed),
        "jpg" | "jpeg" => {
            if image.width().max(image.height()) > JPEG_LIMIT {
                return Err(failed(
                    "it is too long for JPEG. Save it as PNG or PDF.".into(),
                ));
            }
            let mut bytes = Vec::new();
            DynamicImage::ImageRgba8(image.clone())
                .to_rgb8()
                .write_with_encoder(JpegEncoder::new_with_quality(
                    &mut bytes,
                    options.jpeg_quality.clamp(1, 100),
                ))
                .map_err(|e| failed(e.to_string()))?;
            fs::write(path, bytes).map_err(|e| failed(e.to_string()))
        }
        "pdf" => fs::write(path, pdf(image, options.paged)).map_err(|e| failed(e.to_string())),
        _ => Err(failed("use a name ending in .png, .jpg or .pdf.".into())),
    }
}

/// Resizes for a smaller file. Returns the image unchanged at full size.
pub fn shrink(image: &RgbaImage, scale: f32) -> Cow<'_, RgbaImage> {
    if scale >= 1.0 {
        return Cow::Borrowed(image);
    }
    let side = |length: u32| ((length as f32 * scale).round() as u32).max(1);
    Cow::Owned(imageops::resize(
        image,
        side(image.width()),
        side(image.height()),
        imageops::FilterType::Lanczos3,
    ))
}

/// Resizes only if a side is longer than `limit`.
pub fn shrink_to_fit(image: &RgbaImage, limit: u32) -> Cow<'_, RgbaImage> {
    shrink(
        image,
        limit as f32 / image.width().max(image.height()) as f32,
    )
}

/// Lossless. Plain pages compress best without a filter and photos with one,
/// so both are tried and the smaller file wins.
/// Saves as PNG without looking for the smallest file, for when there are many.
pub fn save_quickly(image: &RgbaImage, path: &Path) -> Result<(), String> {
    let mut bytes = Vec::new();
    DynamicImage::ImageRgba8(image.clone())
        .into_rgb8()
        .write_with_encoder(PngEncoder::new_with_quality(
            &mut bytes,
            CompressionType::Fast,
            FilterType::Adaptive,
        ))
        .map_err(|e| e.to_string())
        .and_then(|()| fs::write(path, bytes).map_err(|e| e.to_string()))
        .map_err(|e| format!("Could not save {}: {e}", path.display()))
}

fn png(image: &RgbaImage) -> Result<Vec<u8>, String> {
    // Captures are opaque; leaving out transparency saves space.
    let rgb: RgbImage = DynamicImage::ImageRgba8(image.clone()).into_rgb8();
    let encode = |filter| {
        let mut bytes = Vec::new();
        PngEncoder::new_with_quality(&mut bytes, CompressionType::Best, filter)
            .write_image(
                rgb.as_raw(),
                rgb.width(),
                rgb.height(),
                ExtendedColorType::Rgb8,
            )
            .map(|()| bytes)
            .map_err(|e| e.to_string())
    };
    let (plain, filtered) = std::thread::scope(|scope| {
        let plain = scope.spawn(|| encode(FilterType::NoFilter));
        let filtered = encode(FilterType::Adaptive);
        (plain.join().expect("encoding does not panic"), filtered)
    });
    let (plain, filtered) = (plain?, filtered?);
    Ok(if plain.len() < filtered.len() {
        plain
    } else {
        filtered
    })
}

fn pdf(image: &RgbaImage, paged: bool) -> Vec<u8> {
    let page_rows = (image.width() as f32 * PAGE_HEIGHT / PAGE_WIDTH) as u32;
    let paged = paged && image.height() > page_rows;
    let cuts = if paged {
        page_cuts(image, page_rows)
    } else {
        vec![0, image.height()]
    };

    let mut pdf = Pdf::new();
    let (catalog, tree) = (Ref::new(1), Ref::new(2));
    let count = cuts.len() - 1;
    let refs: Vec<[Ref; 3]> = (0..count as i32)
        .map(|i| [0, 1, 2].map(|k| Ref::new(3 + i * 3 + k)))
        .collect();
    pdf.catalog(catalog).pages(tree);
    pdf.pages(tree)
        .kids(refs.iter().map(|r| r[0]))
        .count(count as i32);

    for (part, [page_id, content_id, image_id]) in cuts.windows(2).zip(refs) {
        let (top, rows) = (part[0], part[1] - part[0]);
        // PDF pages may not be longer than 14400 points.
        let scale = (PAGE_WIDTH / image.width() as f32).min(14_400.0 / rows as f32);
        let (w, h) = (image.width() as f32 * scale, rows as f32 * scale);
        let page_height = if paged { PAGE_HEIGHT.max(h) } else { h };

        let mut page = pdf.page(page_id);
        page.media_box(Rect::new(0.0, 0.0, w, page_height))
            .parent(tree)
            .contents(content_id);
        page.resources().x_objects().pair(Name(b"Im"), image_id);
        page.finish();

        let mut content = Content::new();
        content.transform([w, 0.0, 0.0, h, 0.0, page_height - h]);
        content.x_object(Name(b"Im"));
        pdf.stream(content_id, &content.finish());

        let slice = imageops::crop_imm(image, 0, top, image.width(), rows).to_image();
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
        let rgb = DynamicImage::ImageRgba8(slice).to_rgb8();
        let packed = encoder
            .write_all(rgb.as_raw())
            .and_then(|()| encoder.finish())
            .expect("writing to memory cannot fail");
        let mut object = pdf.image_xobject(image_id, &packed);
        object
            .width(image.width() as i32)
            .height(rows as i32)
            .bits_per_component(8);
        object.color_space().device_rgb();
        object.filter(Filter::FlateDecode);
    }
    pdf.finish()
}

/// Rows where pages begin and end. Each cut moves up a little to a row of
/// one color if there is one, so that lines of text stay whole.
fn page_cuts(image: &RgbaImage, page_rows: u32) -> Vec<u32> {
    let plain = |y: u32| {
        let row = image.width() as usize * 4;
        let start = y as usize * row;
        let row = &image.as_raw()[start..start + row];
        row.as_chunks::<4>()
            .0
            .iter()
            .all(|p| (0..3).all(|i| p[i].abs_diff(row[i]) < 8))
    };
    let mut cuts = vec![0];
    let mut top = 0;
    while image.height() - top > page_rows {
        let latest = top + page_rows;
        let earliest = latest - page_rows / 6;
        top = (earliest..latest)
            .rev()
            .find(|&y| plain(y))
            .unwrap_or(latest)
            .max(top + 1);
        cuts.push(top);
    }
    cuts.push(image.height());
    cuts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{noise_page, paint_rect};
    use image::Rgba;

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("awesome-capture-{}-{name}", std::process::id()))
    }

    #[test]
    fn png_keeps_every_pixel_and_jpeg_keeps_the_size() {
        let page = noise_page(120, 400);
        let (png, jpg) = (temp("a.png"), temp("a.JPG"));
        save(&page, &png, Options::default()).unwrap();
        save(&page, &jpg, Options::default()).unwrap();
        assert!(image::open(&png).unwrap().to_rgba8() == page);
        assert_eq!(image::image_dimensions(&jpg).unwrap(), (120, 400));
        fs::remove_file(png).unwrap();
        fs::remove_file(jpg).unwrap();
    }

    #[test]
    fn png_is_smaller_than_the_usual_encoding() {
        let page = noise_page(800, 1200);
        let mut usual = Vec::new();
        PngEncoder::new(&mut usual)
            .write_image(page.as_raw(), 800, 1200, ExtendedColorType::Rgba8)
            .unwrap();
        let ours = png(&page).unwrap();
        assert!(
            ours.len() < usual.len(),
            "{} >= {}",
            ours.len(),
            usual.len()
        );
    }

    #[test]
    fn scaling_down_shrinks_both_sides() {
        let page = noise_page(120, 400);
        assert_eq!(shrink(&page, 0.5).dimensions(), (60, 200));
        assert!(*shrink(&page, 1.0) == page);
    }

    #[test]
    fn explains_what_went_wrong() {
        let page = noise_page(10, 10);
        assert!(
            save(&page, Path::new("x.gif"), Options::default())
                .unwrap_err()
                .contains(".png")
        );
        let long = RgbaImage::new(1, 70_000);
        assert!(
            save(&long, &temp("l.jpg"), Options::default())
                .unwrap_err()
                .contains("too long")
        );
    }

    #[test]
    fn splits_pages_between_lines_and_loses_nothing() {
        let mut image = RgbaImage::from_pixel(100, 500, Rgba([255, 255, 255, 255]));
        for y in (0..500).step_by(20) {
            paint_rect(&mut image, 10, y, 50, 14, Rgba([0, 0, 0, 255]));
        }
        let cuts = page_cuts(&image, 141);
        assert_eq!((cuts[0], *cuts.last().unwrap()), (0, 500));
        for pair in cuts.windows(2) {
            assert!(pair[1] > pair[0] && pair[1] - pair[0] <= 141);
        }
        for cut in &cuts[1..cuts.len() - 1] {
            assert!(cut % 20 >= 14, "cut through a line at {cut}");
        }
    }

    #[test]
    fn pdf_has_one_long_page_or_several() {
        let page = noise_page(100, 500);
        let count = |bytes: &[u8]| String::from_utf8_lossy(bytes).matches("/MediaBox").count();
        assert_eq!(count(&pdf(&page, false)), 1);
        assert_eq!(count(&pdf(&page, true)), 4);
    }
}
