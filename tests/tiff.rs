//! TIFF, from files made by hand.

mod common;

use image_tracer::tiff::{Alpha, Color, Compression, PageKind, SampleFormat, TiffFile};
use image_tracer::{decode, Channels, DecodeError, Format, Image, Samples};

const SHORT: u16 = 3;
const LONG: u16 = 4;

/// Builds files with one or more pages, in either order of bytes.
struct Tiff {
    out: Vec<u8>,
    big_endian: bool,
    is_big: bool,
    /// Where the place of the next page has to be written.
    link: usize,
}

impl Tiff {
    fn new(big_endian: bool, is_big: bool) -> Tiff {
        let mut tiff = Tiff { out: Vec::new(), big_endian, is_big, link: 4 };
        tiff.out.extend(if big_endian { b"MM" } else { b"II" });
        tiff.add(42 + u64::from(is_big), 2);
        if is_big {
            tiff.add(8, 2);
            tiff.add(0, 2);
            tiff.link = 8;
        }
        tiff.add(0, tiff.place());
        tiff
    }

    /// The length of a place in the file.
    fn place(&self) -> usize {
        if self.is_big {
            8
        } else {
            4
        }
    }

    fn bytes(&self, number: u64, size: usize) -> Vec<u8> {
        if self.big_endian {
            number.to_be_bytes()[8 - size..].to_vec()
        } else {
            number.to_le_bytes()[..size].to_vec()
        }
    }

    fn add(&mut self, number: u64, size: usize) {
        let bytes = self.bytes(number, size);
        self.out.extend(bytes);
    }

    /// Adds a page with these tags, and strips or tiles.
    fn page(mut self, tags: &[(u16, &[u32])], parts: &[&[u8]]) -> Tiff {
        let mut offsets = Vec::new();
        for part in parts {
            offsets.push(self.out.len() as u32);
            self.out.extend(*part);
        }
        let lengths: Vec<u32> = parts.iter().map(|part| part.len() as u32).collect();
        let is_tiled = tags.iter().any(|tag| tag.0 == 322);
        let mut tags = tags.to_vec();
        tags.push((if is_tiled { 324 } else { 273 }, &offsets));
        tags.push((if is_tiled { 325 } else { 279 }, &lengths));

        let mut entries = Vec::new();
        for (tag, values) in tags {
            // Tags with fractions, and with bytes.
            let (kind, size, count) = match tag {
                282 | 283 | 529 | 532 => (5, 4, values.len() / 2),
                347 | 34675 => (7, 1, values.len()),
                273 | 279 | 324 | 325 => (LONG, 4, values.len()),
                _ => (SHORT, 2, values.len()),
            };
            let mut data = Vec::new();
            for &value in values {
                data.extend(self.bytes(value as u64, size));
            }
            if data.len() > self.place() {
                let at = self.out.len() as u64;
                self.out.extend(data);
                data = self.bytes(at, self.place());
            }
            data.resize(self.place(), 0);
            entries.extend(self.bytes(tag as u64, 2));
            entries.extend(self.bytes(kind as u64, 2));
            entries.extend(self.bytes(count as u64, self.place()));
            entries.extend(data);
        }
        let (at, place) = (self.out.len() as u64, self.place());
        let link = self.bytes(at, place);
        self.out[self.link..][..place].copy_from_slice(&link);
        let entry = 4 + 2 * place;
        self.add((entries.len() / entry) as u64, if self.is_big { 8 } else { 2 });
        self.out.extend(entries);
        self.link = self.out.len();
        self.add(0, place);
        self
    }
}

/// A little endian file with one page of one strip.
fn simple(tags: &[(u16, &[u32])], data: &[u8]) -> Vec<u8> {
    Tiff::new(false, false).page(tags, &[data]).out
}

#[track_caller]
fn check(file: &[u8], channels: Channels, expected: Samples) -> Image {
    let image = decode(file).unwrap();
    assert_eq!(image.channels, channels);
    assert_eq!(image.samples, expected);
    assert!(!image.damaged);
    image
}

