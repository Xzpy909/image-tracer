//! What the encoder writes, and that it comes back the same.

use super::common::{Bmp, B, BLACK, G, R, W};
use super::data;
use image_tracer::bmp::{
    encode_rgb8, encode_rgba8, ColorSpace, ColorType, Compression, Decoder, Encoder, Info, Storage,
};
use image_tracer::{decode, Channels, EncodeError, Image};

const FORMATS: [Storage; 3] = [Storage::TrueColor, Storage::Palette, Storage::RunLengths];

/// An image whose pixels take turns with `count` colors in runs of `run` pixels.
fn picture(width: u32, height: u32, count: u32, run: u32) -> Vec<u8> {
    let color = |i: u32| [i as u8, (i >> 4) as u8 ^ 0x5A, (i * 7) as u8];
    (0..width * height).flat_map(|i| color((i / run * 5) % count)).collect()
}

fn encode(width: u32, height: u32, storage: Storage, pixels: &[u8]) -> (Vec<u8>, Image) {
    let file =
        Encoder::new(width, height, ColorType::Rgb8).storage(storage).encode(pixels).unwrap();
    let image = decode(&file).unwrap();
    // The file header states the size of the file.
    assert_eq!(file[2..6], (file.len() as u32).to_le_bytes());
    (file, image)
}

fn info(file: &[u8]) -> Info {
    Decoder::new(file).read_info().unwrap()
}

#[test]
fn everything_comes_back() {
    for format in FORMATS {
        for (width, height) in [(1, 1), (2, 3), (7, 5), (8, 2), (33, 9), (700, 3)] {
            for count in [1, 2, 3, 16, 17, 256, 257] {
                for run in [1, 2, 5, 300] {
                    let pixels = picture(width, height, count, run);
                    let (_, image) = encode(width, height, format, &pixels);
                    assert_eq!((image.width, image.height), (width, height));
                    assert_eq!(image.channels, Channels::Rgb);
                    assert!(data(&image) == pixels, "{format:?} {width}x{height} {count} {run}");
                }
            }
        }
    }
}

#[test]
fn bits_per_pixel_follow_the_colors() {
    for (count, bits) in [(1, 1), (2, 1), (3, 4), (16, 4), (17, 8), (256, 8), (257, 24)] {
        let pixels = picture(40, 40, count, 1);
        assert_eq!(info(&encode(40, 40, Storage::Palette, &pixels).0).bits_per_pixel, bits);
        assert_eq!(info(&encode(40, 40, Storage::TrueColor, &pixels).0).bits_per_pixel, 24);
    }
}

#[test]
fn run_lengths_only_where_they_help() {
    let compression = |count, run| {
        let pixels = picture(64, 64, count, run);
        let (plain, _) = encode(64, 64, Storage::Palette, &pixels);
        let (file, _) = encode(64, 64, Storage::RunLengths, &pixels);
        assert!(file.len() <= plain.len());
        info(&file).compression
    };
    assert_eq!(compression(200, 1), Compression::None);
    assert_eq!(compression(200, 32), Compression::Rle8);
    assert_eq!(compression(16, 32), Compression::Rle4);
    assert_eq!(compression(2, 64), Compression::Rle4);
    assert_eq!(compression(300, 8), Compression::Rle8);
    assert_eq!(compression(300, 1), Compression::None);
}

#[test]
fn exact_files() {
    let expected =
        Bmp::new(2, 2, 24, 0, &[255, 0, 0, 255, 255, 255, 0, 0, 0, 0, 255, 0, 255, 0, 0, 0]);
    let file = encode_rgb8(2, 2, &[R, G, B, W].concat()).unwrap();
    assert_eq!(file, expected.set(20, 16).build());

    let colors = [0, 0, 0, 0, 255, 255, 255, 0];
    let expected = Bmp::new(9, 1, 1, 0, &[0b0100_0001, 0x80, 0, 0]).tables(&colors);
    let pixels = [BLACK, W, BLACK, BLACK, BLACK, BLACK, BLACK, W, W].concat();
    let (file, _) = encode(9, 1, Storage::Palette, &pixels);
    assert_eq!(file, expected.set(20, 4).set(32, 2).build());
}

#[test]
fn alpha() {
    let pixels = [1, 2, 3, 0, 4, 5, 6, 77, 7, 8, 9, 255];
    for format in FORMATS {
        let encoder = Encoder::new(3, 1, ColorType::Rgba8).storage(format);
        let file = encoder.encode(&pixels).unwrap();
        let image = decode(&file).unwrap();
        assert_eq!((image.channels, data(&image)), (Channels::Rgba, &pixels[..]));
        assert_eq!(info(&file).color_space, Some(ColorSpace::Srgb));
    }
    // Alpha takes no space if it is not needed.
    let file = encode_rgba8(1, 1, &[1, 2, 3, 255]).unwrap();
    let image = decode(&file).unwrap();
    assert_eq!((info(&file).bits_per_pixel, data(&image)), (24, &[1, 2, 3][..]));
}

#[test]
fn density_and_color_space() {
    let calibrated = ColorSpace::Calibrated {
        primaries: [[1, 2, 3], [4, 5, 6], [7, 8, 9]],
        gamma: [10, 11, 12],
    };
    let icc = ColorSpace::Icc(b"profile".to_vec());
    for color_space in [None, Some(ColorSpace::Srgb), Some(calibrated), Some(icc)] {
        for format in FORMATS {
            for alpha in [255, 9] {
                let pixels = [[1, 2, 3, alpha]; 40].concat();
                let file = Encoder::new(20, 2, ColorType::Rgba8)
                    .storage(format)
                    .pixels_per_metre(Some((2835, 3780)))
                    .color_space(color_space.clone())
                    .encode(&pixels)
                    .unwrap();
                let info = info(&file);
                let profile = match &color_space {
                    Some(ColorSpace::Icc(profile)) => Some(profile),
                    _ => None,
                };
                assert_eq!(decode(&file).unwrap().icc_profile.as_ref(), profile);
                assert_eq!(info.pixels_per_metre, Some((2835, 3780)));
                let implied = (alpha != 255).then_some(ColorSpace::Srgb);
                assert_eq!(info.color_space, color_space.clone().or(implied));
            }
        }
    }
}

#[test]
fn errors() {
    use EncodeError::*;
    assert_eq!(encode_rgb8(0, 1, &[]), Err(Invalid("image dimensions")));
    assert_eq!(encode_rgb8(1, 1 << 31, &[]), Err(Invalid("image dimensions")));
    assert_eq!(encode_rgba8(1, 2, &[0; 7]), Err(WrongLength { expected: 8, actual: 7 }));
    let max = i32::MAX as u32;
    assert!(matches!(encode_rgba8(max, max, &[0; 7]), Err(WrongLength { .. })));
    let encoder = Encoder::new(1, 1, ColorType::Rgb8);
    let density = encoder.clone().pixels_per_metre(Some((0, 1)));
    assert_eq!(density.encode(&[0; 3]), Err(Invalid("pixel density")));
    let profile = encoder.color_space(Some(ColorSpace::Icc(Vec::new())));
    assert_eq!(profile.encode(&[0; 3]), Err(Invalid("empty ICC profile")));
}
