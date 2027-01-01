# image-tracer

Image decoders in Rust, with no dependencies and no `unsafe` code.

This is the place for formats that do not have their own tracer. PNG, JPEG, GIF, WebP, JPEG XL and HEIC are in
png-tracer, jpeg-tracer, gif-tracer, webp-tracer, jxl-tracer and heic-tracer, and AVIF is in av1-tracer. BMP was in
bmp-tracer before, and is here now.

```rust
// Any format. The extension helps with files that cannot be recognized.
let image = image_tracer::Decoder::new(&file).extension("tga").decode()?;
let (width, height, rgba) = (image.width, image.height, image.to_rgba8());
```

## What it reads

| Format | What is supported |
| --- | --- |
| BMP | All versions of the Windows and OS/2 headers, 1 to 32 bits per pixel, any color masks, run lengths, alpha, ICC profiles |
| ICO, CUR | All images in a file, with 1 to 32 bits per pixel, their masks and alpha, and the hotspots of cursors. PNG files inside are handed out for png-tracer |
| TGA | Palettes, colors and gray with 8 to 32 bits, run lengths, alpha, any order of the pixels |
| DDS | BC1 to BC7 (DXT, ATI), and pixels without compression as whole or floating point numbers. All sizes, layers, sides of cubes and slices of volumes |
| Farbfeld | Everything |
| HDR (Radiance) | RGBE with old and new run lengths, in any direction, as floating point |
| JPEG 2000 | JP2 files and codestreams (J2K), also High-Throughput (JPH), with and without loss, up to 32 bits per sample, tiles, palettes, sYCC, CMYK, alpha, smaller components, ICC profiles |
| OpenEXR | Lines and tiles, all parts and layers, half, float and whole numbers, luminance and chroma, alpha. Not compressed, or with RLE, ZIP, ZIPS, PIZ, PXR24, B44, B44A, DWAA, DWAB, HTJ2K or LJ2K |
| PCX, DCX | 1 to 8 bits per plane, up to 4 planes, palettes, gray, RGB, alpha, all images of a DCX file |
| PNM | PBM, PGM and PPM as text or binary, PAM with up to four channels, PFM. Up to 16 bits, or floating point |
| PSD, PSB | The merged image, and single layers with their masks: 1 to 16 bits or floating point, gray, RGB, palettes, CMYK, duotone, alpha, ICC profiles. Not compressed, or with run lengths or Deflate |
| QOI | Everything |
| SGI | Gray and RGB with 8 or 16 bits, alpha, run lengths |
| Sun Raster | 1 to 32 bits per pixel, palettes, run lengths |
| TIFF | TIFF and BigTIFF with all pages, strips and tiles, 1 to 32 bits or floating point, gray, RGB, palettes, CMYK, YCbCr, alpha, any orientation, ICC profiles. Not compressed, or with LZW, Deflate, PackBits, fax (CCITT) or JPEG 2000. JPEG inside is handed out for jpeg-tracer |

BMP also has an encoder. The other formats have none.

All decoders give the same `Image`: gray or RGB, with or without alpha, with samples of 8 bits, 16 bits or floating point.
`to_rgba8` and `to_rgb8` turn any of them into 8 bits.

Damaged files give an error, and never a panic. `tolerant(true)` gets what can be got from them instead, for viewers.
`max_bytes` limits the size of an image, as small files can claim to be huge. The default is 1 GiB.

## With more control

Each format has a module of its own, which tells more about a file:

