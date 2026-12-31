//! The layers of PSD and PSB files.

use super::{arrange, blocks, decompress, read_header, Color, Header, Reader};
use crate::{Channels, DecodeError, Image, Samples, Settings};

/// A layer, without its pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Layer {
    /// The name that Photoshop shows.
    pub name: String,
    /// Whether this has pixels, or is part of a group.
    pub kind: LayerKind,
    /// The first column of the layer in the image. It can be negative.
    pub x: i32,
    /// The first row of the layer in the image. It can be negative.
    pub y: i32,
    /// Width in pixels. It is zero for layers without pixels, such as those that only change
    /// colors.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// How much the layer covers what is below it, from 0 to 255. This comes on top of its
    /// alpha.
    pub opacity: u8,
    /// Whether the layer is shown. If it is in a group, that must be shown too.
    pub is_visible: bool,
    /// Whether the layer only shows where the one below it does.
    pub is_clipped: bool,
    /// How the layer is mixed with what is below it, as in the file. The usual way is `norm`,
    /// and others are `mul ` for multiply or `scrn` for screen. Groups with `pass` do not mix,
    /// but let their layers do it.
    pub blend_mode: [u8; 4],
    /// The mask, which hides parts of the layer.
    pub mask: Option<Mask>,
}

/// What a layer is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LayerKind {
    /// A layer of its own.
    Layer,
    /// A group. Its layers come before it, back to the `GroupEnd` that belongs to it.
    Group,
    /// Marks the bottom of a group. Photoshop does not show it.
    GroupEnd,
}

/// Where the mask of a layer is. Outside of its area, all pixels have the same value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Mask {
    /// The first column of the mask in the image.
    pub x: i32,
    /// The first row of the mask in the image.
    pub y: i32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// The value outside of the area: 0 hides the layer there, and 255 shows it.
    pub outside: u8,
    /// Whether the mask is used.
    pub is_enabled: bool,
}

/// A layer, and its channels with their number, the compression and the data.
struct Entry<'a> {
    channels: Vec<(i16, &'a [u8])>,
}

const ALPHA: i16 = -1;
const MASK: i16 = -2;

/// The layers of a PSD or PSB file held in memory.
///
/// ```no_run
/// use image_tracer::psd::PsdFile;
///
/// let file = std::fs::read("poster.psd")?;
/// let psd = PsdFile::new(&file)?;
/// for (i, layer) in psd.layers().iter().enumerate().filter(|(_, layer)| layer.width > 0) {
///     let image = psd.decode_layer(i)?;
///     println!("{} is at {}, {}", layer.name, layer.x, layer.y);
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// This does not put the layers together. The merged image from the [`Decoder`](super::Decoder)
/// shows them as Photoshop does.
pub struct PsdFile<'a> {
    header: Header<'a>,
    layers: Vec<Layer>,
    entries: Vec<Entry<'a>>,
    settings: Settings,
}

impl<'a> PsdFile<'a> {
    /// Reads everything but the pixels.
    pub fn new(file: &'a [u8]) -> Result<Self, DecodeError> {
        let header = read_header(file)?;
        let (layers, entries) = match find_layers(header.layers, header.is_large)? {
            Some(data) => read_layers(data, header.is_large)?,
            None => Default::default(),
        };
        Ok(PsdFile { header, layers, entries, settings: Settings::default() })
    }

    /// Sets the most bytes the pixels of a layer may take up, as a guard against files that
    /// claim to be huge. The default is 1 GiB.
    pub fn max_bytes(mut self, max_bytes: usize) -> Self {
        self.settings.max_bytes = max_bytes;
        self
    }

    /// Whether to get what can be got from damaged layers. Samples that are missing are zero.
    pub fn tolerant(mut self, tolerant: bool) -> Self {
        self.settings.tolerant = tolerant;
        self
    }

