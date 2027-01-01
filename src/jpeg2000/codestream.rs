//! The headers of a codestream: its size, how tiles are coded, and where their data is.

use super::block::Style;
use super::wavelet::Area;
use crate::DecodeError;
use std::rc::Rc;

const START: u16 = 0xFF4F;
const SIZE: u16 = 0xFF51;
const CODING: u16 = 0xFF52;
const COMPONENT_CODING: u16 = 0xFF53;
const QUANTIZATION: u16 = 0xFF5C;
const COMPONENT_QUANTIZATION: u16 = 0xFF5D;
const REGION: u16 = 0xFF5E;
const PROGRESSIONS: u16 = 0xFF5F;
const PACKED_MAIN: u16 = 0xFF60;
const PACKED_TILE: u16 = 0xFF61;
const CURVE: u16 = 0xFF76;
const TILE_PART: u16 = 0xFF90;
const DATA: u16 = 0xFF93;
const END: u16 = 0xFFD9;

/// More than this are not in any picture.
const MAX_COMPONENTS: usize = 1024;

/// A plane of the image. Each sample covers `dx` times `dy` points of the grid.
#[derive(Clone, Copy, Debug)]
pub struct Component {
    pub bits: u8,
    /// This makes no difference for pictures, because the smallest sample becomes zero.
    pub is_signed: bool,
    pub dx: u32,
    pub dy: u32,
}

impl Component {
    /// The smallest number that a sample can be.
    pub fn smallest(&self) -> i64 {
        if self.is_signed {
            -1 << (self.bits - 1)
        } else {
            0
        }
    }

    /// The samples that lie in an area of the grid.
    pub fn area(&self, area: Area) -> Area {
        area.divide(self.dx, self.dy)
    }
}

/// The sizes, on a grid that all components share.
pub struct Size {
    pub area: Area,
    tile_width: u32,
    tile_height: u32,
    tiles_x: u32,
    tiles_y: u32,
    /// Where the first tile starts.
    start: (u32, u32),
    pub components: Vec<Component>,
}

impl Size {
    fn read(data: &[u8]) -> Result<Size, DecodeError> {
        let mut data = Reader(data);
        data.u16()?;
        let [x1, y1, x0, y0] = [data.u32()?, data.u32()?, data.u32()?, data.u32()?];
        let [tile_width, tile_height] = [data.u32()?, data.u32()?];
        let start = (data.u32()?, data.u32()?);
        let count = data.u16()? as usize;
        if x0 >= x1 || y0 >= y1 || count == 0 {
            return Err(DecodeError::Invalid("image dimensions"));
        }
        // The first tile must have a part of the image.
        let is_first = |start: u32, size: u32, image: u32| {
            start <= image && start as u64 + size as u64 > image as u64
        };
        if !is_first(start.0, tile_width, x0) || !is_first(start.1, tile_height, y0) {
            return Err(DecodeError::Invalid("tile dimensions"));
        }
        let tiles_x = (x1 - start.0).div_ceil(tile_width);
        let tiles_y = (y1 - start.1).div_ceil(tile_height);
        if tiles_x as u64 * tiles_y as u64 > 65535 {
            return Err(DecodeError::Invalid("too many tiles"));
        }
        if count > MAX_COMPONENTS {
            return Err(DecodeError::Unsupported("so many components"));
        }
        let mut components = Vec::with_capacity(count);
        for _ in 0..count {
            let [depth, dx, dy] = [data.u8()?, data.u8()?, data.u8()?];
            let component = Component {
                bits: (depth & 127) + 1,
                is_signed: depth & 128 != 0,
                dx: dx as u32,
                dy: dy as u32,
            };
            if dx == 0 || dy == 0 || component.bits > 38 {
                return Err(DecodeError::Invalid("component"));
            }
            if component.bits > 32 {
                return Err(DecodeError::Unsupported("more than 32 bits per sample"));
            }
            components.push(component);
        }
        let area = Area { x0, y0, x1, y1 };
        Ok(Size { area, tile_width, tile_height, tiles_x, tiles_y, start, components })
    }

    pub fn tile_count(&self) -> usize {
        (self.tiles_x * self.tiles_y) as usize
    }