```rust
use image_tracer::{bmp, ico::IcoFile, psd::PsdFile, tga, tiff::TiffFile};

// Size, bits per pixel, palette and more, without the pixels.
let info = tga::Decoder::new(&file).read_info()?;

// An image of an icon. `largest` finds the largest one, and `entries` has all.
let icon = IcoFile::new(&file)?;
let entry = icon.largest();
if let Some(png) = entry.png() {
    // Give it to png-tracer.
} else {
    let image = icon.decode(entry)?;
}

// All pages of a scan.
let tiff = TiffFile::new(&file)?;
for page in 0..tiff.page_count() {
    let image = tiff.decode(page)?;
}

// The layers of a Photoshop file, from the bottom to the top.
let psd = PsdFile::new(&file)?;
for (i, layer) in psd.layers().iter().enumerate().filter(|(_, layer)| layer.width > 0) {
    // This belongs at `layer.x`, `layer.y`.
    let image = psd.decode_layer(i)?;
}

// The smallest BMP file, at 72 dpi.
let encoder = bmp::Encoder::new(width, height, bmp::ColorType::Rgb8);
let file = encoder.storage(bmp::Storage::RunLengths).pixels_per_metre(Some((2835, 2835))).encode(&rgb)?;
```

`cargo doc --open` shows the rest. `cargo run --release --example decode -- input.tga output.pam` converts a file.

## What it does not do

- It does not convert colors. An ICC profile is in `Image::icc_profile` for the app to apply.
- It works on whole files in memory, not on streams.
- BMP: more than 8 bits per channel are rounded. Huffman compression (OS/2), CMYK, and JPEG and PNG files inside a BMP
  are very rare, and give the error `Unsupported`.
- ICO and CUR: `decode` gives the error `Unsupported` if the largest image is a PNG file. Pixels of cursors that invert
  what is below them become transparent.
- DDS: YUV, depth and a few other rare kinds of pixels give the error `Unsupported`. With two channels, which are mostly
  directions of light, the image is red and green, and blue is not computed.
- HDR: files with XYZ colors give the error `Unsupported`. The samples are linear light, and `to_rgba8` does not convert
  them.
- OpenEXR: deep pixels, Zstandard, and LJ2K as OpenEXR 3.5.0 and 3.5.1 wrote it give the error `Unsupported`. The image is the data window,
  which can be smaller or larger than the display window in `Info`. Of tiles with several sizes, only the largest one is
  read. Smaller chroma is enlarged without smoothing. The samples are linear light, and `to_rgba8` does not convert them.
- PSD and PSB: layers are read one by one, but not put together, and effects, text and shapes are only read as the pixels
  that Photoshop stored for them. `Decoder` gives the merged image, and `Info::has_merged_image` tells whether Photoshop
  stored it. Lab and multichannel images give the error `Unsupported`. CMYK becomes RGB with a simple formula.
- SGI: palettes and colors packed into 8 bits, which were obsolete when the format was described.
- Sun Raster: the unused byte of pixels with 32 bits is not read as alpha.
- JPEG 2000: Lab colors, samples with a curve (NLT), and files that mix both kinds of code-blocks give the error
  `Unsupported`. Smaller components are enlarged without smoothing. CMYK becomes RGB with a simple formula. Of JPX files,
  only the first image is read.
- TGA: Huffman compression, which hardly any file has.
- TIFF: `decode` gives the error `Unsupported` for JPEG, but `TiffFile::parts` and `TiffFile::jpeg_tables` have what
  jpeg-tracer needs. Other compressions (Zstandard, LZMA, WebP), Lab and LogLuv colors, and samples of
  different sizes in one pixel are not supported. CMYK becomes RGB with a simple formula, without its ICC profile, so
  the colors differ from print. Camera RAW files are often TIFF inside, but need a RAW decoder.
- PNM: only the first image of a file is read. PAM files with other channels, such as CMYK, give an error.

PCX files have only a few bits that say what they are, so another file could be taken for one.
TGA files of the first version have nothing in them that says what they are. They need the extension, or
`tga::Decoder`.

## How it was checked

