//! Farbfeld, HDR, PCX, QOI, SGI and Sun Raster, from files made by hand.

mod common;

use image_tracer::{
    farbfeld, hdr, pcx, qoi, sgi, sun, Channels, DecodeError, Decoder, Format, Image, Samples,
};

fn farbfeld_file() -> Vec<u8> {
    let mut file = b"farbfeld\0\0\0\x02\0\0\0\x01".to_vec();
    file.extend([1, 2, 3, 4, 5, 6, 7, 8, 0, 0, 0, 1, 0, 2, 255, 255]);
    file
}

fn qoi_file(size: (u8, u8), channels: u8, data: &[u8]) -> Vec<u8> {
    let mut file = vec![b'q', b'o', b'i', b'f', 0, 0, 0, size.0, 0, 0, 0, size.1, channels, 0];
    file.extend(data);
    file.extend([0, 0, 0, 0, 0, 0, 0, 1]);
    file
}

fn sgi_file(run_lengths: bool, bytes: u8, size: [u8; 3], data: &[u8]) -> Vec<u8> {
    let [width, height, depth] = size;
    let mut file = vec![1, 0xDA, run_lengths as u8, bytes, 0, 3, 0, width, 0, height, 0, depth];
    file.resize(512, 0);
    file.extend(data);
    file
}

fn sun_file(size: (u8, u8), bits: u8, kind: u8, map: &[u8], data: &[u8]) -> Vec<u8> {
    let has_map = !map.is_empty() as u8;
    let mut file = vec![0x59, 0xA6, 0x6A, 0x95];
    for number in [size.0, size.1, bits, 0, kind, has_map, map.len() as u8] {
        file.extend([0, 0, 0, number]);
    }
    file.extend(map);
    file.extend(data);
    file
}

/// A file with bits per sample, planes and the length of a row. The first colors are red,
/// green, blue and white.
fn pcx_file(size: (u8, u8), bits: u8, planes: u8, row_length: u8, data: &[u8]) -> Vec<u8> {
    let mut file = vec![10, 5, 1, bits, 1, 0, 1, 0, size.0, 0, size.1, 0, 72, 0, 72, 0];
    file.extend([255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255]);
    file.resize(128, 0);
    file[65] = planes;
    file[66] = row_length;
    file.extend(data);
    file
}

fn hdr_file(size: &str, data: &[u8]) -> Vec<u8> {
    let header = "#?RADIANCE\n# made by hand\nFORMAT=32-bit_rle_rgbe\nEXPOSURE=2\nEXPOSURE= 0.25\n";
    let mut file = format!("{header}\n{size}\n").into_bytes();
    file.extend(data);
    file
}

#[track_caller]
fn check(file: &[u8], size: (u32, u32), channels: Channels, expected: &[u8]) -> Image {
    let image = Decoder::new(file).decode().unwrap();
    assert_eq!((image.width, image.height), size);
    assert_eq!(image.channels, channels);
    assert_eq!(image.samples, Samples::U8(expected.to_vec()));
    assert!(!image.damaged);
    image
}

#[test]
fn farbfeld() {
    let file = farbfeld_file();
    let image = image_tracer::decode(&file).unwrap();
    assert_eq!((image.width, image.height, image.channels), (2, 1, Channels::Rgba));
    let expected = vec![0x0102, 0x0304, 0x0506, 0x0708, 0, 1, 2, 0xFFFF];
    assert_eq!(image.samples, Samples::U16(expected));
    let decoder = farbfeld::Decoder::new(&file[..24]);
    assert_eq!(decoder.decode(), Err(DecodeError::Truncated));
    assert!(decoder.tolerant(true).decode().unwrap().damaged);
}

#[test]
fn qoi_operations() {
    let data = [
        [0xFE, 10, 20, 30].as_slice(),
        // Changes of 1, -2 and 0.
        &[0b0111_0010],
        // Green changes by 5, red by 5 - 8, and blue by 5 + 7.
        &[0x80 | 37, 0x0F],
        // Two more of the same.
        &[0xC1],
        // The first one again, which has the place (30 + 100 + 210 + 2805) % 64.
        &[9],
        &[0xFF, 1, 2, 3, 4],
    ];
    let file = qoi_file((7, 1), 4, &data.concat());
    let expected = [
        [10, 20, 30, 255],
        [11, 18, 30, 255],
        [8, 23, 42, 255],
        [8, 23, 42, 255],
        [8, 23, 42, 255],
        [10, 20, 30, 255],
        [1, 2, 3, 4],
    ];
    check(&file, (7, 1), Channels::Rgba, expected.as_flattened());

    let file = qoi_file((2, 1), 3, &[0xFE, 1, 2, 3, 0xC0]);
    check(&file, (2, 1), Channels::Rgb, &[1, 2, 3, 1, 2, 3]);
    assert!(!qoi::Decoder::new(&file).read_info().unwrap().has_alpha);
}