#[track_caller]
fn check8(file: &[u8], channels: Channels, expected: &[u8]) -> Image {
    check(file, channels, Samples::U8(expected.to_vec()))
}

#[test]
fn colors() {
    // Gray, where zero is black or white, and without a statement about it.
    let size: [(u16, &[u32]); 3] = [(256, &[2]), (257, &[1]), (258, &[8])];
    let tags = |more: &[(u16, &'static [u32])]| [&size[..], more].concat();
    check8(&simple(&tags(&[(262, &[1])]), &[1, 250]), Channels::Gray, &[1, 250]);
    check8(&simple(&tags(&[(262, &[0])]), &[1, 250]), Channels::Gray, &[254, 5]);
    check8(&simple(&tags(&[]), &[1, 250]), Channels::Gray, &[1, 250]);
    let file = simple(&tags(&[(262, &[2]), (277, &[3])]), &[1, 2, 3, 4, 5, 6]);
    check8(&file, Channels::Rgb, &[1, 2, 3, 4, 5, 6]);
    // The formula for ink: (1 - c) * (1 - k).
    let cmyk = [0, 255, 51, 0, 0, 0, 0, 102];
    let file = simple(&tags(&[(262, &[5]), (277, &[4]), (34675, &[1, 2])]), &cmyk);
    let image = check8(&file, Channels::Rgb, &[255, 0, 204, 153, 153, 153]);
    // The profile is for the ink.
    assert_eq!(image.icc_profile, None);
    assert_eq!(TiffFile::new(&file).unwrap().info(0).unwrap().icc_profile, Some(vec![1, 2]));
    let file = simple(&tags(&[(262, &[1]), (34675, &[1, 2, 3, 4, 5])]), &[1, 2]);
    assert_eq!(decode(&file).unwrap().icc_profile, Some(vec![1, 2, 3, 4, 5]));

    let unsupported = |tags: &[(u16, &[u32])]| {
        let file = simple(tags, &[0; 100]);
        assert!(matches!(decode(&file), Err(DecodeError::Unsupported(_))));
        assert!(TiffFile::new(&file).unwrap().info(0).is_ok());
    };
    unsupported(&tags(&[(262, &[8]), (277, &[3])]));
    unsupported(&tags(&[(262, &[5]), (277, &[4]), (332, &[2])]));
    unsupported(&tags(&[(262, &[1]), (259, &[50000])]));
}

#[test]
fn palette() {
    let palette = |shift: u32| [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12].map(|v: u32| v << shift);
    for shift in [0, 8] {
        let palette = palette(shift);
        let tags: [(u16, &[u32]); 5] =
            [(256, &[3]), (257, &[1]), (258, &[2]), (262, &[3]), (320, &palette)];
        check8(&simple(&tags, &[0b11_00_01_00]), Channels::Rgb, &[4, 8, 12, 1, 5, 9, 2, 6, 10]);
    }
    let tags: [(u16, &[u32]); 4] = [(256, &[3]), (257, &[1]), (258, &[2]), (262, &[3])];
    assert_eq!(decode(&simple(&tags, &[0])), Err(DecodeError::Invalid("no palette")));
}

#[test]
fn alpha() {
    let rgba = [100, 50, 0, 128, 9, 9, 9, 0];
    let file = |extra: &[u32], samples: u32, data: &[u8]| {
        let samples = [samples];
        let mut tags: Vec<(u16, &[u32])> =
            vec![(256, &[2]), (257, &[1]), (258, &[8]), (262, &[2]), (277, &samples)];
        if !extra.is_empty() {
            tags.push((338, extra));
        }
        simple(&tags, data)
    };
    check8(&file(&[2], 4, &rgba), Channels::Rgba, &rgba);
    check8(&file(&[], 4, &rgba), Channels::Rgba, &rgba);
    check8(&file(&[1], 4, &rgba), Channels::Rgba, &[199, 100, 0, 128, 0, 0, 0, 0]);
    check8(&file(&[0], 4, &rgba), Channels::Rgb, &[100, 50, 0, 9, 9, 9]);
    // Alpha can come after a sample without a meaning.
    let five = [1, 2, 3, 77, 4, 5, 6, 7, 78, 8];
    check8(&file(&[0, 2], 5, &five), Channels::Rgba, &[1, 2, 3, 4, 5, 6, 7, 8]);
    let tiff = file(&[1], 4, &rgba);
    assert_eq!(TiffFile::new(&tiff).unwrap().info(0).unwrap().alpha, Alpha::Premultiplied);
}

#[test]
fn sizes_of_samples() {
    let file = |big_endian, bits: u32, format: u32, data: &[u8]| {
        let (bits, format) = ([bits], [format]);
        let tags: [(u16, &[u32]); 5] =
            [(256, &[2]), (257, &[1]), (258, &bits), (262, &[1]), (339, &format)];
        Tiff::new(big_endian, false).page(&tags, &[data]).out
    };
    let gray = |file: &[u8], samples| {
        check(file, Channels::Gray, samples);
    };
    gray(&file(false, 1, 1, &[0b01_000000]), Samples::U8(vec![0, 255]));
    gray(&file(false, 4, 1, &[0x3F]), Samples::U8(vec![51, 255]));
    gray(&file(false, 6, 1, &[0xFC, 0x10]), Samples::U8(vec![255, 4]));
    gray(&file(false, 12, 1, &[0xFF, 0xF0, 0x01]), Samples::U16(vec![65535, 16]));
    gray(&file(false, 16, 1, &[1, 2, 3, 4]), Samples::U16(vec![0x201, 0x403]));
    gray(&file(true, 16, 1, &[1, 2, 3, 4]), Samples::U16(vec![0x102, 0x304]));
    let data = [0, 0, 0, 0, 255, 255, 255, 255];
    gray(&file(false, 32, 1, &data), Samples::U16(vec![0, 65535]));
    // With a sign, zero is in the middle.
    gray(&file(false, 16, 2, &[0, 0x80, 0, 0]), Samples::U16(vec![0, 32768]));
    gray(&file(false, 8, 2, &[0, 200]), Samples::U8(vec![0, 200]));

    let floats = Samples::F32(vec![0.5, -2.0]);
    gray(&file(true, 16, 3, &[0x38, 0, 0xC0, 0]), floats.clone());
    gray(&file(true, 24, 3, &[0x3E, 0, 0, 0xC0, 0, 0]), floats.clone());
    gray(&file(false, 32, 3, &[0, 0, 0, 0x3F, 0, 0, 0, 0xC0]), floats.clone());
    let data = [0x3F, 0xE0, 0, 0, 0, 0, 0, 0, 0xC0, 0, 0, 0, 0, 0, 0, 0];
    gray(&file(true, 64, 3, &data), floats);
    // The smallest number of 16 bits, and the largest.
    let ends = Samples::F32(vec![2f32.powi(-24), 65504.0]);
    gray(&file(true, 16, 3, &[0, 1, 0x7B, 0xFF]), ends);

    for (bits, format) in [(64, 1), (8, 3), (8, 6)] {
        let file = file(false, bits, format, &[0; 32]);
        assert_eq!(decode(&file), Err(DecodeError::Unsupported("this kind of samples")));
    }
}

#[test]
fn strips_and_tiles() {
    for (big_endian, is_big) in [(false, false), (true, false), (false, true), (true, true)] {
        let new = || Tiff::new(big_endian, is_big);
        // Each sample on its own, in strips of two rows.
        let tags: [(u16, &[u32]); 7] = [
            (256, &[1]),
            (257, &[3]),
            (258, &[8, 8, 8]),
            (262, &[2]),
            (277, &[3]),
            (278, &[2]),
            (284, &[2]),
        ];
        let parts: [&[u8]; 6] = [&[1, 2], &[3], &[4, 5], &[6], &[7, 8], &[9]];
        let file = new().page(&tags, &parts).out;
        assert_eq!(Format::detect(&file), Some(Format::Tiff));
        check8(&file, Channels::Rgb, &[1, 4, 7, 2, 5, 8, 3, 6, 9]);

        // Tiles go beyond the image.
        let tags: [(u16, &[u32]); 6] =
            [(256, &[3]), (257, &[3]), (258, &[8]), (262, &[1]), (322, &[2]), (323, &[2])];
        let parts: [&[u8]; 4] = [&[1, 2, 4, 5], &[3, 0, 6, 0], &[7, 8, 0, 0], &[9, 0, 0, 0]];
        let file = new().page(&tags, &parts).out;
        check8(&file, Channels::Gray, &[1, 2, 3, 4, 5, 6, 7, 8, 9]);
        let tiff = TiffFile::new(&file).unwrap();
        let parts = tiff.parts(0).unwrap();
        assert_eq!((parts[3].x, parts[3].y, parts[3].width, parts[3].height), (2, 2, 2, 2));
        assert_eq!((parts[3].data[0], parts[3].sample), (9, None));
    }
}

#[test]
fn orientation() {
    let expected: [&[u8]; 8] = [
        &[1, 2, 3, 4, 5, 6],
        &[3, 2, 1, 6, 5, 4],
        &[6, 5, 4, 3, 2, 1],
        &[4, 5, 6, 1, 2, 3],
        &[1, 4, 2, 5, 3, 6],
        &[4, 1, 5, 2, 6, 3],
        &[6, 3, 5, 2, 4, 1],
        &[3, 6, 2, 5, 1, 4],
    ];
    for (i, expected) in expected.into_iter().enumerate() {
        let orientation = [i as u32 + 1];
        let tags: [(u16, &[u32]); 8] = [
            (256, &[3]),
            (257, &[2]),
            (258, &[8]),
            (262, &[1]),
            (274, &orientation),
            (282, &[300, 1]),
            (283, &[100, 1]),
            (296, &[2]),
        ];
        let file = simple(&tags, &[1, 2, 3, 4, 5, 6]);
        let image = check8(&file, Channels::Gray, expected);
        let info = TiffFile::new(&file).unwrap().info(0).unwrap();
        assert_eq!((image.width, image.height), (info.width, info.height));
        let (size, dpi) = if i < 4 { ((3, 2), (300., 100.)) } else { ((2, 3), (100., 300.)) };
        assert_eq!(((info.width, info.height), info.dpi), (size, Some(dpi)));
    }
}

#[test]
fn compression() {
    let gray = |compression: u32, predictor: u32, data: &[u8]| {
        let (compression, predictor) = ([compression], [predictor]);
        let tags: [(u16, &[u32]); 6] = [
            (256, &[4]),
            (257, &[2]),
            (258, &[8]),
            (259, &compression),
            (262, &[1]),
            (317, &predictor),
        ];
        simple(&tags, data)
    };
    // Runs may go on into the next row, and 128 does nothing.
    let file = gray(32773, 1, &[1, 1, 2, 128, 251, 9]);
    check8(&file, Channels::Gray, &[1, 2, 9, 9, 9, 9, 9, 9]);
    // The predictor has no meaning for this.
    let file = gray(32773, 2, &[249, 9]);
    check8(&file, Channels::Gray, &[9; 8]);
    // Codes of 9 bits: clear, 7, 258, 259, 7, 7, end.
    let codes = [256, 7, 258, 259, 7, 7, 257];
    let mut data = vec![0; 8];
    let mut old = vec![0; 8];
    for (i, code) in codes.into_iter().enumerate() {
        for bit in 0..9 {
            let at = i * 9 + bit;
            data[at / 8] |= (code >> (8 - bit) & 1) << (7 - at % 8);
            old[at / 8] |= (code >> bit & 1) << (at % 8);
        }
    }
    for data in [data, old] {
        let data: Vec<u8> = data.into_iter().map(|byte: u32| byte as u8).collect();
        check8(&gray(5, 1, &data), Channels::Gray, &[7; 8]);
        // Differences to the left.
        check8(&gray(5, 2, &data), Channels::Gray, &[7, 14, 21, 28, 7, 14, 21, 28]);
    }
    // Stored without compression, and with a wrong checksum, which nobody checks.
    let deflate = [0x78, 1, 1, 8, 0, 0xF7, 0xFF, 1, 2, 3, 4, 5, 6, 7, 8, 0, 0, 0, 0];
    check8(&gray(8, 1, &deflate), Channels::Gray, &[1, 2, 3, 4, 5, 6, 7, 8]);
    check8(&gray(32946, 2, &deflate), Channels::Gray, &[1, 3, 6, 10, 5, 11, 18, 26]);
    // Data that is too short.
    for file in [gray(32773, 1, &[1, 1, 2]), gray(8, 1, &deflate[..12])] {
        assert!(decode(&file).is_err());
    }
}

#[test]
fn floating_point_prediction() {
    // 1.0 and 2.0 are 3F800000 and 40000000. The first bytes of both come first.
    let bytes = [0x3F, 0x40, 0x80, 0, 0, 0, 0, 0];
    let mut data = vec![0x78, 1, 1, 8, 0, 0xF7, 0xFF, bytes[0]];
    data.extend(bytes.windows(2).map(|pair: &[u8]| pair[1].wrapping_sub(pair[0])));
    let tags: [(u16, &[u32]); 7] = [
        (256, &[2]),
        (257, &[1]),
        (258, &[32]),
        (259, &[8]),
        (262, &[1]),
        (317, &[3]),
        (339, &[3]),
    ];
    for big_endian in [false, true] {
        let file = Tiff::new(big_endian, false).page(&tags, &[&data]).out;
        check(&file, Channels::Gray, Samples::F32(vec![1.0, 2.0]));
    }
}

/// Bits as text, to bytes.
fn bits(text: &str) -> Vec<u8> {
    let bits: Vec<u8> = text.bytes().filter(|b| *b != b' ').map(|b| b - b'0').collect();
    let byte =
        |bits: &[u8]| bits.iter().enumerate().fold(0, |byte, (i, bit)| byte | bit << (7 - i));
    bits.chunks(8).map(byte).collect()
}

fn fax(compression: u32, options: u32, order: u32, data: &[u8]) -> Vec<u8> {
    let (compression, options, order) = ([compression], [options], [order]);
    let tags: [(u16, &[u32]); 6] = [
        (256, &[8]),
        (257, &[2]),
        (259, &compression),
        (262, &[0]),
        (266, &order),
        (292, &options),
    ];
    simple(&tags, data)
}

#[test]
fn fax_compression() {
    // Both rows have 3 white, 2 black and 3 white pixels.
    let row = "1000 11 1000";
    let expected = [255, 255, 255, 0, 0, 255, 255, 255].repeat(2);
    let end = "000000000001";
    let files = [
        (2, 0, format!("{row} 000000 {row}")),
        (32771, 0, format!("{row} 000000 {row}")),
        (3, 0, format!("{end} {row} {end} {row}")),
        // The second row refers to the first one, and has the same edges.
        (3, 1, format!("{end} 1 {row} {end} 0 1 1 1")),
        // The first row refers to a white one.
        (4, 0, format!("001 1000 11 1 1 1 1 {end} {end}")),
    ];
    for (compression, options, text) in files {
        let mut data = bits(&text);
        check8(&fax(compression, options, 1, &data), Channels::Gray, &expected);
        data.iter_mut().for_each(|byte| *byte = byte.reverse_bits());
        check8(&fax(compression, options, 2, &data), Channels::Gray, &expected);
    }
    let file = fax(4, 0, 1, &bits("001 1000 11 1 0000000"));
    assert_eq!(decode(&file), Err(DecodeError::Invalid("compressed data")));
    let image = TiffFile::new(&file).unwrap().tolerant(true).decode(0).unwrap();
    assert!(image.damaged);
}

#[test]
fn subsampled_colors() {
    let strips = |width: u32, height: u32, rows: u32, subsampling: &[u32], parts: &[&[u8]]| {
        let (width, height, rows) = ([width], [height], [rows]);
        let tags: [(u16, &[u32]); 7] = [
            (256, &width),
            (257, &height),
            (258, &[8, 8, 8]),
            (262, &[6]),
            (277, &[3]),
            (278, &rows),
            (530, subsampling),
        ];
        Tiff::new(false, false).page(&tags, parts).out
    };
    let file = |width, height, subsampling: &[u32], data: &[u8]| {
        strips(width, height, height, subsampling, &[data])
    };
    // Two by two pixels have one color, and the image ends within them.
    let data = [10, 20, 40, 50, 128, 128, 30, 0, 60, 0, 128, 128];
    let expected = [10, 20, 30, 40, 50, 60].map(|v| [v; 3]);
    check8(&file(3, 2, &[2, 2], &data), Channels::Rgb, expected.as_flattened());
    let data = [10, 20, 128, 128, 30, 40, 128, 128];
    let expected = [10, 20, 30, 40].map(|v| [v; 3]);
    check8(&file(2, 2, &[2, 1], &data), Channels::Rgb, expected.as_flattened());
    // Red is (76, 85, 255).
    check8(&file(1, 1, &[1, 1], &[76, 85, 255]), Channels::Rgb, &[254, 0, 0]);
    assert!(decode(&file(1, 1, &[3, 1], &[0; 9])).is_err());
    // Missing pixels are black, not green.
    let file = strips(1, 2, 1, &[1, 1], &[&[76, 85, 255], &[1]]);
    let image = TiffFile::new(&file).unwrap().tolerant(true).decode(0).unwrap();
    assert_eq!((image.samples, image.damaged), (Samples::U8(vec![254, 0, 0, 0, 0, 0]), true));
}

#[test]
fn pages() {
    let tags = |kind: &'static [u32]| -> [(u16, &[u32]); 5] {
        [(254, kind), (256, &[1]), (257, &[1]), (258, &[8]), (262, &[1])]
    };
    let file = Tiff::new(false, false)
        .page(&tags(&[1]), &[&[1]])
        .page(&tags(&[0]), &[&[2]])
        .page(&tags(&[4]), &[&[3]]);
    let link = file.link;
    let mut file = file.out;
    let tiff = TiffFile::new(&file).unwrap();
    assert_eq!((tiff.page_count(), tiff.main_page()), (3, 1));
    let kinds = [PageKind::Reduced, PageKind::Full, PageKind::Mask];
    for (page, kind) in kinds.into_iter().enumerate() {
        assert_eq!(tiff.info(page).unwrap().kind, kind);
        assert_eq!(tiff.decode(page).unwrap().samples, Samples::U8(vec![page as u8 + 1]));
    }
    assert!(tiff.decode(3).is_err());
    check8(&file, Channels::Gray, &[2]);
    // A page that comes after itself does not go on forever.
    file.copy_within(4..8, link);
    assert_eq!(TiffFile::new(&file).unwrap().page_count(), 3);
}

#[test]
fn jpeg2000() {
    let three = include_bytes!("jpeg2000/three.j2k");
    let gray = include_bytes!("jpeg2000/gray.j2k");
    let tiles = include_bytes!("jpeg2000/tiles.j2k");
    let samples = |file: &[u8]| match image_tracer::jpeg2000::Decoder::new(file).decode() {
        Ok(Image { samples: Samples::U8(samples), .. }) => samples,
        other => panic!("{other:?}"),
    };
    let file = |size: [u32; 2], bits: u32, count: u32, more: &[(u16, &[u32])], parts: &[&[u8]]| {
        let (width, height, bits, count) = ([size[0]], [size[1]], [bits], [count]);
        let mut tags: Vec<(u16, &[u32])> =
            vec![(256, &width), (257, &height), (258, &bits), (277, &count)];
        tags.extend(more);
        Tiff::new(false, false).page(&tags, parts).out
    };
    let rgb = samples(three);
    let image = check8(
        &file([9, 14], 8, 3, &[(259, &[34712]), (262, &[2]), (278, &[7])], &[three, three]),
        Channels::Rgb,
        &[&rgb[..], &rgb].concat(),
    );
    assert!(!image.damaged);
    // This compression means YCbCr, whatever the file says about colors.
    let aperio = file([9, 7], 8, 3, &[(259, &[33003]), (262, &[2])], &[three]);
    let stored = file([9, 7], 8, 3, &[(262, &[6]), (530, &[1, 1])], &[&rgb]);
    let info = TiffFile::new(&aperio).unwrap().info(0).unwrap();
    assert_eq!((info.color, info.compression), (Color::YCbCr, Compression::Jpeg2000));
    assert_eq!(decode(&aperio).unwrap().samples, decode(&stored).unwrap().samples);
    // If the data itself has mixed colors, they are RGB after it.
    let mixed = file([9, 4], 8, 3, &[(259, &[34712]), (262, &[6])], &[tiles]);
    assert!(decode(&mixed).is_err(), "the data is larger than the image");
    let mixed = file([12, 9], 8, 3, &[(259, &[34712]), (262, &[6])], &[tiles]);
    check8(&mixed, Channels::Rgb, &samples(tiles));
    // Tiles that go beyond the image, and samples that are stored apart.
    let tags: [(u16, &[u32]); 5] =
        [(259, &[34712]), (262, &[2]), (284, &[2]), (322, &[13]), (323, &[11])];
    let expected: Vec<u8> = samples(gray).chunks(13).flat_map(|row| &row[..10]).copied().collect();
    let expected: Vec<u8> = expected.iter().flat_map(|&sample| [sample; 3]).collect();
    check8(&file([10, 11], 8, 3, &tags, &[gray.as_slice(); 3]), Channels::Rgb, &expected);
    // Samples of 4 bits are packed.
    let expected: Vec<u8> = samples(gray).iter().map(|sample| (sample & 15) * 17).collect();
    let small = file([13, 11], 4, 1, &[(259, &[34712]), (262, &[1])], &[gray]);
    check8(&small, Channels::Gray, &expected);

    let narrow = file([14, 11], 8, 1, &[(259, &[34712]), (262, &[1])], &[gray]);
    assert_eq!(decode(&narrow), Err(DecodeError::Invalid("compressed data")));
    let few = file([13, 11], 8, 2, &[(259, &[34712]), (262, &[1])], &[gray]);
    assert_eq!(decode(&few), Err(DecodeError::Invalid("number of components")));
}

#[test]
fn jpeg_is_handed_out() {
    let tags: [(u16, &[u32]); 7] = [
        (256, &[8]),
        (257, &[16]),
        (258, &[8]),
        (259, &[7]),
        (262, &[1]),
        (278, &[8]),
        (347, &[0xFF, 0xD8, 0xFF, 0xD9]),
    ];
    let file = Tiff::new(false, false).page(&tags, &[&[1, 2, 3], &[4, 5]]).out;
    let tiff = TiffFile::new(&file).unwrap();
    let info = tiff.info(0).unwrap();
    assert_eq!((info.compression, info.color), (Compression::Jpeg, Color::Gray));
    assert_eq!((info.bits_per_sample, info.sample_format), (8, SampleFormat::Unsigned));
    assert_eq!(tiff.decode(0), Err(DecodeError::Unsupported("JPEG in TIFF")));
    assert_eq!(tiff.jpeg_tables(0), Some(&[0xFF, 0xD8, 0xFF, 0xD9][..]));
    let parts = tiff.parts(0).unwrap();
    assert_eq!((parts.len(), parts[0].data, parts[1].data), (2, &[1, 2, 3][..], &[4, 5][..]));
    assert_eq!((parts[1].y, parts[1].height), (8, 8));
}

#[test]
fn huge_and_missing() {
    let tags: [(u16, &[u32]); 4] = [(256, &[60000]), (257, &[60000]), (258, &[8]), (262, &[1])];
    assert_eq!(decode(&simple(&tags, &[0])), Err(DecodeError::TooLarge));
    // A tile can be huge too, even if the image is not.
    let tags: [(u16, &[u32]); 6] =
        [(256, &[1]), (257, &[60000]), (258, &[8]), (262, &[1]), (322, &[60000]), (323, &[60000])];
    assert_eq!(decode(&simple(&tags, &[0])), Err(DecodeError::TooLarge));
    assert_eq!(decode(b"II*\0\0\0\0\0"), Err(DecodeError::Invalid("no images")));
    assert_eq!(decode(b"II*\0\xFF\0\0\0"), Err(DecodeError::Truncated));
    assert_eq!(decode(b"II*\0"), Err(DecodeError::Truncated));

    // The only strip is there, although its length is wrong.
    let tags: [(u16, &[u32]); 5] =
        [(256, &[2]), (257, &[1]), (258, &[8]), (262, &[1]), (279, &[1])];
    check8(&simple(&tags, &[1, 2]), Channels::Gray, &[1, 2]);

    // Of three strips, the last one is missing.
    let tags: [(u16, &[u32]); 5] =
        [(256, &[1]), (257, &[3]), (258, &[8]), (262, &[0]), (278, &[1])];
    let file = Tiff::new(false, false).page(&tags, &[&[1], &[2]]).out;
    assert_eq!(decode(&file), Err(DecodeError::Truncated));
    let image = TiffFile::new(&file).unwrap().tolerant(true).decode(0).unwrap();
    assert_eq!((image.samples, image.damaged), (Samples::U8(vec![254, 253, 0]), true));
}

#[test]
fn damaged_files() {
    let palette: Vec<u32> = (0..48).map(|i| i * 1000).collect();
    let deflate = [0x78, 1, 1, 8, 0, 0xF7, 0xFF, 1, 2, 3, 4, 5, 6, 7, 8, 0, 0, 0, 0];
    let common = |more: &[(u16, &'static [u32])]| -> Vec<(u16, &'static [u32])> {
        [&[(256, &[4][..]), (257, &[2]), (258, &[8]), (274, &[6])], more].concat()
    };
    let mut with_palette: Vec<(u16, &[u32])> =
        vec![(256, &[4]), (257, &[2]), (258, &[4]), (262, &[3])];
    with_palette.push((320, &palette));
    let subsampled = common(&[(262, &[6]), (277, &[3]), (530, &[2, 2])]);
    let files = [
        simple(&common(&[(259, &[8]), (262, &[1]), (317, &[2])]), &deflate),
        simple(&common(&[(259, &[5]), (262, &[0])]), &[0x80, 1, 0xE0, 0x40, 0x20, 0x20]),
        simple(&common(&[(262, &[5]), (277, &[5]), (338, &[1])]), &[77; 40]),
        simple(&subsampled, &[99; 12]),
        simple(
            &[(256, &[5]), (257, &[4]), (258, &[8]), (259, &[34712]), (262, &[5]), (277, &[4])],
            include_bytes!("jpeg2000/four.j2k"),
        ),
        simple(&with_palette, &[0x12, 0x34, 0x56, 0x78]),
        fax(3, 1, 1, &bits("000000000001 1 1000 11 1000 000000000001 0 1 1 1")),
        fax(4, 0, 1, &bits("001 1000 11 1 1 1 1")),
        Tiff::new(true, true)
            .page(
                &common(&[(262, &[2]), (277, &[3]), (284, &[2]), (278, &[1])]),
                &[[5; 4].as_slice(); 6],
            )
            .page(&common(&[(262, &[1]), (322, &[3]), (323, &[2])]), &[[5; 6].as_slice(); 2])
            .out,
    ];
    for file in files {
        common::damage(&file, |file| {
            let read = |tolerant, page| {
                let tiff = TiffFile::new(file)?.max_bytes(1 << 16).tolerant(tolerant);
                let _ = tiff.parts(page);
                tiff.decode(page)
            };
            for page in 0..2 {
                common::check(read(false, page), read(true, page));
            }
        });
    }
}
