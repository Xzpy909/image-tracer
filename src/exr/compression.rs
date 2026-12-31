//! Decompresses chunks, which are some rows or a tile.

use super::header::{Channel, Kind};
use super::piz;
use super::Compression;
use crate::float::half;
use crate::tiff::flate;
use crate::DecodeError;
use std::sync::OnceLock;

/// The samples of a channel in a chunk.
#[derive(Clone, Copy)]
pub struct Plane {
    pub width: usize,
    pub height: usize,
}

/// Decompresses a chunk. In the result, each row has the samples of one channel after those
/// of the other. `rows` has the numbers of the channels in this order, with one entry for
/// each row of a channel.
pub fn decompress(
    compression: Compression,
    data: &[u8],
    channels: &[Channel],
    planes: &[Plane],
    rows: &[usize],
    length: usize,
) -> Result<Vec<u8>, DecodeError> {
    // Chunks that would become larger are stored as they are.
    if data.len() == length {
        return Ok(data.to_vec());
    }
    let out = match compression {
        Compression::None => return Err(DecodeError::Truncated),
        Compression::RunLengths => restore(&read_run_lengths(data, length)),
        Compression::DeflateRows | Compression::Deflate => restore(&flate::decode(data, length)),
        Compression::Pxr24 => pxr24(data, channels, planes, rows)?,
        Compression::Piz => {
            let sizes: Vec<piz::Plane> = channels
                .iter()
                .zip(planes)
                .map(|(channel, &Plane { width, height })| piz::Plane {
                    width,
                    height,
                    numbers: channel.kind.bytes() / 2,
                })
                .collect();
            let numbers = piz::decode(data, &sizes)?;
            let bytes: Vec<u8> = numbers.iter().flat_map(|number| number.to_le_bytes()).collect();
            interleave(&bytes, channels, planes, rows)
        }
        Compression::B44 | Compression::B44a => {
            interleave(&b44(data, channels, planes)?, channels, planes, rows)
        }
        _ => return Err(DecodeError::Unsupported("this compression")),
    };
    if out.len() == length {
        Ok(out)
    } else {
        Err(DecodeError::Truncated)
    }
}

fn read_run_lengths(mut data: &[u8], length: usize) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some((&count, rest)) = data.split_first().filter(|_| out.len() < length) {
        let count = count as i8;
        if count < 0 {
            let (part, rest) = rest.split_at(rest.len().min(count.unsigned_abs() as usize));
            out.extend_from_slice(part);
            data = rest;
        } else {
            let Some((&byte, rest)) = rest.split_first() else { break };
            out.resize(out.len() + count as usize + 1, byte);
            data = rest;
        }
    }
    out.truncate(length);
    out
}

/// Each byte was stored as the difference to the one before it, and all bytes with even places
/// before the others.
fn restore(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0; data.len()];
    let half = data.len().div_ceil(2);
    let mut last = 128u8;
    for (i, &byte) in data.iter().enumerate() {
        last = last.wrapping_add(byte).wrapping_sub(128);
        let to = if i < half { 2 * i } else { 2 * (i - half) + 1 };
        out[to] = last;
    }
    out
}

/// Differences between samples. Floating point numbers have lost their lowest 8 bits.
fn pxr24(
    data: &[u8],
    channels: &[Channel],
    planes: &[Plane],
    rows: &[usize],
) -> Result<Vec<u8>, DecodeError> {
    let stored = |channel: usize| match channels[channel].kind {
        Kind::Whole => 4,
        Kind::Half => 2,
        Kind::Float => 3,
    };
    let length = rows.iter().map(|&channel| planes[channel].width * stored(channel)).sum();
    let data = flate::decode(data, length);
    if data.len() < length {
        return Err(DecodeError::Truncated);
    }
    let mut data = &data[..];
    let mut out = Vec::new();
    for &channel in rows {
        let (width, bytes) = (planes[channel].width, stored(channel));
        // The highest bytes of all samples come first.
        let (row, rest) = data.split_at(width * bytes);
        data = rest;
        let mut last = 0u32;
        for x in 0..width {
            let change = (0..bytes).fold(0, |sum, i| sum << 8 | row[i * width + x] as u32);
            last = last.wrapping_add(change);
            match channels[channel].kind {
                Kind::Whole => out.extend(last.to_le_bytes()),
                Kind::Half => out.extend((last as u16).to_le_bytes()),
                Kind::Float => out.extend((last << 8).to_le_bytes()),
            }
        }
    }
    Ok(out)
}