#[test]
fn sgi_rows() {
    // The channels are apart, and the last row comes first.
    let file = sgi_file(false, 1, [2, 2, 3], &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
    let expected = [3, 7, 11, 4, 8, 12, 1, 5, 9, 2, 6, 10];
    check(&file, (2, 2), Channels::Rgb, &expected);

    let file = sgi_file(false, 2, [2, 1, 1], &[1, 2, 3, 4]);
    let image = image_tracer::decode(&file).unwrap();
    assert_eq!(image.samples, Samples::U16(vec![0x0102, 0x0304]));
}

#[test]
fn sgi_run_lengths() {
    // Both rows use the same data: two bytes as they are, and a run of three.
    let mut data = [[0, 0, 2, 16], [0, 0, 2, 16], [0, 0, 0, 6], [0, 0, 0, 6]].concat();
    data.extend([0x82, 7, 8, 3, 9, 0]);
    let file = sgi_file(true, 1, [5, 2, 1], &data);
    check(&file, (5, 2), Channels::Gray, &[7, 8, 9, 9, 9, 7, 8, 9, 9, 9]);
    assert!(sgi::Decoder::new(&file).read_info().unwrap().run_lengths);
    let short = &file[..file.len() - 3];
    assert_eq!(image_tracer::decode(short), Err(DecodeError::Truncated));

    let mut data = [[0, 0, 2, 8], [0, 0, 0, 10]].concat();
    data.extend([0, 0x81, 1, 2, 0, 2, 3, 4, 0, 0]);
    let image = image_tracer::decode(&sgi_file(true, 2, [3, 1, 1], &data)).unwrap();
    assert_eq!(image.samples, Samples::U16(vec![0x0102, 0x0304, 0x0304]));
}

#[test]
fn sun_kinds() {
    // Blue comes first, except in files of kind 3. Rows have an even length.
    let data = [1, 2, 3, 0, 4, 5, 6, 0];
    check(&sun_file((1, 2), 24, 1, &[], &data), (1, 2), Channels::Rgb, &[3, 2, 1, 6, 5, 4]);
    check(&sun_file((1, 2), 24, 3, &[], &data), (1, 2), Channels::Rgb, &[1, 2, 3, 4, 5, 6]);
    check(&sun_file((1, 2), 32, 1, &[], &data), (1, 2), Channels::Rgb, &[0, 3, 2, 0, 6, 5]);
    // The padding of the last row can be missing.
    check(&sun_file((1, 2), 24, 1, &[], &data[..7]), (1, 2), Channels::Rgb, &[3, 2, 1, 6, 5, 4]);

    check(&sun_file((3, 1), 1, 1, &[], &[0b0100_0000, 0]), (3, 1), Channels::Gray, &[255, 0, 255]);
    let map = [1, 2, 3, 4, 5, 6];
    let file = sun_file((3, 1), 8, 1, &map, &[1, 0, 2, 0]);
    // The last color does not exist.
    check(&file, (3, 1), Channels::Rgb, &[2, 4, 6, 1, 3, 5, 0, 0, 0]);
    assert_eq!(sun::Decoder::new(&file).read_info().unwrap().palette, [[1, 3, 5], [2, 4, 6]]);
}

#[test]
fn sun_run_lengths() {
    let file = sun_file((6, 1), 8, 2, &[], &[5, 0x80, 2, 7, 0x80, 0, 9]);
    check(&file, (6, 1), Channels::Gray, &[5, 7, 7, 7, 0x80, 9]);
}

#[test]
fn pcx_planes() {
    let (red, green, blue, white) = ([255, 0, 0], [0, 255, 0], [0, 0, 255], [255; 3]);
    // Two planes with one bit, where the first has the lowest bit of the index.
    let file = pcx_file((4, 1), 1, 2, 2, &[0b0101_0000, 0, 0b0011_0000, 0]);
    check(&file, (4, 1), Channels::Rgb, &[red, green, blue, white].concat());
    // The same with one plane.
    let file = pcx_file((4, 1), 2, 1, 2, &[0b0001_1011, 0]);
    check(&file, (4, 1), Channels::Rgb, &[red, green, blue, white].concat());
    // Without colors.
    let file = pcx_file((3, 1), 1, 1, 2, &[0b0100_0000, 0]);
    check(&file, (3, 1), Channels::Gray, &[0, 255, 0]);
    // The planes are colors. 0xC1 starts a run, even of one.
    let file = pcx_file((2, 1), 8, 3, 2, &[0xC2, 1, 2, 3, 0xC1, 0xC1, 5]);
    check(&file, (2, 1), Channels::Rgb, &[1, 2, 0xC1, 1, 3, 5]);
    assert_eq!(image_tracer::decode(&file[..file.len() - 1]), Err(DecodeError::Truncated),);
}

#[test]
fn pcx_palette() {
    let mut file = pcx_file((2, 1), 8, 1, 2, &[1, 2]);
    check(&file, (2, 1), Channels::Gray, &[1, 2]);
    file.push(12);
    file.extend((0..=255).flat_map(|i| [i, 0, 255 - i]));
    check(&file, (2, 1), Channels::Rgb, &[1, 0, 254, 2, 0, 253]);
    assert_eq!(pcx::Decoder::new(&file).read_info().unwrap().palette.len(), 256);
}

#[test]
fn dcx() {
    let pages = [pcx_file((1, 1), 8, 1, 2, &[1, 0]), pcx_file((1, 1), 8, 1, 2, &[2, 0])];
    let mut file = 0x3ADE68B1u32.to_le_bytes().to_vec();
    file.extend([16, 0, 0, 0, 146, 0, 0, 0, 0, 0, 0, 0]);
    file.extend(pages.concat());
    check(&file, (1, 1), Channels::Gray, &[1]);
    assert_eq!(pcx::dcx_pages(&file).unwrap(), pages);
}

#[test]
fn hdr_lines() {
    let samples = |file: &[u8]| match image_tracer::decode(file).unwrap().samples {
        Samples::F32(samples) => samples,
        _ => panic!("not floating point"),
    };
    // The exponent 136 means that the samples are whole numbers.
    let pixels = [1, 2, 3, 136, 4, 6, 8, 135];
    let file = hdr_file("-Y 1 +X 2", &pixels);
    assert_eq!(samples(&file), [1.0, 2.0, 3.0, 2.0, 3.0, 4.0]);
    assert_eq!(hdr::Decoder::new(&file).read_info().unwrap().exposure, 0.5);
    // Other directions.
    assert_eq!(samples(&hdr_file("-Y 1 -X 2", &pixels)), [2.0, 3.0, 4.0, 1.0, 2.0, 3.0]);
    assert_eq!(samples(&hdr_file("+Y 2 +X 1", &pixels)), [2.0, 3.0, 4.0, 1.0, 2.0, 3.0]);
    let file = hdr_file("+X 1 -Y 2", &pixels);
    let info = hdr::Decoder::new(&file).read_info().unwrap();
    assert_eq!((info.width, info.height), (1, 2));
    assert_eq!(samples(&file), [1.0, 2.0, 3.0, 2.0, 3.0, 4.0]);

    // Old run lengths repeat the last pixel.
    let file = hdr_file("-Y 1 +X 4", &[1, 2, 3, 136, 1, 1, 1, 3]);
    assert_eq!(samples(&file), [1.0, 2.0, 3.0].repeat(4));

    // New ones have the parts of the pixels apart.
    let data = [2, 2, 0, 8, 136, 1, 3, 2, 3, 4, 133, 5, 136, 6, 136, 136];
    let decoded = samples(&hdr_file("-Y 1 +X 8", &data));
    let expected = [2, 3, 4, 5, 5, 5, 5, 5].map(|green| [1.0, green as f32, 6.0]);
    assert_eq!(decoded, expected.as_flattened());
    let short = hdr_file("-Y 1 +X 8", &data[..15]);
    assert_eq!(image_tracer::decode(&short), Err(DecodeError::Truncated));
}

#[test]
fn formats() {
    for (file, format, extension) in [
        (farbfeld_file(), Format::Farbfeld, "ff"),
        (hdr_file("-Y 1 +X 1", &[]), Format::Hdr, "hdr"),
        (pcx_file((1, 1), 8, 1, 2, &[]), Format::Pcx, "pcx"),
        (qoi_file((1, 1), 3, &[]), Format::Qoi, "qoi"),
        (sgi_file(false, 1, [1, 1, 1], &[]), Format::Sgi, "bw"),
        (sun_file((1, 1), 8, 1, &[], &[]), Format::Sun, "ras"),
    ] {
        assert_eq!(Format::detect(&file), Some(format));
        assert_eq!(Format::from_extension(extension), Some(format));
    }
}

#[test]
fn damage() {
    let planes = pcx_file((4, 2), 1, 2, 2, &[0b0101_0000, 0, 0xC3, 0b0011_0000, 0xC2, 1]);
    let table = [[0, 0, 2, 16], [0, 0, 2, 16], [0, 0, 0, 6], [0, 0, 0, 6]].concat();
    let run_lengths = [&table[..], &[0x82, 7, 8, 3, 9, 0]].concat();
    for file in [
        farbfeld_file(),
        hdr_file("-Y 1 +X 8", &[2, 2, 0, 8, 136, 1, 136, 2, 136, 3, 136, 136]),
        hdr_file("+X 2 +Y 2", &[1, 2, 3, 136, 1, 1, 1, 3]),
        planes,
        pcx_file((2, 1), 8, 3, 2, &[0xC2, 1, 2, 3, 0xC1, 0xC1, 5]),
        qoi_file((5, 1), 4, &[0xFE, 10, 20, 30, 0x72, 0xA5, 0x0F, 0xC1]),
        sgi_file(true, 1, [5, 2, 1], &run_lengths),
        sun_file((3, 1), 8, 2, &[1, 2, 3, 4, 5, 6], &[1, 0x80, 1, 0, 2]),
        sun_file((3, 2), 1, 1, &[], &[1, 2, 3, 4]),
    ] {
        common::damage(&file, |file| {
            let decoder = Decoder::new(file).max_bytes(1 << 16);
            common::check(decoder.decode(), decoder.clone().tolerant(true).decode());
        });
    }
}
