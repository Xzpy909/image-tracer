//! The boxes of a JP2 file, which tell what the components of the codestream mean.

use super::codestream::Reader;
use crate::DecodeError;

const SIGNATURE: &[u8] = b"\0\0\0\x0CjP  \r\n\x87\n";

pub fn is_jp2(file: &[u8]) -> bool {
    file.starts_with(SIGNATURE)
}

/// What a JP2 file says about its colors. A codestream alone says nothing.
#[derive(Default)]
pub struct Header<'a> {
    /// The number of a color space.
    pub color_space: Option<u32>,
    pub icc_profile: Option<&'a [u8]>,
    pub palette: Option<Palette>,
    /// For each channel, its component, and its column of the palette.
    pub mapping: Vec<(usize, Option<usize>)>,
    /// What channels are for: their number, their type, and the color they belong to.
    pub definitions: Vec<[u16; 3]>,
}

pub struct Palette {
    /// Bits of each column.
    pub bits: Vec<u8>,
    /// In rows.
    pub colors: Vec<u32>,
}

/// Splits a file into boxes. The last one can go on until the end of the file. Damaged ones
/// end the list.
fn boxes(mut data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    std::iter::from_fn(move || {
        let mut reader = Reader(data);
        let length = reader.u32().ok()? as u64;
        let kind = reader.array().ok()?;
        let length = match length {
            0 => data.len() as u64,
            1 => (reader.u32().ok()? as u64) << 32 | reader.u32().ok()? as u64,
            _ => length,
        };
        let header = data.len() - reader.0.len();
        let end = usize::try_from(length).unwrap_or(usize::MAX).min(data.len());
        let contents = data.get(header..end)?;
        data = &data[end..];
        Some((kind, contents))
    })
}

/// Finds the header and the first codestream.
pub fn read(file: &[u8]) -> Result<(Header<'_>, &[u8]), DecodeError> {
    let mut header = None;
    let mut stream = None;
    for (kind, contents) in boxes(file) {
        match &kind {
            b"jp2h" if header.is_none() => header = Some(read_header(contents)?),
            b"jp2c" if stream.is_none() => stream = Some(contents),
            _ => {}
        }
    }
    Ok((header.unwrap_or_default(), stream.ok_or(DecodeError::Invalid("no codestream"))?))
}

fn read_header(data: &[u8]) -> Result<Header<'_>, DecodeError> {
    let mut header = Header::default();
    for (kind, contents) in boxes(data) {
        let mut data = Reader(contents);
        match &kind {
            // The first one that is understood counts.
            b"colr" if header.color_space.is_none() && header.icc_profile.is_none() => {
                let [method, _, _] = data.array()?;
                match method {
                    1 => header.color_space = Some(data.u32()?),
                    2 | 3 => header.icc_profile = Some(data.0),
                    _ => {}
                }
            }
            b"pclr" => {
                let (rows, columns) = (data.u16()? as usize, data.u8()? as usize);
                let mut bits = Vec::with_capacity(columns);
                for &depth in data.take(columns)? {
                    bits.push((depth & 127) + 1);
                }
                if rows == 0 || columns == 0 || bits.iter().any(|&bits| bits > 16) {
                    return Err(DecodeError::Invalid("palette"));
                }
                let mut colors = Vec::with_capacity(rows * columns);
                for i in 0..rows * columns {
                    let bits = bits[i % columns];
                    let value = if bits > 8 { data.u16()? } else { data.u8()? as u16 };
                    colors.push((value as u32).min((1 << bits) - 1));
                }
                header.palette = Some(Palette { bits, colors });
            }
            b"cmap" => {
                header.mapping = contents
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|entry| {
                        let component = u16::from_be_bytes([entry[0], entry[1]]) as usize;
                        (component, (entry[2] == 1).then_some(entry[3] as usize))
                    })
                    .collect();
            }
            b"cdef" => {
                let count = data.u16()?;
                for _ in 0..count {
                    header.definitions.push([data.u16()?, data.u16()?, data.u16()?]);
                }
            }
            _ => {}
        }
    }
    Ok(header)
}
