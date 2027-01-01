//! Files in `tests/jpeg2000` were made with OpenJPEG from the formulas below, and those of
//! High-Throughput JPEG 2000 with OpenJPH.

mod common;

use image_tracer::jpeg2000::{Alpha, Color, Decoder};
use image_tracer::{Channels, DecodeError, Format, Image, Samples};

const GRAY: &[u8] = include_bytes!("jpeg2000/gray.j2k");
const THREE: &[u8] = include_bytes!("jpeg2000/three.j2k");
const FOUR: &[u8] = include_bytes!("jpeg2000/four.j2k");
/// Tiles, two layers, offsets, marks around the headers, and mixed colors.
const TILES: &[u8] = include_bytes!("jpeg2000/tiles.j2k");
/// All options for code-blocks.
const STYLES: &[u8] = include_bytes!("jpeg2000/styles.j2k");
/// 16 bits, with some passes that are plain bits.
const PLAIN: &[u8] = include_bytes!("jpeg2000/plain.j2k");
const PRECINCTS: &[u8] = include_bytes!("jpeg2000/precincts.j2k");
const LOSSY: &[u8] = include_bytes!("jpeg2000/lossy.j2k");
/// High-Throughput JPEG 2000.
const FAST: &[u8] = include_bytes!("jpeg2000/fast.j2k");
/// The same with all three passes. The last two were added by hand, with any bits.
const PASSES: &[u8] = include_bytes!("jpeg2000/passes.j2k");

fn decode(file: &[u8]) -> Result<Image, DecodeError> {
    Decoder::new(file).decode()
}

/// The samples that the files without loss have.
fn pattern(width: u32, height: u32, channels: u32) -> Vec<u8> {
    let mut out = Vec::new();
    for y in 0..height {
        for x in 0..width {
            out.extend((0..channels).map(|c| (x * x * 3 + y * 17 + x * y + c * 40) as u8));
        }
    }
    out
}

fn make_box(kind: &[u8; 4], contents: &[u8]) -> Vec<u8> {
    let length = contents.len() as u32 + 8;
    [&length.to_be_bytes(), &kind[..], contents].concat()
}

/// A JP2 file. `boxes` are those that describe the colors.
fn jp2(boxes: &[Vec<u8>], stream: &[u8]) -> Vec<u8> {
    let mut file = make_box(b"jP  ", b"\r\n\x87\n");
    file.extend(make_box(b"ftyp", b"jp2 \0\0\0\0jp2 "));
    file.extend(make_box(b"jp2h", &boxes.concat()));
    file.extend(make_box(b"jp2c", stream));
    file
}

fn color_space(number: u8) -> Vec<u8> {
    make_box(b"colr", &[1, 0, 0, 0, 0, 0, number])
}

/// What channels are for: their number, their type, and the color they belong to.
fn definitions(entries: &[[u8; 3]]) -> Vec<u8> {
    let mut contents = vec![0, entries.len() as u8];
    contents.extend(entries.as_flattened().iter().flat_map(|&number| [0, number]));
    make_box(b"cdef", &contents)
}

#[test]
fn without_loss() {
    for (file, width, height, channels) in [
        (GRAY, 13, 11, Channels::Gray),
        (THREE, 9, 7, Channels::Rgb),
        (FOUR, 5, 4, Channels::Rgba),
        (TILES, 12, 9, Channels::Rgb),
        (STYLES, 16, 14, Channels::Gray),
        (PRECINCTS, 140, 3, Channels::Gray),
        (FAST, 21, 19, Channels::Rgb),
    ] {
        let image = decode(file).unwrap();
        assert_eq!((image.width, image.height, image.channels), (width, height, channels));
        let expected = pattern(width, height, channels.count() as u32);
        assert!(image.samples == Samples::U8(expected), "{width}x{height}");
        assert!(!image.damaged);
    }
}

#[test]
fn three_fast_passes() {
    // OpenJPH and OpenJPEG give the same.
    #[rustfmt::skip]
    let expected = vec![
        128, 122, 127, 128, 128, 120, 100, 128,
        128, 129, 141, 161, 135, 129, 127, 129,
        128, 127, 128, 129, 140, 128, 145, 135,
        128, 127, 132, 135, 128, 89, 125, 128,
        128, 112, 128, 132, 128, 127, 152, 154,
        127, 128, 120, 137, 127, 127, 162, 128,
    ];
    assert_eq!(decode(PASSES).unwrap().samples, Samples::U8(expected));
}

