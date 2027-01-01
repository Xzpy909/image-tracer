//! OpenEXR. Most files are made by hand. Those in `tests/exr` were made with OpenEXR from the
//! formulas below.

mod common;

use image_tracer::exr::{Compression, ExrFile};
use image_tracer::{Channels, DecodeError, Format, Image, Samples};

const PIZ: &[u8] = include_bytes!("exr/piz.exr");
const DWAA: &[u8] = include_bytes!("exr/dwaa.exr");
/// Floating point colors without loss, and alpha with half precision.
const HTJ2K: &[u8] = include_bytes!("exr/htj2k.exr");
const LJ2K: &[u8] = include_bytes!("exr/lj2k.exr");
const PXR24: &[u8] = include_bytes!("exr/pxr24.exr");

const HALF: u8 = 1;
const FLOAT: u8 = 2;

/// Half precision.
const ZERO: [u8; 2] = [0, 0];
const ONE: [u8; 2] = [0, 0x3C];
const TWO: [u8; 2] = [0, 0x40];
const FOUR: [u8; 2] = [0, 0x44];

fn attribute(name: &str, kind: &str, value: &[u8]) -> Vec<u8> {
    let length = (value.len() as u32).to_le_bytes();
    [name.as_bytes(), &[0], kind.as_bytes(), &[0], &length, value].concat()
}

/// Channels have a name, a kind, whether the eye sees equal steps, and a distance of samples.
fn channels(list: &[(&str, u8, bool, u8)]) -> Vec<u8> {
    let mut value = Vec::new();
    for &(name, kind, is_even, step) in list {
        value.extend(name.as_bytes());
        value.extend([0, kind, 0, 0, 0, is_even as u8, 0, 0, 0, step, 0, 0, 0, step, 0, 0, 0]);
    }
    value.push(0);
    attribute("channels", "chlist", &value)
}

/// A header without its end.
fn header(list: &[(&str, u8, bool, u8)], compression: u8, window: [i32; 4]) -> Vec<u8> {
    let window: Vec<u8> = window.iter().flat_map(|number| number.to_le_bytes()).collect();
    let mut out = channels(list);
    out.extend(attribute("compression", "compression", &[compression]));
    out.extend(attribute("dataWindow", "box2i", &window));
    out.extend(attribute("displayWindow", "box2i", &window));
    out
}

/// Puts a file together. Chunks start with everything that comes before their length.
fn file(flags: u8, headers: &[u8], chunks: &[(Vec<i32>, Vec<u8>)]) -> Vec<u8> {
    let mut out = vec![0x76, 0x2F, 0x31, 0x01, 2, flags, 0, 0];
    out.extend(headers);
    let mut place = out.len() + chunks.len() * 8;
    let mut data = Vec::new();
    for (start, contents) in chunks {
        out.extend((place as u64).to_le_bytes());
        let numbers = start.iter().copied().chain([contents.len() as i32]);
        let chunk: Vec<u8> = numbers.flat_map(i32::to_le_bytes).chain(contents.clone()).collect();
        place += chunk.len();
        data.extend(chunk);
    }
    out.extend(data);
    out
}

/// A file with one part and a chunk for each row, or for all rows.
fn simple(
    list: &[(&str, u8, bool, u8)],
    compression: u8,
    window: [i32; 4],
    chunks: &[&[u8]],
) -> Vec<u8> {
    let mut header = header(list, compression, window);
    header.push(0);
    let chunks = chunks.iter().enumerate();
    let chunks: Vec<_> = chunks.map(|(i, d)| (vec![window[1] + i as i32], d.to_vec())).collect();
    file(0, &header, &chunks)
}

#[track_caller]
fn check(file: &[u8], channels: Channels, expected: &[f32]) -> Image {
    let image = image_tracer::decode(file).unwrap();
    assert_eq!(image.channels, channels);
    assert_eq!(image.samples, Samples::F32(expected.to_vec()));
    assert!(!image.damaged);
    image
}

