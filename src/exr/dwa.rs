//! DWAA and DWAB compression: the discrete cosine transform for colors, and none with loss for
//! the other channels.

use super::compression::{read_run_lengths, restore, Plane};
use super::header::{Channel, Kind, Reader};
use super::piz;
use crate::float::{half, to_half};
use crate::tiff::flate;
use crate::DecodeError;
use std::sync::OnceLock;

const DAMAGED: DecodeError = DecodeError::Invalid("DWA chunk");

/// How a channel is compressed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scheme {
    /// Only with Deflate.
    Plain,
    /// With the discrete cosine transform.
    Lossy,
    RunLengths,
}

/// Which channels are compressed in which way.
struct Rule<'a> {
    /// The name without the layer.
    name: &'a [u8],
    ignores_case: bool,
    kind: Kind,
    scheme: Scheme,
    /// 0 to 2 for red, green and blue, which can be compressed together.
    color: Option<usize>,
}

impl Rule<'_> {
    fn matches(&self, name: &str, kind: Kind) -> bool {
        let name = name.as_bytes();
        let is_same = if self.ignores_case {
            self.name.eq_ignore_ascii_case(name)
        } else {
            self.name == name
        };
        is_same && self.kind == kind
    }
}

/// Reads the rules, which newer files have in each chunk.
fn read_rules<'a>(data: &mut Reader<'a>) -> Result<Vec<Rule<'a>>, DecodeError> {
    let length = u16::from_le_bytes(data.array()?) as usize;
    let mut data = Reader(data.take(length.checked_sub(2).ok_or(DAMAGED)?)?);
    let mut rules = Vec::new();
    while !data.0.is_empty() {
        let name = data.text()?;
        let [flags, kind] = data.array()?;
        rules.push(Rule {
            name,
            ignores_case: flags & 1 == 1,
            kind: Kind::new(kind as u32).ok_or(DAMAGED)?,
            scheme: match flags >> 2 & 3 {
                0 => Scheme::Plain,
                1 => Scheme::Lossy,
                2 => Scheme::RunLengths,
                _ => return Err(DAMAGED),
            },
            color: match flags >> 4 {
                0 => None,
                color @ 1..=3 => Some(color as usize - 1),
                _ => return Err(DAMAGED),
            },
        });
    }
    Ok(rules)
}

/// The rules for files that do not have any.
fn old_rules() -> Vec<Rule<'static>> {
    let names: [(&[u8], Option<usize>); 13] = [
        (b"r", Some(0)),
        (b"red", Some(0)),
        (b"g", Some(1)),
        (b"grn", Some(1)),
        (b"green", Some(1)),
        (b"b", Some(2)),
        (b"blu", Some(2)),
        (b"blue", Some(2)),
        (b"y", None),
        (b"by", None),
        (b"ry", None),
        (b"a", None),
        (b"", None),
    ];
    let mut rules = Vec::new();
    for (name, color) in names {
        for kind in [Kind::Half, Kind::Float, Kind::Whole] {
            let scheme = match (name, kind) {
                (b"a", _) => Scheme::RunLengths,
                (b"", _) | (_, Kind::Whole) => Scheme::Plain,
                _ => Scheme::Lossy,
            };
            let color = color.filter(|_| scheme == Scheme::Lossy);
            rules.push(Rule { name, ignores_case: true, kind, scheme, color });
        }
    }
    rules
}

