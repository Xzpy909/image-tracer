//! Reading run lengths.
//!
//! The data is a series of commands. Most start with a number of pixels and the
//! color they all have. A zero in place of the number starts the others: the end
//! of a row or the image, a step to another position, or a list of pixels.

use super::info::{Compression, Info};
use crate::DecodeError;

const PAST_THE_IMAGE: DecodeError = DecodeError::Invalid("pixels outside the image");

/// What came out.
pub(crate) struct Outcome {
    /// Whether the file has a color for every pixel.
    pub is_complete: bool,
    /// The first problem. Pixels after it may be wrong or missing.
    pub error: Option<DecodeError>,
}

/// Draws into `out`, which must be transparent. Pixels that the file skips stay
/// that way.
pub(crate) fn read(info: &Info, mut data: &[u8], out: &mut [[u8; 4]]) -> Outcome {
    let mut palette = [[0, 0, 0, 255]; 256];
    for (to, &[r, g, b]) in palette.iter_mut().zip(&info.palette) {
        *to = [r, g, b, 255];
    }
    let (width, height) = (info.width as usize, info.height as usize);
    let mut canvas = Canvas { out, width, height, top_down: info.top_down, x: 0, y: 0, painted: 0 };
    let mut error = None;
    loop {
        let Some((&[count, value], rest)) = data.split_first_chunk() else {
            // Leaving out the end of the image is a common mistake.
            if !canvas.is_at_end() {
                error.get_or_insert(DecodeError::Truncated);
            }
            break;
        };
        data = rest;
        // Runs that go past the end of the row are also common.
        let drawn = match (count, value) {
            (0, 0) => {
                canvas.x = 0;
                canvas.y += 1;
                true
            }
            (0, 1) => break,
            (0, 2) => {
                let Some((&[right, up], rest)) = data.split_first_chunk() else {
                    data = &[];
                    continue;
                };
                data = rest;
                canvas.x += right as usize;
                canvas.y += up as usize;
                true
            }
            (0, count) => {
                let count = count as usize;
                let length = match info.compression {
                    Compression::Rle4 => count.div_ceil(2),
                    Compression::Rle24 => count * 3,
                    _ => count,
                };
                let list = &data[..length.min(data.len())];
                // Lists are padded to an even length.
                data = data.get(length.next_multiple_of(2)..).unwrap_or_default();
                let fits = canvas.x + count <= width;
                let drawn = match info.compression {
                    Compression::Rle4 => {
                        let colors = list.iter().flat_map(|b| [b >> 4, b & 15]);
                        canvas.draw(count, colors.map(|i| palette[i as usize]))
                    }
                    Compression::Rle24 => {
                        let colors = list.as_chunks().0.iter();
                        canvas.draw(count, colors.map(|&[b, g, r]| [r, g, b, 255]))
                    }
                    _ => canvas.draw(count, list.iter().map(|&i| palette[i as usize])),
                };
                if list.len() < length {
                    error.get_or_insert(DecodeError::Truncated);
                    break;
                }
                drawn && fits
            }
            (count, value) => {
                let count = count as usize;
                match info.compression {
                    Compression::Rle4 => {
                        let pair = [value >> 4, value & 15].map(|i| palette[i as usize]);
                        canvas.draw(count, pair.into_iter().cycle())
                    }
                    Compression::Rle24 => {
                        let Some((&[g, r], rest)) = data.split_first_chunk() else {
                            data = &[];
                            continue;
                        };
                        data = rest;
                        canvas.draw(count, std::iter::repeat([r, g, value, 255]))
                    }
                    _ => canvas.draw(count, std::iter::repeat(palette[value as usize])),
                }
            }
        };
        if !drawn {
            error.get_or_insert(PAST_THE_IMAGE);
            if canvas.y >= height {
                break;
            }
        }
    }
    // No pixel is drawn twice, as the position only moves forward.
    Outcome { is_complete: canvas.painted == canvas.out.len(), error }
}

struct Canvas<'a> {
    out: &'a mut [[u8; 4]],
    width: usize,
    height: usize,
    top_down: bool,
    x: usize,
    /// Counts rows in the order of the file.
    y: usize,
    painted: usize,
}

impl Canvas<'_> {
    /// Draws up to `count` pixels as far as the row goes. Returns false if there
    /// is no such row.
    fn draw(&mut self, count: usize, colors: impl Iterator<Item = [u8; 4]>) -> bool {
        if self.y >= self.height {
            return false;
        }
        let row = if self.top_down { self.y } else { self.height - 1 - self.y };
        let end = (self.x + count).min(self.width);
        let start = self.x.min(end);
        for (to, color) in self.out[row * self.width..][start..end].iter_mut().zip(colors) {
            *to = color;
            self.painted += 1;
        }
        self.x += count;
        true
    }

    fn is_at_end(&self) -> bool {
        self.y >= self.height || (self.y == self.height - 1 && self.x >= self.width)
    }
}
