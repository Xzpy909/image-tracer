//! Writing run lengths. See [`rle`](super::rle) for what they are made of.

/// The longest run or list.
const MAX: usize = 255;
/// Shorter lists would be taken for other commands.
const MIN_LIST: usize = 3;

/// Compresses an image given as a palette index per pixel, from the top. With 4
/// `bits`, runs alternate between two colors; the other choice is 8.
pub(crate) fn encode(indices: &[u8], width: usize, bits: usize) -> Vec<u8> {
    let mut encoder = RowEncoder::new(width, bits);
    let mut out = Vec::new();
    for row in indices.chunks_exact(width).rev() {
        encoder.encode(row, &mut out);
        out.extend([0, 0]);
    }
    // The end of the image takes the place of the end of the last row.
    if let [.., last] = out.as_mut_slice() {
        *last = 1;
    }
    out
}

#[derive(Clone, Copy, Default)]
struct Step {
    /// Bytes from here to the end of the row.
    cost: usize,
    length: usize,
    is_list: bool,
}

/// Finds the shortest commands for a row, working from its end.
struct RowEncoder {
    bits: usize,
    /// The best step from each pixel, and one for the end of the row.
    steps: Vec<Step>,
    /// Ends of lists that may be the best for some pixel to come, by their
    /// remainder. Within one of these, costs grow evenly with the length of the
    /// list, so that an end which beats another keeps doing so.
    ends: Vec<Queue>,
}

impl RowEncoder {
    fn new(width: usize, bits: usize) -> Self {
        let ends = (0..16 / bits).map(|_| Queue::default()).collect();
        RowEncoder { bits, steps: vec![Step::default(); width + 1], ends }
    }

    fn encode(&mut self, row: &[u8], out: &mut Vec<u8>) {
        self.plan(row);
        let mut at = 0;
        while at < row.len() {
            let step = self.steps[at];
            let pixels = &row[at..at + step.length];
            let pair = |p: &[u8]| p[0] << 4 | p.get(1).copied().unwrap_or(0);
            if !step.is_list {
                let color = if self.bits == 4 { pair(pixels) } else { pixels[0] };
                out.extend([step.length as u8, color]);
            } else {
                out.extend([0, step.length as u8]);
                let start = out.len();
                if self.bits == 4 {
                    out.extend(pixels.chunks(2).map(pair));
                } else {
                    out.extend(pixels);
                }
                if (out.len() - start) % 2 == 1 {
                    out.push(0);
                }
            }
            at += step.length;
        }
    }

    fn plan(&mut self, row: &[u8]) {
        // Pixels in two bytes, the unit of lists.
        let unit = 16 / self.bits;
        // Colors in a run repeat after this many pixels.
        let period = 8 / self.bits;
        self.ends.iter_mut().for_each(Queue::clear);
        self.steps[row.len()] = Step::default();
        let mut run = 0;
        for at in (0..row.len()).rev() {
            let goes_on = row.get(at + period).is_none_or(|&next| next == row[at]);
            run = if goes_on { run + 1 } else { period };
            // The longest run is never worse than a shorter one, as a row does
            // not get more expensive by losing its first pixel.
            let length = run.min(MAX);
            let mut best = Step { cost: 2 + self.steps[at + length].cost, length, is_list: false };

            let end = at + MIN_LIST;
            if end <= row.len() {
                let cost = unit * self.steps[end].cost + 2 * end;
                self.ends[end % unit].push(end, cost);
            }
            for ends in &mut self.ends {
                let Some(end) = ends.best(at + MAX) else { continue };
                let length = end - at;
                let cost = 2 + 2 * length.div_ceil(unit) + self.steps[end].cost;
                if cost < best.cost {
                    best = Step { cost, length, is_list: true };
                }
            }
            self.steps[at] = best;
        }
    }
}

/// Finds the cheapest of the last positions added. These must be falling.
#[derive(Default)]
struct Queue {
    /// Positions and costs. Each costs less than all after it.
    items: std::collections::VecDeque<(usize, usize)>,
}

impl Queue {
    fn clear(&mut self) {
        self.items.clear();
    }

    fn push(&mut self, position: usize, cost: usize) {
        while self.items.back().is_some_and(|&(_, other)| other >= cost) {
            self.items.pop_back();
        }
        self.items.push_back((position, cost));
    }

    /// Forgets positions after `last`.
    fn best(&mut self, last: usize) -> Option<usize> {
        while self.items.front().is_some_and(|&(position, _)| position > last) {
            self.items.pop_front();
        }
        self.items.front().map(|&(position, _)| position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The size of the best commands, found by trying all.
    fn smallest(row: &[u8], bits: usize) -> usize {
        let period = 8 / bits;
        let mut costs = vec![0; row.len() + 1];
        for at in (0..row.len()).rev() {
            let rest = &row[at..];
            costs[at] = (1..=rest.len().min(MAX))
                .flat_map(|n| {
                    let is_run = (period..n).all(|i| rest[i] == rest[i - period]);
                    let list = 2 + (n * bits).div_ceil(16) * 2;
                    [is_run.then_some(2), (n >= MIN_LIST).then_some(list)]
                        .map(|cost| cost.map(|cost| cost + costs[at + n]))
                })
                .flatten()
                .min()
                .unwrap();
        }
        costs[0]
    }

    #[test]
    fn nothing_is_smaller() {
        let mut state = 1u32;
        let mut random = |end: u32| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (state >> 16) % end
        };
        for i in 0..3000 {
            let width = if i % 30 == 0 { 700 } else { 1 + random(40) } as usize;
            let change = 1 + random(8);
            let mut row = vec![0; width];
            for x in 1..width {
                row[x] = if random(change) == 0 { random(4) as u8 } else { row[x - 1] };
                if i % 3 == 0 && x > 1 && random(4) > 0 {
                    row[x] = row[x - 2];
                }
            }
            for bits in [4, 8] {
                let size = encode(&row, width, bits).len();
                assert_eq!(size, smallest(&row, bits) + 2, "{bits} bits: {row:?}");
            }
        }
    }
}
