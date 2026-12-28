//! Writes BMP files piece by piece, also ones that break the rules.
#![allow(dead_code)] // Not every test uses everything.

/// Red, green, blue and white, as palettes store them.
pub const COLORS: [u8; 16] = [0, 0, 255, 0, 0, 255, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0];

pub const R: [u8; 3] = [255, 0, 0];
pub const G: [u8; 3] = [0, 255, 0];
pub const B: [u8; 3] = [0, 0, 255];
pub const W: [u8; 3] = [255, 255, 255];
pub const BLACK: [u8; 3] = [0, 0, 0];

pub struct Bmp {
    /// The header after the file header, without its length.
    pub header: Vec<u8>,
    /// Masks and colors.
    pub tables: Vec<u8>,
    pub pixels: Vec<u8>,
    /// Where the pixels are said to start, if not where they do.
    pub start: Option<u32>,
}

impl Bmp {
    /// A file with the usual header of 40 bytes.
    pub fn new(width: i32, height: i32, bits: u16, compression: u32, pixels: &[u8]) -> Self {
        let mut header = Vec::new();
        header.extend(width.to_le_bytes());
        header.extend(height.to_le_bytes());
        header.extend([1, 0]);
        header.extend(bits.to_le_bytes());
        header.extend(compression.to_le_bytes());
        header.resize(36, 0);
        let tables = if bits <= 8 { COLORS.to_vec() } else { Vec::new() };
        Bmp { header, tables, pixels: pixels.to_vec(), start: None }
    }

    /// A file with the header of the first OS/2 version, whose colors have three bytes.
    pub fn core(width: u16, height: u16, bits: u16, pixels: &[u8]) -> Self {
        let header = [width, height, 1, bits].iter().flat_map(|n| n.to_le_bytes()).collect();
        let tables = if bits <= 8 {
            COLORS.chunks(4).flat_map(|c| c[..3].to_vec()).collect()
        } else {
            Vec::new()
        };
        Bmp { header, tables, pixels: pixels.to_vec(), start: None }
    }

    /// Changes the length of the header, which selects its version.
    pub fn header_length(mut self, length: usize) -> Self {
        self.header.resize(length - 4, 0);
        self
    }

    /// Sets a field, given its place in the header including the length.
    pub fn set(mut self, at: usize, value: u32) -> Self {
        self.header[at - 4..][..4].copy_from_slice(&value.to_le_bytes());
        self
    }

    pub fn tables(mut self, tables: &[u8]) -> Self {
        self.tables = tables.to_vec();
        self
    }

    pub fn start(mut self, start: u32) -> Self {
        self.start = Some(start);
        self
    }

    pub fn build(&self) -> Vec<u8> {
        let start = 14 + 4 + self.header.len() + self.tables.len();
        let mut out = b"BM".to_vec();
        out.extend(((start + self.pixels.len()) as u32).to_le_bytes());
        out.extend([0; 4]);
        out.extend(self.start.unwrap_or(start as u32).to_le_bytes());
        out.extend((self.header.len() as u32 + 4).to_le_bytes());
        for part in [&self.header, &self.tables, &self.pixels] {
            out.extend(part);
        }
        out
    }
}

/// Masks as they are stored.
pub fn masks(masks: &[u32]) -> Vec<u8> {
    masks.iter().flat_map(|m| m.to_le_bytes()).collect()
}
