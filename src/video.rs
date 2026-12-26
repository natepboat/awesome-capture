//! Reads H.264 video from MP4 and MOV files, whoever made them.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::iter::repeat_n;
use std::ops::Range;
use std::path::Path;
use std::time::Duration;

use image::{RgbaImage, imageops};
use openh264::decoder::{DecodeOptions, DecodedYUV, Decoder, Flush};
use openh264::formats::YUVSource;

const DAMAGED: &str = "The video file is damaged or incomplete.";
const START_CODE: [u8; 4] = [0, 0, 0, 1];
/// Longer lists of pictures than this are not from a real video.
const LARGEST_INDEX: u64 = 1 << 28;

struct Sample {
    offset: u64,
    size: u32,
    /// When it appears. Samples are stored in the order to decode them, which
    /// can be another one.
    shown: Duration,
    /// How many others appear before it.
    rank: usize,
    /// Decoding may be able to start here.
    key: bool,
}

/// Where the pictures of a video file are, and how to read them.
pub struct Track {
    samples: Vec<Sample>,
    /// When each picture appears, in order.
    starts: Vec<Duration>,
    end: Duration,
    /// What the decoder needs to know first.
    headers: Vec<u8>,
    /// How many bytes the length before each unit takes.
    length_size: usize,
    /// Before it is turned.
    size: (usize, usize),
    colors: Colors,
    quarter_turns: u8,
    has_sound: bool,
}

impl Track {
    pub fn read(path: &Path) -> Result<Self, String> {
        let mut file = File::open(path).map_err(|e| e.to_string())?;
        let length = file.metadata().map_err(|e| e.to_string())?.len();
        let (_, index) = read_index(&mut file)?;
        let video = track(&index, b"vide").ok_or("There is no video in this file.")?;
        let format = find(video, &[b"mdia", b"minf", b"stbl", b"stsd"])
            .and_then(|list| boxes(list.get(8..)?).next())
            .ok_or(DAMAGED)?;
        let codec = match format.0 {
            b"avc1" | b"avc3" => None,
            b"hvc1" | b"hev1" | b"dvh1" | b"dvhe" => Some("H.265 (HEVC)"),
            b"av01" => Some("AV1"),
            b"vp08" | b"vp09" => Some("VP8 or VP9"),
            b"encv" => Some("a copy-protected format"),
            _ => Some("a format the app does not know"),
        };
        if let Some(codec) = codec {
            return Err(format!(
                "This video is in {codec}. The app can open H.264 videos and GIF files."
            ));
        }
        if find(&index, &[b"mvex"]).is_some() {
            return Err(
                "This video is stored in fragments, which the app cannot open. \
                 Save it as an ordinary MP4 file first."
                    .into(),
            );
        }
        let has_sound = track(&index, b"soun").is_some();
        Self::parse(video, format.1, length, has_sound)?.ok_or_else(|| DAMAGED.into())
    }

