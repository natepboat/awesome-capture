//! Writes H.264 video to an MP4 file. [`crate::video`] reads it back.

use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use image::RgbaImage;
use openh264::OpenH264API;
use openh264::encoder::{
    Complexity, Encoder, EncoderConfig, FrameRate, FrameType, IntraFramePeriod, RateControlMode,
    UsageType, VuiConfig,
};
use openh264::formats::{RgbaSliceU8, YUVBuffer};

use crate::video::{Track, boxes, find, read_index, stretches, track, u32_at};

/// Time units per second in the file.
const TIMESCALE: u64 = 1000;
/// The largest picture the encoder accepts, either way up.
pub const LONG_SIDE: u32 = 3840;
pub const SHORT_SIDE: u32 = 2160;
/// The video data starts after the file header and its own long header.
const DATA_START: u64 = 32 + 16;

struct Sample {
    offset: u64,
    size: u32,
    duration: u32,
    /// Players can jump to these.
    key: bool,
}

pub struct Mp4 {
    path: PathBuf,
    file: BufWriter<File>,
    encoder: Encoder,
    size: (u32, u32),
    samples: Vec<Sample>,
    position: u64,
    ended: u64,
    sps: Vec<u8>,
    pps: Vec<u8>,
}

impl Mp4 {
    /// Both sides must be even.
    pub fn create(path: &Path, size: (u32, u32), fps: u32) -> Result<Self, String> {
        let (long, short) = (size.0.max(size.1), size.0.min(size.1));
        if long > LONG_SIDE || short > SHORT_SIDE {
            return Err(format!(
                "Videos can be saved up to {LONG_SIDE} × {SHORT_SIDE}. This one is larger."
            ));
        }
        let config = EncoderConfig::new()
            // The mode made for screen content is three times slower without the
            // encoder's assembly code, too slow for a whole screen.
            .usage_type(UsageType::CameraVideoRealTime)
            .complexity(Complexity::Low)
            // A fixed quality: text stays sharp, and still parts cost almost nothing.
            .rate_control_mode(RateControlMode::Off)
            .skip_frames(false)
            .adaptive_quantization(false)
            .background_detection(false)
            .max_frame_rate(FrameRate::from_hz(fps as f32))
            .intra_frame_period(IntraFramePeriod::from_num_frames(fps * 10))
            .vui(VuiConfig::bt601());
        let encoder = Encoder::with_api_config(OpenH264API::from_source(), config)
            .map_err(|e| format!("Could not start the video encoder: {e}"))?;
        let mut file = BufWriter::new(File::create(path).map_err(|e| e.to_string())?);
        let start = [
            atom(b"ftyp", &[b"isom\0\0\x02\0isomiso2avc1mp41"]),
            // The length is filled in at the end.
            [&1u32.to_be_bytes()[..], b"mdat", &[0; 8]].concat(),
        ]
        .concat();
        debug_assert_eq!(start.len() as u64, DATA_START);
        file.write_all(&start).map_err(|e| e.to_string())?;
        Ok(Self {
            path: path.into(),
            file,
            encoder,
            size,
            samples: Vec::new(),
            position: DATA_START,
            ended: 0,
            sps: Vec::new(),
            pps: Vec::new(),
        })
    }

    /// Adds a picture that stays on screen until `until`.
    pub fn add(&mut self, picture: &RgbaImage, until: Duration) -> Result<(), String> {
        let end = until.as_millis() as u64 * TIMESCALE / 1000;
        let duration = end.saturating_sub(self.ended).max(1) as u32;
        let (width, height) = (self.size.0 as usize, self.size.1 as usize);
        let yuv = YUVBuffer::from_rgba8_source(RgbaSliceU8::new(picture.as_raw(), (width, height)));
        let coded = self
            .encoder
            .encode(&yuv)
            .map_err(|e| format!("Could not encode the video: {e}"))?;

        let mut data = Vec::new();
        for layer in (0..coded.num_layers()).filter_map(|i| coded.layer(i)) {
            for unit in (0..layer.nal_count()).filter_map(|i| layer.nal_unit(i)) {
                let unit = without_start_code(unit);
                match unit.first().map(|b| b & 31) {
                    Some(7) => self.sps = unit.to_vec(),
                    Some(8) => self.pps = unit.to_vec(),
                    Some(_) => {
                        data.extend((unit.len() as u32).to_be_bytes());
                        data.extend(unit);
                    }
                    None => {}
                }
            }
        }
        if data.is_empty() {
            // The encoder left this picture out: the last one stays longer.
            if let Some(last) = self.samples.last_mut() {
                last.duration += duration;
                self.ended += u64::from(duration);
            }
            return Ok(());
        }
        self.file.write_all(&data).map_err(|e| e.to_string())?;
        self.samples.push(Sample {
            offset: self.position,
            size: data.len() as u32,
            duration,
            key: coded.frame_type() == FrameType::IDR,
        });
        self.position += data.len() as u64;
        self.ended += u64::from(duration);
        Ok(())
    }

