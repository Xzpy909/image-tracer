//! Icons and cursors, from files made by hand.

mod common;

use image_tracer::ico::IcoFile;
use image_tracer::{decode, DecodeError, Format};

/// A bitmap as icons have it. `height` is the one in its header.
fn bitmap(width: i32, height: i32, bits: u16, colors: &[u8], pixels: &[u8]) -> Vec<u8> {
    let mut out = 40u32.to_le_bytes().to_vec();
    out.extend(width.to_le_bytes());
    out.extend(height.to_le_bytes());
    out.extend([1, 0]);
    out.extend(bits.to_le_bytes());
    out.extend([0; 16]);
    out.extend((colors.len() as u32 / 4).to_le_bytes());
    out.extend([0; 4]);
    out.extend(colors);
    out.extend(pixels);
    out
}

/// `kind` is 1 for icons and 2 for cursors. The images come with the size in the list.
fn file(kind: u8, images: &[(u8, u8, Vec<u8>)]) -> Vec<u8> {
    let mut out = vec![0, 0, kind, 0, images.len() as u8, 0];
    let mut start = 6 + 16 * images.len();
    for (width, height, data) in images {
        out.extend([*width, *height, 0, 0, 5, 0, 7, 0]);
        out.extend((data.len() as u32).to_le_bytes());
        out.extend((start as u32).to_le_bytes());
        start += data.len();
    }
    images.iter().for_each(|(_, _, data)| out.extend(data));
    out
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n\0\0\0\x0DIHDR".to_vec();
    out.extend(width.to_be_bytes());
    out.extend(height.to_be_bytes());
    out.extend([8, 6, 0, 0, 0, 1, 2, 3, 4]);
    out
}

const RED_AND_BLUE: [u8; 8] = [0, 0, 255, 0, 255, 0, 0, 0];
const R: [u8; 4] = [255, 0, 0, 255];
const B: [u8; 4] = [0, 0, 255, 255];
const NONE: [u8; 4] = [0; 4];

#[track_caller]
fn check(file: &[u8], width: u32, height: u32, expected: &[[u8; 4]]) {
    let image = decode(file).unwrap();
    assert_eq!((image.width, image.height), (width, height));
    assert_eq!(image.to_rgba8().as_chunks().0, expected);
    assert!(!image.damaged);
}

#[test]
fn mask() {
    // Rows start at the bottom, in the image and in its mask.
    let pixels = [0b0100_0000, 0, 0, 0, 0b1000_0000, 0, 0, 0];
    let mask = [0b1000_0000, 0, 0, 0, 0b0100_0000, 0, 0, 0];
    let image = bitmap(2, 4, 1, &RED_AND_BLUE, &[pixels, mask].concat());
    let ico = file(1, &[(2, 2, image)]);
    check(&ico, 2, 2, &[B, NONE, NONE, B]);
    let icon = IcoFile::new(&ico).unwrap();
    assert!(!icon.is_cursor());
    assert_eq!((icon.largest().bits_per_pixel, icon.largest().hotspot), (1, None));
    // The padding of the last row does not matter, but the mask does.
    check(&ico[..ico.len() - 3], 2, 2, &[B, NONE, NONE, B]);
    assert_eq!(decode(&ico[..ico.len() - 4]), Err(DecodeError::Truncated));
}

#[test]
fn alpha() {
    // The mask does not count if there is alpha.
    let pixels = [0, 0, 255, 99, 255, 0, 0, 0];
    let mask = [0b1000_0000, 0, 0, 0];
    let image = |pixels: &[u8], mask: &[u8]| {
        file(1, &[(2, 1, bitmap(2, 2, 32, &[], &[pixels, mask].concat()))])
    };
    let expected = [[255, 0, 0, 99], [0, 0, 255, 0]];
    check(&image(&pixels, &mask), 2, 1, &expected);
    check(&image(&pixels, &[]), 2, 1, &expected);
    // If alpha is zero everywhere, it was not meant.
    let pixels = [0, 0, 255, 0, 255, 0, 0, 0];
    check(&image(&pixels, &mask), 2, 1, &[NONE, B]);
    check(&image(&pixels, &[]), 2, 1, &[R, B]);
    // The height can leave out the mask.
    let short = file(1, &[(1, 2, bitmap(1, 2, 32, &[], &[0, 0, 255, 255, 255, 0, 0, 255]))]);
    check(&short, 1, 2, &[B, R]);
}