    /// All layers, from the bottom to the top. Files without layers have none, only the merged
    /// image.
    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    /// Decodes a layer, which has the size of its area. Layers count from 0. The mask and the
    /// opacity are not applied.
    ///
    /// Layers without pixels, such as groups, give the error `Unsupported`.
    pub fn decode_layer(&self, layer: usize) -> Result<Image, DecodeError> {
        let (layer, entry) = self.layer(layer)?;
        let info = &self.header.info;
        let (colors, channels) = match info.color {
            Color::Gray | Color::Duotone => (1, Channels::Gray),
            Color::Rgb => (3, Channels::Rgb),
            Color::Cmyk => (4, Channels::Rgb),
            Color::Other(9) => return Err(DecodeError::Unsupported("Lab colors")),
            _ => return Err(DecodeError::Unsupported("this kind of color")),
        };
        let has_alpha = entry.channels.iter().any(|&(id, _)| id == ALPHA);
        let channels = match (channels, has_alpha) {
            (channels, false) => channels,
            (Channels::Gray, true) => Channels::GrayAlpha,
            _ => Channels::Rgba,
        };
        let size = (layer.width, layer.height);
        let image = self.read(entry, size, channels, (colors, has_alpha), 0)?;
        // A profile for CMYK does not describe the RGB made from it.
        let icc_profile = info.icc_profile.clone().filter(|_| info.color != Color::Cmyk);
        Ok(Image { icc_profile, ..image })
    }

    /// Decodes the mask of a layer as gray, or gives `None` if there is no mask. White shows
    /// the layer, and black hides it. See [`Mask`] for the area that it covers.
    pub fn decode_mask(&self, layer: usize) -> Result<Option<Image>, DecodeError> {
        let (layer, entry) = self.layer(layer)?;
        match layer.mask {
            Some(mask) if mask.width > 0 && mask.height > 0 => {
                let size = (mask.width, mask.height);
                self.read(entry, size, Channels::Gray, (1, false), MASK).map(Some)
            }
            _ => Ok(None),
        }
    }

    fn layer(&self, index: usize) -> Result<(&Layer, &Entry<'a>), DecodeError> {
        let layer = self.layers.get(index).ok_or(DecodeError::Invalid("no such layer"))?;
        Ok((layer, &self.entries[index]))
    }

    /// Decodes the channels with these numbers.
    fn read(
        &self,
        entry: &Entry,
        (width, height): (u32, u32),
        channels: Channels,
        (colors, has_alpha): (usize, bool),
        first: i16,
    ) -> Result<Image, DecodeError> {
        if width == 0 || height == 0 {
            return Err(DecodeError::Unsupported("layers without pixels"));
        }
        let bits = self.header.info.bits_per_sample;
        if bits < 8 {
            return Err(DecodeError::Unsupported("layers with 1 bit"));
        }
        let bytes = bits as usize / 8;
        self.settings.samples(width, height, channels.count(), bytes)?;
        let mut stored = Vec::new();
        let mut damaged = false;
        for source in (first..).take(colors).chain(has_alpha.then_some(ALPHA)) {
            let channel = entry.channels.iter().find(|&&(id, _)| id == source);
            let &(_, data) = channel.ok_or(DecodeError::Invalid("missing channel"))?;
            let mut data = Reader(data);
            let row_length = width as usize * bytes;
            let rows = height as usize;
            let compression = match data.u16() {
                Ok(compression) => compression,
                Err(error) => {
                    damaged |= self.settings.check(Err(error))?;
                    stored.resize(stored.len() + rows * row_length, 0);
                    continue;
                }
            };
            let (samples, is_damaged) = decompress(
                data,
                compression,
                (row_length, bits as usize),
                (rows, rows),
                self.header.is_large,
                &self.settings,
            )?;
            stored.extend(samples);
            damaged |= is_damaged;
        }
        let pixels = width as usize * height as usize;
        let samples = match bits {
            8 => Samples::U8(arrange(&stored, pixels, (colors, false), |[sample]: [u8; 1]| sample)),
            16 => Samples::U16(arrange(&stored, pixels, (colors, false), u16::from_be_bytes)),
            _ => Samples::F32(arrange(&stored, pixels, (colors, false), f32::from_be_bytes)),
        };
        Ok(Image { damaged, ..Image::new(width, height, channels, samples) })
    }
}

/// Finds the data of the layers, which starts with their number.
fn find_layers(mut data: Reader, is_large: bool) -> Result<Option<Reader>, DecodeError> {
    if data.0.is_empty() {
        return Ok(None);
    }
    let layers = data.section(is_large)?;
    if !layers.0.is_empty() {
        return Ok(Some(layers));
    }
    // Files with more than 8 bits have the layers in one of the parts that follow.
    if data.section(false).is_err() {
        return Ok(None);
    }
    let mut blocks = blocks(data, is_large).filter_map(Result::ok);
    Ok(blocks.find(|&(key, _)| matches!(key, b"Lr16" | b"Lr32" | b"Layr")).map(|(_, data)| data))
}