    pub fn finish(mut self) -> Result<Track, String> {
        if self.sps.len() < 4 || self.samples.is_empty() {
            return Err("The video is empty.".into());
        }
        let index = self.index();
        let mut write = || {
            self.file.write_all(&index)?;
            // The data block counts its own headers, but not the file header.
            self.file.seek(SeekFrom::Start(32 + 8))?;
            self.file.write_all(&(self.position - 32).to_be_bytes())?;
            self.file.flush()
        };
        write().map_err(|e: std::io::Error| e.to_string())?;
        drop(self.file);
        Track::read(&self.path)
    }

    /// Everything players need to know about the data before it.
    fn index(&self) -> Vec<u8> {
        let (width, height) = self.size;
        let length = (self.ended as u32).to_be_bytes();
        let scale = (TIMESCALE as u32).to_be_bytes();
        let count = (self.samples.len() as u32).to_be_bytes();
        let one = 1u32.to_be_bytes();
        let zero = [0u8; 4];
        let upright: Vec<u8> = [0x10000u32, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000]
            .iter()
            .flat_map(|n| n.to_be_bytes())
            .collect();

        let movie = atom(
            b"mvhd",
            &[
                &[0; 12],
                &scale,
                &length,
                &0x10000u32.to_be_bytes(),
                &[1, 0],
                &[0; 10],
                &upright,
                &[0; 24],
                // The next free number for a track. Sound may take 2.
                &3u32.to_be_bytes(),
            ],
        );
        let track = atom(
            b"tkhd",
            &[
                // Enabled, and part of the movie.
                &[0, 0, 0, 3],
                &[0; 8],
                &one,
                &zero,
                &length,
                &[0; 16],
                &upright,
                &(width << 16).to_be_bytes(),
                &(height << 16).to_be_bytes(),
            ],
        );
        let media = atom(
            b"mdhd",
            // 0x55C4 stands for "no language".
            &[&[0; 12], &scale, &length, &[0x55, 0xC4, 0, 0]],
        );
        let handler = atom(b"hdlr", &[&[0; 8], b"vide", &[0; 12], b"Video\0"]);
        let source = atom(
            b"dinf",
            &[&atom(b"dref", &[&zero, &one, &atom(b"url ", &[&one])])],
        );

        let decoder = atom(
            b"avcC",
            &[
                &[1],
                &self.sps[1..4],
                // Lengths take 4 bytes; one SPS follows.
                &[0xFF, 0xE1],
                &(self.sps.len() as u16).to_be_bytes(),
                &self.sps,
                &[1],
                &(self.pps.len() as u16).to_be_bytes(),
                &self.pps,
            ],
        );
        let format = atom(
            b"avc1",
            &[
                &[0, 0, 0, 0, 0, 0, 0, 1],
                &[0; 16],
                &(width as u16).to_be_bytes(),
                &(height as u16).to_be_bytes(),
                &0x0048_0000u32.to_be_bytes(),
                &0x0048_0000u32.to_be_bytes(),
                &zero,
                &[0, 1],
                &[0; 32],
                &[0, 24, 0xFF, 0xFF],
                &decoder,
            ],
        );
        let each = |value: fn(&Sample) -> Vec<u8>| -> Vec<u8> {
            self.samples.iter().flat_map(value).collect()
        };
        let keys: Vec<u8> = (1u32..)
            .zip(&self.samples)
            .filter(|(_, sample)| sample.key)
            .flat_map(|(number, _)| number.to_be_bytes())
            .collect();
        let table = atom(
            b"stbl",
            &[
                &atom(b"stsd", &[&zero, &one, &format]),
                &atom(
                    b"stts",
                    &[
                        &zero,
                        &count,
                        &each(|s| [1u32.to_be_bytes(), s.duration.to_be_bytes()].concat()),
                    ],
                ),
                &atom(
                    b"stss",
                    &[&zero, &(keys.len() as u32 / 4).to_be_bytes(), &keys],
                ),
                // Every chunk holds one sample.
                &atom(b"stsc", &[&zero, &one, &one, &one, &one]),
                &atom(
                    b"stsz",
                    &[&zero, &zero, &count, &each(|s| s.size.to_be_bytes().into())],
                ),
                &atom(
                    b"co64",
                    &[&zero, &count, &each(|s| s.offset.to_be_bytes().into())],
                ),
            ],
        );
        let video = atom(b"vmhd", &[&[0, 0, 0, 1], &[0; 8]]);
        let info = atom(b"minf", &[&video, &source, &table]);
        let media = atom(b"mdia", &[&media, &handler, &info]);
        atom(b"moov", &[&movie, &atom(b"trak", &[&track, &media])])
    }
}

