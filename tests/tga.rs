//! TGA, from files made by hand.

mod common;

use image_tracer::tga::{Alpha, Decoder, Kind};
use image_tracer::{decode, Channels, DecodeError, Format, Image, Samples};

/// A file with a header of these parts. `palette` is the number of its colors and
/// their bits.
struct Tga<'a> {
    kind: u8,
    size: (u16, u16),
    bits: u8,
    descriptor: u8,
    palette: (u16, u8),
    data: &'a [u8],
}

impl Tga<'_> {
    fn build(&self) -> Vec<u8> {
        let mut out = vec![0, (self.palette.0 > 0) as u8, self.kind, 0, 0];
        out.extend(self.palette.0.to_le_bytes());
        out.extend([self.palette.1, 0, 0, 0, 0]);
        out.extend(self.size.0.to_le_bytes());
        out.extend(self.size.1.to_le_bytes());
        out.extend([self.bits, self.descriptor]);
        out.extend(self.data);
        out
    }

    /// Adds what version 2 of the format has at the end.
    fn with_attributes(&self, attributes: u8) -> Vec<u8> {
        let mut out = self.build();
        let start = out.len() as u32;
        let mut extension = [0; 495];
        extension[..2].copy_from_slice(&495u16.to_le_bytes());
        extension[494] = attributes;
        out.extend(extension);
        out.extend(start.to_le_bytes());
        out.extend(b"\0\0\0\0TRUEVISION-XFILE.\0");
        out
    }
}

fn color<'a>(size: (u16, u16), bits: u8, descriptor: u8, data: &'a [u8]) -> Tga<'a> {
    Tga { kind: 2, size, bits, descriptor, palette: (0, 0), data }
}

#[track_caller]
fn check(file: &[u8], channels: Channels, expected: &[u8]) -> Image {
    let image = Decoder::new(file).decode().unwrap();
    assert_eq!(image.channels, channels);
    assert_eq!(image.samples, Samples::U8(expected.to_vec()));
    assert!(!image.damaged);
    image
}

#[test]
fn order_of_the_pixels() {
    let data = [1, 2, 3, 4];
    let gray = |descriptor| Tga { kind: 3, ..color((2, 2), 8, descriptor, &data) }.build();
    check(&gray(0), Channels::Gray, &[3, 4, 1, 2]);
    check(&gray(0x20), Channels::Gray, &[1, 2, 3, 4]);
    check(&gray(0x10), Channels::Gray, &[4, 3, 2, 1]);
    check(&gray(0x30), Channels::Gray, &[2, 1, 4, 3]);
    // Every second row first.
    let rows = [1, 2, 3, 4, 5];
    let gray = |descriptor| Tga { kind: 3, ..color((1, 5), 8, descriptor, &rows) }.build();
    check(&gray(0x60), Channels::Gray, &[1, 4, 2, 5, 3]);
    check(&gray(0xA0), Channels::Gray, &[1, 3, 4, 5, 2]);
    assert!(Decoder::new(&gray(0xE0)).decode().is_err());
}

#[test]
fn colors() {
    let file = color((2, 1), 24, 0, &[3, 2, 1, 6, 5, 4]).build();
    check(&file, Channels::Rgb, &[1, 2, 3, 4, 5, 6]);
    let bits = [0x00, 0x7C, 0xE0, 0x83, 0x1F, 0x00, 0x10, 0x42];
    let expected = [255, 0, 0, 0, 255, 0, 0, 0, 255, 132, 132, 132];
    check(&color((4, 1), 15, 0, &bits).build(), Channels::Rgb, &expected);
    check(&color((4, 1), 16, 0, &bits).build(), Channels::Rgb, &expected);
    let file = color((2, 1), 16, 1, &bits).build();
    check(&file, Channels::Rgba, &[255, 0, 0, 0, 0, 255, 0, 255]);
    let gray = Tga { kind: 3, ..color((2, 1), 16, 8, &[1, 2, 3, 4]) }.build();
    check(&gray, Channels::GrayAlpha, &[1, 2, 3, 4]);
}

#[test]
fn palette() {
    let data = [3, 2, 1, 6, 5, 4, 1, 0, 9];
    let file = Tga { kind: 1, palette: (2, 24), ..color((3, 1), 8, 0, &data) }.build();
    // The last index has no color.
    check(&file, Channels::Rgb, &[4, 5, 6, 1, 2, 3, 0, 0, 0]);
    let mut from_8 = file.clone();
    from_8[3] = 8;
    check(&from_8, Channels::Rgb, &[0, 0, 0, 0, 0, 0, 4, 5, 6]);

    let info = Decoder::new(&file).read_info().unwrap();
    assert_eq!((info.kind, info.bits_per_pixel, info.alpha), (Kind::Palette, 8, Alpha::None));
    // Images without use for a palette can have one anyway.
    let file = Tga { palette: (2, 24), ..color((1, 1), 24, 0, &data) }.build();
    check(&file, Channels::Rgb, &[9, 0, 1]);
}