/// Blocks of 4x4 samples with half precision. Others are not compressed. Returns one channel
/// after the other.
fn b44(mut data: &[u8], channels: &[Channel], planes: &[Plane]) -> Result<Vec<u8>, DecodeError> {
    let mut out = Vec::new();
    for (channel, &Plane { width, height }) in channels.iter().zip(planes) {
        let length = width * height * channel.kind.bytes();
        if channel.kind != Kind::Half {
            let (part, rest) = data.split_at_checked(length).ok_or(DecodeError::Truncated)?;
            out.extend_from_slice(part);
            data = rest;
            continue;
        }
        let start = out.len();
        // Every block has at least 3 bytes.
        if data.len() / 3 < width.div_ceil(4) * height.div_ceil(4) {
            return Err(DecodeError::Truncated);
        }
        out.resize(start + length, 0);
        let table = logarithms();
        let samples = out[start..].as_chunks_mut::<2>().0;
        for y in (0..height).step_by(4) {
            for x in (0..width).step_by(4) {
                let mut block = read_block(&mut data)?;
                if channel.is_even {
                    block = block.map(|sample| table[sample as usize]);
                }
                for (row, from) in samples[y * width..].chunks_mut(width).zip(block.chunks(4)) {
                    let to = row[x..].iter_mut();
                    to.zip(from).for_each(|(to, sample)| *to = sample.to_le_bytes());
                }
            }
        }
    }
    Ok(out)
}

/// Reads 14 bytes, or 3 if all samples are the same.
fn read_block(data: &mut &[u8]) -> Result<[u16; 16], DecodeError> {
    let (&[high, low, third], _) = data.split_first_chunk().ok_or(DecodeError::Truncated)?;
    let mut block = [u16::from_be_bytes([high, low]); 16];
    if third >= 13 << 2 {
        *data = &data[3..];
    } else {
        let (bytes, rest) = data.split_first_chunk::<14>().ok_or(DecodeError::Truncated)?;
        *data = rest;
        let bits = bytes.iter().fold(0u128, |sum, &byte| sum << 8 | byte as u128);
        let shift = third >> 2;
        // Differences of 6 bits: to the sample above in the first column, and else to the left.
        for i in 1..16 {
            let (x, y) = (i / 4, i % 4);
            let change = (bits >> (6 * (15 - i)) & 63) as u16;
            let before = if x == 0 { block[4 * y - 4] } else { block[4 * y + x - 1] };
            block[4 * y + x] = before.wrapping_add(change << shift).wrapping_sub(32 << shift);
        }
    }
    // Changes the order of the numbers back to that of floating point numbers.
    Ok(block.map(|sample| if sample & 0x8000 != 0 { sample & 0x7FFF } else { !sample }))
}

/// The logarithms of all numbers with half precision.
fn logarithms() -> &'static [u16] {
    static TABLE: OnceLock<Vec<u16>> = OnceLock::new();
    TABLE.get_or_init(|| (0..=u16::MAX).map(logarithm).collect())
}

/// The logarithm of a sample, times 8. It is rounded to half precision.
fn logarithm(sample: u16) -> u16 {
    let value = half(sample);
    if !value.is_finite() || value < 0.0 {
        return 0;
    }
    if value == 0.0 {
        // Minus infinity.
        return 0xFC00;
    }
    let value = (value as f64).ln() * 8.0;
    to_half(value.abs()) | if value < 0.0 { 0x8000 } else { 0 }
}

/// Rounds a number from 0 to 65504 to nearest.
fn to_half(value: f64) -> u16 {
    // The numbers of 16 bits have the same order as what they mean.
    let mut low = 0u16;
    let mut high = 0x7BFF;
    while low < high {
        let middle = low + (high - low).div_ceil(2);
        if half(middle) as f64 <= value {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    let next = (low + 1).min(0x7BFF);
    let (below, above) = (value - half(low) as f64, half(next) as f64 - value);
    if above < below || above == below && low % 2 == 1 {
        next
    } else {
        low
    }
}

/// Puts the rows of the channels in the usual order.
fn interleave(data: &[u8], channels: &[Channel], planes: &[Plane], rows: &[usize]) -> Vec<u8> {
    let mut start = 0;
    let mut starts = Vec::with_capacity(channels.len());
    for (channel, plane) in channels.iter().zip(planes) {
        starts.push(start);
        start += plane.width * plane.height * channel.kind.bytes();
    }
    let mut out = Vec::with_capacity(data.len());
    for &channel in rows {
        let length = planes[channel].width * channels[channel].kind.bytes();
        out.extend_from_slice(&data[starts[channel]..][..length]);
        starts[channel] += length;
    }
    out
}
