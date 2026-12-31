//! DDS, from files made by hand.

mod common;

use image_tracer::dds::{Decoder, Place, Storage};
use image_tracer::{Channels, DecodeError, Format, Image, Samples};

struct Dds<'a> {
    size: [u8; 3],
    levels: u8,
    /// Which sides of a cube there are, or that it is a volume.
    kind: u32,
    /// Flags, a code of four letters, bits per pixel and the masks of the channels.
    pixels: (u32, &'a [u8; 4], u32, [u32; 4]),
    data: &'a [u8],
}

const DDS: Dds =
    Dds { size: [4, 4, 1], levels: 1, kind: 0, pixels: (4, b"DX10", 0, [0; 4]), data: &[] };

impl Dds<'_> {
    fn build(&self) -> Vec<u8> {
        let [width, height, depth] = self.size.map(u32::from);
        let (flags, code, bits, masks) = self.pixels;
        let code = u32::from_le_bytes(*code);
        let mut numbers = vec![124, 0x82_1007, height, width, 0, depth, self.levels as u32];
        numbers.resize(18, 0);
        numbers.extend([32, flags, code, bits]);
        numbers.extend(masks);
        numbers.extend([0x1000, self.kind, 0, 0, 0]);
        let mut out = b"DDS ".to_vec();
        out.extend(numbers.iter().flat_map(|number| number.to_le_bytes()));
        out.extend(self.data);
        out
    }
}

/// A file with a number of DXGI.
fn dxgi(size: [u8; 3], code: u8, data: &[u8]) -> Vec<u8> {
    let mut more = [0; 20];
    (more[0], more[4], more[12]) = (code, 3, 1);
    Dds { size, data: &[&more, data].concat(), ..DDS }.build()
}

fn decode(file: &[u8]) -> Image {
    let image = image_tracer::decode(file).unwrap();
    assert!(!image.damaged);
    image
}

#[track_caller]
fn check(file: &[u8], channels: Channels, expected: &[u8]) {
    let image = decode(file);
    assert_eq!((image.channels, image.samples), (channels, Samples::U8(expected.to_vec())));
}

#[test]
fn bc1() {
    // Red and blue, and then the colors between them. Each row has all four.
    let data = [0x00, 0xF8, 0x1F, 0, 0b1110_0100, 0b1110_0100, 0b1110_0100, 0b1110_0100];
    let row = [255, 0, 0, 255, 0, 0, 255, 255, 170, 0, 85, 255, 85, 0, 170, 255];
    let file = Dds { pixels: (4, b"DXT1", 0, [0; 4]), data: &data, ..DDS }.build();
    check(&file, Channels::Rgba, &row.repeat(4));
    assert_eq!(Decoder::new(&file).read_info().unwrap().storage, Storage::Bc1);
    // With the smaller color first, the last one is transparent.
    let data = [0x1F, 0, 0x00, 0xF8, 0b1110_0100, 0, 0, 0];
    let row = [0, 0, 255, 255, 255, 0, 0, 255, 127, 0, 127, 255];
    let file = dxgi([3, 1, 1], 71, &data);
    check(&file, Channels::Rgba, &row);
    check(&dxgi([4, 1, 1], 71, &data), Channels::Rgba, &[&row[..], &[0; 4]].concat());
}

#[test]
fn alpha_blocks() {
    let white = [255, 255, 255, 255, 0, 0, 0, 0];
    let alpha = [0x10, 0x32, 0x54, 0x76, 0x98, 0xBA, 0xDC, 0xFE];
    let file = Dds { pixels: (4, b"DXT3", 0, [0; 4]), data: &[alpha, white].concat(), ..DDS };
    let expected: Vec<u8> = (0..16).flat_map(|i| [255, 255, 255, i * 17]).collect();
    check(&file.build(), Channels::Rgba, &expected);

    // The first eight pixels have the indices 0 to 7.
    let bits = [0b1000_1000, 0b1100_0110, 0b1111_1010, 0, 0, 0];
    let block = |a, b| [&[a, b], &bits[..]].concat();
    let file = dxgi([4, 2, 1], 80, &block(210, 0));
    check(&file, Channels::Gray, &[210, 0, 180, 150, 120, 90, 60, 30]);
    let file = dxgi([4, 2, 1], 80, &block(0, 100));
    check(&file, Channels::Gray, &[0, 100, 20, 40, 60, 80, 0, 255]);
    // Signed: -127, 127, and those between.
    let file = dxgi([4, 1, 1], 81, &block(0x81, 127));
    check(&file, Channels::Gray, &[0, 255, 51, 102]);
    let file = dxgi([1, 1, 1], 83, &[block(210, 0), block(0, 100)].concat());
    check(&file, Channels::Rgb, &[210, 0, 0]);
}