    /// `Ok(None)` if something is missing or makes no sense.
    fn parse(
        video: &[u8],
        format: &[u8],
        file_length: u64,
        has_sound: bool,
    ) -> Result<Option<Self>, String> {
        let decoder = (|| {
            let extra = format.get(78..)?;
            let info = find(extra, &[b"avcC"])?;
            let length_size = usize::from(info.get(4)? & 3) + 1;
            let mut headers = Vec::new();
            let mut first = None;
            let mut at = 5;
            for mask in [31, 255] {
                let count = info.get(at)? & mask;
                at += 1;
                for _ in 0..count {
                    let length = usize::from(u16_at(info, at)?);
                    let unit = info.get(at + 2..at + 2 + length)?;
                    first = first.or(Some(unit));
                    headers.extend(START_CODE);
                    headers.extend(unit);
                    at += 2 + length;
                }
            }
            let shape = Shape::parse(first?)?;
            let colors = find(extra, &[b"colr"]).and_then(Colors::parse);
            Some((length_size, headers, shape, colors))
        })();
        let Some((length_size, headers, shape, colors)) = decoder else {
            return Ok(None);
        };
        if !shape.common {
            return Err("This kind of H.264 video cannot be opened. \
                 Only 8-bit video that is not interlaced can."
                .into());
        }
        let (width, height) = shape.size;
        let guess = Colors {
            // What players assume if the file does not say.
            matrix: if width >= 1280 || height > 576 { 1 } else { 6 },
            full: false,
        };
        let samples = (|| {
            let mut samples = samples(video, file_length)?;
            // Time starts where the file says, as for the sound. Pictures before
            // that are not shown, and the first one after it is there at once.
            let first = samples.iter().map(|(_, shown, _)| *shown).min()?;
            let last = samples.iter().map(|(_, _, until)| *until).max()?;
            let start = first_moment(video)
                .filter(|start| *start < last)
                .unwrap_or(first);
            for (_, shown, until) in &mut samples {
                let own = *shown - start;
                *shown = if *shown == first { own.min(0) } else { own };
                *until -= start;
            }
            Some(samples)
        })();
        let Some(samples) = samples else {
            return Ok(None);
        };
        let scale = find(video, &[b"mdia", b"mdhd"]).and_then(|header| {
            let at = if *header.first()? == 1 { 20 } else { 12 };
            u32_at(header, at).filter(|&scale| scale > 0)
        });
        let Some(scale) = scale else {
            return Ok(None);
        };
        let time = |units: i64| {
            let nanos = units.max(0) as u128 * 1_000_000_000 / u128::from(scale);
            Duration::from_nanos(nanos.min(u64::MAX.into()) as u64)
        };
        let end = samples.iter().map(|(_, _, until)| time(*until)).max();
        let mut order: Vec<_> = (0..samples.len()).collect();
        order.sort_by_key(|&i| samples[i].1);
        let mut ranks = vec![0; order.len()];
        for (rank, i) in order.into_iter().enumerate() {
            ranks[i] = rank;
        }
        let samples: Vec<_> = samples
            .into_iter()
            .zip(ranks)
            .map(|((place, shown, _), rank)| Sample {
                rank,
                offset: place.offset,
                size: place.size,
                key: place.key,
                shown: time(shown),
            })
            .collect();
        let mut starts: Vec<_> = samples.iter().map(|sample| sample.shown).collect();
        starts.sort();
        Ok(Some(Self {
            samples,
            starts,
            end: end.unwrap_or_default(),
            headers,
            length_size,
            size: shape.size,
            colors: colors.or(shape.colors).unwrap_or(guess),
            quarter_turns: find(video, &[b"tkhd"]).map_or(0, quarter_turns),
            has_sound,
        }))
    }

    pub fn length(&self) -> Duration {
        self.end
    }

    pub fn has_sound(&self) -> bool {
        self.has_sound
    }
}

/// The time that counts as the start, if the file has a note about it.
fn first_moment(video: &[u8]) -> Option<i64> {
    let list = find(video, &[b"edts", b"elst"])?;
    let entries = list.get(8..)?;
    let mut times: Box<dyn Iterator<Item = i64>> = if list[0] == 1 {
        let (entries, _) = entries.as_chunks::<20>();
        Box::new(
            entries
                .iter()
                .filter_map(|e| Some(i64::from_be_bytes(e[8..16].try_into().ok()?))),
        )
    } else {
        let (entries, _) = entries.as_chunks::<12>();
        Box::new(
            entries
                .iter()
                .filter_map(|e| Some(u32_at(e, 4)? as i32 as i64)),
        )
    };
    // Below zero stands for a pause.
    times.find(|time| *time >= 0)
}

struct Place {
    offset: u64,
    size: u32,
    key: bool,
}

/// Every sample with the time it appears and the time it goes, in the units of
/// the track.
fn samples(video: &[u8], file_length: u64) -> Option<Vec<(Place, i64, i64)>> {
    let table = find(video, &[b"mdia", b"minf", b"stbl"])?;
    let sizes = sizes(table, file_length)?;
    let steps = rows::<2>(find(table, &[b"stts"])?.get(8..)?)
        .into_iter()
        .flat_map(|pair| repeat_n(pair[1], pair[0] as usize))
        .take(sizes.len())
        .collect::<Vec<_>>();
    let shifts = match find(table, &[b"ctts"]) {
        Some(list) => rows::<2>(list.get(8..)?)
            .into_iter()
            // Some are below zero.
            .flat_map(|pair| repeat_n(pair[1] as i32, pair[0] as usize))
            .take(sizes.len())
            .collect(),
        None => Vec::new(),
    };
    let keys: Option<Vec<_>> = match find(table, &[b"stss"]) {
        Some(list) => Some(numbers(list.get(8..)?).collect()),
        None => None,
    };
    let mut found = Vec::with_capacity(sizes.len());
    let mut time = 0;
    for (mut offset, range) in chunks(table, sizes.len())? {
        for i in range {
            let size = sizes[i];
            if offset.checked_add(size.into())? > file_length {
                return None;
            }
            let step = i64::from(*steps.get(i).or(steps.last())?);
            let shown = time + i64::from(shifts.get(i).copied().unwrap_or(0));
            let number = i as u32 + 1;
            let key = i == 0
                || keys
                    .as_ref()
                    .is_none_or(|k| k.binary_search(&number).is_ok());
            found.push((Place { offset, size, key }, shown, shown + step));
            offset += u64::from(size);
            time += step;
        }
    }
    (!found.is_empty()).then_some(found)
}

