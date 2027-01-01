//! The headers of the parts of a file.

use super::{Compression, Window};
use crate::DecodeError;

const MARK: [u8; 4] = [0x76, 0x2F, 0x31, 0x01];

pub fn is_exr(file: &[u8]) -> bool {
    file.starts_with(&MARK)
}

/// How the samples of a channel are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Whole,
    Half,
    Float,
}

impl Kind {
    pub fn new(number: u32) -> Option<Self> {
        match number {
            0 => Some(Kind::Whole),
            1 => Some(Kind::Half),
            2 => Some(Kind::Float),
            _ => None,
        }
    }

    pub fn bytes(self) -> usize {
        if self == Kind::Half {
            2
        } else {
            4
        }
    }
}

#[derive(Clone, Debug)]
pub struct Channel {
    pub name: String,
    pub kind: Kind,
    /// Whether the eye sees equal steps of the samples as equal. B44 changes these samples, so
    /// that it needs a logarithm to get them back.
    pub is_even: bool,
    /// Only each so many columns and rows have samples.
    pub step: (u32, u32),
}

/// The attributes that matter here.
pub struct Header {
    pub name: String,
    pub channels: Vec<Channel>,
    pub compression: Compression,
    pub data_window: Window,
    pub display_window: Window,
    /// Width and height of the tiles, if there are any.
    pub tiles: Option<(u32, u32)>,
    pub is_deep: bool,
    /// How much red, green and blue there is in white.
    pub weights: [f32; 3],
    /// The number of chunks. All files with several parts have it.
    chunks: Option<usize>,
    /// Where the table with the places of the chunks starts.
    pub table: usize,
}

pub struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn take(&mut self, length: usize) -> Result<&'a [u8], DecodeError> {
        let (data, rest) = self.0.split_at_checked(length).ok_or(DecodeError::Truncated)?;
        self.0 = rest;
        Ok(data)
    }

    pub fn array<const N: usize>(&mut self) -> Result<[u8; N], DecodeError> {
        let (data, rest) = self.0.split_first_chunk().ok_or(DecodeError::Truncated)?;
        self.0 = rest;
        Ok(*data)
    }

    pub fn u32(&mut self) -> Result<u32, DecodeError> {
        self.array().map(u32::from_le_bytes)
    }

    pub fn i32(&mut self) -> Result<i32, DecodeError> {
        self.array().map(i32::from_le_bytes)
    }

    /// Text that ends with a zero.
    pub fn text(&mut self) -> Result<&'a [u8], DecodeError> {
        let length = self.0.iter().position(|&byte| byte == 0).ok_or(DecodeError::Truncated)?;
        let text = &self.0[..length];
        self.0 = &self.0[length + 1..];
        Ok(text)
    }
}

/// Reads the headers of all parts, and tells whether the file can have several.
pub fn read(file: &[u8]) -> Result<(Vec<Header>, bool), DecodeError> {
    if !is_exr(file) {
        return Err(DecodeError::UnknownFormat);
    }
    let mut data = Reader(&file[4..]);
    let version = data.u32()?;
    if version & 255 != 2 {
        return Err(DecodeError::Unsupported("this version of OpenEXR"));
    }
    let (is_tiled, has_parts) = (version & 0x200 != 0, version & 0x1000 != 0);
    let has_deep = version & 0x800 != 0;
    let mut headers = Vec::new();
    while let Some(header) = read_header(&mut data, is_tiled, has_parts)? {
        // Some files have the wrong type, and are not deep if this mark is missing.
        headers.push(Header { is_deep: header.is_deep && has_deep, ..header });
        if !has_parts {
            break;
        }
    }
    if headers.is_empty() {
        return Err(DecodeError::Invalid("no image"));
    }
    // The tables of all parts follow each other.
    let mut table = file.len() - data.0.len();
    for header in &mut headers {
        header.table = table;
        if has_parts {
            let count = header.chunks.ok_or(DecodeError::Invalid("number of chunks"))?;
            table = table.saturating_add(count.saturating_mul(8));
        }
    }
    Ok((headers, has_parts))
}