#[test]
fn bc6h_and_bc7() {
    // Mode 6 has one part: 7 bits for each end of a channel, and one more for each end.
    let ends = [127u128, 0, 0, 127, 64, 64, 127, 127];
    let mut bits = 1 << 6;
    for (i, end) in ends.into_iter().enumerate() {
        bits |= end << (7 + 7 * i);
    }
    // The second pixel has the last of 16 indices.
    bits |= 15 << (65 + 3);
    let file = dxgi([2, 1, 1], 98, &bits.to_le_bytes());
    check(&file, Channels::Rgba, &[254, 0, 128, 254, 0, 254, 128, 254]);

    // Two colors with 10 bits: 0 and the largest one, which is 65504 as half precision.
    let mut bits = 0b00011u128 | 1023 << 5 | 1023 << (5 + 40);
    bits |= 15 << (65 + 3);
    let image = decode(&dxgi([2, 1, 1], 95, &bits.to_le_bytes()));
    assert_eq!(image.samples, Samples::F32(vec![65504.0, 0.0, 0.0, 0.0, 65504.0, 0.0]));
}

#[test]
fn masks() {
    let masks = [0xFF0000, 0xFF00, 0xFF, 0xFF00_0000];
    let data = [1, 2, 3, 4];
    let file = |pixels, data| Dds { size: [1, 1, 1], pixels, data, ..DDS }.build();
    check(&file((0x41, &[0; 4], 32, masks), &data), Channels::Rgba, &[3, 2, 1, 4]);
    check(&file((0x40, &[0; 4], 32, masks), &data), Channels::Rgb, &[3, 2, 1]);
    let masks = [0x7C00, 0x3E0, 0x1F, 0];
    check(&file((0x40, &[0; 4], 16, masks), &[0x1F, 0x7C]), Channels::Rgb, &[255, 0, 255]);
    let masks = [0xFF, 0, 0, 0xFF00];
    check(&file((0x2_0001, &[0; 4], 16, masks), &[7, 8]), Channels::GrayAlpha, &[7, 8]);
    let error = Err(DecodeError::Invalid("bits of a channel"));
    let wrong = file((0x40, &[0; 4], 32, [5, 0, 0, 0]), &data);
    assert_eq!(image_tracer::decode(&wrong), error);

    let mut data = [9; 1025];
    data[36..40].copy_from_slice(&[1, 2, 3, 4]);
    check(&file((0x20, &[0; 4], 8, [0; 4]), &data), Channels::Rgba, &[1, 2, 3, 4]);
}

#[test]
fn numbers() {
    let one = [1, 1, 1];
    let half = [0x00, 0x3C, 0x00, 0xC0, 0, 0, 0x00, 0x38];
    let image = decode(&dxgi(one, 10, &half));
    assert_eq!(image.samples, Samples::F32(vec![1.0, -2.0, 0.0, 0.5]));
    let image = decode(&dxgi(one, 34, &half[..4]));
    assert_eq!(image.samples, Samples::F32(vec![1.0, -2.0, 0.0]));
    let image = decode(&dxgi(one, 24, &(1023u32 | 3 << 30).to_le_bytes()));
    assert_eq!(image.samples, Samples::U16(vec![65535, 0, 0, 65535]));
    // 1, 2 and 0.5, with an exponent of 15 for 1.
    let small = 15u32 << 6 | 16 << 17 | 14 << 27;
    let image = decode(&dxgi(one, 26, &small.to_le_bytes()));
    assert_eq!(image.samples, Samples::F32(vec![1.0, 2.0, 0.5]));
    let shared = 256u32 | 128 << 9 | 16 << 27;
    let image = decode(&dxgi(one, 67, &shared.to_le_bytes()));
    assert_eq!(image.samples, Samples::F32(vec![1.0, 0.5, 0.0]));
    // -127, 0, 127 and -128.
    check(&dxgi(one, 31, &[0x81, 0, 127, 0x80]), Channels::Rgba, &[0, 128, 255, 0]);
}

