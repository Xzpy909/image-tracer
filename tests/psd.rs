//! PSD and PSB, from files made by hand.

mod common;

use image_tracer::psd::{Color, Decoder};
use image_tracer::{Channels, DecodeError, Format, Image, Samples};

struct Psd<'a> {
    is_large: bool,
    channels: u8,
    size: (u8, u8),
    bits: u8,
    color: u8,
    palette: &'a [u8],
    /// Numbers and contents.
    resources: &'a [(u16, &'a [u8])],
    layers: &'a [u8],
    /// With the number of the compression.
    pixels: &'a [u8],
}

const PSD: Psd = Psd {
    is_large: false,
    channels: 3,
    size: (2, 1),
    bits: 8,
    color: 3,
    palette: &[],
    resources: &[],
    layers: &[],
    pixels: &[],
};

/// A section with one layer. The negative number means that the merged image has alpha.
const TRANSPARENT: &[u8] = &[0, 0, 0, 2, 0xFF, 0xFF];

impl Psd<'_> {
    fn build(&self) -> Vec<u8> {
        let mut out = b"8BPS\0".to_vec();
        out.extend([1 + self.is_large as u8, 0, 0, 0, 0, 0, 0, 0, self.channels]);
        out.extend([0, 0, 0, self.size.1, 0, 0, 0, self.size.0, 0, self.bits, 0, self.color]);
        out.extend((self.palette.len() as u32).to_be_bytes());
        out.extend(self.palette);
        let mut resources = Vec::new();
        for (id, contents) in self.resources {
            resources.extend(b"8BIM");
            resources.extend(id.to_be_bytes());
            // A name with its length.
            resources.extend([2, b'a', b'b', 0]);
            resources.extend((contents.len() as u32).to_be_bytes());
            resources.extend(*contents);
            resources.resize(resources.len().next_multiple_of(2), 0);
        }
        out.extend((resources.len() as u32).to_be_bytes());
        out.extend(resources);
        if self.is_large {
            out.extend([0; 4]);
        }
        out.extend((self.layers.len() as u32).to_be_bytes());
        out.extend(self.layers);
        out.extend(self.pixels);
        out
    }
}

#[track_caller]
fn check(psd: Psd, channels: Channels, expected: &[u8]) -> Image {
    let image = Decoder::new(&psd.build()).decode().unwrap();
    assert_eq!((image.width, image.height), (psd.size.0 as u32, psd.size.1 as u32));
    assert_eq!((image.channels, image.damaged), (channels, false));
    assert_eq!(image.samples, Samples::U8(expected.to_vec()));
    image
}

#[test]
fn colors() {
    let rgb = [0, 0, 1, 2, 3, 4, 5, 6];
    check(Psd { pixels: &rgb, ..PSD }, Channels::Rgb, &[1, 3, 5, 2, 4, 6]);
    let gray = Psd { channels: 1, color: 1, pixels: &[0, 0, 7, 8], ..PSD };
    check(gray, Channels::Gray, &[7, 8]);
    let bitmap = Psd { channels: 1, color: 0, bits: 1, pixels: &[0, 0, 0b0100_0000], ..PSD };
    check(bitmap, Channels::Gray, &[255, 0]);
    // The most is no ink.
    let inks = [0, 0, 255, 0, 255, 255, 0, 255, 255, 51];
    let cmyk = Psd { channels: 4, color: 4, pixels: &inks, ..PSD };
    check(cmyk, Channels::Rgb, &[255, 255, 0, 0, 51, 51]);
    let lab = Psd { color: 9, pixels: &rgb, ..PSD };
    assert_eq!(Decoder::new(&lab.build()).decode(), Err(DecodeError::Unsupported("Lab colors")),);
}

#[test]
fn palette() {
    let palette: Vec<u8> = (0..768u32).map(|i| (i % 256 + i / 256) as u8).collect();
    let psd = Psd { channels: 1, color: 2, palette: &palette, pixels: &[0, 0, 5, 9], ..PSD };
    check(psd, Channels::Rgb, &[5, 6, 7, 9, 10, 11]);
    let resources = [(1047, &[0, 9][..])];
    let psd = Psd {
        channels: 1,
        color: 2,
        palette: &palette,
        resources: &resources,
        pixels: &[0, 0, 5, 9],
        ..PSD
    };
    check(psd, Channels::Rgba, &[5, 6, 7, 255, 9, 10, 11, 0]);
}

#[test]
fn alpha() {
    // The second pixel is half transparent, and was put on white.
    let pixels = [0, 0, 1, 127, 2, 255, 3, 177, 255, 128];
    let psd = Psd { channels: 4, layers: TRANSPARENT, pixels: &pixels, ..PSD };
    check(psd, Channels::Rgba, &[1, 2, 3, 255, 0, 255, 100, 128]);
    // Without layers, the fourth channel is a selection.
    let psd = Psd { channels: 4, pixels: &pixels, ..PSD };
    check(psd, Channels::Rgb, &[1, 2, 3, 127, 255, 177]);
    // Files with 16 bits have the layers in another place.
    let layers = b"\0\0\0\0\0\0\0\08BIMabcd\0\0\0\x02\x01\x028BIMLr16\0\0\0\x02\xFF\xFF";
    let psd = Psd { channels: 4, bits: 16, layers, pixels: &[0; 18], ..PSD };
    assert!(Decoder::new(&psd.build()).read_info().unwrap().has_alpha);
}

