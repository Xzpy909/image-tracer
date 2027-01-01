//! Puts the bands of an image together again.

/// A coefficient: whole numbers for the wavelet without loss (5/3), floating point for the
/// one with loss (9/7). Samples with many bits need the larger whole numbers.
pub trait Coefficient: Copy + Default {
    /// From twice the absolute value, the sign, and the size of a step.
    fn new(doubled: u64, negative: bool, step: f32) -> Self;
    /// What a line of only one sample becomes, if the sample has a high frequency.
    fn halve(self) -> Self;
    /// Turns a line with alternating low and high frequencies into samples. `first_low` is
    /// the place of the first low one, 0 or 1. The line has at least two entries.
    fn synthesize<const N: usize>(line: &mut [[Self; N]], first_low: usize);
}

macro_rules! whole_coefficient {
    ($type:ty) => {
        impl Coefficient for $type {
            fn new(doubled: u64, negative: bool, _: f32) -> Self {
                let value = (doubled >> 1) as $type;
                if negative {
                    value.wrapping_neg()
                } else {
                    value
                }
            }

            fn halve(self) -> Self {
                self / 2
            }

            fn synthesize<const N: usize>(line: &mut [[Self; N]], first_low: usize) {
                // Only damaged files get out of range.
                lift(line, first_low, |x, a, b| {
                    x.wrapping_sub(a.wrapping_add(b).wrapping_add(2) >> 2)
                });
                lift(line, 1 - first_low, |x, a, b| x.wrapping_add(a.wrapping_add(b) >> 1));
            }
        }
    };
}

whole_coefficient!(i32);
whole_coefficient!(i64);

impl Coefficient for f32 {
    fn new(doubled: u64, negative: bool, step: f32) -> Self {
        let value = doubled as f32 * 0.5 * step;
        if negative {
            -value
        } else {
            value
        }
    }

    fn halve(self) -> Self {
        self / 2.0
    }

    fn synthesize<const N: usize>(line: &mut [[Self; N]], first_low: usize) {
        const SCALE: f32 = 1.230_174_1;
        for (i, entry) in line.iter_mut().enumerate() {
            let factor = if i % 2 == first_low { SCALE } else { 1.0 / SCALE };
            entry.iter_mut().for_each(|x| *x *= factor);
        }
        lift(line, first_low, |x, a, b| x - 0.443_506_85 * (a + b));
        lift(line, 1 - first_low, |x, a, b| x - 0.882_911_1 * (a + b));
        lift(line, first_low, |x, a, b| x + 0.052_980_12 * (a + b));
        lift(line, 1 - first_low, |x, a, b| x + 1.586_134_3 * (a + b));
    }
}

/// Changes every other entry, from `first` on, with the ones before and after it. At the
/// ends, the only neighbor counts twice.
#[inline]
fn lift<T: Copy, const N: usize>(line: &mut [[T; N]], first: usize, f: impl Fn(T, T, T) -> T) {
    let last = line.len() - 1;
    let mut change = |at: usize, before: usize, after: usize| {
        let (a, b) = (line[before], line[after]);
        for ((x, a), b) in line[at].iter_mut().zip(a).zip(b) {
            *x = f(*x, a, b);
        }
    };
    if first == 0 {
        change(0, 1, 1);
    }
    let mut at = if first == 0 { 2 } else { 1 };
    while at < last {
        change(at, at - 1, at + 1);
        at += 2;
    }
    if at == last {
        change(last, last - 1, last - 1);
    }
}

/// Where a resolution lies in its own coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Area {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl Area {
    pub fn width(&self) -> usize {
        self.x1.saturating_sub(self.x0) as usize
    }

    pub fn height(&self) -> usize {
        self.y1.saturating_sub(self.y0) as usize
    }

    pub fn is_empty(&self) -> bool {
        self.width() == 0 || self.height() == 0
    }

    /// The same area on a coarser grid.
    pub fn divide(&self, dx: u32, dy: u32) -> Area {
        Area {
            x0: self.x0.div_ceil(dx),
            y0: self.y0.div_ceil(dy),
            x1: self.x1.div_ceil(dx),
            y1: self.y1.div_ceil(dy),
        }
    }
}

/// How many columns are done at once.
const COLUMNS: usize = 16;

/// Puts the bands together, from the smallest resolution to the largest. `data` has rows of
/// `stride` coefficients. A smaller resolution lies in the upper left corner of the next
/// one, with the bands beside it, below it, and across from it.
pub fn synthesize<T: Coefficient>(data: &mut [T], stride: usize, resolutions: &[Area]) {
    let mut row = Vec::new();
    let mut columns = Vec::new();
    for pair in resolutions.windows(2) {
        let (low, area) = (pair[0], pair[1]);
        let (width, height) = (area.width(), area.height());
        if area.is_empty() {
            continue;
        }

        let first_low = (area.x0 % 2) as usize;
        row.resize(width, [T::default()]);
        for line in data.chunks_mut(stride).take(height) {
            let line = &mut line[..width];
            if width == 1 {
                if first_low == 1 {
                    line[0] = line[0].halve();
                }
                continue;
            }
            let (lows, highs) = line.split_at(low.width());
            row[first_low..].iter_mut().step_by(2).zip(lows).for_each(|(to, &x)| *to = [x]);
            row[1 - first_low..].iter_mut().step_by(2).zip(highs).for_each(|(to, &x)| *to = [x]);
            T::synthesize(&mut row, first_low);
            line.copy_from_slice(row.as_flattened());
        }

        let first_low = (area.y0 % 2) as usize;
        if height == 1 {
            if first_low == 1 {
                data[..width].iter_mut().for_each(|x| *x = x.halve());
            }
            continue;
        }
        columns.resize(height, [T::default(); COLUMNS]);
        for x in (0..width).step_by(COLUMNS) {
            let count = COLUMNS.min(width - x);
            for (y, line) in data.chunks(stride).take(height).enumerate() {
                let to = match y.checked_sub(low.height()) {
                    None => 2 * y + first_low,
                    Some(y) => 2 * y + 1 - first_low,
                };
                columns[to][..count].copy_from_slice(&line[x..][..count]);
            }
            T::synthesize(&mut columns, first_low);
            for (line, from) in data.chunks_mut(stride).zip(&columns) {
                line[x..][..count].copy_from_slice(&from[..count]);
            }
        }
    }
}
