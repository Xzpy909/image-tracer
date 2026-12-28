//! Damaged files must give an error or some picture, but never a panic. Overflows
//! panic in tests.

use super::data;
use image_tracer::bmp::{self, Decoder};
use image_tracer::{DecodeError, Image};

fn decode(file: &[u8]) -> Result<Image, DecodeError> {
    bmp::Decoder::new(file).decode()
}
use super::common::{masks, Bmp};

/// Numbers that look random (xorshift).
struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % end as u64) as usize
    }
}

fn samples() -> Vec<Vec<u8>> {
    let bytes: Vec<u8> = (0..160u8).map(|i| i.wrapping_mul(37)).collect();
    let rle = [4, 1, 0, 0, 0, 3, 0, 2, 3, 0, 0, 2, 1, 1, 3, 0, 0, 1];
    let rle24 = [2, 1, 2, 3, 0, 0, 0, 2, 1, 1, 0, 3, 1, 2, 3, 4, 5, 6, 7, 8, 9, 0, 0, 1];
    let mut files: Vec<_> =
        [1, 2, 4, 8, 16, 24, 32].map(|bits| Bmp::new(5, 4, bits, 0, &bytes)).into();
    files.extend([
        Bmp::core(5, 4, 4, &bytes),
        Bmp::new(5, -4, 16, 6, &bytes).tables(&masks(&[0xF00, 0xF0, 0xF, 0xF000])),
        Bmp::new(5, 4, 32, 3, &bytes).tables(&masks(&[0x3FF0_0000, 0xF_FC00, 0x3FF])),
        Bmp::new(5, 4, 24, 0, &bytes)
            .header_length(124)
            .set(56, u32::from_be_bytes(*b"MBED"))
            .set(112, 124)
            .set(116, 20),
        Bmp::new(5, 4, 8, 1, &rle),
        Bmp::new(5, 4, 4, 2, &rle),
        Bmp::new(5, 4, 24, 4, &rle24).header_length(64),
    ]);
    files.iter().map(Bmp::build).collect()
}

/// Reads a file in every way.
fn read(file: &[u8]) {
    let decoder = Decoder::new(file).max_bytes(1 << 16);
    let tolerant = decoder.clone().tolerant(true);
    let info = decoder.read_info();
    for (strict, tolerant) in
        [(decoder.decode(), tolerant.decode()), (decoder.decode_rgba8(), tolerant.decode_rgba8())]
    {
        if let Ok(image) = &strict {
            assert!(!image.damaged);
            assert_eq!(tolerant.as_ref(), Ok(image));
        }
        if let Ok(image) = tolerant {
            let info = info.as_ref().unwrap();
            assert_eq!((image.width, image.height), (info.width, info.height));
            let count = image.width as usize * image.height as usize;
            assert_eq!(data(&image).len(), count * image.channels.count());
            assert_eq!(image.damaged, strict.is_err());
        }
    }
}

#[test]
fn files_that_end_early() {
    for file in samples() {
        assert!(decode(&file).is_ok());
        for length in 0..file.len() {
            read(&file[..length]);
        }
    }
}

#[test]
fn files_with_changed_bytes() {
    let mut random = Random(1);
    for file in samples() {
        for at in 0..file.len() {
            for value in [0, 1, 2, 0x7F, 0x80, 0xFF] {
                let mut file = file.clone();
                file[at] = value;
                read(&file);
            }
        }
        for _ in 0..20_000 {
            let mut file = file.clone();
            for _ in 0..=random.below(8) {
                let at = random.below(file.len());
                file[at] = random.below(256) as u8;
            }
            read(&file);
        }
    }
}

#[test]
fn random_run_lengths() {
    let mut random = Random(2);
    for i in 0..30_000 {
        // Small numbers make more commands that fit.
        let data: Vec<u8> = (0..random.below(100))
            .map(|_| random.below(if i % 2 == 0 { 8 } else { 256 }) as u8)
            .collect();
        read(&Bmp::new(20, 10, 8, 1, &data).build());
        read(&Bmp::new(20, 10, 4, 2, &data).build());
        read(&Bmp::new(20, 10, 24, 4, &data).header_length(64).build());
    }
}

