//! Reads the packets of a tile, which tell where the data of each code-block is.

use super::codestream::{Order, Parameters, Progression};
use super::layout::{Block, Plane, Precinct, Segment};
use super::wavelet::Area;
use crate::DecodeError;

/// More planes than any coefficient can have.
const MAX_PLANES: u32 = 80;

/// Packets that were read before and are passed over. Only a file made to waste time has more.
const MAX_SKIPPED: usize = 1 << 26;

/// Reads bits. After a byte of ones, the next one has only 7 bits.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    byte: u8,
    left: u32,
}

impl Bits<'_> {
    fn bit(&mut self) -> Result<u32, DecodeError> {
        if self.left == 0 {
            self.left = if self.byte == 0xFF { 7 } else { 8 };
            self.byte = *self.data.get(self.at).ok_or(DecodeError::Truncated)?;
            self.at += 1;
        }
        self.left -= 1;
        Ok(self.byte as u32 >> self.left & 1)
    }

    fn bits(&mut self, count: u32) -> Result<u32, DecodeError> {
        (0..count).try_fold(0, |value, _| Ok(value << 1 | self.bit()?))
    }

    /// The place of the next whole byte.
    fn end(self) -> usize {
        // A byte of ones is never the last one.
        self.at + (self.byte == 0xFF) as usize
    }
}

/// A tree that stores the numbers of a grid. Each node has the smallest number of the up
/// to four nodes below it.
#[derive(Default)]
pub struct Tree {
    /// Width of each level and where it starts, from the grid to the root.
    levels: Vec<(usize, usize)>,
    /// A lower limit of each number, and whether it is the number itself.
    nodes: Vec<(u32, bool)>,
}

impl Tree {
    pub fn new(mut width: usize, mut height: usize) -> Tree {
        let mut tree = Tree::default();
        let mut count = 0;
        if width * height > 0 {
            loop {
                tree.levels.push((width, count));
                count += width * height;
                if width * height == 1 {
                    break;
                }
                (width, height) = (width.div_ceil(2), height.div_ceil(2));
            }
        }
        tree.nodes = vec![(0, false); count];
        tree
    }

    /// Reads until it is known whether the number is less than `limit`, and returns it if so.
    fn read(
        &mut self,
        bits: &mut Bits,
        (x, y): (usize, usize),
        limit: u32,
    ) -> Result<Option<u32>, DecodeError> {
        let mut low = 0;
        let mut is_known = false;
        for (level, &(width, start)) in self.levels.iter().enumerate().rev() {
            let node = &mut self.nodes[start + (y >> level) * width + (x >> level)];
            node.0 = node.0.max(low);
            while !node.1 && node.0 < limit {
                if bits.bit()? == 1 {
                    node.1 = true;
                } else {
                    node.0 += 1;
                }
            }
            (low, is_known) = *node;
        }
        Ok((is_known && low < limit).then_some(low))
    }
}

/// A packet: which precinct it belongs to, and where that starts on the grid.
#[derive(Clone, Copy)]
struct Place {
    resolution: usize,
    component: usize,
    precinct: usize,
    x: u32,
    y: u32,
}

/// Reads all packets of a tile. `data` has the packets, and `headers` their headers if
/// they are apart. After an error, the packets before it can still be used.
pub fn read(
    parameters: &Parameters,
    area: Area,
    planes: &mut [Plane],
    data: &[u8],
    headers: Option<&[u8]>,
) -> Result<(), DecodeError> {
    let mut reader = PacketReader { parameters, data, headers, at: 0, header_at: 0, skipped: 0 };
    for progression in parameters.progressions() {
        reader.read_progression(&progression, area, planes)?;
    }
    let mut all = planes.iter().flat_map(|plane| &plane.resolutions).flat_map(|r| &r.precincts);
    let layers = parameters.progressions().iter().map(|p| p.layers).max().unwrap_or(0);
    if all.any(|precinct| precinct.layers < layers) {
        return Err(DecodeError::Invalid("missing packets"));
    }
    Ok(())
}

struct PacketReader<'a> {
    parameters: &'a Parameters,
    data: &'a [u8],
    headers: Option<&'a [u8]>,
    /// Where the next packet starts, and its header if that is apart.
    at: usize,
    header_at: usize,
    skipped: usize,
}

