//! PSD and PSB, from files made by hand.

mod common;

use image_tracer::psd::{Color, Decoder, LayerKind, PsdFile};
use image_tracer::{Channels, DecodeError, Format, Image, Samples};

struct Psd<'a> {
    is_large: bool,
    channels: u8,
    size: (u8, u8),
    bits: u8,
    color: u8,
    palette: &'a [u8],
    /// Numbers and contents.
    resources: &'a [(u16, &'a [u8])],
    layers: &'a [u8],
    /// With the number of the compression.
    pixels: &'a [u8],
}

const PSD: Psd = Psd {
    is_large: false,
    channels: 3,
    size: (2, 1),
    bits: 8,
    color: 3,
    palette: &[],
    resources: &[],
    layers: &[],
    pixels: &[],
};

/// A section with one layer. The negative number means that the merged image has alpha.
const TRANSPARENT: &[u8] = &[0, 0, 0, 2, 0xFF, 0xFF];

impl Psd<'_> {
    fn build(&self) -> Vec<u8> {
        let mut out = b"8BPS\0".to_vec();
        out.extend([1 + self.is_large as u8, 0, 0, 0, 0, 0, 0, 0, self.channels]);
        out.extend([0, 0, 0, self.size.1, 0, 0, 0, self.size.0, 0, self.bits, 0, self.color]);
        out.extend((self.palette.len() as u32).to_be_bytes());
        out.extend(self.palette);
        let mut resources = Vec::new();
        for (id, contents) in self.resources {
            resources.extend(b"8BIM");
            resources.extend(id.to_be_bytes());
            // A name with its length.
            resources.extend([2, b'a', b'b', 0]);
            resources.extend((contents.len() as u32).to_be_bytes());
            resources.extend(*contents);
            resources.resize(resources.len().next_multiple_of(2), 0);
        }
        out.extend((resources.len() as u32).to_be_bytes());
        out.extend(resources);
        if self.is_large {
            out.extend([0; 4]);
        }
        out.extend((self.layers.len() as u32).to_be_bytes());
        out.extend(self.layers);
        out.extend(self.pixels);
        out
    }
}

#[track_caller]
fn check(psd: Psd, channels: Channels, expected: &[u8]) -> Image {
    let image = Decoder::new(&psd.build()).decode().unwrap();
    assert_eq!((image.width, image.height), (psd.size.0 as u32, psd.size.1 as u32));
    assert_eq!((image.channels, image.damaged), (channels, false));
    assert_eq!(image.samples, Samples::U8(expected.to_vec()));
    image
}

#[test]
fn colors() {
    let rgb = [0, 0, 1, 2, 3, 4, 5, 6];
    check(Psd { pixels: &rgb, ..PSD }, Channels::Rgb, &[1, 3, 5, 2, 4, 6]);
    let gray = Psd { channels: 1, color: 1, pixels: &[0, 0, 7, 8], ..PSD };
    check(gray, Channels::Gray, &[7, 8]);
    let bitmap = Psd { channels: 1, color: 0, bits: 1, pixels: &[0, 0, 0b0100_0000], ..PSD };
    check(bitmap, Channels::Gray, &[255, 0]);
    // The most is no ink.
    let inks = [0, 0, 255, 0, 255, 255, 0, 255, 255, 51];
    let cmyk = Psd { channels: 4, color: 4, pixels: &inks, ..PSD };
    check(cmyk, Channels::Rgb, &[255, 255, 0, 0, 51, 51]);
    let lab = Psd { color: 9, pixels: &rgb, ..PSD };
    assert_eq!(Decoder::new(&lab.build()).decode(), Err(DecodeError::Unsupported("Lab colors")),);
}

#[test]
fn palette() {
    let palette: Vec<u8> = (0..768u32).map(|i| (i % 256 + i / 256) as u8).collect();
    let psd = Psd { channels: 1, color: 2, palette: &palette, pixels: &[0, 0, 5, 9], ..PSD };
    check(psd, Channels::Rgb, &[5, 6, 7, 9, 10, 11]);
    let resources = [(1047, &[0, 9][..])];
    let psd = Psd {
        channels: 1,
        color: 2,
        palette: &palette,
        resources: &resources,
        pixels: &[0, 0, 5, 9],
        ..PSD
    };
    check(psd, Channels::Rgba, &[5, 6, 7, 255, 9, 10, 11, 0]);
}