/// Copies the sound of another video into one written by [`Mp4`].
pub fn add_sound(path: &Path, source: &Path) -> Result<(), String> {
    let problem = |e: std::io::Error| format!("Could not copy the sound: {e}");
    let mut from = File::open(source).map_err(problem)?;
    let (_, index) = read_index(&mut from)?;
    let Some(sound) = track(&index, b"soun") else {
        return Ok(());
    };
    let length = from.metadata().map_err(problem)?.len();
    let scale = find(&index, &[b"mvhd"]).and_then(|header| {
        let at = if *header.first()? == 1 { 20 } else { 12 };
        u32_at(header, at).filter(|&scale| scale > 0)
    });
    let (Some(stretches), Some(scale)) = (stretches(sound, length), scale) else {
        return Err("Could not copy the sound: the file is damaged.".into());
    };

    // The sound goes where the index was, and a new index follows.
    let mut to = File::options()
        .read(true)
        .write(true)
        .open(path)
        .map_err(problem)?;
    let (start, index) = read_index(&mut to)?;
    let total: u64 = stretches.iter().map(|(_, length)| length).sum();
    let mut places = Vec::with_capacity(stretches.len());
    let copy = || {
        to.set_len(start)?;
        to.seek(SeekFrom::Start(start))?;
        to.write_all(
            &[
                &1u32.to_be_bytes()[..],
                b"mdat",
                &(total + 16).to_be_bytes(),
            ]
            .concat(),
        )?;
        let mut at = start + 16;
        for (offset, length) in stretches {
            from.seek(SeekFrom::Start(offset))?;
            std::io::copy(&mut (&from).take(length), &mut to)?;
            places.push(at);
            at += length;
        }
        let sound = moved(b"trak", sound, &places, scale);
        to.write_all(&atom(b"moov", &[&index, &sound]))
    };
    copy().map_err(problem)
}

/// A box of a sound track with everything in it, changed to fit its new file.
fn moved(name: &[u8; 4], inside: &[u8], places: &[u64], scale: u32) -> Vec<u8> {
    let mut inside = inside.to_vec();
    let long = inside.first() == Some(&1);
    // Lengths are in the units of the movie, which differ from file to file.
    let rescale = |data: &mut [u8], at: usize| {
        let width = if long { 8 } else { 4 };
        if let Some(field) = data.get_mut(at..at + width) {
            let old = field.iter().fold(0, |sum, b| sum << 8 | u128::from(*b));
            let new = (old * u128::from(TIMESCALE) / u128::from(scale)) as u64;
            field.copy_from_slice(&new.to_be_bytes()[8 - width..]);
        }
    };
    match name {
        b"trak" | b"edts" | b"mdia" | b"minf" | b"stbl" => {
            inside = boxes(&inside)
                // Links to other tracks, which are not there any more.
                .filter(|(name, _)| *name != b"tref")
                .flat_map(|(name, inside)| moved(name, inside, places, scale))
                .collect();
        }
        b"tkhd" => {
            let (id, length) = if long { (20, 28) } else { (12, 20) };
            if let Some(field) = inside.get_mut(id..id + 4) {
                field.copy_from_slice(&2u32.to_be_bytes());
            }
            rescale(&mut inside, length);
        }
        b"elst" => {
            let step = if long { 20 } else { 12 };
            for at in (8..inside.len()).step_by(step) {
                rescale(&mut inside, at);
            }
        }
        b"stco" | b"co64" => {
            let list: Vec<u8> = places.iter().flat_map(|p| p.to_be_bytes()).collect();
            let count = (places.len() as u32).to_be_bytes();
            return atom(b"co64", &[&[0; 4], &count, &list]);
        }
        _ => {}
    }
    atom(name, &[&inside])
}

