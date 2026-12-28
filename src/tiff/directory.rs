//! Reading the directories of a file, which hold numbers and other data by tag.

use crate::DecodeError;
use std::collections::HashSet;

/// The numbers of a file, whose order of bytes it states at the start.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Bytes<'a> {
    pub file: &'a [u8],
    pub little_endian: bool,
    /// BigTIFF, with numbers of 64 bits for places in the file.
    is_big: bool,
}

impl<'a> Bytes<'a> {
    pub fn has_mark(file: &[u8]) -> bool {
        Bytes::mark(file).is_some()
    }

    /// Whether numbers have the lowest byte first, and whether the file is BigTIFF.
    fn mark(file: &[u8]) -> Option<(bool, bool)> {
        Some(match file {
            [b'I', b'I', 42, 0, ..] => (true, false),
            [b'M', b'M', 0, 42, ..] => (false, false),
            [b'I', b'I', 43, 0, ..] => (true, true),
            [b'M', b'M', 0, 43, ..] => (false, true),
            _ => return None,
        })
    }

    /// Also returns the place of the first directory.
    pub fn new(file: &'a [u8]) -> Result<(Self, u64), DecodeError> {
        let (little_endian, is_big) = Bytes::mark(file).ok_or(DecodeError::UnknownFormat)?;
        let bytes = Bytes { file, little_endian, is_big };
        let first = if is_big { bytes.number(8, 8) } else { bytes.number(4, 4) };
        Ok((bytes, first.ok_or(DecodeError::Truncated)?))
    }

    /// The number of `size` bytes at a place in the file.
    fn number(&self, at: u64, size: usize) -> Option<u64> {
        Some(number(self.slice(at, size as u64)?, self.little_endian))
    }

    pub fn slice(&self, at: u64, length: u64) -> Option<&'a [u8]> {
        let at = usize::try_from(at).ok()?;
        self.file.get(at..at.checked_add(usize::try_from(length).ok()?)?)
    }
}

pub(crate) fn number(bytes: &[u8], little_endian: bool) -> u64 {
    let add = |number, &byte| number << 8 | byte as u64;
    if little_endian {
        bytes.iter().rev().fold(0, add)
    } else {
        bytes.iter().fold(0, add)
    }
}

struct Entry<'a> {
    tag: u16,
    kind: u16,
    data: &'a [u8],
}

/// What a file says about one image.
pub(crate) struct Directory<'a> {
    entries: Vec<Entry<'a>>,
    little_endian: bool,
    /// In bytes, without the values that are somewhere else.
    length: usize,
}

impl<'a> Directory<'a> {
    /// Reads the directory at a place, and returns the place of the next one, or 0.
    fn read(bytes: &Bytes<'a>, at: u64) -> Option<(Self, u64)> {
        // The lengths of the count of entries, of an entry, and of a place in the file.
        let (count_size, entry_size, place_size) =
            if bytes.is_big { (8, 20, 8) } else { (2, 12, 4) };
        let count = bytes.number(at, count_size)?;
        let list = at.checked_add(count_size as u64)?;
        let length = count.checked_mul(entry_size)?;
        let mut entries = Vec::new();
        for entry in bytes.slice(list, length)?.chunks_exact(entry_size as usize) {
            let number =
                |at: usize, size: usize| number(&entry[at..at + size], bytes.little_endian);
            let (tag, kind) = (number(0, 2) as u16, number(2, 2) as u16);
            let length = number(4, place_size).checked_mul(size_of(kind) as u64);
            let value = &entry[4 + place_size..];
            // Short values are here, and others somewhere else. Damaged ones are left out.
            let data = match length {
                Some(length) if length <= value.len() as u64 => Some(&value[..length as usize]),
                Some(length) => bytes.slice(number(4 + place_size, place_size), length),
                None => None,
            };
            entries.extend(data.map(|data| Entry { tag, kind, data }));
        }
        let next = bytes.number(list + length, place_size).unwrap_or(0);
        let little_endian = bytes.little_endian;
        Some((Directory { entries, little_endian, length: length as usize }, next))
    }

    /// Reads all directories. Those after damage are left out.
    pub fn read_all(bytes: &Bytes<'a>, first: u64) -> Result<Vec<Self>, DecodeError> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut at = first;
        // Directories do not overlap, so together they cannot be longer than the file.
        let mut length = 0;
        while at != 0 && seen.insert(at) && length <= bytes.file.len() {
            let Some((directory, next)) = Directory::read(bytes, at) else { break };
            length += directory.length;
            out.push(directory);
            at = next;
        }
        if out.is_empty() {
            return Err(if first == 0 {
                DecodeError::Invalid("no images")
            } else {
                DecodeError::Truncated
            });
        }
        Ok(out)
    }

    fn entry(&self, tag: u16) -> Option<&Entry<'a>> {
        self.entries.iter().find(|entry| entry.tag == tag)
    }

    /// The bytes of a value, whatever its type is.
    pub fn data(&self, tag: u16) -> Option<&'a [u8]> {
        self.entry(tag).map(|entry| entry.data).filter(|data| !data.is_empty())
    }

    /// The whole numbers of a value, which is empty if there is none.
    pub fn numbers(&self, tag: u16) -> Vec<u64> {
        let Some(entry) = self.entry(tag) else { return Vec::new() };
        // Bytes, numbers of 16, 32 and 64 bits, and places of directories.
        if !matches!(entry.kind, 1 | 3 | 4 | 7 | 13 | 16 | 18) {
            return Vec::new();
        }
        let numbers = entry.data.chunks_exact(size_of(entry.kind));
        numbers.map(|bytes| number(bytes, self.little_endian)).collect()
    }

    pub fn number(&self, tag: u16) -> Option<u64> {
        self.numbers(tag).first().copied()
    }

    /// The fractions of a value.
    pub fn fractions(&self, tag: u16) -> Vec<f64> {
        let Some(entry) = self.entry(tag).filter(|entry| entry.kind == 5) else {
            return Vec::new();
        };
        let fraction = |bytes: &[u8; 8]| {
            let (upper, lower) = bytes.split_at(4);
            number(upper, self.little_endian) as f64 / number(lower, self.little_endian) as f64
        };
        entry.data.as_chunks::<8>().0.iter().map(fraction).collect()
    }
}

/// The number of bytes that a number of a type takes. Unknown types count as bytes.
fn size_of(kind: u16) -> usize {
    match kind {
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 | 16 | 17 | 18 => 8,
        _ => 1,
    }
}