#[track_caller]
fn check_error(bmp: Bmp, expected: DecodeError) {
    assert_eq!(decode(&bmp.build()), Err(expected));
}

#[test]
fn errors() {
    use DecodeError::*;
    assert_eq!(decode(b""), Err(UnknownFormat));
    assert_eq!(decode(b"\x89PNG\r\n\x1a\n and more"), Err(UnknownFormat));
    assert_eq!(decode(b"BM"), Err(Truncated));
    let pixel = [1, 2, 3, 4];
    check_error(Bmp::new(0, 1, 24, 0, &pixel), Invalid("image dimensions"));
    check_error(Bmp::new(-1, 1, 24, 0, &pixel), Invalid("image dimensions"));
    check_error(Bmp::new(1, 0, 24, 0, &pixel), Invalid("image dimensions"));
    check_error(Bmp::new(1, 1, 5, 0, &pixel), Invalid("bits per pixel"));
    check_error(Bmp::new(1, 1, 24, 1, &pixel), Invalid("bits per pixel"));
    check_error(Bmp::new(1, 1, 24, 99, &pixel), Invalid("compression method"));
    check_error(Bmp::new(1, 1, 8, 0, &pixel).tables(&[]), Invalid("no palette"));
    check_error(Bmp::new(1, 1, 0, 4, &pixel), Unsupported("embedded JPEG"));
    check_error(Bmp::new(1, 1, 0, 5, &pixel), Unsupported("embedded PNG"));
    let huffman = Bmp::new(1, 1, 1, 3, &pixel).header_length(64);
    check_error(huffman, Unsupported("Huffman compression"));
    for wrong in [[0, 0, 0], [0xF0F, 0xF0, 0], [0xFF, 0xFF, 0], [0x1_0000, 1, 2]] {
        let bmp = Bmp::new(1, 1, 16, 3, &pixel).tables(&masks(&wrong));
        check_error(bmp, Invalid("color masks"));
    }
    check_error(Bmp::new(2, 1, 8, 1, &[0, 3, 1, 1, 1, 0]), Invalid("pixels outside the image"));
    check_error(Bmp::new(2, 1, 8, 1, &[0, 0, 1, 1]), Invalid("pixels outside the image"));
    check_error(Bmp::new(2, 2, 8, 1, &[2, 1]), Truncated);
}

#[test]
fn huge_images_in_small_files() {
    let max = i32::MAX;
    let pixels = [0; 8];
    for tolerant in [false, true] {
        for (bits, compression) in [(1, 0), (8, 1), (32, 0)] {
            for height in [max, i32::MIN] {
                let file = Bmp::new(max, height, bits, compression, &pixels).build();
                let result = Decoder::new(&file).tolerant(tolerant).decode();
                assert_eq!(result, Err(DecodeError::TooLarge));
            }
        }
    }
    // Without a limit, a file that is too short is found out before getting memory.
    let file = Bmp::new(1 << 20, 1 << 20, 32, 0, &pixels).build();
    let result = Decoder::new(&file).max_bytes(usize::MAX).decode();
    assert_eq!(result, Err(DecodeError::Truncated));
}

#[test]
fn half_an_image() {
    let file = Bmp::new(2, 3, 24, 0, &[1, 1, 1, 2, 2, 2, 0, 0, 3, 3, 3, 4]).build();
    assert_eq!(decode(&file), Err(DecodeError::Truncated));
    let image = Decoder::new(&file).tolerant(true).decode().unwrap();
    assert!(image.damaged);
    // Rows come from the bottom, and half a pixel does not count.
    assert_eq!(data(&image), [0, 0, 0, 0, 0, 0, 3, 3, 3, 0, 0, 0, 1, 1, 1, 2, 2, 2]);
}