    /// The part of the grid that a tile covers.
    pub fn tile(&self, index: usize) -> Area {
        let (x, y) = (index as u32 % self.tiles_x, index as u32 / self.tiles_x);
        let edge = |start: u32, size: u32, i: u32, low: u32, high: u32| {
            (start as u64 + size as u64 * i as u64).clamp(low as u64, high as u64) as u32
        };
        let (area, (left, top)) = (self.area, self.start);
        Area {
            x0: edge(left, self.tile_width, x, area.x0, area.x1),
            y0: edge(top, self.tile_height, y, area.y0, area.y1),
            x1: edge(left, self.tile_width, x + 1, area.x0, area.x1),
            y1: edge(top, self.tile_height, y + 1, area.y0, area.y1),
        }
    }
}

/// How the coefficients of a component are coded.
pub struct Coding {
    /// How often the image was halved.
    pub levels: usize,
    /// The size of the code-blocks, as powers of two.
    pub block: (u32, u32),
    pub style: Style,
    /// Whether the wavelet has no loss.
    pub reversible: bool,
    /// The size of the precincts of each resolution, as powers of two.
    pub precincts: Vec<(u32, u32)>,
}

impl Coding {
    fn read(data: &mut Reader, has_precincts: bool) -> Result<Coding, DecodeError> {
        let [levels, width, height, style, wavelet] = data.array()?;
        if levels > 32 {
            return Err(DecodeError::Invalid("number of resolutions"));
        }
        let block = ((width & 15) as u32 + 2, (height & 15) as u32 + 2);
        if block.0 > 10 || block.1 > 10 || block.0 + block.1 > 12 {
            return Err(DecodeError::Invalid("size of the code-blocks"));
        }
        if style & 0x80 != 0 {
            return Err(DecodeError::Unsupported("both kinds of code-blocks in one image"));
        }
        let mut precincts = vec![(15, 15); levels as usize + 1];
        if has_precincts {
            for (i, size) in precincts.iter_mut().enumerate() {
                let byte = data.u8()? as u32;
                *size = (byte & 15, byte >> 4);
                // The bands of all but the first have half the size.
                if i > 0 && (size.0 == 0 || size.1 == 0) {
                    return Err(DecodeError::Invalid("size of the precincts"));
                }
            }
        }
        Ok(Coding {
            levels: levels as usize,
            block,
            style: Style(style),
            reversible: match wavelet {
                0 => false,
                1 => true,
                _ => return Err(DecodeError::Unsupported("other wavelets")),
            },
            precincts,
        })
    }
}

/// The size of the steps that coefficients are stored in.
pub struct Quantization {
    /// The first band tells the steps of all others.
    is_derived: bool,
    pub guard_bits: u32,
    /// Exponent and mantissa for each band.
    steps: Vec<(u32, u32)>,
}

impl Quantization {
    fn read(data: &mut Reader) -> Result<Quantization, DecodeError> {
        let style = data.u8()?;
        let mut steps = Vec::new();
        match style & 31 {
            0 => steps.extend(data.0.iter().map(|&byte| (byte as u32 >> 3, 0))),
            1 | 2 => steps.extend(data.0.as_chunks().0.iter().map(|&pair| {
                let value = u16::from_be_bytes(pair) as u32;
                (value >> 11, value & 0x7FF)
            })),
            _ => return Err(DecodeError::Invalid("quantization")),
        }
        if steps.is_empty() {
            return Err(DecodeError::Truncated);
        }
        Ok(Quantization { is_derived: style & 31 == 1, guard_bits: style as u32 >> 5, steps })
    }

    /// Exponent and mantissa of a band. Bands count from the smallest one, and `resolution`
    /// is the one that they belong to.
    pub fn step(&self, band: usize, resolution: usize) -> Option<(u32, u32)> {
        if !self.is_derived {
            return self.steps.get(band).copied();
        }
        let (exponent, mantissa) = self.steps[0];
        Some((exponent.checked_sub(resolution.saturating_sub(1) as u32)?, mantissa))
    }
}

/// Changes the samples after everything else.
pub enum Curve {
    /// Negative numbers count in the other direction, which is the order of floating point
    /// numbers.
    Flip,
    /// Points at even distances, and maybe `Flip` after them.
    Table { first: f64, last: f64, points: Vec<f64>, flips: bool },
}

