//! The decoder for all formats.

use crate::{
    bmp, dds, exr, farbfeld, hdr, ico, jpeg2000, pcx, pnm, psd, qoi, sgi, sun, tga, tiff,
    DecodeError, Image, Settings,
};

/// The formats that can be decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Format {
    /// BMP, see [`bmp`].
    Bmp,
    /// DDS, see [`dds`].
    Dds,
    /// OpenEXR, see [`exr`].
    Exr,
    /// Farbfeld, see [`farbfeld`].
    Farbfeld,
    /// The HDR format of Radiance, see [`hdr`].
    Hdr,
    /// Icons (ICO) and cursors (CUR), see [`ico`].
    Ico,
    /// JPEG 2000, see [`jpeg2000`].
    Jpeg2000,
    /// PCX and DCX, see [`pcx`].
    Pcx,
    /// PBM, PGM, PPM, PAM and PFM, see [`pnm`].
    Pnm,
    /// PSD and PSB, see [`psd`].
    Psd,
    /// QOI, see [`qoi`].
    Qoi,
    /// The images of Silicon Graphics, see [`sgi`].
    Sgi,
    /// Sun Raster, see [`sun`].
    Sun,
    /// TGA, see [`tga`].
    Tga,
    /// TIFF and BigTIFF, see [`tiff`].
    Tiff,
}

impl Format {
    /// Finds out the format from the contents of a file.
    ///
    /// Older TGA files cannot be recognized, because nothing in them says what
    /// they are. For those, use [`from_extension`](Self::from_extension).
    pub fn detect(file: &[u8]) -> Option<Format> {
        // TGA comes late, because its mark is at the end of a file, where any other file
        // could have it too. The mark of PCX is only a few bits.
        if bmp::is_bmp(file) {
            Some(Format::Bmp)
        } else if ico::is_ico(file) {
            Some(Format::Ico)
        } else if jpeg2000::is_jpeg2000(file) {
            Some(Format::Jpeg2000)
        } else if pnm::is_pnm(file) {
            Some(Format::Pnm)
        } else if tiff::is_tiff(file) {
            Some(Format::Tiff)
        } else if dds::is_dds(file) {
            Some(Format::Dds)
        } else if exr::is_exr(file) {
            Some(Format::Exr)
        } else if farbfeld::is_farbfeld(file) {
            Some(Format::Farbfeld)
        } else if hdr::is_hdr(file) {
            Some(Format::Hdr)
        } else if psd::is_psd(file) {
            Some(Format::Psd)
        } else if qoi::is_qoi(file) {
            Some(Format::Qoi)
        } else if sgi::is_sgi(file) {
            Some(Format::Sgi)
        } else if sun::is_sun(file) {
            Some(Format::Sun)
        } else if tga::has_footer(file) {
            Some(Format::Tga)
        } else if pcx::is_pcx(file) {
            Some(Format::Pcx)
        } else {
            None
        }
    }

    /// The format that files with this extension have, such as `tga`. Upper and
    /// lower case make no difference.
    pub fn from_extension(extension: &str) -> Option<Format> {
        Some(match extension.to_ascii_lowercase().as_str() {
            "bmp" | "dib" | "rle" => Format::Bmp,
            "dds" => Format::Dds,
            "exr" => Format::Exr,
            "ff" => Format::Farbfeld,
            "hdr" | "pic" | "rgbe" => Format::Hdr,
            "ico" | "cur" => Format::Ico,
            "jp2" | "jpx" | "jpf" | "jph" | "j2k" | "j2c" | "jpc" | "jhc" => Format::Jpeg2000,
            "pcx" | "pcc" | "dcx" => Format::Pcx,
            "pbm" | "pgm" | "ppm" | "pnm" | "pam" | "pfm" => Format::Pnm,
            "psd" | "psb" => Format::Psd,
            "qoi" => Format::Qoi,
            "sgi" | "rgb" | "rgba" | "bw" | "int" | "inta" => Format::Sgi,
            "ras" | "sun" | "im1" | "im8" | "im24" | "im32" => Format::Sun,
            "tga" | "icb" | "vda" | "vst" => Format::Tga,
            "tif" | "tiff" => Format::Tiff,
            _ => return None,
        })
    }
}

/// Decodes an image in any format that can be recognized, with default settings.
pub fn decode(file: &[u8]) -> Result<Image, DecodeError> {
    Decoder::new(file).decode()
}

/// Decodes a file held in memory, in any format.
///
/// ```no_run
/// use image_tracer::{Decoder, Format};
///
/// let file = std::fs::read("picture.tga")?;
/// // The extension helps with files that cannot be recognized.
/// let image = Decoder::new(&file).extension("tga").max_bytes(200 << 20).decode()?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug)]
pub struct Decoder<'a> {
    file: &'a [u8],
    format: Option<Format>,
    settings: Settings,
}

impl<'a> Decoder<'a> {
    /// A decoder for the given file contents. Only the format is found out yet.
    pub fn new(file: &'a [u8]) -> Self {
        Decoder { file, format: Format::detect(file), settings: Settings::default() }
    }

    /// Tells the extension of the file's name. It only matters if the contents do
    /// not say what the format is.
    pub fn extension(mut self, extension: &str) -> Self {
        self.format = self.format.or_else(|| Format::from_extension(extension));
        self
    }

    /// Sets the most bytes the pixels of an image may take up, as a guard against
    /// files that claim to be huge. The default is 1 GiB.
    pub fn max_bytes(mut self, max_bytes: usize) -> Self {
        self.settings.max_bytes = max_bytes;
        self
    }

    /// Whether to get what can be got from damaged files. Meant for viewers.
    /// [`Image::damaged`] tells whether there was damage.
    pub fn tolerant(mut self, tolerant: bool) -> Self {
        self.settings.tolerant = tolerant;
        self
    }

    /// The format of the file, if it is known.
    pub fn format(&self) -> Option<Format> {
        self.format
    }

    /// Decodes the image. Of an icon or a cursor, this is the
    /// [largest](ico::IcoFile::largest), of a TIFF file the
    /// [main page](tiff::TiffFile::main_page), and of an OpenEXR file the
    /// [main part](exr::ExrFile::main_part).
    pub fn decode(&self) -> Result<Image, DecodeError> {
        let Settings { max_bytes, tolerant } = self.settings;
        let file = self.file;
        macro_rules! decode {
            ($format:ident) => {
                $format::Decoder::new(file).max_bytes(max_bytes).tolerant(tolerant).decode()
            };
        }
        match self.format.ok_or(DecodeError::UnknownFormat)? {
            Format::Bmp => decode!(bmp),
            Format::Dds => decode!(dds),
            Format::Exr => {
                let file = exr::ExrFile::new(file)?.max_bytes(max_bytes).tolerant(tolerant);
                file.decode(file.main_part())
            }
            Format::Farbfeld => decode!(farbfeld),
            Format::Hdr => decode!(hdr),
            Format::Pcx => decode!(pcx),
            Format::Psd => decode!(psd),
            Format::Qoi => decode!(qoi),
            Format::Sgi => decode!(sgi),
            Format::Sun => decode!(sun),
            Format::Ico => {
                let file = ico::IcoFile::new(file)?.max_bytes(max_bytes).tolerant(tolerant);
                file.decode(file.largest())
            }
            Format::Jpeg2000 => decode!(jpeg2000),
            Format::Pnm => decode!(pnm),
            Format::Tga => decode!(tga),
            Format::Tiff => {
                let file = tiff::TiffFile::new(file)?.max_bytes(max_bytes).tolerant(tolerant);
                file.decode(file.main_page())
            }
        }
    }
}