/// The schemes of all channels, and the groups of red, green and blue.
fn classify(
    rules: &[Rule],
    channels: &[Channel],
) -> Result<(Vec<Scheme>, Vec<[usize; 3]>), DecodeError> {
    let mut schemes = vec![Scheme::Plain; channels.len()];
    // For each layer, the channels with its colors.
    let mut layers: Vec<(&str, [Option<usize>; 3])> = Vec::new();
    for (i, channel) in channels.iter().enumerate() {
        let (layer, name) = channel.name.split_at(channel.name.rfind('.').map_or(0, |dot| dot + 1));
        let position = layers.iter().position(|(other, _)| *other == layer);
        let position = position.unwrap_or_else(|| {
            layers.push((layer, [None; 3]));
            layers.len() - 1
        });
        for rule in rules.iter().filter(|rule| rule.matches(name, channel.kind)) {
            schemes[i] = rule.scheme;
            if let Some(color) = rule.color {
                layers[position].1[color] = Some(i);
            }
        }
        if schemes[i] == Scheme::Lossy && channel.kind == Kind::Whole {
            return Err(DAMAGED);
        }
    }
    let mut groups = Vec::new();
    for (_, colors) in layers {
        let [Some(red), Some(green), Some(blue)] = colors else { continue };
        let group = [red, green, blue];
        if group.iter().any(|&i| channels[i].step != channels[red].step) {
            continue;
        }
        let is_twice = red == green || green == blue || red == blue;
        if is_twice || group.iter().any(|&i| schemes[i] != Scheme::Lossy) {
            return Err(DAMAGED);
        }
        groups.push(group);
    }
    Ok((schemes, groups))
}

/// Returns the samples of all channels, one channel after the other.
pub fn decode(data: &[u8], channels: &[Channel], planes: &[Plane]) -> Result<Vec<u8>, DecodeError> {
    let mut data = Reader(data);
    let mut numbers = [0; 11];
    for number in &mut numbers {
        *number = usize::try_from(u64::from_le_bytes(data.array()?)).map_err(|_| DAMAGED)?;
    }
    let [version, plain_length, plain_stored, ac_stored, dc_stored, runs_stored, runs_length, raw_length, ac_count, dc_count, ac_method] =
        numbers;
    let rules = match version {
        0 | 1 => old_rules(),
        2 => read_rules(&mut data)?,
        _ => return Err(DecodeError::Unsupported("this version of DWA")),
    };
    let (schemes, groups) = classify(&rules, channels)?;

    let bytes = |i: usize| planes[i].width * planes[i].height * channels[i].kind.bytes();
    let blocks = |i: usize| planes[i].width.div_ceil(8) * planes[i].height.div_ceil(8);
    let sum = |scheme: Scheme, size: &dyn Fn(usize) -> usize| -> usize {
        (0..channels.len()).filter(|&i| schemes[i] == scheme).map(size).sum()
    };
    let all_blocks = sum(Scheme::Lossy, &blocks);
    if plain_length != sum(Scheme::Plain, &bytes)
        || raw_length != sum(Scheme::RunLengths, &bytes)
        // Run lengths can make the data longer, but not by much.
        || runs_length > 2 * raw_length
        || dc_count != all_blocks
        || ac_count > 63 * all_blocks
    {
        return Err(DAMAGED);
    }

    let full = |data: Vec<u8>, length: usize| {
        if data.len() == length {
            Ok(data)
        } else {
            Err(DecodeError::Truncated)
        }
    };
    let inflate = |data: &[u8], length: usize| {
        full(if length > 0 { flate::decode(data, length) } else { Vec::new() }, length)
    };
    let words = |data: Vec<u8>| -> Vec<u16> {
        data.as_chunks().0.iter().map(|&word| u16::from_le_bytes(word)).collect()
    };
    let plain = inflate(data.take(plain_stored)?, plain_length)?;
    let ac = data.take(ac_stored)?;
    let ac = match ac_method {
        _ if ac_count == 0 => Vec::new(),
        0 => piz::read_codes(ac, ac_count)?,
        1 => words(inflate(ac, 2 * ac_count)?),
        _ => return Err(DAMAGED),
    };
    let dc = words(restore(&inflate(data.take(dc_stored)?, 2 * dc_count)?));
    let runs = inflate(data.take(runs_stored)?, runs_length)?;
    let raw = full(read_run_lengths(&runs, raw_length), raw_length)?;

    let mut lossy = Lossy { ac: &ac, dc: &dc };
    let mut out = vec![Vec::new(); channels.len()];
    for group in groups {
        for (i, samples) in group.into_iter().zip(lossy.read::<3>(planes[group[0]], true)?) {
            out[i] = store(&samples, channels[i].kind);
        }
    }
    let (mut plain, mut raw) = (&plain[..], &raw[..]);
    for (i, channel) in channels.iter().enumerate().filter(|&(i, _)| bytes(i) > 0) {
        match schemes[i] {
            // Those of a group are done.
            Scheme::Lossy if !out[i].is_empty() => {}
            Scheme::Lossy => {
                let [samples] = lossy.read(planes[i], !channel.is_even)?;
                out[i] = store(&samples, channel.kind);
            }
            Scheme::Plain => {
                let (data, rest) = plain.split_at(bytes(i));
                out[i] = data.to_vec();
                plain = rest;
            }
            Scheme::RunLengths => {
                // The first bytes of all samples, then the second ones and so on.
                let (data, rest) = raw.split_at(bytes(i));
                raw = rest;
                let count = data.len() / channel.kind.bytes();
                out[i] = vec![0; data.len()];
                for (byte, data) in data.chunks_exact(count).enumerate() {
                    let to = out[i][byte..].iter_mut().step_by(channel.kind.bytes());
                    to.zip(data).for_each(|(to, &byte)| *to = byte);
                }
            }
        }
    }
    Ok(out.concat())
}

