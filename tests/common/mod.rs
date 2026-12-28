//! Damages files in many ways. They must give an error or some picture, but never a
//! panic. Overflows panic in tests.

/// Calls `read` with versions of a file that end early, or have other bytes.
pub fn damage(file: &[u8], mut read: impl FnMut(&[u8])) {
    for length in 0..file.len() {
        read(&file[..length]);
    }
    for at in 0..file.len() {
        for value in [0, 1, 2, 0x7F, 0x80, 0xFF] {
            let mut file = file.to_vec();
            file[at] = value;
            read(&file);
        }
    }
    // Numbers that look random (xorshift).
    let mut state = 1u64;
    let mut below = |end: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % end as u64) as usize
    };
    for _ in 0..10_000 {
        let mut file = file.to_vec();
        for _ in 0..=below(8) {
            let at = below(file.len());
            file[at] = below(256) as u8;
        }
        read(&file);
    }
}

/// Compares a strict and a tolerant decoder, and checks the length of the pixels.
pub fn check(
    strict: Result<image_tracer::Image, image_tracer::DecodeError>,
    tolerant: Result<image_tracer::Image, image_tracer::DecodeError>,
) {
    match (strict, tolerant) {
        (Ok(strict), Ok(tolerant)) => {
            assert!(!strict.damaged && !tolerant.damaged);
            assert_eq!((strict.width, strict.height), (tolerant.width, tolerant.height));
            // Not the samples, because NaN is not equal to itself.
            assert_eq!(strict.to_rgba8(), tolerant.to_rgba8());
        }
        (Ok(_), Err(error)) => panic!("only the tolerant decoder fails: {error}"),
        (Err(_), Ok(image)) => {
            assert!(image.damaged);
            let count = image.width as usize * image.height as usize;
            assert_eq!(image.to_rgba8().len(), count * 4);
        }
        (Err(_), Err(_)) => {}
    }
}