fn sizes(table: &[u8], file_length: u64) -> Option<Vec<u32>> {
    let list = find(table, &[b"stsz"])?;
    let (same, count) = (u32_at(list, 4)?, u32_at(list, 8)?);
    if same == 0 {
        return Some(numbers(list.get(12..)?).take(count as usize).collect());
    }
    (u64::from(same) * u64::from(count) <= file_length).then(|| vec![same; count as usize])
}

/// Where each run of samples starts, and which samples it has.
fn chunks(table: &[u8], samples: usize) -> Option<Vec<(u64, Range<usize>)>> {
    let offsets: Vec<u64> = match find(table, &[b"stco"]) {
        Some(list) => numbers(list.get(8..)?).map(u64::from).collect(),
        None => rows::<2>(find(table, &[b"co64"])?.get(8..)?)
            .into_iter()
            .map(|half| u64::from(half[0]) << 32 | u64::from(half[1]))
            .collect(),
    };
    let mut runs = rows::<3>(find(table, &[b"stsc"])?.get(8..)?)
        .into_iter()
        .peekable();
    let mut each = 0;
    let mut next = 0;
    let mut found = Vec::new();
    for (number, offset) in (1..).zip(offsets) {
        while let Some(run) = runs.next_if(|run| run[0] <= number) {
            each = run[1] as usize;
        }
        let end = next.max(samples.min(next + each));
        found.push((offset, next..end));
        next = end;
    }
    Some(found)
}

// ----- Boxes, which everything in the file is made of -----

pub type Name = [u8; 4];

/// The boxes in a row, with what is inside.
pub fn boxes(mut data: &[u8]) -> impl Iterator<Item = (&Name, &[u8])> {
    std::iter::from_fn(move || {
        let name = data.get(4..8)?.try_into().ok()?;
        let (start, length) = match u32_at(data, 0)? {
            0 => (8, data.len()),
            1 => (
                16,
                usize::try_from(u64::from(u32_at(data, 8)?) << 32 | u64::from(u32_at(data, 12)?))
                    .ok()?,
            ),
            length => (8, length as usize),
        };
        let inside = data.get(start..length)?;
        data = &data[length..];
        Some((name, inside))
    })
}

/// What is inside the first box along these names.
pub fn find<'a>(data: &'a [u8], path: &[&Name]) -> Option<&'a [u8]> {
    path.iter().try_fold(data, |data, name| {
        boxes(data)
            .find(|(n, _)| n == name)
            .map(|(_, inside)| inside)
    })
}

/// The first track of this kind.
pub fn track<'a>(index: &'a [u8], kind: &Name) -> Option<&'a [u8]> {
    boxes(index)
        .filter(|(name, _)| *name == b"trak")
        .map(|(_, track)| track)
        .find(|track| {
            find(track, &[b"mdia", b"hdlr"]).and_then(|h| h.get(8..12)) == Some(&kind[..])
        })
}

/// The box that says where everything is, and where it starts in the file.
pub fn read_index(file: &mut File) -> Result<(u64, Vec<u8>), String> {
    let length = file.metadata().map_err(|e| e.to_string())?.len();
    let mut at = 0;
    while at + 8 <= length {
        let mut head = [0; 16];
        let known = (length - at).min(16) as usize;
        file.seek(SeekFrom::Start(at))
            .and_then(|_| file.read_exact(&mut head[..known]))
            .map_err(|e| e.to_string())?;
        let short = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
        let (start, size) = match short {
            0 => (8, length - at),
            1 => (16, u64::from_be_bytes(head[8..].try_into().unwrap())),
            size => (8, size.into()),
        };
        if size < start || size > length - at {
            break;
        }
        if &head[4..8] == b"moov" {
            if size > LARGEST_INDEX {
                break;
            }
            let mut index = vec![0; (size - start) as usize];
            file.seek(SeekFrom::Start(at + start))
                .and_then(|_| file.read_exact(&mut index))
                .map_err(|e| e.to_string())?;
            return Ok((at, index));
        }
        at += size;
    }
    Err(DAMAGED.into())
}

/// The runs of bytes that hold a track, as place and length.
pub fn stretches(track: &[u8], file_length: u64) -> Option<Vec<(u64, u64)>> {
    let table = find(track, &[b"mdia", b"minf", b"stbl"])?;
    let sizes = sizes(table, file_length)?;
    chunks(table, sizes.len())?
        .into_iter()
        .map(|(offset, range)| {
            let length = sizes[range].iter().map(|&size| u64::from(size)).sum();
            (offset.checked_add(length)? <= file_length).then_some((offset, length))
        })
        .collect()
}