#[test]
fn places() {
    let gray = (0x2_0000, &[0; 4], 8, [255, 0, 0, 0]);
    let place = |layer, level, slice| Place { layer, level, slice };
    let first = |file: &[u8], place| Decoder::new(file).decode_at(place).unwrap().to_rgb8()[0];
    let data: Vec<u8> = (0..200).collect();

    // Six sides with 16 + 4 + 1 pixels.
    let cube = Dds { levels: 3, kind: 0xFE00, pixels: gray, data: &data, ..DDS }.build();
    let info = Decoder::new(&cube).read_info().unwrap();
    assert_eq!((info.layers, info.levels, info.is_cube), (6, 3, true));
    assert_eq!(first(&cube, place(0, 1, 0)), 16);
    assert_eq!(first(&cube, place(2, 2, 0)), 42 + 20);
    let error = Err(DecodeError::Invalid("no such image"));
    assert_eq!(Decoder::new(&cube).decode_at(place(6, 0, 0)), error);

    // Four slices, and then two of half the size.
    let volume = Dds { size: [4, 4, 4], levels: 2, kind: 0x20_0000, pixels: gray, data: &data };
    let volume = volume.build();
    assert_eq!(first(&volume, place(0, 0, 3)), 48);
    assert_eq!(first(&volume, place(0, 1, 1)), 68);
    assert_eq!(Decoder::new(&volume).decode_at(place(0, 1, 2)), error);
}

#[test]
fn premultiplied() {
    // Half transparent with DXT4: the colors double.
    let alpha = [128, 128, 0, 0, 0, 0, 0, 0];
    let gray = [0x08, 0x42, 0x08, 0x42, 0, 0, 0, 0];
    let data = [alpha, gray].concat();
    let file = Dds { size: [1, 1, 1], pixels: (4, b"DXT4", 0, [0; 4]), data: &data, ..DDS };
    let image = decode(&file.build());
    assert_eq!(image.samples, Samples::U8(vec![131, 129, 131, 128]));
}

#[test]
fn formats() {
    let file = dxgi([1, 1, 1], 61, &[]);
    assert_eq!(Format::detect(&file), Some(Format::Dds));
    assert_eq!(Format::from_extension("dds"), Some(Format::Dds));
    assert_eq!(image_tracer::decode(&file), Err(DecodeError::Truncated));
    let error = Err(DecodeError::Unsupported("this kind of pixels"));
    assert_eq!(image_tracer::decode(&dxgi([1, 1, 1], 100, &[])), error);
}

#[test]
fn damage() {
    let bytes: Vec<u8> = (0..64u8).map(|i| i.wrapping_mul(37)).collect();
    let masks = [0xFF0000, 0xFF00, 0xFF, 0xFF00_0000];
    for file in [
        dxgi([6, 5, 1], 71, &bytes),
        dxgi([5, 6, 1], 84, &bytes),
        dxgi([5, 6, 1], 96, &bytes),
        dxgi([5, 6, 1], 98, &bytes),
        dxgi([4, 2, 1], 10, &bytes),
        Dds { pixels: (0x41, &[0; 4], 32, masks), data: &bytes, ..DDS }.build(),
    ] {
        common::damage(&file, |file| {
            let decoder = Decoder::new(file).max_bytes(1 << 16);
            common::check(decoder.decode(), decoder.clone().tolerant(true).decode());
        });
    }
}
