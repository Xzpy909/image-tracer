//! Reads the chunks of a part and makes an image out of its channels.

use super::compression::{decompress, Plane};
use super::header::{Channel, Header, Kind, Reader};
use super::{Compression, Window};
use crate::float::half;
use crate::{Channels, DecodeError, Image, Samples, Settings};

/// What the image is made of. The numbers are those of the channels in the file.
struct Selection {
    channels: Channels,
    /// The channel for each sample of a pixel. Those without any are zero.
    sources: Vec<Option<usize>>,
    /// Whether they are brightness and two differences of color.
    has_differences: bool,
}

impl Selection {
    fn new(channels: &[Channel]) -> Option<Selection> {
        let split = |name: &str| name.rfind('.').map_or(0, |dot| dot + 1);
        // Channels without a layer first, and then all layers in their order.
        let mut layers = vec![""];
        layers.extend(channels.iter().map(|channel| &channel.name[..split(&channel.name)]));
        for layer in layers {
            let find = |name: &str| {
                let is_it = |c: &Channel| c.name.strip_prefix(layer) == Some(name);
                channels.iter().position(is_it)
            };
            let alpha = find("A");
            let rgb = [find("R"), find("G"), find("B")];
            let differences = [find("RY"), find("Y"), find("BY")];
            let has_differences = differences.iter().all(Option::is_some);
            let (mut sources, kinds) = if rgb.iter().any(Option::is_some) {
                (rgb.to_vec(), [Channels::Rgb, Channels::Rgba])
            } else if has_differences {
                (differences.to_vec(), [Channels::Rgb, Channels::Rgba])
            } else if let Some(gray) = find("Y") {
                (vec![Some(gray)], [Channels::Gray, Channels::GrayAlpha])
            } else {
                continue;
            };
            sources.extend(alpha.map(Some));
            let has_differences = has_differences && rgb == [None; 3];
            let channels = kinds[alpha.is_some() as usize];
            return Some(Selection { channels, sources, has_differences });
        }
        let sources = vec![Some(0)];
        (!channels.is_empty()).then_some(Selection {
            channels: Channels::Gray,
            sources,
            has_differences: false,
        })
    }
}

/// Decodes a part. `number` is its number, if the file can have several.
pub fn decode(
    file: &[u8],
    header: &Header,
    number: Option<usize>,
    settings: &Settings,
) -> Result<Image, DecodeError> {
    if header.is_deep {
        return Err(DecodeError::Unsupported("deep pixels"));
    }
    if let Compression::Other(_) = header.compression {
        return Err(DecodeError::Unsupported("this compression"));
    }
    let selection = Selection::new(&header.channels).ok_or(DecodeError::Invalid("no channels"))?;
    let Window { width, height, .. } = header.data_window;
    let count = settings.samples(width, height, selection.channels.count(), 4)?;
    let (chunk_width, chunk_height) = header.tiles.unwrap_or((width, header.compression.rows()));
    let (columns, rows) = (width.div_ceil(chunk_width), height.div_ceil(chunk_height));
    // A chunk has all channels, also those that are not used.
    let bytes = header.channels.iter().map(|channel| channel.kind.bytes()).sum();
    settings.samples(chunk_width.min(width), chunk_height.min(height), bytes, 1)?;

    let chunks = columns as usize * rows as usize;
    let table = file.get(header.table..).unwrap_or_default().as_chunks::<8>().0;
    let mut result = if table.len() < chunks { Err(DecodeError::Truncated) } else { Ok(()) };
    if !settings.tolerant {
        result.clone()?;
    }
    let mut samples = vec![0.0; count];
    for (i, place) in table.iter().take(chunks).enumerate() {
        let (column, row) = (i as u32 % columns, i as u32 / columns);
        let (x, y) = (column * chunk_width, row * chunk_height);
        let area = Window {
            x: (header.data_window.x as i64 + x as i64) as i32,
            y: (header.data_window.y as i64 + y as i64) as i32,
            width: chunk_width.min(width - x),
            height: chunk_height.min(height - y),
        };
        let place = usize::try_from(u64::from_le_bytes(*place)).unwrap_or(usize::MAX);
        let chunk = Chunk { header, selection: &selection, area };
        let found = chunk
            .find(file, place, number, (column, row))
            .and_then(|data| chunk.read(data, &mut samples, (x as usize, y as usize)));
        if found.is_err() {
            result = found;
            if !settings.tolerant {
                break;
            }
        }
    }
    let damaged = settings.check(result)?;

    let step = selection.channels.count();
    spread(&mut samples, header, &selection);
    if selection.has_differences {
        let [red, green, blue] = header.weights;
        for pixel in samples.chunks_exact_mut(step) {
            let y = pixel[1];
            let (r, b) = ((pixel[0] + 1.0) * y, (pixel[2] + 1.0) * y);
            pixel[..3].copy_from_slice(&[r, (y - r * red - b * blue) / green, b]);
        }
    }
    if selection.channels.has_alpha() {
        for pixel in samples.chunks_exact_mut(step) {
            let alpha = pixel[step - 1];
            if alpha != 0.0 && alpha != 1.0 {
                pixel[..step - 1].iter_mut().for_each(|sample| *sample /= alpha);
            }
        }
    }
    let image = Image::new(width, height, selection.channels, Samples::F32(samples));
    Ok(Image { damaged, ..image })
}

/// Some rows of the image, or a tile.
struct Chunk<'a> {
    header: &'a Header,
    selection: &'a Selection,
    area: Window,
}