#[test]
fn deep_samples() {
    let pixels = [0, 0, 1, 2, 3, 4];
    let psd = Psd { channels: 1, color: 1, bits: 16, pixels: &pixels, ..PSD };
    let image = image_tracer::decode(&psd.build()).unwrap();
    assert_eq!(image.samples, Samples::U16(vec![0x0102, 0x0304]));
    let pixels = [&[0, 0], &1.5f32.to_be_bytes()[..], &(-2.0f32).to_be_bytes()].concat();
    let psd = Psd { channels: 1, color: 1, bits: 32, pixels: &pixels, ..PSD };
    let image = image_tracer::decode(&psd.build()).unwrap();
    assert_eq!(image.samples, Samples::F32(vec![1.5, -2.0]));
}

#[test]
fn compression() {
    // Two rows: a run of three, and three as they are.
    let gray = Psd { channels: 1, color: 1, size: (3, 2), ..PSD };
    let pixels = [0, 1, 0, 2, 0, 4, 254, 9, 2, 1, 2, 3];
    check(Psd { pixels: &pixels, ..gray }, Channels::Gray, &[9, 9, 9, 1, 2, 3]);
    let pixels = [0, 1, 0, 0, 0, 2, 0, 0, 0, 4, 254, 9, 2, 1, 2, 3];
    let large = Psd { is_large: true, pixels: &pixels, ..gray };
    check(large, Channels::Gray, &[9, 9, 9, 1, 2, 3]);

    // Deflate without compression, first as it is and then with differences.
    let zip = |kind: u8, data: &[u8]| {
        let length = data.len() as u8;
        [&[0, kind, 0x78, 1, 1, length, 0, !length, 255], data].concat()
    };
    let pixels = zip(2, &[1, 2, 3, 4, 5, 6]);
    check(Psd { pixels: &pixels, ..gray }, Channels::Gray, &[1, 2, 3, 4, 5, 6]);
    let pixels = zip(3, &[1, 1, 1, 4, 255, 1]);
    check(Psd { pixels: &pixels, ..gray }, Channels::Gray, &[1, 2, 3, 4, 3, 4]);
    let pixels = zip(3, &[1, 255, 0, 2]);
    let psd = Psd { bits: 16, size: (2, 1), pixels: &pixels, ..gray };
    let image = image_tracer::decode(&psd.build()).unwrap();
    assert_eq!(image.samples, Samples::U16(vec![0x01FF, 0x0201]));
    // 1.0 and 2.0 are 3F800000 and 40000000. Their first bytes come first.
    let pixels = zip(3, &[0x3F, 1, 0x40, 0x80, 0, 0, 0, 0]);
    let psd = Psd { bits: 32, size: (2, 1), pixels: &pixels, ..gray };
    let image = image_tracer::decode(&psd.build()).unwrap();
    assert_eq!(image.samples, Samples::F32(vec![1.0, 2.0]));
}

#[test]
fn info() {
    let resolution = [0, 72, 128, 0, 0, 1, 0, 1, 1, 44, 0, 0, 0, 1, 0, 1];
    let resources = [(1005, &resolution[..]), (1039, &[1, 2, 3]), (1057, &[0, 0, 0, 1, 0, 0])];
    let file = Psd { resources: &resources, pixels: &[0; 8], ..PSD }.build();
    let info = Decoder::new(&file).read_info().unwrap();
    assert_eq!((info.width, info.height, info.color), (2, 1, Color::Rgb));
    assert_eq!(info.dpi, Some((72.5, 300.0)));
    assert_eq!(info.icc_profile, Some(vec![1, 2, 3]));
    assert!(!info.has_merged_image);
    assert_eq!(Format::detect(&file), Some(Format::Psd));
    assert_eq!(Format::from_extension("psb"), Some(Format::Psd));
}

#[test]
fn damage() {
    let palette = [7; 768];
    let resources = [(1047, &[0, 9][..]), (1039, &[1, 2, 3])];
    let rows = [0, 1, 0, 2, 0, 4, 254, 9, 2, 1, 2, 3];
    let deflate = [0, 3, 0x78, 1, 1, 6, 0, 249, 255, 1, 2, 3, 4, 5, 6];
    let gray = Psd { channels: 1, color: 1, size: (3, 2), ..PSD };
    for psd in [
        Psd { channels: 4, layers: TRANSPARENT, pixels: &[0; 10], ..PSD },
        Psd { channels: 1, color: 2, palette: &palette, resources: &resources, ..PSD },
        Psd { pixels: &rows, ..gray },
        Psd { is_large: true, pixels: &rows, ..gray },
        Psd { pixels: &deflate, ..gray },
        Psd { bits: 32, pixels: &deflate, ..gray },
    ] {
        common::damage(&psd.build(), |file| {
            let decoder = Decoder::new(file).max_bytes(1 << 16);
            common::check(decoder.decode(), decoder.clone().tolerant(true).decode());
        });
    }
}
