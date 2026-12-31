//! Decodes an image to a PAM file, or to a PFM file if it has floating point
//! samples, which leaves out alpha. Icons and cursors give their largest image.
//!
//! `cargo run --release --example decode -- input.tga output.pam`

use image_tracer::{Channels, Decoder, Samples};
use std::error::Error;
use std::path::Path;
use std::time::Instant;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [input, output] = args.as_slice() else {
        return Err("usage: decode <input> <output>".into());
    };
    let file = std::fs::read(input)?;
    let extension = Path::new(input).extension().unwrap_or_default().to_string_lossy();
    let decoder = Decoder::new(&file).extension(&extension).tolerant(true);
    let start = Instant::now();
    let image = decoder.decode()?;
    let time = start.elapsed();

    let (width, height) = (image.width, image.height);
    let name = match image.channels {
        Channels::Gray => "GRAYSCALE",
        Channels::GrayAlpha => "GRAYSCALE_ALPHA",
        Channels::Rgb => "RGB",
        Channels::Rgba => "RGB_ALPHA",
    };
    let pam = |max: u32| {
        let depth = image.channels.count();
        format!(
            "P7\nWIDTH {width}\nHEIGHT {height}\nDEPTH {depth}\nMAXVAL {max}\nTUPLTYPE {name}\nENDHDR\n"
        )
    };
    let mut out;
    match &image.samples {
        Samples::U8(samples) => {
            out = pam(255).into_bytes();
            out.extend(samples);
        }
        Samples::U16(samples) => {
            out = pam(65535).into_bytes();
            out.extend(samples.iter().flat_map(|sample| sample.to_be_bytes()));
        }
        Samples::F32(samples) => {
            let count = image.channels.count();
            let colors = count - image.channels.has_alpha() as usize;
            let mark = if colors == 1 { "Pf" } else { "PF" };
            out = format!("{mark}\n{width} {height}\n-1.0\n").into_bytes();
            for row in samples.chunks(width as usize * count).rev() {
                let samples = row.chunks(count).flat_map(|pixel| &pixel[..colors]);
                out.extend(samples.flat_map(|sample| sample.to_le_bytes()));
            }
        }
        _ => return Err("these samples cannot be written yet".into()),
    }
    std::fs::write(output, out)?;
    let format = decoder.format();
    let damaged = if image.damaged { ", damaged" } else { "" };
    println!("{format:?} {width}x{height} {name}, {:.4} s{damaged}", time.as_secs_f64());
    Ok(())
}