/// How many numbers from `first` on can be divided by `step`, if there are `count`.
fn multiples(first: i32, count: u32, step: u32) -> usize {
    let (first, step) = (first as i64, step as i64);
    let before = |end: i64| (end + step - 1).div_euclid(step);
    (before(first + count as i64) - before(first)) as usize
}

impl Chunk<'_> {
    /// Returns the data of the chunk, after a check that it is the right one.
    fn find<'f>(
        &self,
        file: &'f [u8],
        place: usize,
        part: Option<usize>,
        (column, row): (u32, u32),
    ) -> Result<&'f [u8], DecodeError> {
        let mut data = Reader(file.get(place..).ok_or(DecodeError::Truncated)?);
        let error = Err(DecodeError::Invalid("place of a chunk"));
        if let Some(part) = part {
            if data.u32()? as usize != part {
                return error;
            }
        }
        if self.header.tiles.is_some() {
            if [data.u32()?, data.u32()?, data.u32()?, data.u32()?] != [column, row, 0, 0] {
                return error;
            }
        } else if data.i32()? != self.area.y {
            return error;
        }
        let length = data.u32()? as usize;
        data.take(length)
    }

    /// Decompresses the chunk and copies its samples to their place in the image.
    fn read(
        &self,
        data: &[u8],
        out: &mut [f32],
        (left, top): (usize, usize),
    ) -> Result<(), DecodeError> {
        let channels = &self.header.channels;
        let Window { x, y, width, height } = self.area;
        let plane = |channel: &Channel| Plane {
            width: multiples(x, width, channel.step.0),
            height: multiples(y, height, channel.step.1),
        };
        let planes: Vec<Plane> = channels.iter().map(plane).collect();
        let has_row = |channel: &Channel, row: u32| {
            (y as i64 + row as i64).rem_euclid(channel.step.1 as i64) == 0
        };
        let mut rows = Vec::new();
        for row in 0..height {
            rows.extend((0..channels.len()).filter(|&i| has_row(&channels[i], row)));
        }
        let row_length = |i: usize| planes[i].width * channels[i].kind.bytes();
        let length = rows.iter().map(|&i| row_length(i)).sum();
        // Deflate makes the data up to about 1000 times smaller, and PIZ even a bit more. This
        // stops small files from using a lot of memory. DWAA and DWAB can shrink a block of 64
        // samples to 4 bytes before that. JPEG 2000 needs almost nothing for large areas without
        // a picture.
        let most = match self.header.compression {
            Compression::Dwaa | Compression::Dwab => 4096 * 64,
            Compression::Htj2k256 | Compression::Htj2k32 | Compression::Lj2k => usize::MAX,
            _ => 4096,
        };
        if data.len() < length / most {
            return Err(DecodeError::Truncated);
        }
        let compression = self.header.compression;
        let size = (width, height);
        let data = decompress(compression, data, channels, &planes, &rows, size, length)?;

        let mut data = &data[..];
        let step = self.selection.sources.len();
        let stride = self.header.data_window.width as usize * step;
        for row in 0..height {
            for (i, channel) in channels.iter().enumerate().filter(|(_, c)| has_row(c, row)) {
                let (stored, rest) = data.split_at(row_length(i));
                data = rest;
                let to = &mut out[(top + row as usize) * stride + left * step..];
                let to = &mut to[..width as usize * step];
                // The samples of smaller channels get to their own place, and are spread later.
                let first = (-(x as i64)).rem_euclid(channel.step.0 as i64) as usize;
                let own = channel.step.0 as usize * step;
                for (sample, _) in
                    self.selection.sources.iter().enumerate().filter(|(_, &s)| s == Some(i))
                {
                    let to = to.iter_mut().skip(first * step + sample).step_by(own);
                    match channel.kind {
                        Kind::Half => to
                            .zip(stored.as_chunks().0)
                            .for_each(|(to, &b)| *to = half(u16::from_le_bytes(b))),
                        Kind::Float => to
                            .zip(stored.as_chunks().0)
                            .for_each(|(to, &b)| *to = f32::from_le_bytes(b)),
                        Kind::Whole => to
                            .zip(stored.as_chunks().0)
                            .for_each(|(to, &b)| *to = u32::from_le_bytes(b) as f32),
                    }
                }
            }
        }
        Ok(())
    }
}

/// Fills the gaps of channels that do not have a sample for each pixel, with the sample at the
/// left and above.
fn spread(samples: &mut [f32], header: &Header, selection: &Selection) {
    let window = header.data_window;
    let step = selection.sources.len();
    let stride = window.width as usize * step;
    for (sample, source) in selection.sources.iter().enumerate() {
        let Some(source) = source else { continue };
        let (dx, dy) = header.channels[*source].step;
        if (dx, dy) == (1, 1) {
            continue;
        }
        let find = |first: i32, i: usize, step: u32, count: u32| {
            let behind = (first as i64 + i as i64).rem_euclid(step as i64) as usize;
            // Before the first sample, there is only the next one.
            if behind <= i { i - behind } else { i + step as usize - behind }
                .min(count as usize - 1)
        };
        let mut line = vec![0.0; window.width as usize];
        let mut last = None;
        for y in 0..window.height as usize {
            let from = find(window.y, y, dy, window.height);
            if last != Some(from) {
                last = Some(from);
                let row = &samples[from * stride..][..stride];
                for (x, value) in line.iter_mut().enumerate() {
                    *value = row[find(window.x, x, dx, window.width) * step + sample];
                }
            }
            let row = &mut samples[y * stride..][..stride];
            row[sample..].iter_mut().step_by(step).zip(&line).for_each(|(to, &v)| *to = v);
        }
    }
}