fn numbers(data: &[u8]) -> impl Iterator<Item = u32> {
    data.as_chunks().0.iter().map(|b| u32::from_be_bytes(*b))
}

/// The rows of a table with `N` numbers in each.
fn rows<const N: usize>(data: &[u8]) -> Vec<[u32; N]> {
    let numbers: Vec<_> = numbers(data).collect();
    numbers.as_chunks().0.to_vec()
}

pub fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

/// Phones store upright videos lying down and say how to turn them.
fn quarter_turns(header: &[u8]) -> u8 {
    let start = if header.first() == Some(&1) { 52 } else { 40 };
    let part = |i: usize| u32_at(header, start + i * 4).map_or(0, |n| (n as i32).signum());
    match (part(0), part(1), part(3), part(4)) {
        (0, 1, -1, 0) => 1,
        (-1, 0, 0, -1) => 2,
        (0, -1, 1, 0) => 3,
        _ => 0,
    }
}

// ----- What the video says about itself -----

/// How brightness and color become red, green and blue.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Colors {
    matrix: u16,
    /// Black is 0 and white is 255, instead of 16 and 235.
    full: bool,
}

impl Colors {
    fn parse(info: &[u8]) -> Option<Self> {
        let full = match info.get(..4)? {
            b"nclx" => info.get(10)? & 128 > 0,
            b"nclc" => false,
            _ => return None,
        };
        Self::new(u16_at(info, 8)?, full)
    }

    /// 2 stands for "not known".
    fn new(matrix: u16, full: bool) -> Option<Self> {
        (matrix != 2).then_some(Self { matrix, full })
    }

    fn picture(self, yuv: &DecodedYUV) -> RgbaImage {
        let (width, height) = yuv.dimensions();
        let mut image = RgbaImage::new(width as u32, height as u32);
        let (red, blue) = match self.matrix {
            1 => (0.2126, 0.0722),
            9 | 10 => (0.2627, 0.0593),
            _ if !self.full => {
                yuv.write_rgba8(&mut image);
                return image;
            }
            _ => (0.299, 0.114),
        };
        let green = 1.0 - red - blue;
        let (black, light, color) = if self.full {
            (0, 1.0, 1.0)
        } else {
            (16, 255.0 / 219.0, 255.0 / 224.0)
        };
        let fixed = |n: f64| (n * 65536.0).round() as i32;
        let light = fixed(light);
        let v_red = fixed(color * 2.0 * (1.0 - red));
        let u_blue = fixed(color * 2.0 * (1.0 - blue));
        let v_green = fixed(-color * 2.0 * (1.0 - red) * red / green);
        let u_green = fixed(-color * 2.0 * (1.0 - blue) * blue / green);
        let (y_stride, u_stride, v_stride) = yuv.strides();
        let (ys, us, vs) = (yuv.y(), yuv.u(), yuv.v());
        for (row, line) in image.chunks_exact_mut(width * 4).enumerate() {
            let y = &ys[row * y_stride..][..width];
            let u = &us[row / 2 * u_stride..][..width.div_ceil(2)];
            let v = &vs[row / 2 * v_stride..][..width.div_ceil(2)];
            for (((pair, y), u), v) in line.chunks_mut(8).zip(y.chunks(2)).zip(u).zip(v) {
                let (u, v) = (i32::from(*u) - 128, i32::from(*v) - 128);
                let add = [v_red * v, u_green * u + v_green * v, u_blue * u];
                for (pixel, y) in pair.as_chunks_mut::<4>().0.iter_mut().zip(y) {
                    let y = (i32::from(*y) - black) * light + 32768;
                    for (out, add) in pixel.iter_mut().zip(add) {
                        *out = ((y + add) >> 16).clamp(0, 255) as u8;
                    }
                    pixel[3] = 255;
                }
            }
        }
        image
    }
}

/// From the "sequence parameter set" of the video.
#[derive(Debug, PartialEq)]
struct Shape {
    size: (usize, usize),
    /// Has 8 bits, halved colors, and is not interlaced.
    common: bool,
    colors: Option<Colors>,
}