#[test]
fn alpha() {
    let data = [0, 0, 0, 0, 30, 20, 10, 51];
    let tga = color((2, 1), 32, 8, &data);
    let straight = [0, 0, 0, 0, 10, 20, 30, 51];
    check(&tga.build(), Channels::Rgba, &straight);
    // Many files do not say that they have alpha.
    check(&color((2, 1), 32, 0, &data).build(), Channels::Rgba, &straight);
    check(&tga.with_attributes(3), Channels::Rgba, &straight);
    check(&tga.with_attributes(0), Channels::Rgba, &straight);
    check(&tga.with_attributes(4), Channels::Rgba, &[0, 0, 0, 0, 50, 100, 150, 51]);
    let opaque = [0, 0, 0, 10, 20, 30];
    check(&tga.with_attributes(1), Channels::Rgb, &opaque);
    check(&tga.with_attributes(2), Channels::Rgb, &opaque);
    check(&color((2, 1), 32, 0, &data).with_attributes(0), Channels::Rgb, &opaque);
    // Zero everywhere is not meant.
    check(&color((1, 1), 32, 8, &[3, 2, 1, 0]).build(), Channels::Rgba, &[1, 2, 3, 255]);
}

#[test]
fn run_lengths() {
    // A list of one, and a run that goes on in the next row and past the end.
    let data = [0, 3, 2, 1, 0x89, 6, 5, 4];
    let file = Tga { kind: 10, ..color((2, 2), 24, 0x20, &data) }.build();
    check(&file, Channels::Rgb, &[1, 2, 3, 4, 5, 6, 4, 5, 6, 4, 5, 6]);

    let short = Tga { kind: 10, ..color((2, 2), 24, 0x20, &data[..6]) }.build();
    assert_eq!(Decoder::new(&short).decode(), Err(DecodeError::Truncated));
    let image = Decoder::new(&short).tolerant(true).decode().unwrap();
    assert!(image.damaged);
    assert_eq!(image.to_rgb8(), [1, 2, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
}

#[test]
fn recognition() {
    let tga = color((1, 1), 24, 0, &[3, 2, 1]);
    assert_eq!(decode(&tga.build()), Err(DecodeError::UnknownFormat));
    let file = tga.build();
    let image = image_tracer::Decoder::new(&file).extension("TGA").decode().unwrap();
    assert_eq!(image.to_rgb8(), [1, 2, 3]);
    assert_eq!(Format::detect(&tga.with_attributes(0)), Some(Format::Tga));
}

#[test]
fn errors() {
    let error = |tga: Tga| Decoder::new(&tga.build()).decode().unwrap_err();
    assert_eq!(Decoder::new(b"").decode(), Err(DecodeError::Truncated));
    assert_eq!(error(color((0, 1), 24, 0, &[])), DecodeError::Invalid("image dimensions"));
    assert_eq!(error(color((1, 1), 8, 0, &[0])), DecodeError::Invalid("bits per pixel"));
    assert_eq!(error(color((1, 1), 24, 0, &[0, 0])), DecodeError::Truncated);
    let huge = color((65535, 65535), 24, 0, &[]);
    assert_eq!(error(huge), DecodeError::TooLarge);
    let kind = |kind| error(Tga { kind, ..color((1, 1), 8, 0, &[0]) });
    assert_eq!(kind(0), DecodeError::Invalid("no image"));
    assert_eq!(kind(1), DecodeError::Invalid("no palette"));
    assert_eq!(kind(33), DecodeError::Unsupported("Huffman compression"));
    assert_eq!(kind(77), DecodeError::UnknownFormat);
}

#[test]
fn damaged_files() {
    let bytes: Vec<u8> = (0..60u8).map(|i| i.wrapping_mul(37)).collect();
    let files = [
        color((4, 3), 32, 8, &bytes).with_attributes(4),
        color((4, 3), 16, 1, &bytes).build(),
        Tga { kind: 9, palette: (5, 32), ..color((4, 3), 8, 0, &bytes) }.build(),
        Tga { kind: 10, ..color((4, 3), 24, 0x50, &bytes) }.build(),
        Tga { kind: 11, ..color((4, 3), 16, 8, &bytes) }.build(),
    ];
    for file in files {
        common::damage(&file, |file| {
            let strict = Decoder::new(file).max_bytes(1 << 16);
            common::check(strict.decode(), strict.clone().tolerant(true).decode());
        });
    }
}