#[test]
fn alpha() {
    // The second pixel is half transparent, and was put on white.
    let pixels = [0, 0, 1, 127, 2, 255, 3, 177, 255, 128];
    let psd = Psd { channels: 4, layers: TRANSPARENT, pixels: &pixels, ..PSD };
    check(psd, Channels::Rgba, &[1, 2, 3, 255, 0, 255, 100, 128]);
    // Without layers, the fourth channel is a selection.
    let psd = Psd { channels: 4, pixels: &pixels, ..PSD };
    check(psd, Channels::Rgb, &[1, 2, 3, 127, 255, 177]);
    // Files with 16 bits have the layers in another place.
    let layers = b"\0\0\0\0\0\0\0\08BIMabcd\0\0\0\x02\x01\x028BIMLr16\0\0\0\x02\xFF\xFF";
    let psd = Psd { channels: 4, bits: 16, layers, pixels: &[0; 18], ..PSD };
    assert!(Decoder::new(&psd.build()).read_info().unwrap().has_alpha);
}

#[test]
fn deep_samples() {
    let pixels = [0, 0, 1, 2, 3, 4];
    let psd = Psd { channels: 1, color: 1, bits: 16, pixels: &pixels, ..PSD };
    let image = image_tracer::decode(&psd.build()).unwrap();
    assert_eq!(image.samples, Samples::U16(vec![0x0102, 0x0304]));
    let pixels = [&[0, 0], &1.5f32.to_be_bytes()[..], &(-2.0f32).to_be_bytes()].concat();
    let psd = Psd { channels: 1, color: 1, bits: 32, pixels: &pixels, ..PSD };
    let image = image_tracer::decode(&psd.build()).unwrap();
    assert_eq!(image.samples, Samples::F32(vec![1.5, -2.0]));
}

#[test]
fn compression() {
    // Two rows: a run of three, and three as they are.
    let gray = Psd { channels: 1, color: 1, size: (3, 2), ..PSD };
    let pixels = [0, 1, 0, 2, 0, 4, 254, 9, 2, 1, 2, 3];
    check(Psd { pixels: &pixels, ..gray }, Channels::Gray, &[9, 9, 9, 1, 2, 3]);
    let pixels = [0, 1, 0, 0, 0, 2, 0, 0, 0, 4, 254, 9, 2, 1, 2, 3];
    let large = Psd { is_large: true, pixels: &pixels, ..gray };
    check(large, Channels::Gray, &[9, 9, 9, 1, 2, 3]);

    // Deflate without compression, first as it is and then with differences.
    let zip = |kind: u8, data: &[u8]| {
        let length = data.len() as u8;
        [&[0, kind, 0x78, 1, 1, length, 0, !length, 255], data].concat()
    };
    let pixels = zip(2, &[1, 2, 3, 4, 5, 6]);
    check(Psd { pixels: &pixels, ..gray }, Channels::Gray, &[1, 2, 3, 4, 5, 6]);
    let pixels = zip(3, &[1, 1, 1, 4, 255, 1]);
    check(Psd { pixels: &pixels, ..gray }, Channels::Gray, &[1, 2, 3, 4, 3, 4]);
    let pixels = zip(3, &[1, 255, 0, 2]);
    let psd = Psd { bits: 16, size: (2, 1), pixels: &pixels, ..gray };
    let image = image_tracer::decode(&psd.build()).unwrap();
    assert_eq!(image.samples, Samples::U16(vec![0x01FF, 0x0201]));
    // 1.0 and 2.0 are 3F800000 and 40000000. Their first bytes come first.
    let pixels = zip(3, &[0x3F, 1, 0x40, 0x80, 0, 0, 0, 0]);
    let psd = Psd { bits: 32, size: (2, 1), pixels: &pixels, ..gray };
    let image = image_tracer::decode(&psd.build()).unwrap();
    assert_eq!(image.samples, Samples::F32(vec![1.0, 2.0]));
}

#[test]
fn info() {
    let resolution = [0, 72, 128, 0, 0, 1, 0, 1, 1, 44, 0, 0, 0, 1, 0, 1];
    let resources = [(1005, &resolution[..]), (1039, &[1, 2, 3]), (1057, &[0, 0, 0, 1, 0, 0])];
    let file = Psd { resources: &resources, pixels: &[0; 8], ..PSD }.build();
    let info = Decoder::new(&file).read_info().unwrap();
    assert_eq!((info.width, info.height, info.color), (2, 1, Color::Rgb));
    assert_eq!(info.dpi, Some((72.5, 300.0)));
    assert_eq!(info.icc_profile, Some(vec![1, 2, 3]));
    assert!(!info.has_merged_image);
    assert_eq!(Format::detect(&file), Some(Format::Psd));
    assert_eq!(Format::from_extension("psb"), Some(Format::Psd));
}