impl Shape {
    fn parse(unit: &[u8]) -> Option<Self> {
        let mut bits = Bits::new(unit.get(1..)?);
        let profile = bits.take(8)?;
        bits.take(16)?;
        bits.number()?;
        let mut common = true;
        if [100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 139, 134, 135].contains(&profile) {
            let chroma = bits.number()?;
            if chroma == 3 {
                bits.take(1)?;
            }
            let depths = (bits.number()?, bits.number()?);
            common = chroma == 1 && depths == (0, 0);
            bits.take(1)?;
            if bits.flag()? {
                for list in 0..if chroma == 3 { 12 } else { 8 } {
                    if bits.flag()? {
                        bits.skip_scaling_list(if list < 6 { 16 } else { 64 })?;
                    }
                }
            }
        }
        bits.number()?;
        match bits.number()? {
            0 => {
                bits.number()?;
            }
            1 => {
                bits.take(1)?;
                bits.number()?;
                bits.number()?;
                for _ in 0..bits.number()? {
                    bits.number()?;
                }
            }
            _ => {}
        }
        bits.number()?;
        bits.take(1)?;
        let (across, down) = (bits.number()? + 1, bits.number()? + 1);
        let whole = bits.flag()?;
        if !whole {
            common = false;
            bits.take(1)?;
        }
        bits.take(1)?;
        let mut cut = [0; 4];
        if bits.flag()? {
            for side in &mut cut {
                *side = bits.number()?;
            }
        }
        let fields = if whole { 1 } else { 2 };
        let side = |blocks: u32, cut: u32| blocks.checked_mul(16)?.checked_sub(cut);
        let width = side(across, cut[0].checked_add(cut[1])?.checked_mul(2)?)?;
        let height = side(
            down.checked_mul(fields)?,
            cut[2].checked_add(cut[3])?.checked_mul(2 * fields)?,
        )?;
        if width == 0 || height == 0 || width > 16384 || height > 16384 {
            return None;
        }
        Some(Self {
            size: (width as usize, height as usize),
            common,
            // Nothing important is missing if this ends early.
            colors: bits.colors().flatten(),
        })
    }
}

struct Bits {
    data: Vec<u8>,
    at: usize,
}

impl Bits {
    fn new(unit: &[u8]) -> Self {
        // A 3 after two zeros is only there to break up long runs of zeros.
        let mut data: Vec<u8> = Vec::with_capacity(unit.len());
        let mut zeros = 0;
        for &byte in unit {
            if zeros >= 2 && byte == 3 {
                zeros = 0;
                continue;
            }
            zeros = if byte == 0 { zeros + 1 } else { 0 };
            data.push(byte);
        }
        Self { data, at: 0 }
    }

    fn take(&mut self, count: u32) -> Option<u32> {
        let mut value = 0;
        for _ in 0..count {
            let byte = self.data.get(self.at / 8)?;
            value = value << 1 | u32::from(byte >> (7 - self.at % 8) & 1);
            self.at += 1;
        }
        Some(value)
    }

    fn flag(&mut self) -> Option<bool> {
        Some(self.take(1)? == 1)
    }

    /// Small numbers take fewer bits.
    fn number(&mut self) -> Option<u32> {
        let mut length = 0;
        while !self.flag()? {
            length += 1;
        }
        // Real ones are far smaller.
        (length < 31).then_some(())?;
        Some((1 << length) - 1 + self.take(length)?)
    }

    fn skip_scaling_list(&mut self, length: u32) -> Option<()> {
        let (mut last, mut next) = (8, 8);
        for _ in 0..length {
            if next != 0 {
                let code = i64::from(self.number()?);
                let change = if code % 2 == 1 {
                    (code + 1) / 2
                } else {
                    -code / 2
                };
                next = (last + change).rem_euclid(256);
            }
            if next != 0 {
                last = next;
            }
        }
        Some(())
    }

    fn colors(&mut self) -> Option<Option<Colors>> {
        if !self.flag()? {
            return None;
        }
        if self.flag()? && self.take(8)? == 255 {
            self.take(32)?;
        }
        if self.flag()? {
            self.take(1)?;
        }
        if !self.flag()? {
            return None;
        }
        self.take(3)?;
        let full = self.flag()?;
        if !self.flag()? {
            return None;
        }
        self.take(16)?;
        Some(Colors::new(self.take(8)? as u16, full))
    }
}

// ----- Playing -----

pub struct Player<'a> {
    file: File,
    decoder: Decoder,
    track: &'a Track,
    /// The next sample to decode and the next picture to come out.
    sample: usize,
    picture: usize,
}

impl<'a> Player<'a> {
    /// Starts at the last place before `from` where decoding can start.
    pub fn open(path: &Path, track: &'a Track, from: Duration) -> Result<Self, String> {
        let mut decoder = Decoder::new().map_err(|e| e.to_string())?;
        decoder.decode(&track.headers).map_err(|e| e.to_string())?;
        let mut player = Self {
            file: File::open(path).map_err(|e| e.to_string())?,
            decoder,
            track,
            sample: 0,
            picture: 0,
        };
        for (i, sample) in track.samples.iter().enumerate().rev() {
            if sample.key && sample.shown <= from && (i == 0 || player.is_fresh_start(sample)?) {
                player.sample = i;
                player.picture = sample.rank;
                break;
            }
        }
        Ok(player)
    }