impl Curve {
    fn read(data: &mut Reader, bits: u8) -> Result<Option<Curve>, DecodeError> {
        let [depth, kind] = data.array()?;
        match kind {
            0 => return Ok(None),
            2..=4 if (depth & 127) + 1 != bits => return Err(DecodeError::Invalid("curve")),
            2 | 4 => {}
            3 => return Ok(Some(Curve::Flip)),
            _ => return Err(DecodeError::Unsupported("this kind of curve")),
        }
        let count = data.u16()? as usize + 1;
        let [first, last] = [data.u32()?, data.u32()?].map(|x| x as f64 / u32::MAX as f64);
        let point_bits = data.u8()?;
        if count < 2 || first >= last || !(1..=32).contains(&point_bits) {
            return Err(DecodeError::Invalid("curve"));
        }
        let bytes = match point_bits {
            0..=8 => 1,
            9..=16 => 2,
            _ => 4,
        };
        let points = data.take(count * bytes)?.chunks_exact(bytes).map(|bytes| {
            let point = bytes.iter().fold(0, |sum, &byte| sum << 8 | byte as u64);
            point as f64 / (1u64 << point_bits) as f64
        });
        Ok(Some(Curve::Table { first, last, points: points.collect(), flips: kind == 4 }))
    }

    /// Changes a sample. `middle` is half the number of values that it can have, and zero is in
    /// the middle of them here.
    pub fn apply(&self, sample: f64, middle: f64, is_signed: bool) -> f64 {
        let sample = match self {
            Curve::Flip => sample,
            Curve::Table { first, last, points, .. } => {
                let input = (sample / (2.0 * middle) + 0.5).clamp(*first, *last);
                let place = (input - first) / (last - first) * (points.len() - 1) as f64;
                let i = (place as usize).min(points.len() - 2);
                let value = points[i] + (place - i as f64) * (points[i + 1] - points[i]);
                (value - 0.5) * (2.0 * middle)
            }
        };
        let sample = sample.round_ties_even().clamp(-middle, middle - 1.0);
        let flips = matches!(self, Curve::Flip | Curve::Table { flips: true, .. });
        if flips && is_signed && sample < 0.0 {
            -sample - middle - 1.0
        } else {
            sample
        }
    }
}

/// The order in which the packets of a tile come. The letters are layer, resolution,
/// component and position.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Lrcp,
    Rlcp,
    Rpcl,
    Pcrl,
    Cprl,
}

impl Order {
    fn new(number: u8) -> Result<Order, DecodeError> {
        Ok(match number {
            0 => Order::Lrcp,
            1 => Order::Rlcp,
            2 => Order::Rpcl,
            3 => Order::Pcrl,
            4 => Order::Cprl,
            _ => return Err(DecodeError::Invalid("order of the packets")),
        })
    }
}

/// A part of the packets, in one order.
#[derive(Clone)]
pub struct Progression {
    pub order: Order,
    pub resolutions: std::ops::Range<usize>,
    pub components: std::ops::Range<usize>,
    /// The first layer that is not in it.
    pub layers: u32,
}

/// How a tile is coded, or all tiles that do not say otherwise.
#[derive(Clone)]
pub struct Parameters {
    order: Order,
    layers: u32,
    pub mixes_colors: bool,
    pub has_packet_starts: bool,
    pub has_header_ends: bool,
    progressions: Vec<Progression>,
    pub components: Vec<ComponentParameters>,
}

#[derive(Clone)]
pub struct ComponentParameters {
    coding: Option<Rc<Coding>>,
    quantization: Option<Rc<Quantization>>,
    /// Whether this header has these for this component alone.
    is_own: (bool, bool, bool),
    pub curve: Option<Rc<Curve>>,
    bits: u8,
    /// By how many planes the important coefficients are moved up.
    pub shift: u32,
}

impl Parameters {
    fn new(components: &[Component]) -> Self {
        let new = |component: &Component| ComponentParameters {
            coding: None,
            quantization: None,
            is_own: (false, false, false),
            curve: None,
            bits: component.bits,
            shift: 0,
        };
        Parameters {
            order: Order::Lrcp,
            layers: 0,
            mixes_colors: false,
            has_packet_starts: false,
            has_header_ends: false,
            progressions: Vec::new(),
            components: components.iter().map(new).collect(),
        }
    }

