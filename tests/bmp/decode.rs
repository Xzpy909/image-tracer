//! Every kind of BMP, from files made by hand.

use super::common::{masks, Bmp, B, BLACK, G, R, W};
use super::data;
use image_tracer::bmp::{ColorSpace, Compression, Decoder, Info, Masks};
use image_tracer::{decode, Channels};

#[track_caller]
fn check_rgb(bmp: &Bmp, expected: &[[u8; 3]]) -> Info {
    let file = bmp.build();
    let image = decode(&file).unwrap();
    assert_eq!(image.channels, Channels::Rgb);
    assert_eq!(data(&image).as_chunks().0, expected);
    let rgba = Decoder::new(&file).decode_rgba8().unwrap();
    assert_eq!(rgba.channels, Channels::Rgba);
    let opaque: Vec<_> = expected.iter().map(|&[r, g, b]| [r, g, b, 255]).collect();
    assert_eq!(data(&rgba).as_chunks().0, opaque);
    assert!(!image.damaged && !rgba.damaged);
    let info = Decoder::new(&file).read_info().unwrap();
    assert_eq!((info.width, info.height), (image.width, image.height));
    info
}

#[track_caller]
fn check_rgba(bmp: &Bmp, expected: &[[u8; 4]]) {
    let file = bmp.build();
    let image = decode(&file).unwrap();
    assert_eq!(image.channels, Channels::Rgba);
    assert_eq!(data(&image).as_chunks().0, expected);
    assert_eq!(Decoder::new(&file).decode_rgba8().unwrap(), image);
}

#[test]
fn palettes() {
    // Nine pixels do not end at a byte boundary with 1, 2 or 4 bits.
    check_rgb(&Bmp::new(9, 1, 1, 0, &[0b0101_0011, 0x80, 0, 0]), &[R, G, R, G, R, R, G, G, G]);
    check_rgb(
        &Bmp::new(9, 1, 2, 0, &[0b0001_1011, 0b1110_0100, 0x40, 0]),
        &[R, G, B, W, W, B, G, R, G],
    );
    check_rgb(
        &Bmp::new(9, 1, 4, 0, &[0x01, 0x23, 0x32, 0x10, 0x20, 0, 0, 0]),
        &[R, G, B, W, W, B, G, R, B],
    );
    let info = check_rgb(&Bmp::new(3, 1, 8, 0, &[3, 1, 0, 0]), &[W, G, R]);
    assert_eq!(info.palette, [R, G, B, W]);
}

#[test]
fn rows_start_at_the_bottom_unless_the_height_is_negative() {
    let pixels = [0, 1, 9, 9, 2, 3, 9, 9];
    let info = check_rgb(&Bmp::new(2, 2, 8, 0, &pixels), &[B, W, R, G]);
    assert!(!info.top_down);
    let info = check_rgb(&Bmp::new(2, -2, 8, 0, &pixels), &[R, G, B, W]);
    assert!(info.top_down);
    assert_eq!(info.height, 2);
}

#[test]
fn true_color() {
    check_rgb(&Bmp::new(1, 2, 24, 0, &[3, 2, 1, 0, 6, 5, 4, 0]), &[[4, 5, 6], [1, 2, 3]]);
    // The fourth byte is not alpha unless the file says so.
    check_rgb(&Bmp::new(2, 1, 32, 0, &[3, 2, 1, 0, 6, 5, 4, 77]), &[[1, 2, 3], [4, 5, 6]]);
    // 5 bits per channel, and the highest bit has no meaning.
    let pixels = [0x00, 0x7C, 0xE0, 0x03, 0x1F, 0x80, 0x10, 0x42];
    check_rgb(&Bmp::new(4, 1, 16, 0, &pixels), &[R, G, B, [132, 132, 132]]);
}

