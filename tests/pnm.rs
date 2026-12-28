//! The formats of Netpbm, from files made by hand.

mod common;

use image_tracer::pnm::{Decoder, Kind, Range};
use image_tracer::{decode, Channels, DecodeError, Samples};

#[track_caller]
fn check(file: &[u8], channels: Channels, expected: Samples) {
    let image = decode(file).unwrap();
    assert_eq!(image.channels, channels);
    assert_eq!(image.samples, expected);
    assert!(!image.damaged);
}

fn u8s(samples: &[u8]) -> Samples {
    Samples::U8(samples.to_vec())
}

#[test]
fn black_and_white() {
    // 1 is black. Digits need no space between them.
    check(b"P1\n# note\n3 2\n010\n1 1 0", Channels::Gray, u8s(&[255, 0, 255, 0, 0, 255]));
    let file = b"P4 9 2\n\x80\x80\x00\x7F";
    let mut expected = [255; 18];
    expected[0] = 0;
    expected[8] = 0;
    check(file, Channels::Gray, u8s(&expected));
}

#[test]
fn gray_and_color() {
    check(b"P2 2 2 255 0 9\n255\t300", Channels::Gray, u8s(&[0, 9, 255, 255]));
    check(b"P3 1 1 3 # note\n1 2 3", Channels::Rgb, u8s(&[85, 170, 255]));
    check(b"P5 3 1 255\n\n\x01\xFF", Channels::Gray, u8s(&[10, 1, 255]));
    // Comments can be anywhere in the header.
    check(b"P6#a\n1#b\n#c\n1 255\n\x01\x02\x03", Channels::Rgb, u8s(&[1, 2, 3]));
}

#[test]
fn more_than_8_bits() {
    check(b"P5 2 1 65535\n\x01\x02\xFF\xFF", Channels::Gray, Samples::U16(vec![258, 65535]));
    check(b"P2 2 1 1023 512 1023", Channels::Gray, Samples::U16(vec![32800, 65535]));
    let image = decode(b"P5 2 1 65535\n\x80\x80\xFF\xFF").unwrap();
    assert_eq!(image.to_rgba8(), [128, 128, 128, 255, 255, 255, 255, 255]);
}

#[test]
fn pam() {
    let file = |depth: usize, kind: &str, data: &[u8]| {
        let kind = if kind.is_empty() { String::new() } else { format!("TUPLTYPE {kind}\n") };
        let header =
            format!("P7\n#note\nWIDTH 1\nHEIGHT 1\nDEPTH {depth}\nMAXVAL 255\n{kind}ENDHDR\n");
        [header.as_bytes(), data].concat()
    };
    check(&file(4, "RGB_ALPHA", &[1, 2, 3, 4]), Channels::Rgba, u8s(&[1, 2, 3, 4]));
    check(&file(2, "GRAYSCALE_ALPHA", &[1, 2]), Channels::GrayAlpha, u8s(&[1, 2]));
    check(&file(3, "", &[1, 2, 3]), Channels::Rgb, u8s(&[1, 2, 3]));
    assert_eq!(decode(&file(2, "", &[7, 9])).unwrap().to_rgba8(), [7, 7, 7, 9]);
    // Unlike in PBM, 1 is white.
    let file = file(1, "BLACKANDWHITE", &[1]);
    let file = String::from_utf8(file).unwrap().replace("MAXVAL 255", "MAXVAL 1");
    check(file.as_bytes(), Channels::Gray, u8s(&[255]));
    let cmyk = file.replace("DEPTH 1", "DEPTH 4").replace("BLACKANDWHITE", "CMYK");
    assert!(matches!(decode(cmyk.as_bytes()), Err(DecodeError::Unsupported(_))));
}

#[test]
fn floating_point() {
    let numbers = [0.5f32, -1.0, 2.0, f32::NAN];
    // Rows start at the bottom.
    let little: Vec<u8> = numbers.iter().flat_map(|n| n.to_le_bytes()).collect();
    let file = [b"Pf\n1 3\n-2.5\n", &little[..12]].concat();
    check(&file, Channels::Gray, Samples::F32(vec![2.0, -1.0, 0.5]));
    let info = Decoder::new(&file).read_info().unwrap();
    assert_eq!(info.kind, Kind::Pfm);
    assert_eq!(info.range, Range::Float { scale: 2.5, little_endian: true });
    assert_eq!(decode(&file).unwrap().to_rgb8(), [255, 255, 255, 0, 0, 0, 128, 128, 128]);

    let big: Vec<u8> = numbers[..3].iter().flat_map(|n| n.to_be_bytes()).collect();
    let file = [b"PF 1 1 1.0\n", &big[..]].concat();
    check(&file, Channels::Rgb, Samples::F32(vec![0.5, -1.0, 2.0]));
    // Numbers that are none become black.
    let file = [b"Pf 1 1 -1\n", &little[12..]].concat();
    assert_eq!(decode(&file).unwrap().to_rgb8(), [0, 0, 0]);
}

#[test]
fn errors() {
    let error = |file: &[u8]| Decoder::new(file).decode().unwrap_err();
    assert_eq!(error(b""), DecodeError::UnknownFormat);
    assert_eq!(error(b"P8 1 1"), DecodeError::UnknownFormat);
    assert_eq!(error(b"P5 1"), DecodeError::Truncated);
    assert_eq!(error(b"P5 x"), DecodeError::Invalid("header"));
    assert_eq!(error(b"P5 0 1 255\n"), DecodeError::Invalid("image dimensions"));
    assert_eq!(error(b"P5 1 1 0\n\0"), DecodeError::Invalid("largest sample"));
    assert_eq!(error(b"P5 1 1 65536\n\0"), DecodeError::Invalid("largest sample"));
    assert_eq!(error(b"P5 2 1 255\n\0"), DecodeError::Truncated);
    assert_eq!(error(b"P2 2 1 255\n1 x 3"), DecodeError::Invalid("number"));
    assert_eq!(error(b"PF 1 1 0\n\0"), DecodeError::Invalid("scale"));
    assert_eq!(error(b"P5 99999999999 99999999999 255\n"), DecodeError::TooLarge);
    let image = Decoder::new(b"P5 2 1 255\n\x05").tolerant(true).decode().unwrap();
    assert!(image.damaged);
    assert_eq!(image.samples, u8s(&[5, 0]));
}

#[test]
fn damaged_files() {
    let files: [&[u8]; 8] = [
        b"P1 4 2\n0101 1100",
        b"P2 2 2 99\n1 22 33 4",
        b"P3 1 2 9 #a\n1 2 3 4 5 6",
        b"P4 9 2\n\x80\x80\x00\x7F",
        b"P5 2 2 65535\n12345678",
        b"P6 2 1 200\n123456",
        b"P7\nWIDTH 2\nHEIGHT 1\nDEPTH 2\nMAXVAL 255\nTUPLTYPE GRAYSCALE_ALPHA\nENDHDR\n1234",
        b"PF 1 2 -1.0\n123456789012345678901234",
    ];
    for file in files {
        common::damage(file, |file| {
            let strict = Decoder::new(file).max_bytes(1 << 16);
            common::check(strict.decode(), strict.clone().tolerant(true).decode());
        });
    }
}
