//! High-Throughput JPEG 2000. Each chunk has a small header and a codestream, with a component
//! for each channel.

use super::compression::Plane;
use super::header::{Channel, Kind};
use crate::jpeg2000::Components;
use crate::{DecodeError, Settings};

/// How many columns and rows the kind with loss can add, so that the edges get better.
const PADDING: u32 = 31;

/// Decompresses a chunk of a size. Returns one channel after the other.
pub fn decode(
    data: &[u8],
    channels: &[Channel],
    planes: &[Plane],
    (width, height): (u32, u32),
    has_loss: bool,
) -> Result<Vec<u8>, DecodeError> {
    let (&[high, low, a, b, c, d], rest) =
        data.split_first_chunk().ok_or(DecodeError::Truncated)?;
    match (&[high, low], has_loss) {
        (b"HT", false) | (b"HL", true) => {}
        // OpenEXR 3.5.0 and 3.5.1 wrote this.
        (b"HT", true) => return Err(DecodeError::Unsupported("LJ2K of an early version")),
        _ => return Err(DecodeError::Invalid("compressed data")),
    }
    let length = u32::from_be_bytes([a, b, c, d]) as usize;
    let (header, stream) = rest.split_at_checked(length).ok_or(DecodeError::Truncated)?;
    let (numbers, _) = header.as_chunks::<2>();
    let mut numbers = numbers.iter().map(|&number| u16::from_be_bytes(number) as usize);
    if numbers.next() != Some(channels.len()) {
        return Err(DecodeError::Invalid("number of channels"));
    }
    // Which component each channel is in.
    let mut components = vec![None; channels.len()];
    for (component, channel) in numbers.take(channels.len()).enumerate() {
        *components.get_mut(channel).ok_or(DecodeError::Invalid("channel"))? = Some(component);
    }

    let padding = if has_loss { PADDING } else { 0 };
    let size = (width.saturating_add(padding), height.saturating_add(padding));
    // The size above is limited already.
    let settings = Settings { max_bytes: usize::MAX, tolerant: false };
    let image = Components::decode(stream, channels.len(), size, &settings)?;
    let mut out = Vec::new();
    for ((channel, plane), component) in channels.iter().zip(planes).zip(components) {
        let component = component.ok_or(DecodeError::Invalid("channel"))?;
        if plane.width == 0 || plane.height == 0 {
            continue;
        }
        let (columns, rows) = image.size(component);
        if columns < plane.width || rows < plane.height {
            return Err(DecodeError::Invalid("size of JPEG 2000 data"));
        }
        for y in 0..plane.height {
            let row = image.stored_row(component, y).take(plane.width);
            match channel.kind {
                Kind::Half => out.extend(row.flat_map(|value| (value as u16).to_le_bytes())),
                _ => out.extend(row.flat_map(|value| (value as u32).to_le_bytes())),
            }
        }
    }
    Ok(out)
}