#[test]
fn masks_after_the_header() {
    let rgb565 = masks(&[0xF800, 0x7E0, 0x1F]);
    let pixels = [0x00, 0xF8, 0xE0, 0x07, 0x1F, 0x00, 0x20, 0x00];
    let info = check_rgb(&Bmp::new(4, 1, 16, 3, &pixels).tables(&rgb565), &[R, G, B, [0, 4, 0]]);
    let expected = Masks { red: 0xF800, green: 0x7E0, blue: 0x1F, alpha: 0 };
    assert_eq!(info.masks, Some(expected));

    // Another order of bytes.
    let rgbx = masks(&[0xFF, 0xFF00, 0xFF_0000]);
    check_rgb(&Bmp::new(1, 1, 32, 3, &[1, 2, 3, 4]).tables(&rgbx), &[[1, 2, 3]]);

    // 10 bits per channel: 1023, 512 and 2.
    let wide = masks(&[0x3FF0_0000, 0xF_FC00, 0x3FF]);
    let pixel = (1023u32 << 20 | 512 << 10 | 2).to_le_bytes();
    check_rgb(&Bmp::new(1, 1, 32, 3, &pixel).tables(&wide), &[[255, 128, 0]]);

    // Only green, with all the bits there are.
    let green = masks(&[0, u32::MAX, 0]);
    let pixels = [[0xFF; 4], [0, 0, 0, 0x80]].concat();
    check_rgb(&Bmp::new(2, 1, 32, 3, &pixels).tables(&green), &[G, [0, 128, 0]]);

    // Compression method 6 adds a mask for alpha.
    let rgba4444 = masks(&[0xF00, 0xF0, 0xF, 0xF000]);
    check_rgba(
        &Bmp::new(2, 1, 16, 6, &[0x12, 0x8F, 0x00, 0x00]).tables(&rgba4444),
        &[[255, 17, 34, 136], [0; 4]],
    );
}

/// A file with the masks of BGRA in a longer header.
fn bgra(header_length: usize, width: i32, height: i32, pixels: &[u8]) -> Bmp {
    let bmp = Bmp::new(width, height, 32, 3, pixels).header_length(header_length);
    let bmp = bmp.set(40, 0xFF_0000).set(44, 0xFF00).set(48, 0xFF);
    if header_length >= 56 {
        bmp.set(52, 0xFF00_0000)
    } else {
        bmp
    }
}

#[test]
fn masks_in_the_header() {
    let pixels = [3, 2, 1, 0, 6, 5, 4, 77];
    check_rgb(&bgra(52, 2, 1, &pixels), &[[1, 2, 3], [4, 5, 6]]);
    for length in [56, 108, 124, 200] {
        check_rgba(&bgra(length, 2, 1, &pixels), &[[1, 2, 3, 0], [4, 5, 6, 77]]);
    }
}

#[test]
fn alpha_that_is_zero_everywhere_is_not_meant() {
    let pixels = [3, 2, 1, 0, 6, 5, 4, 0];
    check_rgba(&bgra(124, 1, 2, &pixels), &[[4, 5, 6, 255], [1, 2, 3, 255]]);
    // Rows that are missing stay transparent.
    let file = bgra(124, 1, 2, &pixels[..4]).build();
    let image = Decoder::new(&file).tolerant(true).decode().unwrap();
    assert!(image.damaged);
    assert_eq!(data(&image), [0, 0, 0, 0, 1, 2, 3, 255]);
}

#[test]
fn os2_headers() {
    let info = check_rgb(&Bmp::core(3, 1, 8, &[3, 1, 0, 0]), &[W, G, R]);
    assert_eq!(info.pixels_per_metre, None);
    check_rgb(&Bmp::core(1, 1, 24, &[3, 2, 1, 0]), &[[1, 2, 3]]);
    // Version 2 may leave out fields.
    check_rgb(&Bmp::new(3, 1, 8, 0, &[3, 1, 0, 0]).header_length(16), &[W, G, R]);
    check_rgb(&Bmp::new(3, 1, 8, 0, &[3, 1, 0, 0]).header_length(64), &[W, G, R]);
}

#[test]
fn os2_bitmap_array() {
    let mut file = b"BA".to_vec();
    file.extend([0; 12]);
    let start = 14 + 14 + 40 + 16;
    file.extend(Bmp::new(3, 1, 8, 0, &[3, 1, 0, 0]).start(start).build());
    assert_eq!(data(&decode(&file).unwrap()), [W, G, R].concat());
}

#[test]
fn rle8() {
    let data = [
        2, 1, 0, 0, // two green
        0, 3, 0, 2, 3, 0, 0, 0, // a list, padded
        3, 0, 0, 1, // three red
    ];
    let bmp = Bmp::new(3, 3, 8, 1, &data);
    let (r, g, b, w, none) =
        ([255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255; 4], [0; 4]);
    check_rgba(&bmp, &[r, r, r, r, b, w, g, g, none]);

    let data = [3, 1, 0, 0, 0, 3, 0, 2, 3, 0, 0, 0, 3, 0, 0, 1];
    let info = check_rgb(&Bmp::new(3, 3, 8, 1, &data), &[R, R, R, R, B, W, G, G, G]);
    assert_eq!(info.compression, Compression::Rle8);

    // A step one to the right and one up.
    let data = [1, 1, 0, 2, 1, 1, 1, 2, 0, 1];
    check_rgba(&Bmp::new(3, 2, 8, 1, &data), &[none, none, b, g, none, none]);
}