#[test]
fn several_images() {
    let small = bitmap(1, 2, 24, &[], &[0, 0, 255, 0, 0, 0, 0, 0]);
    let same = bitmap(1, 2, 32, &[], &[255, 0, 0, 255, 0, 0, 0, 0]);
    let ico = file(1, &[(1, 1, small.clone()), (1, 1, same.clone()), (1, 1, small.clone())]);
    let icon = IcoFile::new(&ico).unwrap();
    assert_eq!(icon.entries().len(), 3);
    // More bits win if the size is the same.
    check(&ico, 1, 1, &[B]);
    assert_eq!(icon.decode(&icon.entries()[0]).unwrap().to_rgba8(), R);

    // The size in the list says 0 for 256, and can be wrong.
    let ico = file(1, &[(1, 1, small), (0, 0, png(256, 256)), (9, 9, same)]);
    let icon = IcoFile::new(&ico).unwrap();
    let sizes: Vec<_> = icon.entries().iter().map(|e| (e.width, e.bits_per_pixel)).collect();
    assert_eq!(sizes, [(1, 24), (256, 32), (1, 32)]);
    // PNG files are for another decoder.
    assert_eq!(icon.largest().png(), Some(&png(256, 256)[..]));
    assert!(matches!(decode(&ico), Err(DecodeError::Unsupported(_))));
    assert_eq!(icon.entries()[2].png(), None);
    // Images that cannot be read are not the largest.
    let ico = file(1, &[(0, 0, vec![1; 9]), (1, 1, bitmap(1, 2, 24, &[], &[0; 8]))]);
    check(&ico, 1, 1, &[[0, 0, 0, 255]]);
}

#[test]
fn cursor() {
    let image = bitmap(1, 2, 24, &[], &[0, 0, 255, 0, 0, 0, 0, 0]);
    let cur = file(2, &[(1, 1, image)]);
    assert_eq!(Format::detect(&cur), Some(Format::Ico));
    let cursor = IcoFile::new(&cur).unwrap();
    assert!(cursor.is_cursor());
    assert_eq!(cursor.entries()[0].hotspot, Some((5, 7)));
    check(&cur, 1, 1, &[R]);
}

#[test]
fn errors() {
    let error = |file: &[u8]| IcoFile::new(file).unwrap_err();
    assert_eq!(error(b""), DecodeError::UnknownFormat);
    assert_eq!(error(&[0, 0, 3, 0, 1, 0]), DecodeError::UnknownFormat);
    assert_eq!(error(&[0, 0, 1, 0, 0, 0]), DecodeError::Invalid("no images"));
    assert_eq!(error(&[0, 0, 1, 0, 1, 0]), DecodeError::Truncated);
    let huge = file(1, &[(0, 0, bitmap(i32::MAX, i32::MAX, 32, &[], &[0; 8]))]);
    assert_eq!(decode(&huge), Err(DecodeError::TooLarge));
}

#[test]
fn damaged_files() {
    let bytes: Vec<u8> = (0..60u8).map(|i| i.wrapping_mul(37)).collect();
    let images = [
        (3, 3, bitmap(3, 6, 1, &RED_AND_BLUE, &bytes)),
        (3, 3, bitmap(3, 6, 24, &[], &bytes)),
        (3, 3, bitmap(3, 6, 32, &[], &bytes)),
        (0, 0, png(256, 256)),
    ];
    common::damage(&file(1, &images), |file| {
        let Ok(strict) = IcoFile::new(file) else { return };
        let strict = strict.max_bytes(1 << 16);
        let tolerant = strict.clone().tolerant(true);
        strict.largest();
        for entry in strict.entries() {
            common::check(strict.decode(entry), tolerant.decode(entry));
        }
    });
}