    /// Some places that files offer still need pictures from before.
    fn is_fresh_start(&mut self, sample: &Sample) -> Result<bool, String> {
        let data = self.read(sample)?;
        Ok(units(&data, self.track.length_size).any(|unit| unit[0] & 31 == 5))
    }

    fn read(&mut self, sample: &Sample) -> Result<Vec<u8>, String> {
        let mut data = vec![0; sample.size as usize];
        self.file
            .seek(SeekFrom::Start(sample.offset))
            .and_then(|_| self.file.read_exact(&mut data))
            .map_err(|e| format!("Could not read the video: {e}"))?;
        Ok(data)
    }

    /// The next picture that is still shown after `after`, and until when.
    pub fn next(&mut self, after: Duration) -> Result<Option<(RgbaImage, Duration)>, String> {
        let track = self.track;
        loop {
            let ended = self.sample >= track.samples.len();
            let mut stream = Vec::new();
            // At the end, nothing goes in and the pictures left come out.
            if let Some(sample) = track.samples.get(self.sample) {
                let data = self.read(sample)?;
                for unit in units(&data, track.length_size) {
                    stream.extend(START_CODE);
                    stream.extend(unit);
                }
                self.sample += 1;
                if stream.is_empty() {
                    continue;
                }
            }
            let flush = if ended { Flush::Flush } else { Flush::NoFlush };
            let options = DecodeOptions::new().flush_after_decode(flush);
            // Pictures come out in the order to show them, some of them later.
            let picture = self
                .decoder
                .decode_with_options(&stream, options)
                .map_err(|e| format!("Could not read the video: {e}"))?;
            let Some(picture) = picture else {
                if ended {
                    return Ok(None);
                }
                continue;
            };
            self.picture += 1;
            let until = *track.starts.get(self.picture).unwrap_or(&track.end);
            if until <= after {
                continue;
            }
            if picture.dimensions() != track.size {
                return Err("The size of this video changes, which the app cannot show.".into());
            }
            let picture = track.colors.picture(&picture);
            let turned = match track.quarter_turns {
                1 => imageops::rotate90(&picture),
                2 => imageops::rotate180(&picture),
                3 => imageops::rotate270(&picture),
                _ => picture,
            };
            return Ok(Some((turned, until)));
        }
    }
}