#[test]
fn channels_of_the_image() {
    // The channels of a row are apart, in the order of the alphabet.
    let rgb = [("B", HALF, false, 1), ("G", HALF, false, 1), ("R", FLOAT, false, 1)];
    let row = [&ONE[..], &TWO, &ZERO, &FOUR, &0.25f32.to_le_bytes(), &(-3f32).to_le_bytes()];
    let expected = [0.25, 0.0, 1.0, -3.0, 4.0, 2.0];
    let image = check(&simple(&rgb, 0, [5, -7, 6, -7], &[&row.concat()]), Channels::Rgb, &expected);
    assert_eq!((image.width, image.height), (2, 1));

    // Colors were multiplied with alpha.
    let gray = [("A", HALF, false, 1), ("Y", HALF, false, 1)];
    let row = [TWO, ZERO, FOUR, ONE].concat();
    let file = simple(&gray, 0, [0, 0, 1, 0], &[&row]);
    check(&file, Channels::GrayAlpha, &[2.0, 2.0, 1.0, 0.0]);

    // A layer, and a channel that nobody knows.
    let layer = [("a.x", HALF, false, 1), ("b.G", HALF, false, 1), ("b.R", HALF, false, 1)];
    let row = [ONE, TWO, FOUR].concat();
    check(&simple(&layer, 0, [0; 4], &[&row]), Channels::Rgb, &[4.0, 2.0, 0.0]);
    check(&simple(&layer[..1], 0, [0; 4], &[&ONE]), Channels::Gray, &[1.0]);
}

#[test]
fn differences_of_color() {
    // Red is twice the brightness, and blue is nothing.
    let list = [("BY", HALF, false, 2), ("RY", HALF, false, 2), ("Y", HALF, false, 1)];
    let minus_one = [0, 0xBC];
    let first = [&minus_one[..], &ONE, &ONE, &TWO, &ZERO].concat();
    let second = [ONE, ONE, FOUR].concat();
    let file = simple(&list, 0, [0, 0, 2, 1], &[&first, &second]);
    // The first row has two samples of the smaller channels.
    let error = image_tracer::decode(&file);
    assert_eq!(error, Err(DecodeError::Truncated));
    let first = [&minus_one[..], &minus_one, &ONE, &ONE, &ONE, &TWO, &ZERO].concat();
    let file = simple(&list, 0, [0, 0, 2, 1], &[&first, &second]);
    let image = image_tracer::decode(&file).unwrap();
    let Samples::F32(samples) = image.samples else { panic!("not floating point") };
    let green = (1.0 - 2.0 * 0.2126) / 0.7152;
    for (pixel, y) in samples.chunks(3).zip([1.0, 2.0, 0.0, 1.0, 1.0, 4.0]) {
        assert_eq!((pixel[0], pixel[2]), (2.0 * y, 0.0));
        assert!((pixel[1] - green * y).abs() < 1e-5);
    }
}

#[test]
fn run_lengths_and_deflate() {
    let gray = [("Y", HALF, false, 1)];
    // Eight times 1.0. The bytes with even places come first, as differences plus 128.
    let wide = [255, 0, 6, 128, 255, 188, 6, 128];
    let file = simple(&gray, 1, [0, 0, 7, 0], &[&wide]);
    check(&file, Channels::Gray, &[1.0; 8]);

    let differences = [0, 128, 128, 128, 188, 128, 128, 128];
    let mut deflate = vec![0x78, 1, 1, 8, 0, 247, 255];
    deflate.extend(differences);
    let file = simple(&gray, 3, [0, 0, 1, 1], &[&deflate]);
    check(&file, Channels::Gray, &[1.0; 4]);
}

#[test]
fn blocks() {
    // All samples are the same.
    let flat = |sample: u16| [(sample >> 8) as u8, sample as u8, 0xFC];
    let gray = [("Y", HALF, false, 1)];
    let file = simple(&gray, 7, [0, 0, 4, 2], &[&[flat(0x3C00 | 0x8000), flat(!0xC000)].concat()]);
    let row = [1.0, 1.0, 1.0, 1.0, -2.0];
    check(&file, Channels::Gray, &row.repeat(3));

    // Each sample is one step above the last one: first down, and then to the right.
    let mut bits = (0xBC00u128) << 96;
    for i in 0..15 {
        bits |= 33 << (6 * i);
    }
    let block = &bits.to_be_bytes()[2..];
    let image = image_tracer::decode(&simple(&gray, 6, [0, 0, 3, 3], &[block])).unwrap();
    let Samples::F32(samples) = image.samples else { panic!("not floating point") };
    for (i, sample) in samples.iter().enumerate() {
        assert_eq!(*sample, 1.0 + (i % 4 + i / 4) as f32 / 1024.0);
    }

    // With a logarithm: 8 * ln(1) and 8 * ln(2).
    let gray = [("Y", HALF, true, 1)];
    let blocks = [flat(0x3C00 | 0x8000), flat(0x4000 | 0x8000)].concat();
    let image = image_tracer::decode(&simple(&gray, 7, [0, 0, 4, 0], &[&blocks])).unwrap();
    let Samples::F32(samples) = image.samples else { panic!("not floating point") };
    assert_eq!(samples[0], 0.0);
    assert!((samples[4] - 8.0 * 2f32.ln()).abs() < 0.002);
}