#[test]
fn deep_samples() {
    let expected = (0..14u32)
        .flat_map(|y| (0..16u32).map(move |x| ((x * x * 3 + y * 17 + x * y) * 257) as u16));
    let image = decode(PLAIN).unwrap();
    assert_eq!(image.samples, Samples::U16(expected.collect()));
}

#[test]
fn with_loss() {
    let image = decode(LOSSY).unwrap();
    let Samples::U8(samples) = image.samples else { panic!("not 8 bits") };
    assert_eq!(samples.len(), 32 * 24 * 3);
    for (i, &sample) in samples.iter().enumerate() {
        let (x, y, c) = (i / 3 % 32, i / 96, i % 3);
        assert!(sample.abs_diff((x * 4 + y * 5 + c * 8) as u8) <= 3, "{x} {y} {c}: {sample}");
    }
    assert!(!Decoder::new(LOSSY).read_info().unwrap().reversible);
}

#[test]
fn info() {
    let icc = [&[0; 16][..], b"RGB ", &[1, 2, 3]].concat();
    let profile = make_box(b"colr", &[&[2, 0, 0][..], &icc].concat());
    let file = jp2(&[profile], THREE);
    let info = Decoder::new(&file).read_info().unwrap();
    assert_eq!((info.width, info.height), (9, 7));
    assert_eq!((info.color, info.alpha), (Color::Rgb, Alpha::None));
    assert_eq!(info.bits_per_component, [8, 8, 8]);
    assert!(info.reversible && !info.has_palette);
    assert_eq!(info.icc_profile.as_ref(), Some(&icc));
    assert_eq!(decode(&file).unwrap().icc_profile, Some(icc));
}

#[test]
fn finds_the_format() {
    assert_eq!(Format::detect(GRAY), Some(Format::Jpeg2000));
    assert_eq!(Format::detect(&jp2(&[], GRAY)), Some(Format::Jpeg2000));
    assert_eq!(Format::from_extension("JP2"), Some(Format::Jpeg2000));
    assert_eq!(image_tracer::decode(GRAY).unwrap(), decode(GRAY).unwrap());
}

#[test]
fn order_of_channels() {
    // The first component is blue and the last one red.
    let file = jp2(&[color_space(16), definitions(&[[0, 0, 3], [1, 0, 2], [2, 0, 1]])], THREE);
    let mut expected = pattern(9, 7, 3);
    expected.as_chunks_mut::<3>().0.iter_mut().for_each(|pixel| pixel.reverse());
    assert_eq!(decode(&file).unwrap().samples, Samples::U8(expected));

    // Alpha comes first.
    let alpha = definitions(&[[0, 1, 0], [1, 0, 1], [2, 0, 2], [3, 0, 3]]);
    let image = decode(&jp2(&[color_space(16), alpha], FOUR)).unwrap();
    let mut expected = pattern(5, 4, 4);
    expected.as_chunks_mut::<4>().0.iter_mut().for_each(|pixel| pixel.rotate_left(1));
    assert_eq!((image.channels, image.samples), (Channels::Rgba, Samples::U8(expected)));

    // The fourth one is neither a color nor alpha.
    let other = definitions(&[[0, 0, 1], [1, 0, 2], [2, 0, 3], [3, 255, 255]]);
    let image = decode(&jp2(&[color_space(16), other], FOUR)).unwrap();
    assert_eq!(image.channels, Channels::Rgb);
}

#[test]
fn premultiplied_alpha() {
    let alpha = definitions(&[[0, 0, 1], [1, 0, 2], [2, 0, 3], [3, 2, 0]]);
    let file = jp2(&[color_space(16), alpha], FOUR);
    assert_eq!(Decoder::new(&file).read_info().unwrap().alpha, Alpha::Premultiplied);
    // The first pixel is 0, 40, 80, 120.
    assert_eq!(decode(&file).unwrap().to_rgba8()[..4], [0, 85, 170, 120]);
}

#[test]
fn other_colors() {
    // The first pixel is 0, 40, 80.
    let image = decode(&jp2(&[color_space(18)], THREE)).unwrap();
    assert_eq!(image.to_rgb8()[..3], [0, 65, 0]);
    // The first pixel is 0, 40, 80, 120.
    let image = decode(&jp2(&[color_space(12)], FOUR)).unwrap();
    assert_eq!(image.channels, Channels::Rgb);
    assert_eq!(image.to_rgb8()[..3], [135, 114, 93]);
    let error = DecodeError::Unsupported("this kind of color");
    assert_eq!(decode(&jp2(&[color_space(14)], THREE)), Err(error));
}