- BMP: the pixels of the 60 images of [BMP Suite](https://entropymine.com/jason/bmpsuite/) were compared with Pillow and
  ImageMagick. `tests/bmp/fetch-suite.sh` downloads them for `cargo test`.
- ICO and CUR: 56 bitmaps in icons and cursors, most of them from real programs and the others from the tests of Pillow
  and a browser, have the same pixels as in ImageMagick and Pillow. So do 19 that these two programs made. Icons that
  leave out the mask and give only the height of the image are read in full, as in browsers, while both programs cut
  them in half.
- DDS: 24 real files from the tests of Pillow have the same pixels as in Pillow, except for rounding. So do 4,096 random
  blocks of each kind from BC1 to BC7 as in bcdec. BC6H and BC7 are exactly the same there.
- JPEG 2000: about 30 real files, most from the tests of Pillow and glymur, were compared with OpenJPEG 2.5.4. Files
  without loss have the same samples, and files with loss differ by rounding. So do about 1,200 random ones that OpenJPEG
  wrote, with all options that it has for tiles, precincts, code-blocks and the order of the packets.
- High-Throughput JPEG 2000: 600 random files that OpenJPH 0.33.0 wrote have the same samples as in OpenJPH, or as in
  OpenJPEG for files with loss, except for rounding. OpenJPH writes only the first of three passes. The others were
  compared with both programs in about 1,000 files that were made for it. No files from other encoders were at hand.
- OpenEXR: 38 real files, most from the tests of OpenEXR, have the same samples as in OpenEXR 3.5.5. So do about 1,100
  random ones that it wrote, with all compressions that are supported. DWAA and DWAB differ by rounding in a few samples.
  400 random files with HTJ2K have the same samples. With LJ2K, 1% of the samples with half precision are one
  step away, and samples with 32 bits differ by about 0.003%.
- PCX, QOI, SGI, Sun Raster and HDR: 16 real files have the same pixels as in Pillow, FFmpeg, ImageMagick or
  imagecodecs. So do about 120 random ones that Pillow and ImageMagick wrote. Farbfeld was only checked with files made for
  it, as none of these programs could write it.
- PSD and PSB: 10 real files from the tests of Pillow have the same pixels as in Pillow and ImageMagick. So do 32 that
  ImageMagick wrote, except for rounding. For gray with alpha, where ImageMagick differs, psd-tools agrees.
  Of the layers, 75 in 19 real files have the same pixels, masks and places as in psd-tools 1.29.0. So do about 700 in
  300 random files that psd-tools and ImageMagick wrote.
- TGA: 25 real files, with the 10 official ones among them, have the same colors as in FFmpeg 6.1, except for rounding
  with 15 and 16 bits. So do about 220 random ones. The exceptions are files with 15 bits that are stored from right to
  left, which FFmpeg does not turn around. Whether there is alpha differs, as FFmpeg does not read what version 2 of the
  format says about it.
- PNM: 6 real files are the same as in Pillow and FFmpeg. About 170 random ones have the expected samples, and those that
  Netpbm converted too are the same there.
- TIFF: about 170 real files, most from the tests of libtiff and Pillow, were compared with ImageMagick, which uses
  libtiff, and with Pillow, FFmpeg and tifffile. All that are not damaged have the same pixels as in at least one of
  them, except for rounding. The exceptions are a file with signed samples of 32 bits, where the programs disagree, and a
  tiny one where ImageMagick mixes up gray and alpha. 700 random files that tifffile wrote have the expected samples,
  with all compressions except fax and JPEG 2000. About 490,000 damaged versions of these files gave no panic.
- JPEG 2000 in TIFF: 520 random files that tifffile and OpenJPEG wrote have the expected samples, and those with loss
  differ by at most 3 of 65535, or by rounding with fewer bits. No files from microscopes were at hand.

`cargo test` also tries many damaged versions of small files in every format.

## License

[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), whichever you prefer.

If you pass on image-tracer or a program that contains it, please give credit: keep the copyright line and the text of
the license that you chose. With the Apache License, [NOTICE](NOTICE) belongs to it too.
