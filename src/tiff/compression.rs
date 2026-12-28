//! LZW and PackBits. Both return up to `limit` bytes, and fewer if the data ends early or
//! is damaged.

pub(crate) fn pack_bits(mut data: &[u8], limit: usize) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some((&length, rest)) = data.split_first().filter(|_| out.len() < limit) {
        let length = length as usize;
        data = match length {
            0..128 => {
                let (part, rest) = rest.split_at(rest.len().min(length + 1));
                out.extend_from_slice(part);
                rest
            }
            128 => rest,
            _ => {
                let Some((&byte, rest)) = rest.split_first() else { break };
                out.resize(out.len() + 257 - length, byte);
                rest
            }
        };
    }
    out.truncate(limit);
    out
}

pub(crate) fn lzw(data: &[u8], limit: usize) -> Vec<u8> {
    const CLEAR: usize = 256;
    const END: usize = 257;
    const MAX_CODES: usize = 4096;
    // Files start with the code to clear the table. The first programs that wrote TIFF
    // stored codes with the lowest bit first, and made them longer one code later.
    let is_old = matches!(data, [0, second, ..] if second & 1 == 1);
    let mut out: Vec<u8> = Vec::new();
    // Where in `out` the text of each code from 258 on starts, and how long it is.
    let mut texts: Vec<(usize, usize)> = Vec::new();
    let mut last: Option<(usize, usize)> = None;
    let (mut buffer, mut count) = (0u32, 0);
    let mut width = 9;
    for &byte in data {
        if is_old {
            buffer |= (byte as u32) << count;
        } else {
            buffer = buffer << 8 | byte as u32;
        }
        count += 8;
        if count < width {
            continue;
        }
        count -= width;
        let mask = (1 << width) - 1;
        let code = if is_old {
            let code = buffer & mask;
            buffer >>= width;
            code as usize
        } else {
            (buffer >> count & mask) as usize
        };
        if code == END || out.len() >= limit {
            break;
        }
        if code == CLEAR {
            texts.clear();
            last = None;
            width = 9;
            continue;
        }
        let start = out.len();
        // Each code adds a text: the last one and the byte that follows.
        if let Some((start, length)) = last.filter(|_| texts.len() + 258 < MAX_CODES) {
            texts.push((start, length + 1));
        }
        if code < CLEAR {
            out.push(code as u8);
        } else if let Some(&(from, length)) = texts.get(code - 258) {
            // The text may go on into what is being written.
            if from + length <= start {
                out.extend_from_within(from..from + length);
            } else {
                for i in from..from + length {
                    out.push(out[i]);
                }
            }
        } else {
            break;
        }
        last = Some((start, out.len() - start));
        width = match texts.len() + 259 + usize::from(!is_old) {
            0..=512 => 9,
            513..=1024 => 10,
            1025..=2048 => 11,
            _ => 12,
        };
    }
    out.truncate(limit);
    out
}