impl PacketReader<'_> {
    fn read_progression(
        &mut self,
        progression: &Progression,
        area: Area,
        planes: &mut [Plane],
    ) -> Result<(), DecodeError> {
        let mut places = Vec::new();
        let components = progression.components.clone();
        for (component, plane) in planes.iter().enumerate().filter(|(i, _)| components.contains(i))
        {
            let resolutions = progression.resolutions.clone();
            for (i, resolution) in
                plane.resolutions.iter().enumerate().filter(|(i, _)| resolutions.contains(i))
            {
                for precinct in 0..resolution.precincts.len() {
                    let (x, y) = resolution.place(precinct, plane, area);
                    places.push(Place { resolution: i, component, precinct, x, y });
                }
            }
        }
        self.skip(places.len())?;
        match progression.order {
            Order::Lrcp | Order::Rlcp => {
                places.sort_by_key(|p| (p.resolution, p.component, p.precinct))
            }
            Order::Rpcl => {
                places.sort_by_key(|p| (p.resolution, p.y, p.x, p.component, p.precinct))
            }
            Order::Pcrl => {
                places.sort_by_key(|p| (p.y, p.x, p.component, p.resolution, p.precinct))
            }
            Order::Cprl => {
                places.sort_by_key(|p| (p.component, p.y, p.x, p.resolution, p.precinct))
            }
        }
        // All layers of a group come before the next group.
        let groups: Vec<&[Place]> = match progression.order {
            Order::Lrcp => vec![&places[..]],
            Order::Rlcp => places.chunk_by(|a, b| a.resolution == b.resolution).collect(),
            _ => places.chunks(1).collect(),
        };
        for group in groups {
            for layer in 0..progression.layers {
                for place in group {
                    let plane = &mut planes[place.component];
                    let precinct =
                        &mut plane.resolutions[place.resolution].precincts[place.precinct];
                    if precinct.layers == layer {
                        self.read_packet(precinct)?;
                        precinct.layers += 1;
                    } else {
                        // An earlier progression had it.
                        self.skip(1)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn skip(&mut self, count: usize) -> Result<(), DecodeError> {
        self.skipped += count;
        if self.skipped > MAX_SKIPPED {
            return Err(DecodeError::Invalid("order of the packets"));
        }
        Ok(())
    }

    fn read_packet(&mut self, precinct: &mut Precinct) -> Result<(), DecodeError> {
        let rest = self.data.get(self.at..).unwrap_or_default();
        if self.parameters.has_packet_starts && rest.starts_with(&[0xFF, 0x91]) {
            self.at += 6;
        }
        let (source, start) = match self.headers {
            Some(headers) => (headers, self.header_at),
            None => (self.data, self.at),
        };
        let mut bits = Bits { data: source, at: start, byte: 0, left: 0 };
        let mut found = Vec::new();
        if bits.bit()? == 1 {
            precinct.prepare();
            for (i, band) in precinct.bands.iter_mut().enumerate() {
                for index in 0..band.blocks.len() {
                    let at = (index % band.columns, index / band.columns);
                    let block = &mut band.blocks[index];
                    if block.passes > 0 {
                        if bits.bit()? == 0 {
                            continue;
                        }
                    } else {
                        if band.first_layers.read(&mut bits, at, precinct.layers + 1)?.is_none() {
                            continue;
                        }
                        block.empty_planes = band
                            .empty_planes
                            .read(&mut bits, at, MAX_PLANES)?
                            .ok_or(DecodeError::Invalid("empty planes"))?;
                    }
                    read_segments(&mut bits, block, |segment, length| {
                        found.push((i, index, segment, length))
                    })?;
                }
            }
        }
        let mut end = bits.end();
        if self.parameters.has_header_ends
            && source.get(end..).unwrap_or_default().starts_with(&[0xFF, 0x92])
        {
            end += 2;
        }
        match self.headers {
            Some(_) => self.header_at = end,
            None => self.at = end,
        }

        for (band, block, segment, length) in found {
            let start = self.at.min(self.data.len());
            let end = start.saturating_add(length).min(self.data.len());
            precinct.bands[band].blocks[block].segments[segment].data.push((start, end));
            if end - start < length {
                self.at = end;
                return Err(DecodeError::Truncated);
            }
            self.at = end;
        }
        Ok(())
    }
}

/// Reads how many passes a packet adds to a block, and hands out the segments that they are
/// in and the length of their data.
fn read_segments(
    bits: &mut Bits,
    block: &mut Block,
    mut found: impl FnMut(usize, usize),
) -> Result<(), DecodeError> {
    let mut passes = 1;
    // Each field goes on in the next one if it has only ones.
    for (length, most) in [(1, 1), (1, 1), (2, 3), (5, 31), (7, 127)] {
        let value = bits.bits(length)?;
        passes += value;
        if value < most {
            break;
        }
    }
    while bits.bit()? == 1 {
        block.length_bits += 1;
    }
    while passes > 0 {
        let room = |segment: &Segment| segment.capacity - segment.passes;
        if block.segments.last().is_none_or(|segment| room(segment) == 0) {
            let capacity = block.style.capacity(block.passes, passes);
            block.segments.push(Segment { passes: 0, capacity, data: Vec::new() });
        }
        let index = block.segments.len() - 1;
        let segment = &mut block.segments[index];
        let count = passes.min(room(segment));
        let length_bits = block.length_bits + count.ilog2();
        if length_bits > 31 {
            return Err(DecodeError::Invalid("length of a code-block"));
        }
        found(index, bits.bits(length_bits)? as usize);
        segment.passes += count;
        block.passes += count;
        passes -= count;
    }
    Ok(())
}
