use std::fmt;

/// Why a file could not be decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DecodeError {
    /// The file is not in the format of the decoder, or in none that is known.
    UnknownFormat,
    /// The file ends too early.
    Truncated,
    /// The file breaks the rules of its format.
    Invalid(&'static str),
    /// The file uses a rare part of its format that is not supported.
    Unsupported(&'static str),
    /// The image takes up more memory than `max_bytes` allows.
    TooLarge,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecodeError::UnknownFormat => f.write_str("the file has another format"),
            DecodeError::Truncated => f.write_str("the file ends too early"),
            DecodeError::Invalid(what) => write!(f, "invalid file: {what}"),
            DecodeError::Unsupported(what) => write!(f, "not supported: {what}"),
            DecodeError::TooLarge => f.write_str("the image exceeds the size limit"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// Why an image could not be encoded.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum EncodeError {
    /// The format cannot represent an image like this.
    Invalid(&'static str),
    /// The pixel data has the wrong length.
    WrongLength {
        /// Bytes the image needs.
        expected: usize,
        /// Bytes given.
        actual: usize,
    },
    /// The file would be larger than the format allows.
    TooLarge,
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EncodeError::Invalid(what) => write!(f, "cannot encode: {what}"),
            EncodeError::WrongLength { expected, actual } => {
                write!(f, "pixel data is {actual} bytes long instead of {expected}")
            }
            EncodeError::TooLarge => f.write_str("the file would be too large for its format"),
        }
    }
}

impl std::error::Error for EncodeError {}