type Layers<'a> = (Vec<Layer>, Vec<Entry<'a>>);

fn read_layers(mut data: Reader, is_large: bool) -> Result<Layers, DecodeError> {
    let count = (data.u16()? as i16).unsigned_abs();
    let mut layers = Vec::new();
    // The lengths of the channels, whose data comes after all layers.
    let mut lengths = Vec::new();
    for _ in 0..count {
        let (layer, channels) = read_layer(&mut data, is_large)?;
        layers.push(layer);
        lengths.push(channels);
    }
    let mut entries = Vec::new();
    for channels in lengths {
        let channels = channels.into_iter().map(|(id, length)| {
            let length = usize::try_from(length).unwrap_or(usize::MAX).min(data.0.len());
            let (contents, rest) = data.0.split_at(length);
            data.0 = rest;
            (id, contents)
        });
        entries.push(Entry { channels: channels.collect() });
    }
    Ok((layers, entries))
}

/// Reads an area: first column and row, width and height.
fn read_area(data: &mut Reader) -> Result<(i32, i32, u32, u32), DecodeError> {
    let mut number = || data.array().map(i32::from_be_bytes);
    let [top, left, bottom, right] = [number()?, number()?, number()?, number()?];
    let size = |start: i32, end: i32| (end as i64 - start as i64).max(0) as u32;
    Ok((left, top, size(left, right), size(top, bottom)))
}

/// Reads a layer, and the numbers and lengths of its channels.
fn read_layer(data: &mut Reader, is_large: bool) -> Result<(Layer, Vec<(i16, u64)>), DecodeError> {
    let (x, y, width, height) = read_area(data)?;
    let mut channels = Vec::new();
    for _ in 0..data.u16()? {
        let id = data.u16()? as i16;
        let length = if is_large { u64::from_be_bytes(data.array()?) } else { data.u32()? as u64 };
        channels.push((id, length));
    }
    if data.take(4)? != b"8BIM" {
        return Err(DecodeError::Invalid("layer"));
    }
    let mut blend_mode = data.array()?;
    let [opacity, clipping, flags, _] = data.array()?;
    let mut data = data.section(false)?;

    let mut mask = data.section(false)?;
    let mask = if mask.0.is_empty() {
        None
    } else {
        let (x, y, width, height) = read_area(&mut mask)?;
        let [outside, flags] = mask.array()?;
        Some(Mask { x, y, width, height, outside, is_enabled: flags & 2 == 0 })
    };
    // Ranges of brightness.
    data.section(false)?;
    // A short name comes after its length. Both together are a multiple of four bytes.
    let [length] = data.array()?;
    let name = data.take(length as usize)?;
    let mut name = String::from_utf8_lossy(name).into_owned();
    let _ = data.take(3 - length as usize % 4);

    let mut kind = LayerKind::Layer;
    for (key, mut contents) in blocks(data, is_large).map_while(Result::ok) {
        match key {
            // The full name.
            b"luni" => {
                let length = contents.u32()? as usize;
                let units = contents.0.as_chunks().0.iter().take(length);
                let units: Vec<u16> = units.map(|&unit| u16::from_be_bytes(unit)).collect();
                name = String::from_utf16_lossy(&units).trim_end_matches('\0').to_owned();
            }
            b"lsct" | b"lsdk" => {
                kind = match contents.u32()? {
                    1 | 2 => LayerKind::Group,
                    3 => LayerKind::GroupEnd,
                    _ => LayerKind::Layer,
                };
                // Groups can have a mode that layers can not.
                if kind == LayerKind::Group && contents.take(4).is_ok_and(|key| key == b"8BIM") {
                    blend_mode = contents.array()?;
                }
            }
            _ => {}
        }
    }
    let layer = Layer {
        name,
        kind,
        x,
        y,
        width,
        height,
        opacity,
        is_visible: flags & 2 == 0,
        is_clipped: clipping != 0,
        blend_mode,
        mask,
    };
    Ok((layer, channels))
}