#[test]
fn files_of_openexr() {
    let mut expected = Vec::new();
    for (y, x) in (0..35).flat_map(|y| (0..45).map(move |x| (y, x))) {
        let value = ((x / 4 + y / 3) % 7) as f32;
        expected.extend([value * 0.5, value, 0.0]);
    }
    check(PIZ, Channels::Rgb, &expected);

    let mut expected = Vec::new();
    for (y, x) in (0..7).flat_map(|y| (0..11).map(move |x| (y, x))) {
        let value = ((x * x * 3 + y * 17 + x * y) % 256) as f32;
        expected.extend([value * 0.5, value, value + 1000.0]);
    }
    check(PXR24, Channels::Rgb, &expected);
}

#[test]
fn cosines() {
    // One block, which has only its average times 8.
    let zlib = |data: [u8; 2]| [&[0x78, 1, 1, 2, 0, 0xFD, 0xFF][..], &data].concat();
    let (ac, dc) = (zlib([0, 0xFF]), zlib([0, 0x48 + 128]));
    let numbers = [0, 0, 0, ac.len() as u64, dc.len() as u64, 0, 0, 0, 1, 1, 1];
    let numbers: Vec<u8> = numbers.into_iter().flat_map(u64::to_le_bytes).collect();
    let data = [numbers, ac, dc].concat();
    let file = simple(&[("Y", HALF, false, 1)], 9, [0, 0, 2, 1], &[&data]);
    check(&file, Channels::Gray, &[1.0; 6]);

    // Colors with loss, and alpha without.
    let image = image_tracer::decode(DWAA).unwrap();
    assert_eq!((image.width, image.height, image.channels), (21, 13, Channels::Rgba));
    let Samples::F32(samples) = image.samples else { panic!("not floating point") };
    for (i, pixel) in samples.chunks(4).enumerate() {
        let (x, y) = ((i % 21) as f32, (i / 21) as f32);
        let alpha = if x < 9.0 { 1.0 } else { 0.5 };
        assert_eq!(pixel[3], alpha);
        for (sample, expected) in pixel.iter().zip([x / 10.0, y / 10.0 + x / 20.0, 0.25]) {
            assert!((sample * alpha - expected).abs() < 0.05, "{sample} at {x}, {y}");
        }
    }
}

#[test]
fn jpeg2000() {
    let image = image_tracer::decode(HTJ2K).unwrap();
    assert_eq!((image.width, image.height, image.channels), (21, 13, Channels::Rgba));
    let expected: Vec<f32> = (0..13 * 21)
        .flat_map(|i| {
            let (x, y) = ((i % 21) as f32, (i / 21) as f32);
            [(x - y) / 4.0, x * y / 8.0, if x < 4.0 { y * 1e5 } else { -x }, 1.0]
        })
        .collect();
    assert_eq!(image.samples, Samples::F32(expected));
    let info = ExrFile::new(HTJ2K).unwrap().info(0).unwrap();
    assert_eq!(info.compression, Compression::Htj2k32);

    let image = image_tracer::decode(LJ2K).unwrap();
    assert_eq!((image.width, image.height, image.channels), (50, 40, Channels::Rgb));
    let Samples::F32(samples) = image.samples else { panic!("not floating point") };
    for (i, pixel) in samples.chunks(3).enumerate() {
        let (x, y) = ((i % 50) as f32, (i / 50) as f32);
        for (sample, expected) in pixel.iter().zip([x / 10.0, y / 10.0 + x / 20.0, 0.25]) {
            assert!((sample - expected).abs() < 0.05, "{sample} at {x}, {y}");
        }
    }
    let info = ExrFile::new(LJ2K).unwrap().info(0).unwrap();
    assert_eq!(info.compression, Compression::Lj2k);
}