/// Files store the length before each unit.
fn units(mut data: &[u8], length_size: usize) -> impl Iterator<Item = &[u8]> {
    std::iter::from_fn(move || {
        loop {
            let (length, rest) = data.split_at_checked(length_size)?;
            let length = length.iter().fold(0, |sum, b| sum << 8 | usize::from(*b));
            let (unit, rest) = rest.split_at_checked(length)?;
            data = rest;
            if !unit.is_empty() {
                return Some(unit);
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;
    use crate::clip::Clip;
    use crate::mp4::{Mp4, add_sound, atom};
    use crate::record::Format;

    fn list(numbers: &[u32]) -> Vec<u8> {
        numbers.iter().flat_map(|n| n.to_be_bytes()).collect()
    }

    /// A small video whose upper left corner is red, after a change to its bytes.
    fn video(change: impl Fn(&mut Vec<u8>)) -> std::path::PathBuf {
        let path = Clip::new_path(Format::Mp4);
        let mut video = Mp4::create(&path, (96, 64), 30).unwrap();
        for i in 1..=3 {
            let picture = RgbaImage::from_fn(96, 64, |x, y| {
                Rgba(if x < 32 && y < 32 {
                    [220, 20, 20, 255]
                } else {
                    [20, 20, 20 * i, 255]
                })
            });
            let until = Duration::from_millis(u64::from(i) * 500);
            video.add(&picture, until).unwrap();
        }
        video.finish().unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        change(&mut bytes);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// Where the inside of a box starts.
    fn place(bytes: &[u8], name: &Name) -> usize {
        // The index comes last, so that video data cannot be mistaken for it.
        bytes.windows(4).rposition(|w| w == name).unwrap() + 4
    }

    #[test]
    fn pictures_that_are_stored_out_of_order_get_their_own_times() {
        let table = [
            atom(b"stsz", &[&list(&[0, 0, 5, 10, 20, 30, 40, 50])]),
            // Two chunks of two samples, then one of one.
            atom(b"stsc", &[&list(&[0, 2, 1, 2, 1, 3, 1, 1])]),
            atom(b"stco", &[&list(&[0, 3, 100, 500, 900])]),
            atom(b"stts", &[&list(&[0, 2, 4, 10, 1, 15])]),
            // Shown as 1 3 2 5 4, once with a time below zero.
            atom(
                b"ctts",
                &[&list(&[0, 5, 1, 0, 1, 10, 1, -10i32 as u32, 1, 10, 1, 0])],
            ),
            atom(b"stss", &[&list(&[0, 2, 1, 4])]),
        ]
        .concat();
        let track = atom(b"mdia", &[&atom(b"minf", &[&atom(b"stbl", &[&table])])]);
        let found = samples(&track, 1000).unwrap();
        let places: Vec<_> = found
            .iter()
            .map(|(p, ..)| (p.offset, p.size, p.key))
            .collect();
        assert_eq!(
            places,
            [
                (100, 10, true),
                (110, 20, false),
                (500, 30, false),
                (530, 40, true),
                (900, 50, false)
            ]
        );
        let times: Vec<_> = found.iter().map(|(_, from, to)| (*from, *to)).collect();
        assert_eq!(times, [(0, 10), (20, 30), (10, 20), (40, 50), (40, 55)]);
        assert!(samples(&track, 940).is_none(), "the file is cut off");
        assert_eq!(
            stretches(&track, 1000).unwrap(),
            [(100, 30), (500, 70), (900, 50)]
        );
    }

    #[test]
    fn time_starts_where_the_file_says() {
        let list = |entries: &[u32]| {
            let count = (entries.len() / 3) as u32;
            let list = atom(b"elst", &[&list(&[0, count]), &list(entries)]);
            atom(b"edts", &[&list])
        };
        assert_eq!(first_moment(&list(&[100, 512, 1])), Some(512));
        assert_eq!(first_moment(&list(&[50, u32::MAX, 1, 100, 7, 1])), Some(7));
        assert_eq!(first_moment(&[]), None);

        // An own video, whose pictures change at 0.5 and 1 seconds.
        for (start, changes) in [
            (0, [500, 1000, 1500]),
            (200, [300, 800, 1300]),
            (600, [0, 400, 900]),
        ] {
            let path = video(|_| {});
            let mut file = File::open(&path).unwrap();
            let length = file.metadata().unwrap().len();
            let (_, index) = read_index(&mut file).unwrap();
            let track = super::track(&index, b"vide").unwrap();
            let track = [track, &list(&[1500, start, 1])].concat();
            let format = find(&track, &[b"mdia", b"minf", b"stbl", b"stsd"]).unwrap();
            let format = boxes(&format[8..]).next().unwrap().1;
            let track = Track::parse(&track, format, length, false)
                .unwrap()
                .unwrap();
            let mut player = Player::open(&path, &track, Duration::ZERO).unwrap();
            let mut seen = Vec::new();
            while let Some((_, until)) = player.next(Duration::ZERO).unwrap() {
                seen.push(until.as_millis());
            }
            let expected: Vec<_> = changes.into_iter().filter(|c| *c > 0).collect();
            assert_eq!(seen, expected);
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn a_video_says_what_it_looks_like() {
        // From a camera video of 1280 x 720.
        let unit = [
            0x67, 0x64, 0x00, 0x1f, 0xac, 0x34, 0xe5, 0x01, 0x40, 0x16, 0xec, 0x04, 0x40, 0x00,
            0x00, 0x19, 0x00, 0x00, 0x05, 0xda, 0xa3, 0xc6, 0x0c, 0x45, 0x80,
        ];
        let shape = Shape::parse(&unit).unwrap();
        assert_eq!((shape.size, shape.common), ((1280, 720), true));
        for end in 0..unit.len() {
            // Must not panic.
            let _ = Shape::parse(&unit[..end]);
        }
    }

    #[test]
    fn phone_videos_are_turned_upright() {
        let one = 0x10000;
        for (matrix, size, red) in [
            ([one, 0, 0, 0, one], (96, 64), (5, 5)),
            ([0, one, 0, -one, 0], (64, 96), (58, 5)),
            ([-one, 0, 0, 0, -one], (96, 64), (90, 58)),
            ([0, -one, 0, one, 0], (64, 96), (5, 90)),
        ] {
            let path = video(|bytes| {
                let at = place(bytes, b"tkhd") + 40;
                for (i, n) in matrix.iter().enumerate() {
                    bytes[at + i * 4..][..4].copy_from_slice(&i32::to_be_bytes(*n));
                }
            });
            let track = Track::read(&path).unwrap();
            assert_eq!(track.length(), Duration::from_millis(1500));
            let mut player = Player::open(&path, &track, Duration::ZERO).unwrap();
            let (picture, until) = player.next(Duration::from_millis(600)).unwrap().unwrap();
            assert_eq!(
                (picture.dimensions(), until),
                (size, Duration::from_millis(1000))
            );
            assert!(picture.get_pixel(red.0, red.1)[0] > 180, "{matrix:?}");
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn colors_follow_what_the_file_says() {
        // The same numbers are a slightly different red in HD video.
        let red = |matrix: u8, full: bool| {
            let path = video(|_| {});
            let mut track = Track::read(&path).unwrap();
            assert_eq!(
                track.colors,
                Colors {
                    matrix: 6,
                    full: false
                }
            );
            track.colors = Colors {
                matrix: matrix.into(),
                full,
            };
            let mut player = Player::open(&path, &track, Duration::ZERO).unwrap();
            let picture = player.next(Duration::ZERO).unwrap().unwrap().0;
            std::fs::remove_file(path).unwrap();
            picture.get_pixel(10, 10).0
        };
        let near = |a: [u8; 4], b: [u8; 4]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 6);
        let (sd, hd, full) = (red(6, false), red(1, false), red(6, true));
        assert!(near(sd, [220, 20, 20, 255]), "{sd:?}");
        // Worked out by hand from the matrices of BT.601 and BT.709.
        assert!(near(hd, [238, 41, 23, 255]), "{hd:?}");
        assert!(near(full, [204, 33, 33, 255]), "{full:?}");
        assert_eq!(
            Colors::parse(b"nclx\0\x01\0\x01\0\x01\x80"),
            Some(Colors {
                matrix: 1,
                full: true
            })
        );
    }

    #[test]
    fn videos_that_cannot_be_opened_say_why() {
        for (name, new, words) in [
            (b"avc1", &b"hvc1"[..], "H.265"),
            (b"vide", b"soun", "no video"),
            (b"stsz", b"xxxx", "damaged"),
            (b"moov", b"xxxx", "damaged"),
        ] {
            let path = video(|bytes| {
                let at = place(bytes, name);
                bytes[at - 4..at].copy_from_slice(new);
            });
            let problem = Track::read(&path).err().unwrap();
            assert!(problem.contains(words), "{problem}");
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn broken_files_do_not_crash_the_app() {
        let good = video(|_| {});
        let bytes = std::fs::read(&good).unwrap();
        let start = place(&bytes, b"moov");
        for at in start..bytes.len() {
            for value in [0, 1, 255] {
                let mut bad = bytes[start..].to_vec();
                bad[at - start] = value;
                let Some(video) = super::track(&bad, b"vide") else {
                    continue;
                };
                let format = find(video, &[b"mdia", b"minf", b"stbl", b"stsd"])
                    .and_then(|list| boxes(list.get(8..)?).next());
                if let Some((_, format)) = format {
                    let _ = Track::parse(video, format, bytes.len() as u64, false);
                }
            }
        }
        std::fs::remove_file(good).unwrap();
    }

    #[test]
    fn sound_is_copied_into_a_new_video() {
        // The pictures of one video stand in for the sound.
        let source = video(|bytes| {
            let at = place(bytes, b"vide");
            bytes[at - 4..at].copy_from_slice(b"soun");
            // Half as many units in a second, so every length counts double.
            let at = place(bytes, b"mvhd") + 12;
            bytes[at..at + 4].copy_from_slice(&500u32.to_be_bytes());
        });
        let target = video(|_| {});
        let before = Track::read(&target).unwrap();
        add_sound(&target, &source).unwrap();
        let after = Track::read(&target).unwrap();
        assert!(!before.has_sound() && after.has_sound());
        assert_eq!(before.starts, after.starts);
        let mut player = Player::open(&target, &after, Duration::ZERO).unwrap();
        assert!(player.next(Duration::ZERO).unwrap().is_some());

        let sound = |path: &Path| {
            let bytes = std::fs::read(path).unwrap();
            let (_, index) = read_index(&mut File::open(path).unwrap()).unwrap();
            let track = super::track(&index, b"soun").unwrap();
            let data: Vec<u8> = stretches(track, bytes.len() as u64)
                .unwrap()
                .into_iter()
                .flat_map(|(at, length)| bytes[at as usize..][..length as usize].to_vec())
                .collect();
            let header = find(track, &[b"tkhd"]).unwrap();
            (data, u32_at(header, 12), u32_at(header, 20))
        };
        let (old, new) = (sound(&source), sound(&target));
        assert!(old.0 == new.0 && !new.0.is_empty());
        assert_eq!((old.1, old.2), (Some(1), Some(1500)));
        assert_eq!((new.1, new.2), (Some(2), Some(3000)));
        std::fs::remove_file(source).unwrap();
        std::fs::remove_file(target).unwrap();
    }
}