/// The bytes of samples as in a file without compression.
fn store(samples: &[u16], kind: Kind) -> Vec<u8> {
    if kind == Kind::Half {
        samples.iter().flat_map(|sample| sample.to_le_bytes()).collect()
    } else {
        samples.iter().flat_map(|&sample| half(sample).to_le_bytes()).collect()
    }
}

/// The place of each coefficient in the file, in the order of the rows.
#[rustfmt::skip]
const ZIGZAG: [u8; 64] = [
    0, 1, 5, 6, 14, 15, 27, 28,
    2, 4, 7, 13, 16, 26, 29, 42,
    3, 8, 12, 17, 25, 30, 41, 43,
    9, 11, 18, 24, 31, 40, 44, 53,
    10, 19, 23, 32, 39, 45, 52, 54,
    20, 22, 33, 38, 46, 51, 55, 60,
    21, 34, 37, 47, 50, 56, 59, 61,
    35, 36, 48, 49, 57, 58, 62, 63,
];

type Block = [[f32; 8]; 8];

/// The coefficients that are left. All have half precision.
struct Lossy<'a> {
    ac: &'a [u16],
    dc: &'a [u16],
}

impl Lossy<'_> {
    /// Reads a channel, or red, green and blue.
    fn read<const N: usize>(
        &mut self,
        Plane { width, height }: Plane,
        has_curve: bool,
    ) -> Result<[Vec<u16>; N], DecodeError> {
        let (columns, rows) = (width.div_ceil(8), height.div_ceil(8));
        // These are not mixed, unlike the other coefficients.
        let (dc, rest) = self.dc.split_at_checked(N * columns * rows).ok_or(DAMAGED)?;
        self.dc = rest;
        let table = linear();
        let mut out = [(); N].map(|_| vec![0; width * height]);
        for i in 0..columns * rows {
            let mut blocks = [[[0.0; 8]; 8]; N];
            let mut is_flat = true;
            for (n, block) in blocks.iter_mut().enumerate() {
                let mut numbers = [0; 64];
                numbers[0] = dc[n * columns * rows + i];
                if self.read_block(&mut numbers)? {
                    is_flat = false;
                    for (value, &place) in block.as_flattened_mut().iter_mut().zip(&ZIGZAG) {
                        *value = half(numbers[place as usize]);
                    }
                    transform(block);
                } else {
                    *block = [[half(numbers[0]) * COSINES[0] * COSINES[0]; 8]; 8];
                }
            }
            if let [y, blue, red] = &mut blocks[..] {
                let count = if is_flat { 1 } else { 64 };
                let y = y.as_flattened_mut()[..count].iter_mut();
                let blue = blue.as_flattened_mut().iter_mut();
                for ((y, blue), red) in y.zip(blue).zip(red.as_flattened_mut()) {
                    let green = *y - 0.1873 * *blue - 0.4682 * *red;
                    (*y, *blue, *red) = (*y + 1.5747 * *red, green, *y + 1.8556 * *blue);
                }
            }
            let (left, top) = (i % columns * 8, i / columns * 8);
            let finish = |value: f32| {
                let sample = to_half(value);
                if has_curve {
                    table[sample as usize]
                } else {
                    sample
                }
            };
            for (out, block) in out.iter_mut().zip(&blocks) {
                let first = finish(block[0][0]);
                for (row, values) in out[top * width..].chunks_mut(width).zip(block) {
                    let to = &mut row[left..width.min(left + 8)];
                    if is_flat {
                        to.fill(first);
                    } else {
                        to.iter_mut().zip(values).for_each(|(to, &value)| *to = finish(value));
                    }
                }
            }
        }
        Ok(out)
    }

    /// Reads all coefficients of a block except the first, and tells whether there are any.
    fn read_block(&mut self, numbers: &mut [u16; 64]) -> Result<bool, DecodeError> {
        let mut has_any = false;
        let mut i = 1;
        while i < 64 {
            let (&number, rest) = self.ac.split_first().ok_or(DecodeError::Truncated)?;
            self.ac = rest;
            i += match number {
                // Only zeros until the end.
                0xFF00 => 64,
                0xFF01.. => number as usize & 255,
                _ => {
                    numbers[i] = number;
                    has_any = true;
                    1
                }
            };
        }
        Ok(has_any)
    }
}

