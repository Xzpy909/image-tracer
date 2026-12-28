//! Decodes the images of BMP Suite.
//!
//! The images are not part of the repository. `tests/bmp/fetch-suite.sh`
//! downloads them; without them this test does nothing.

use super::data;
use image_tracer::bmp::Decoder;
use std::path::Path;

/// Name, width, height and CRC-32 of the RGBA pixels, or "error". Images that
/// only a tolerant decoder reads end with "damaged".
///
/// The pixels were compared with what Pillow and ImageMagick make of the files,
/// or with undamaged versions of the same image where neither reads them.
const EXPECTED: &str = include_str!("suite.txt");

fn crc(data: &[u8]) -> u32 {
    !data.iter().fold(!0, |crc, &byte| {
        (0..8).fold(crc ^ byte as u32, |c, _| c >> 1 ^ if c & 1 != 0 { 0xEDB8_8320 } else { 0 })
    })
}

#[test]
fn bmpsuite() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/bmp/suite");
    if !dir.exists() {
        eprintln!("skipped: run tests/bmp/fetch-suite.sh first");
        return;
    }
    for line in EXPECTED.lines() {
        let name = line.split(' ').next().unwrap();
        let file = std::fs::read(dir.join(name)).unwrap();
        let strict = Decoder::new(&file).decode_rgba8();
        let result = match Decoder::new(&file).tolerant(true).decode_rgba8() {
            Ok(image) => {
                assert_eq!(image.damaged, strict.is_err(), "{line}");
                let (width, height) = (image.width, image.height);
                let damaged = if image.damaged { " damaged" } else { "" };
                format!("{name} {width} {height} {:08x}{damaged}", crc(data(&image)))
            }
            Err(_) => format!("{name} error"),
        };
        assert_eq!(result, line);
    }
}
