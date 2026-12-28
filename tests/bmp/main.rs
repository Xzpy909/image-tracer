//! Tests of BMP.

mod common;
mod damage;
mod decode;
mod encode;
mod suite;

use image_tracer::{Image, Samples};

fn data(image: &Image) -> &[u8] {
    match &image.samples {
        Samples::U8(samples) => samples,
        _ => panic!("BMP has 8 bits per sample"),
    }
}