    /// Reads a segment that the main header and tiles can both have. Others are ignored.
    fn read(&mut self, marker: u16, data: &[u8]) -> Result<(), DecodeError> {
        let mut data = Reader(data);
        let is_wide = self.components.len() > 256;
        match marker {
            CODING => {
                let [flags, order] = data.array()?;
                self.order = Order::new(order)?;
                self.layers = data.u16()? as u32;
                self.mixes_colors = data.u8()? != 0;
                self.has_packet_starts = flags & 2 != 0;
                self.has_header_ends = flags & 4 != 0;
                let coding = Rc::new(Coding::read(&mut data, flags & 1 != 0)?);
                for component in self.components.iter_mut().filter(|c| !c.is_own.0) {
                    component.coding = Some(coding.clone());
                }
            }
            QUANTIZATION => {
                let quantization = Rc::new(Quantization::read(&mut data)?);
                for component in self.components.iter_mut().filter(|c| !c.is_own.1) {
                    component.quantization = Some(quantization.clone());
                }
            }
            COMPONENT_CODING | COMPONENT_QUANTIZATION | REGION => {
                let index = data.index(is_wide)?;
                let component =
                    self.components.get_mut(index).ok_or(DecodeError::Invalid("component"))?;
                match marker {
                    COMPONENT_CODING => {
                        let flags = data.u8()?;
                        component.coding = Some(Rc::new(Coding::read(&mut data, flags & 1 != 0)?));
                        component.is_own.0 = true;
                    }
                    COMPONENT_QUANTIZATION => {
                        component.quantization = Some(Rc::new(Quantization::read(&mut data)?));
                        component.is_own.1 = true;
                    }
                    _ => {
                        let [_, shift] = data.array()?;
                        component.shift = shift as u32;
                    }
                }
            }
            PROGRESSIONS => {
                while !data.0.is_empty() {
                    let first_resolution = data.u8()? as usize;
                    let first_component = data.index(is_wide)?;
                    let layers = data.u16()? as u32;
                    let end_resolution = data.u8()? as usize;
                    let end_component = match data.index(is_wide)? {
                        // 256 does not fit.
                        0 => self.components.len(),
                        end => end,
                    };
                    self.progressions.push(Progression {
                        order: Order::new(data.u8()?)?,
                        resolutions: first_resolution..end_resolution,
                        components: first_component..end_component,
                        layers,
                    });
                }
            }
            CURVE => {
                let index = data.u16()? as usize;
                let is_own = index != 0xFFFF;
                for (i, component) in self.components.iter_mut().enumerate() {
                    let is_meant = if is_own { i == index } else { !component.is_own.2 };
                    if is_meant {
                        let curve = Curve::read(&mut Reader(data.0), component.bits)?;
                        component.curve = curve.map(Rc::new);
                        component.is_own.2 = is_own;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The parts that the packets of the tile come in.
    pub fn progressions(&self) -> Vec<Progression> {
        if !self.progressions.is_empty() {
            let cut =
                |p: &Progression| Progression { layers: p.layers.min(self.layers), ..p.clone() };
            return self.progressions.iter().map(cut).collect();
        }
        vec![Progression {
            order: self.order,
            resolutions: 0..33,
            components: 0..self.components.len(),
            layers: self.layers,
        }]
    }

    pub fn component(&self, index: usize) -> Result<(&Coding, &Quantization, u32), DecodeError> {
        let component = &self.components[index];
        match (&component.coding, &component.quantization) {
            (Some(coding), Some(quantization)) => Ok((coding, quantization, component.shift)),
            _ => Err(DecodeError::Invalid("no coding parameters")),
        }
    }
}

/// What the file has about a tile.
pub struct Tile<'a> {
    pub parameters: Parameters,
    /// The data, in one or more parts.
    pub parts: Vec<&'a [u8]>,
    /// The headers of the packets, if they are apart from the packets.
    pub headers: Option<Vec<u8>>,
}

pub struct Codestream<'a> {
    pub size: Size,
    pub parameters: Parameters,
    /// The headers of all packets, with their number and the part of a tile they are in.
    packed: Vec<(u8, &'a [u8])>,
    /// The rest of the file, from the first tile on.
    rest: &'a [u8],
}

/// Whether this is the start of a codestream.
pub fn is_codestream(file: &[u8]) -> bool {
    file.starts_with(&[0xFF, 0x4F, 0xFF, 0x51])
}

impl<'a> Codestream<'a> {
    /// Reads the main header.
    pub fn new(file: &'a [u8]) -> Result<Self, DecodeError> {
        let mut data = Reader(file);
        if data.u16()? != START || data.u16()? != SIZE {
            return Err(DecodeError::UnknownFormat);
        }
        let size = Size::read(data.segment()?)?;
        let mut parameters = Parameters::new(&size.components);
        let mut packed = Vec::new();
        loop {
            let rest = data.0;
            let marker = data.u16()?;
            match marker {
                TILE_PART => {
                    parameters.component(0)?;
                    return Ok(Codestream { size, parameters, packed, rest });
                }
                PACKED_MAIN => {
                    let mut segment = Reader(data.segment()?);
                    packed.push((segment.u8()?, segment.0));
                }
                // These have no contents.
                0xFF30..=0xFF3F => {}
                0xFF00.. => parameters.read(marker, data.segment()?)?,
                _ => return Err(DecodeError::Invalid("marker")),
            }
        }
    }

    /// Finds the data of the tiles. Those without any are `None`. If the headers are damaged,
    /// this gives the tiles until there, and the error.
    pub fn tiles(&self) -> (Vec<Option<Tile<'a>>>, Result<(), DecodeError>) {
        let mut tiles = Vec::new();
        tiles.resize_with(self.size.tile_count(), || None);
        let result = self.read_tiles(&mut tiles);
        (tiles, result)
    }

    fn read_tiles(&self, tiles: &mut [Option<Tile<'a>>]) -> Result<(), DecodeError> {
        let mut packed = self.packed.clone();
        packed.sort_by_key(|&(number, _)| number);
        let packed: Vec<u8> = packed.iter().flat_map(|(_, data)| *data).copied().collect();
        let mut packed = Reader(&packed);

        let mut file = Reader(self.rest);
        while !file.0.is_empty() {
            let start = file.0;
            match file.u16()? {
                TILE_PART => {}
                END => break,
                _ => return Err(DecodeError::Invalid("marker")),
            }
            let mut segment = Reader(file.segment()?);
            let index = segment.u16()? as usize;
            let length = segment.u32()? as usize;
            let [part, _] = segment.array()?;
            let slot = tiles.get_mut(index).ok_or(DecodeError::Invalid("number of a tile"))?;
            let is_first = slot.is_none();
            let tile = slot.get_or_insert_with(|| {
                let mut parameters = self.parameters.clone();
                parameters.components.iter_mut().for_each(|c| c.is_own = (false, false, false));
                Tile { parameters, parts: Vec::new(), headers: None }
            });
            if is_first != (part == 0) {
                return Err(DecodeError::Invalid("order of the parts of a tile"));
            }

            let mut progressions_seen = !is_first && !tile.parameters.progressions.is_empty();
            let mut packed_tile = Vec::new();
            loop {
                match file.u16()? {
                    DATA => break,
                    PACKED_TILE => {
                        let mut segment = Reader(file.segment()?);
                        packed_tile.push((segment.u8()?, segment.0));
                    }
                    marker @ 0xFF00.. => {
                        // The first ones replace those of the main header, and others add to them.
                        if marker == PROGRESSIONS && !progressions_seen {
                            tile.parameters.progressions.clear();
                            progressions_seen = true;
                        }
                        tile.parameters.read(marker, file.segment()?)?;
                    }
                    _ => return Err(DecodeError::Invalid("marker")),
                }
            }
            if !packed_tile.is_empty() {
                packed_tile.sort_by_key(|&(number, _)| number);
                let headers = tile.headers.get_or_insert_default();
                headers.extend(packed_tile.iter().flat_map(|(_, data)| *data));
            } else if !self.packed.is_empty() {
                let length = packed.u32()? as usize;
                let headers = packed.take(length)?;
                tile.headers.get_or_insert_default().extend(headers);
            }

            let header = start.len() - file.0.len();
            let length = match length {
                // The part goes on until the end of the file.
                0 => file.0.strip_suffix(&END.to_be_bytes()).unwrap_or(file.0).len(),
                _ => length.checked_sub(header).ok_or(DecodeError::Invalid("length of a tile"))?,
            };
            tile.parts.push(&file.0[..length.min(file.0.len())]);
            file.take(length)?;
        }
        Ok(())
    }
}

/// Reads numbers from the start of a slice.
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

    pub fn u8(&mut self) -> Result<u8, DecodeError> {
        self.array().map(|[byte]| byte)
    }

    pub fn u16(&mut self) -> Result<u16, DecodeError> {
        self.array().map(u16::from_be_bytes)
    }

    pub fn u32(&mut self) -> Result<u32, DecodeError> {
        self.array().map(u32::from_be_bytes)
    }

    /// The number of a component. It has two bytes if there are more than 256.
    fn index(&mut self, is_wide: bool) -> Result<usize, DecodeError> {
        if is_wide {
            self.u16().map(usize::from)
        } else {
            self.u8().map(usize::from)
        }
    }

    /// The contents of a segment, whose length counts itself.
    fn segment(&mut self) -> Result<&'a [u8], DecodeError> {
        let length = self.u16()? as usize;
        self.take(length.checked_sub(2).ok_or(DecodeError::Invalid("length of a segment"))?)
    }
}