#[test]
fn damage() {
    let palette = [7; 768];
    let resources = [(1047, &[0, 9][..]), (1039, &[1, 2, 3])];
    let rows = [0, 1, 0, 2, 0, 4, 254, 9, 2, 1, 2, 3];
    let deflate = [0, 3, 0x78, 1, 1, 6, 0, 249, 255, 1, 2, 3, 4, 5, 6];
    let gray = Psd { channels: 1, color: 1, size: (3, 2), ..PSD };
    for psd in [
        Psd { channels: 4, layers: TRANSPARENT, pixels: &[0; 10], ..PSD },
        Psd { channels: 1, color: 2, palette: &palette, resources: &resources, ..PSD },
        Psd { pixels: &rows, ..gray },
        Psd { is_large: true, pixels: &rows, ..gray },
        Psd { pixels: &deflate, ..gray },
        Psd { bits: 32, pixels: &deflate, ..gray },
    ] {
        common::damage(&psd.build(), |file| {
            let decoder = Decoder::new(file).max_bytes(1 << 16);
            common::check(decoder.decode(), decoder.clone().tolerant(true).decode());
        });
    }
}

/// A layer with an area (top, left, bottom, right), and channels with their numbers.
struct Layer<'a> {
    area: [i32; 4],
    channels: &'a [(i16, &'a [u8])],
    /// Opacity, clipping and flags.
    settings: [u8; 3],
    mask: &'a [u8],
    name: &'a str,
    blocks: &'a [u8],
}

const LAYER: Layer = Layer {
    area: [-1, 4, 0, 6],
    channels: &[],
    settings: [255, 0, 0],
    mask: &[],
    name: "Whiplash",
    blocks: &[],
};

/// Puts the number and the data of layers together.
fn layers(layers: &[Layer], is_large: bool) -> Vec<u8> {
    let mut out = (layers.len() as u16).to_be_bytes().to_vec();
    let mut pixels: Vec<u8> = Vec::new();
    for layer in layers {
        out.extend(layer.area.iter().flat_map(|edge| edge.to_be_bytes()));
        out.extend((layer.channels.len() as u16).to_be_bytes());
        for (id, data) in layer.channels {
            out.extend(id.to_be_bytes());
            out.extend([0; 4].iter().take(4 * is_large as usize));
            out.extend((data.len() as u32).to_be_bytes());
            pixels.extend(*data);
        }
        out.extend(b"8BIMnorm");
        out.extend(layer.settings);
        out.push(0);
        let mut name = vec![layer.name.len() as u8];
        name.extend(layer.name.bytes());
        name.resize(name.len().next_multiple_of(4), 0);
        out.extend(((8 + layer.mask.len() + name.len() + layer.blocks.len()) as u32).to_be_bytes());
        out.extend((layer.mask.len() as u32).to_be_bytes());
        out.extend(layer.mask);
        out.extend([0; 4]);
        out.extend(name);
        out.extend(layer.blocks);
    }
    out.extend(pixels);
    out
}

/// Puts layers into the section of a file.
fn section(contents: &[u8], is_large: bool) -> Vec<u8> {
    let mut out = vec![0; 4 * is_large as usize];
    out.extend((contents.len() as u32).to_be_bytes());
    out.extend(contents);
    out
}