fn read_header(
    data: &mut Reader,
    is_tiled: bool,
    has_parts: bool,
) -> Result<Option<Header>, DecodeError> {
    let mut channels = None;
    let mut compression = None;
    let (mut data_window, mut display_window) = (None, None);
    let (mut tiles, mut chunks, mut kind) = (None, None, None);
    let mut name = String::new();
    let mut weights = [0.2126, 0.7152, 0.0722];
    let mut is_empty = true;
    loop {
        let attribute = data.text()?;
        if attribute.is_empty() {
            break;
        }
        is_empty = false;
        let kind_of_value = data.text()?;
        let length = data.u32()? as usize;
        let mut value = Reader(data.take(length)?);
        match (attribute, kind_of_value) {
            (b"channels", b"chlist") => channels = Some(read_channels(value)?),
            (b"compression", _) => {
                let [number] = value.array()?;
                compression = Some(Compression::new(number));
            }
            (b"dataWindow", _) => data_window = Some(read_window(value)?),
            (b"displayWindow", _) => display_window = Some(read_window(value)?),
            (b"tiles", _) => {
                let size = (value.u32()?, value.u32()?);
                if size.0 == 0 || size.1 == 0 {
                    return Err(DecodeError::Invalid("size of the tiles"));
                }
                tiles = Some(size);
            }
            (b"chunkCount", _) => chunks = Some(value.u32()? as usize),
            (b"type", _) => kind = Some(value.0),
            (b"name", _) => name = String::from_utf8_lossy(value.0).into_owned(),
            (b"chromaticities", _) => {
                let mut points = [0.0; 8];
                for point in &mut points {
                    *point = f32::from_bits(value.u32()?);
                }
                weights = find_weights(points).unwrap_or(weights);
            }
            _ => {}
        }
    }
    if is_empty && has_parts {
        return Ok(None);
    }
    let missing = DecodeError::Invalid("missing attribute");
    let is_tiled = match kind {
        Some(kind) if has_parts => kind.starts_with(b"tiled") || kind.starts_with(b"deeptile"),
        _ => is_tiled,
    };
    if is_tiled && tiles.is_none() {
        return Err(missing);
    }
    let data_window = data_window.ok_or(missing.clone())?;
    Ok(Some(Header {
        name,
        channels: channels.ok_or(missing.clone())?,
        compression: compression.ok_or(missing)?,
        data_window,
        display_window: display_window.unwrap_or(data_window),
        tiles: tiles.filter(|_| is_tiled),
        is_deep: kind.is_some_and(|kind| kind.starts_with(b"deep")),
        weights,
        chunks,
        table: 0,
    }))
}

fn read_window(mut data: Reader) -> Result<Window, DecodeError> {
    let [left, top, right, bottom] = [data.i32()?, data.i32()?, data.i32()?, data.i32()?];
    let size = |first: i32, last: i32| {
        u32::try_from(last as i64 - first as i64 + 1).ok().filter(|&size| size > 0)
    };
    match (size(left, right), size(top, bottom)) {
        (Some(width), Some(height)) => Ok(Window { x: left, y: top, width, height }),
        _ => Err(DecodeError::Invalid("image dimensions")),
    }
}

fn read_channels(mut data: Reader) -> Result<Vec<Channel>, DecodeError> {
    let mut channels = Vec::new();
    loop {
        let name = data.text()?;
        if name.is_empty() {
            return Ok(channels);
        }
        let kind = Kind::new(data.u32()?).ok_or(DecodeError::Invalid("kind of samples"))?;
        let [is_even, _, _, _] = data.array()?;
        let step = (data.u32()?, data.u32()?);
        if step.0 == 0 || step.1 == 0 || step.0 > 1 << 16 || step.1 > 1 << 16 {
            return Err(DecodeError::Invalid("distance of samples"));
        }
        let name = String::from_utf8_lossy(name).into_owned();
        channels.push(Channel { name, kind, is_even: is_even != 0, step });
    }
}

/// How bright red, green and blue are, by the places of the colors and of white.
fn find_weights(points: [f32; 8]) -> Option<[f32; 3]> {
    // Red, green, blue and white as X, Y and Z, where Y is 1.
    let [r, g, b, w] = [0, 2, 4, 6].map(|i| {
        let (x, y) = (points[i] as f64, points[i + 1] as f64);
        [x / y, 1.0, (1.0 - x - y) / y]
    });
    let determinant = |a: [f64; 3], b: [f64; 3], c: [f64; 3]| {
        a[0] * (b[1] * c[2] - b[2] * c[1]) - b[0] * (a[1] * c[2] - a[2] * c[1])
            + c[0] * (a[1] * b[2] - a[2] * b[1])
    };
    let all = determinant(r, g, b);
    let weights = [determinant(w, g, b), determinant(r, w, b), determinant(r, g, w)];
    let weights = weights.map(|weight| (weight / all) as f32);
    weights.iter().all(|weight| weight.is_finite() && *weight != 0.0).then_some(weights)
}