#[test]
fn tiles() {
    let mut header = header(&[("Y", HALF, false, 1)], 0, [1, 1, 3, 2]);
    header.extend(attribute("tiles", "tiledesc", &[2, 0, 0, 0, 2, 0, 0, 0, 0]));
    header.push(0);
    let chunks = [
        (vec![0, 0, 0, 0], [ZERO, ONE, TWO, FOUR].concat()),
        (vec![1, 0, 0, 0], [FOUR, ONE].concat()),
    ];
    check(&file(2, &header, &chunks), Channels::Gray, &[0.0, 1.0, 4.0, 2.0, 4.0, 1.0]);
}

#[test]
fn parts() {
    let part = |name: &str, kind: &str| {
        let mut header = header(&[("Y", HALF, false, 1)], 0, [0; 4]);
        header.extend(attribute("name", "string", name.as_bytes()));
        header.extend(attribute("type", "string", kind.as_bytes()));
        header.extend(attribute("chunkCount", "int", &[1, 0, 0, 0]));
        header.push(0);
        header
    };
    let mut headers = part("first", "deepscanline");
    headers.extend(part("second", "scanlineimage"));
    headers.extend(part("third", "scanlineimage"));
    headers.push(0);
    let chunks = [(vec![0, 0], vec![]), (vec![1, 0], TWO.to_vec()), (vec![2, 0], FOUR.to_vec())];
    let file = file(0x18, &headers, &chunks);
    let exr = ExrFile::new(&file).unwrap();
    assert_eq!((exr.part_count(), exr.main_part()), (3, 1));
    assert_eq!(exr.info(2).unwrap().name, "third");
    assert_eq!(exr.decode(0), Err(DecodeError::Unsupported("deep pixels")));
    assert_eq!(exr.decode(2).unwrap().samples, Samples::F32(vec![4.0]));
    check(&file, Channels::Gray, &[2.0]);
}

#[test]
fn info() {
    let file = simple(&[("Y", HALF, false, 1)], 13, [-1, 2, 3, 4], &[]);
    let info = ExrFile::new(&file).unwrap().info(0).unwrap();
    assert_eq!((info.data_window.x, info.data_window.y), (-1, 2));
    assert_eq!((info.data_window.width, info.data_window.height), (5, 3));
    assert_eq!((info.channels, info.compression), (vec!["Y".into()], Compression::Other(13)));
    assert_eq!(Format::detect(&file), Some(Format::Exr));
    assert_eq!(Format::from_extension("exr"), Some(Format::Exr));
    let error = DecodeError::Unsupported("this compression");
    assert_eq!(image_tracer::decode(&file), Err(error));
}

#[test]
fn unfinished_files() {
    let gray = [("Y", HALF, false, 1)];
    let mut file = simple(&gray, 0, [0, 0, 0, 1], &[&ONE, &TWO]);
    file.truncate(file.len() - 1);
    assert_eq!(image_tracer::decode(&file), Err(DecodeError::Truncated));
    let image = image_tracer::Decoder::new(&file).tolerant(true).decode().unwrap();
    assert!(image.damaged);
    assert_eq!(image.samples, Samples::F32(vec![1.0, 0.0]));
}

#[test]
fn damage() {
    let smaller = [("BY", HALF, false, 2), ("RY", HALF, false, 2), ("Y", HALF, false, 1)];
    let gray = [("Y", HALF, true, 1)];
    for file in [
        PIZ.to_vec(),
        DWAA.to_vec(),
        HTJ2K.to_vec(),
        PXR24.to_vec(),
        simple(&smaller, 0, [-1, 0, 1, 1], &[&[1; 8], &[1; 6]]),
        simple(&gray, 7, [0, 0, 4, 0], &[&[0xBC, 0, 0xFC, 0xBC, 0, 0xFC]]),
        simple(&gray, 1, [0, 0, 7, 0], &[&[255, 0, 6, 128, 255, 188, 6, 128]]),
    ] {
        common::damage(&file, |file| {
            let decoder = image_tracer::Decoder::new(file).max_bytes(1 << 16);
            common::check(decoder.decode(), decoder.clone().tolerant(true).decode());
        });
    }
}