#[test]
fn single_layers() {
    for is_large in [false, true] {
        // A mask of one pixel at 5, -1, which is turned off.
        let mask = [&[255; 4][..], &[0, 0, 0, 5, 0, 0, 0, 0, 0, 0, 0, 6, 255, 2, 0, 0]].concat();
        let runs: &[u8] =
            if is_large { &[0, 1, 0, 0, 0, 2, 255, 9] } else { &[0, 1, 0, 2, 255, 9] };
        let contents = layers(
            &[
                Layer { area: [0; 4], blocks: b"8BIMlsct\0\0\0\x04\0\0\0\x03", ..LAYER },
                Layer {
                    // Alpha comes first, as Photoshop writes it.
                    channels: &[
                        (-1, &[0, 0, 7, 8]),
                        (0, &[0, 0, 1, 2]),
                        (1, runs),
                        (2, &[0, 0, 5, 6]),
                        (-2, &[0, 0, 77]),
                    ],
                    settings: [128, 1, 2],
                    mask: &mask,
                    blocks: b"8BIMluni\0\0\0\x08\0\0\0\x02\0M\x01\x4D",
                    ..LAYER
                },
                Layer {
                    area: [0; 4],
                    name: "Calypso",
                    blocks: b"8BIMlsct\0\0\0\x0C\0\0\0\x018BIMpass",
                    ..LAYER
                },
                Layer { channels: &[(0, &[0, 0, 1, 2]), (2, &[0, 0, 1, 2])], ..LAYER },
            ],
            is_large,
        );
        let layers = section(&contents, is_large);
        let file = Psd { is_large, layers: &layers, pixels: &[0; 8], ..PSD }.build();
        let psd = PsdFile::new(&file).unwrap();
        let [end, layer, group, broken] = psd.layers() else { panic!("{:?}", psd.layers()) };

        assert_eq!((end.kind, group.kind), (LayerKind::GroupEnd, LayerKind::Group));
        assert_eq!((&*group.name, &group.blend_mode), ("Calypso", b"pass"));
        assert_eq!((&*layer.name, &*broken.name), ("M\u{14D}", "Whiplash"));
        assert_eq!((layer.kind, &layer.blend_mode), (LayerKind::Layer, b"norm"));
        assert_eq!((layer.x, layer.y, layer.width, layer.height), (4, -1, 2, 1));
        assert_eq!((layer.opacity, layer.is_visible, layer.is_clipped), (128, false, true));
        assert_eq!((broken.opacity, broken.is_visible, broken.is_clipped), (255, true, false));
        let mask = layer.mask.unwrap();
        assert_eq!((mask.x, mask.y, mask.width, mask.height), (5, -1, 1, 1));
        assert_eq!((mask.outside, mask.is_enabled), (255, false));

        let image = psd.decode_layer(1).unwrap();
        assert_eq!((image.width, image.height, image.channels), (2, 1, Channels::Rgba));
        assert_eq!(image.samples, Samples::U8(vec![1, 9, 5, 7, 2, 9, 6, 8]));
        let mask = psd.decode_mask(1).unwrap().unwrap();
        assert_eq!((mask.channels, mask.samples), (Channels::Gray, Samples::U8(vec![77])));
        assert_eq!(psd.decode_mask(0), Ok(None));
        assert_eq!(psd.decode_layer(0), Err(DecodeError::Unsupported("layers without pixels")));
        assert_eq!(psd.decode_layer(3), Err(DecodeError::Invalid("missing channel")));
        assert_eq!(psd.decode_layer(4), Err(DecodeError::Invalid("no such layer")));
        assert!(psd.max_bytes(7).decode_layer(1).is_err());
    }
}

#[test]
fn deep_layers() {
    // Files with 16 bits have the layers after an empty section.
    let contents = layers(&[Layer { channels: &[(0, &[0, 0, 1, 2, 3, 4])], ..LAYER }], false);
    let mut data = vec![0; 8];
    data.extend(b"8BIMLr16");
    data.extend(section(&contents, false));
    let gray = Psd { channels: 1, color: 1, bits: 16, pixels: &[0; 6], ..PSD };
    let file = Psd { layers: &data, ..gray }.build();
    let image = PsdFile::new(&file).unwrap().decode_layer(0).unwrap();
    assert_eq!((image.channels, image.samples), (Channels::Gray, Samples::U16(vec![258, 772])));
    // No layers at all.
    assert!(PsdFile::new(&gray.build()).unwrap().layers().is_empty());
}

#[test]
fn damaged_layers() {
    let mask = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0];
    let channels: &[(i16, &[u8])] =
        &[(0, &[0, 1, 0, 2, 255, 9]), (-1, &[0, 0, 7, 8]), (-2, &[0, 0, 1])];
    let blocks = b"8BIMluni\0\0\0\x08\0\0\0\x02\0M\x01\x4D8BIMlsct\0\0\0\x04\0\0\0\0";
    let contents = layers(&[Layer { channels, mask: &mask, blocks, ..LAYER }], false);
    let layers = section(&contents, false);
    let file = Psd { channels: 1, color: 1, layers: &layers, pixels: &[0; 4], ..PSD }.build();
    common::damage(&file, |file| {
        let open = || PsdFile::new(file).map(|psd| psd.max_bytes(1 << 16));
        let (Ok(strict), Ok(tolerant)) = (open(), open()) else { return };
        let tolerant = tolerant.tolerant(true);
        for i in 0..strict.layers().len().min(4) {
            common::check(strict.decode_layer(i), tolerant.decode_layer(i));
            if strict.layers()[i].mask.is_some_and(|mask| mask.width > 0 && mask.height > 0) {
                let decode = |psd: &PsdFile| psd.decode_mask(i).map(Option::unwrap);
                common::check(decode(&strict), decode(&tolerant));
            }
        }
    });
}