#[test]
fn palette() {
    // Three colors, and the last one is used for all indices after it.
    let colors = make_box(b"pclr", &[0, 3, 3, 7, 7, 7, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
    let mapping = make_box(b"cmap", &[0, 0, 1, 0, 0, 0, 1, 1, 0, 0, 1, 2]);
    let file = jp2(&[color_space(16), colors.clone(), mapping], GRAY);
    let image = decode(&file).unwrap();
    assert_eq!(image.channels, Channels::Rgb);
    // The indices are 0, 3, 12, and so on.
    assert_eq!(image.to_rgb8()[..9], [1, 2, 3, 7, 8, 9, 7, 8, 9]);
    assert!(Decoder::new(&file).read_info().unwrap().has_palette);

    let wrong = make_box(b"cmap", &[0, 0, 1, 3]);
    let file = jp2(&[color_space(16), colors, wrong], GRAY);
    assert_eq!(decode(&file), Err(DecodeError::Invalid("palette")));
}

#[test]
fn smaller_components() {
    // The second and third component cover twice the width, which only fits the headers.
    // Their data is too short or too long then, but the size must be right.
    let mut file = THREE.to_vec();
    file[46] = 2;
    file[49] = 2;
    let info = Decoder::new(&file).read_info().unwrap();
    assert_eq!((info.width, info.height, info.color), (9, 7, Color::YCbCr));
}

#[test]
fn files_that_end_early() {
    let file = &TILES[..TILES.len() / 2];
    assert_eq!(decode(file), Err(DecodeError::Truncated));
    let image = Decoder::new(file).tolerant(true).decode().unwrap();
    assert!(image.damaged);
    assert_eq!((image.width, image.height), (12, 9));
    // The first tile is there.
    assert_eq!(image.to_rgb8()[..6], pattern(12, 9, 3)[..6]);
}

#[test]
fn size_limit() {
    assert_eq!(Decoder::new(GRAY).max_bytes(142).decode(), Err(DecodeError::TooLarge));
    assert!(Decoder::new(GRAY).max_bytes(143).decode().is_ok());
}

#[test]
fn too_many_precincts() {
    // Precincts of one pixel, in an image that is 30000 pixels wide and high.
    let size = 30000u32.to_be_bytes();
    let mut file = vec![0xFF, 0x4F, 0xFF, 0x51, 0, 41, 0, 0];
    file.extend([size, size, [0; 4], [0; 4], size, size, [0; 4], [0; 4]].concat());
    file.extend([0, 1, 7, 1, 1]);
    file.extend([0xFF, 0x52, 0, 13, 1, 0, 0, 1, 0, 0, 4, 4, 0, 1, 0]);
    file.extend([0xFF, 0x5C, 0, 4, 0x40, 0x40]);
    file.extend([0xFF, 0x90, 0, 10, 0, 0, 0, 0, 0, 0, 0, 1, 0xFF, 0x93, 0, 0, 0xFF, 0xD9]);
    assert_eq!(decode(&file), Err(DecodeError::Truncated));
}

#[test]
fn damage() {
    let colors = make_box(b"pclr", &[0, 2, 3, 7, 7, 7, 1, 2, 3, 4, 5, 6]);
    let mapping = make_box(b"cmap", &[0, 0, 1, 0, 0, 0, 1, 1, 0, 0, 1, 2]);
    let with_boxes = jp2(&[color_space(16), definitions(&[[0, 0, 1]]), colors, mapping], GRAY);
    for file in [&with_boxes, TILES, STYLES, PLAIN, LOSSY, PRECINCTS, FAST, PASSES] {
        common::damage(file, |file| {
            let decoder = Decoder::new(file).max_bytes(1 << 16);
            let _ = decoder.read_info();
            common::check(decoder.decode(), decoder.clone().tolerant(true).decode());
        });
    }
}

#[test]
fn no_samples() {
    // The image is one column wide, and only every fourth column has a sample.
    let mut file = GRAY.to_vec();
    (file[11], file[19], file[43]) = (2, 1, 4);
    assert_eq!(decode(&file), Err(DecodeError::Invalid("image dimensions")));
}
