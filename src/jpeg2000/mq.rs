//! The arithmetic decoder (MQ) of JPEG 2000, and the plain bits that can replace it.

/// Probability of the rarer symbol, the next state after the usual symbol, the next one
/// after the rarer symbol, and whether the symbols change their roles then.
/// This is table C.2 of the standard.
const STATES: [(u16, u8, u8, bool); 47] = [
    (0x5601, 1, 1, true),
    (0x3401, 2, 6, false),
    (0x1801, 3, 9, false),
    (0x0AC1, 4, 12, false),
    (0x0521, 5, 29, false),
    (0x0221, 38, 33, false),
    (0x5601, 7, 6, true),
    (0x5401, 8, 14, false),
    (0x4801, 9, 14, false),
    (0x3801, 10, 14, false),
    (0x3001, 11, 17, false),
    (0x2401, 12, 18, false),
    (0x1C01, 13, 20, false),
    (0x1601, 29, 21, false),
    (0x5601, 15, 14, true),
    (0x5401, 16, 14, false),
    (0x5101, 17, 15, false),
    (0x4801, 18, 16, false),
    (0x3801, 19, 17, false),
    (0x3401, 20, 18, false),
    (0x3001, 21, 19, false),
    (0x2801, 22, 19, false),
    (0x2401, 23, 20, false),
    (0x2201, 24, 21, false),
    (0x1C01, 25, 22, false),
    (0x1801, 26, 23, false),
    (0x1601, 27, 24, false),
    (0x1401, 28, 25, false),
    (0x1201, 29, 26, false),
    (0x1101, 30, 27, false),
    (0x0AC1, 31, 28, false),
    (0x09C1, 32, 29, false),
    (0x08A1, 33, 30, false),
    (0x0521, 34, 31, false),
    (0x0441, 35, 32, false),
    (0x02A1, 36, 33, false),
    (0x0221, 37, 34, false),
    (0x0141, 38, 35, false),
    (0x0111, 39, 36, false),
    (0x0085, 40, 37, false),
    (0x0049, 41, 38, false),
    (0x0025, 42, 39, false),
    (0x0015, 43, 40, false),
    (0x0009, 44, 41, false),
    (0x0005, 45, 42, false),
    (0x0001, 45, 43, false),
    (0x5601, 46, 46, false),
];

/// A state together with the usual symbol, as twice the state plus the symbol.
#[derive(Clone, Copy)]
struct Step {
    probability: u32,
    after_usual: u8,
    after_rare: u8,
}

const STEPS: [Step; 94] = {
    let mut steps = [Step { probability: 0, after_usual: 0, after_rare: 0 }; 94];
    let mut i = 0;
    while i < steps.len() {
        let (probability, usual, rare, switch) = STATES[i / 2];
        let symbol = (i % 2) as u8;
        steps[i] = Step {
            probability: probability as u32,
            after_usual: usual * 2 + symbol,
            after_rare: rare * 2 + if switch { 1 - symbol } else { symbol },
        };
        i += 1;
    }
    steps
};

/// What was learned about a kind of symbol.
#[derive(Clone, Copy)]
pub struct Context(u8);

impl Context {
    pub const fn new(state: u8) -> Self {
        Context(state * 2)
    }
}

pub struct Arithmetic<'a> {
    data: &'a [u8],
    at: usize,
    interval: u32,
    code: u32,
    /// Bits until the next byte is needed.
    left: u32,
}

impl<'a> Arithmetic<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        let mut decoder = Arithmetic { data, at: 0, interval: 0x8000, code: 0, left: 0 };
        decoder.code = (decoder.byte(0) as u32) << 16;
        decoder.next_byte();
        decoder.code <<= 7;
        decoder.left -= 7;
        decoder
    }

    /// After its end, the data goes on with ones.
    fn byte(&self, at: usize) -> u8 {
        self.data.get(at).copied().unwrap_or(0xFF)
    }

    fn next_byte(&mut self) {
        let next = self.byte(self.at + 1) as u32;
        if self.byte(self.at) != 0xFF {
            self.at += 1;
            self.code += next << 8;
            self.left = 8;
        } else if next > 0x8F {
            // A marker, which ends the data.
            self.code += 0xFF00;
            self.left = 8;
        } else {
            self.at += 1;
            self.code += next << 9;
            self.left = 7;
        }
    }

    #[inline]
    pub fn decode(&mut self, context: &mut Context) -> bool {
        let step = &STEPS[context.0 as usize];
        let usual = context.0 & 1 == 1;
        self.interval -= step.probability;
        let is_usual = if self.code >> 16 < step.probability {
            let is_usual = self.interval < step.probability;
            self.interval = step.probability;
            is_usual
        } else {
            self.code -= step.probability << 16;
            if self.interval & 0x8000 != 0 {
                return usual;
            }
            self.interval >= step.probability
        };
        context.0 = if is_usual { step.after_usual } else { step.after_rare };
        while self.interval & 0x8000 == 0 {
            if self.left == 0 {
                self.next_byte();
            }
            self.interval <<= 1;
            self.code <<= 1;
            self.left -= 1;
        }
        usual == is_usual
    }
}

/// Bits without compression. After a byte of ones, the next one has only 7 bits.
pub struct Plain<'a> {
    data: &'a [u8],
    at: usize,
    byte: u8,
    left: u32,
}

impl<'a> Plain<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Plain { data, at: 0, byte: 0, left: 0 }
    }

    pub fn bit(&mut self) -> bool {
        if self.left == 0 {
            self.left = if self.byte == 0xFF { 7 } else { 8 };
            self.byte = self.data.get(self.at).copied().unwrap_or(0xFF);
            self.at += 1;
        }
        self.left -= 1;
        self.byte >> self.left & 1 == 1
    }
}