/// Half the cosines of 4, 1, 2, 3, 5, 6 and 7 times 11.25 degrees, rounded as in OpenEXR.
const COSINES: [f32; 7] =
    [0.3535536, 0.4903927, 0.4619398, 0.4157349, 0.2777855, 0.1913422, 0.09754573];

/// The inverse of the discrete cosine transform.
fn transform(block: &mut Block) {
    turn(block);
    transform_columns(block);
    turn(block);
    transform_columns(block);
}

fn turn(block: &mut Block) {
    for y in 0..8 {
        for x in 0..y {
            (block[y][x], block[x][y]) = (block[x][y], block[y][x]);
        }
    }
}

fn transform_columns(rows: &mut Block) {
    let [a, b, c, d, e, f, g] = COSINES;
    for x in 0..8 {
        let v = [0, 1, 2, 3, 4, 5, 6, 7].map(|y| rows[y][x]);
        let odd = [
            b * v[1] + d * v[3] + e * v[5] + g * v[7],
            d * v[1] - g * v[3] - b * v[5] - e * v[7],
            e * v[1] - b * v[3] + g * v[5] + d * v[7],
            g * v[1] - e * v[3] + d * v[5] - b * v[7],
        ];
        let (sum, difference) = (a * (v[0] + v[4]), a * (v[0] - v[4]));
        let (outer, inner) = (c * v[2] + f * v[6], f * v[2] - c * v[6]);
        let even = [sum + outer, difference + inner, difference - inner, sum - outer];
        for y in 0..4 {
            rows[y][x] = even[y] + odd[y];
            rows[7 - y][x] = even[y] - odd[y];
        }
    }
}

/// Turns samples back into linear light. Below 1 they had a gamma curve, and a logarithm above.
fn linear() -> &'static [u16] {
    static TABLE: OnceLock<Vec<u16>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let convert = |sample: u16| {
            let value = half(sample) as f64;
            if !value.is_finite() {
                return 0;
            }
            let size = value.abs();
            let light = if size <= 1.0 { size.powf(2.2) } else { (2.2 * (size - 1.0)).exp() };
            to_half(light.copysign(value) as f32)
        };
        (0..=u16::MAX).map(convert).collect()
    })
}