pub fn atom(name: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let body = parts.concat();
    let length = (body.len() + 8) as u32;
    [&length.to_be_bytes()[..], name, &body].concat()
}

fn without_start_code(unit: &[u8]) -> &[u8] {
    unit.strip_prefix(&[0, 0, 0, 1])
        .or_else(|| unit.strip_prefix(&[0, 0, 1]))
        .unwrap_or(unit)
}

#[cfg(test)]
mod tests {
    use image::Rgba;
    use openh264::decoder::Decoder;
    use openh264::formats::YUVSource;

    use super::*;

    fn find<'a>(data: &'a [u8], path: &[&[u8; 4]]) -> &'a [u8] {
        let Some((name, rest)) = path.split_first() else {
            return data;
        };
        let mut left = data;
        while left.len() >= 8 {
            let mut length = u32::from_be_bytes(left[..4].try_into().unwrap()) as usize;
            if length == 1 {
                length = u64::from_be_bytes(left[8..16].try_into().unwrap()) as usize;
            }
            if &left[4..8] == *name {
                return find(&left[8..length], rest);
            }
            left = &left[length..];
        }
        panic!("no {}", String::from_utf8_lossy(*name));
    }

    fn numbers(data: &[u8]) -> Vec<u32> {
        data.chunks(4)
            .map(|c| u32::from_be_bytes(c.try_into().unwrap()))
            .collect()
    }

    #[test]
    fn the_file_holds_every_picture_at_the_right_time() {
        let path = std::env::temp_dir().join(format!("awesome-test-{}.mp4", std::process::id()));
        let mut video = Mp4::create(&path, (64, 48), 30).unwrap();
        let colors = [[200, 30, 30, 255], [30, 200, 30, 255], [30, 30, 200, 255]];
        for (color, until) in colors.iter().zip([100, 1100, 1350]) {
            let picture = RgbaImage::from_pixel(64, 48, Rgba(*color));
            video.add(&picture, Duration::from_millis(until)).unwrap();
        }
        video.finish().unwrap();
        let file = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();

        let table = [b"moov", b"trak", b"mdia", b"minf", b"stbl"];
        let entry = |name| find(&file, &[&table[..], &[name]].concat());
        assert_eq!(
            numbers(entry(b"stts")),
            [0, 3, 1, 100, 1, 1000, 1, 250],
            "how long each picture stays"
        );
        assert_eq!(numbers(find(&file, &[b"moov", b"mvhd"]))[4], 1350);
        assert_eq!(numbers(entry(b"stss"))[2], 1, "starts with a key picture");

        // Decode what the tables point at.
        let decoder_info = &entry(b"stsd")[8 + 8 + 78 + 8..];
        let sps_length = usize::from(u16::from_be_bytes([decoder_info[6], decoder_info[7]]));
        let (sps, rest) = decoder_info[8..].split_at(sps_length);
        let start = [0, 0, 0, 1];
        let mut decoder = Decoder::new().unwrap();
        let headers = [&start[..], sps, &start, &rest[3..]].concat();
        decoder.decode(&headers).unwrap();
        let sizes = &numbers(entry(b"stsz"))[3..];
        let offsets = &numbers(entry(b"co64"))[2..];
        for (i, color) in colors.iter().enumerate() {
            let from = offsets[i * 2 + 1] as usize;
            let mut data = &file[from..from + sizes[i] as usize];
            let mut stream = Vec::new();
            while !data.is_empty() {
                let length = u32::from_be_bytes(data[..4].try_into().unwrap()) as usize;
                stream.extend(start);
                stream.extend(&data[4..4 + length]);
                data = &data[4 + length..];
            }
            let picture = decoder.decode(&stream).unwrap().expect("a picture");
            assert_eq!(picture.dimensions(), (64, 48));
            let mut rgb = vec![0; 64 * 48 * 3];
            picture.write_rgb8(&mut rgb);
            let middle = &rgb[(24 * 64 + 32) * 3..][..3];
            for (a, b) in middle.iter().zip(color) {
                assert!(a.abs_diff(*b) < 12, "{middle:?} instead of {color:?}");
            }
        }
    }
}