#[test]
fn rle4() {
    let data = [5, 0x12, 0, 0, 0, 5, 0x01, 0x23, 0x10, 0, 0, 1];
    let bmp = Bmp::new(5, 2, 4, 2, &data);
    check_rgb(&bmp, &[R, G, B, W, G, G, B, G, B, G]);
}

#[test]
fn rle24() {
    // Two pixels and one, then a list of three with padding.
    let data = [2, 3, 2, 1, 1, 6, 5, 4, 0, 0, 0, 3, 9, 8, 7, 0, 255, 0, 3, 2, 1, 0, 0, 1];
    let bmp = Bmp::new(3, 2, 24, 4, &data).header_length(64);
    check_rgb(&bmp, &[[7, 8, 9], G, [1, 2, 3], [1, 2, 3], [1, 2, 3], [4, 5, 6]]);
}

#[test]
fn common_mistakes_in_run_lengths() {
    // Runs that are too long, and no end.
    check_rgb(&Bmp::new(2, 2, 8, 1, &[9, 1, 0, 0, 2, 2]), &[B, B, G, G]);
    check_rgb(&Bmp::new(2, 1, 8, 1, &[2, 1, 0, 0]), &[G, G]);
}

#[test]
fn unusual_palettes() {
    // Fewer colors than the header leads to expect, as the pixels start earlier.
    let bmp = Bmp::new(4, 1, 8, 0, &[0, 1, 2, 255]).tables(&COLORS_2);
    let info = check_rgb(&bmp, &[R, G, BLACK, BLACK]);
    assert_eq!(info.palette.len(), 2);
    // More colors than there are indices.
    let many = [super::common::COLORS, super::common::COLORS].concat();
    let bmp = Bmp::new(8, 1, 1, 0, &[0x0F, 0, 0, 0]).tables(&many).set(32, 8);
    assert_eq!(check_rgb(&bmp, &[R, R, R, R, G, G, G, G]).palette, [R, G]);
}

const COLORS_2: [u8; 8] = [0, 0, 255, 0, 0, 255, 0, 0];

#[test]
fn start_of_the_pixels() {
    // Not stated: they follow the palette.
    let bmp = Bmp::new(3, 1, 8, 0, &[3, 1, 0, 0]).set(32, 4).start(0);
    check_rgb(&bmp, &[W, G, R]);
    // A gap after the header.
    let bmp = Bmp::new(1, 1, 24, 0, &[9, 9, 9, 9, 3, 2, 1, 0]).start(14 + 40 + 4);
    check_rgb(&bmp, &[[1, 2, 3]]);
}

#[test]
fn padding_missing_at_the_end() {
    check_rgb(&Bmp::new(1, 2, 24, 0, &[3, 2, 1, 0, 6, 5, 4]), &[[4, 5, 6], [1, 2, 3]]);
}

#[test]
fn density_and_color_space() {
    let pixel = [3, 2, 1, 0];
    let info = |bmp: Bmp| Decoder::new(&bmp.build()).read_info().unwrap();
    let plain = info(Bmp::new(1, 1, 24, 0, &pixel));
    assert_eq!((plain.pixels_per_metre, plain.color_space), (None, None));

    let v4 = || Bmp::new(1, 1, 24, 0, &pixel).header_length(108);
    assert_eq!(info(v4()).color_space, None);
    let bmp = v4().set(24, 2835).set(28, 3780).set(56, 0x7352_4742);
    let srgb = info(bmp);
    assert_eq!(srgb.pixels_per_metre, Some((2835, 3780)));
    assert_eq!(srgb.color_space, Some(ColorSpace::Srgb));

    let mut bmp = v4();
    for i in 0..12 {
        bmp = bmp.set(60 + 4 * i, i as u32 + 1);
    }
    let primaries = [[1, 2, 3], [4, 5, 6], [7, 8, 9]];
    let expected = ColorSpace::Calibrated { primaries, gamma: [10, 11, 12] };
    assert_eq!(info(bmp).color_space, Some(expected));

    let profile = |start, length| {
        let pixels = [&pixel[..], b"profile"].concat();
        let bmp = Bmp::new(1, 1, 24, 0, &pixels).header_length(124);
        info(bmp.set(56, u32::from_be_bytes(*b"MBED")).set(112, start).set(116, length)).color_space
    };
    assert_eq!(profile(128, 7), Some(ColorSpace::Icc(b"profile".to_vec())));
    assert_eq!(profile(128, 8), None);
    assert_eq!(profile(u32::MAX, u32::MAX), None);
}
