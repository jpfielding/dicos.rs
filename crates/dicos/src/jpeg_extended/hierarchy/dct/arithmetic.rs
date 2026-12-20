//! Binary arithmetic decoding for differential DCT frames (T.81 D, F and G).
use super::{invalid, Band, Block, Channel, Result};

pub(super) struct Conditioning {
    dc: [u8; 4],
    ac: [u8; 4],
}

impl Default for Conditioning {
    fn default() -> Self {
        Self {
            dc: [0x10; 4],
            ac: [5; 4],
        }
    }
}

impl Conditioning {
    pub(super) fn define(&mut self, data: &[u8]) -> Result<()> {
        if data.len() % 2 != 0 {
            return Err(invalid());
        }
        for pair in data.chunks_exact(2) {
            let id = usize::from(pair[0]);
            let v = pair[1];
            match id {
                0..=3 if v & 15 <= v >> 4 => self.dc[id] = v,
                16..=19 if v <= 63 => self.ac[id - 16] = v,
                _ => return Err(invalid()),
            }
        }
        Ok(())
    }
}

struct Qm<'a> {
    source: &'a [u8],
    buffer: u8,
    bits: u8,
    range: u32,
    code: u32,
}

impl<'a> Qm<'a> {
    fn new(source: &'a [u8]) -> Self {
        let mut q = Self {
            source,
            buffer: 0,
            bits: 0,
            range: 65536,
            code: 0,
        };
        for _ in 0..16 {
            q.shift();
        }
        q
    }
    fn shift(&mut self) {
        if self.bits == 0 {
            // At a marker the arithmetic code is extended with zero bits.
            if let Some((&b, rest)) = self.source.split_first() {
                self.buffer = b;
                self.source = if b == 255 {
                    rest.strip_prefix(&[0]).unwrap_or(rest)
                } else {
                    rest
                };
            }
            self.bits = 8;
        }
        self.code = (self.code << 1) | u32::from(self.buffer >> 7);
        self.buffer <<= 1;
        self.bits -= 1;
    }
    fn decision(&mut self, state: &mut u8) -> u8 {
        let (qe, mps, lps) = TRANSITIONS[usize::from(*state & 127)];
        let split = self.range - u32::from(qe);
        let upper = self.code >= split;
        let uncommon = upper ^ (split < u32::from(qe));
        if upper {
            self.code -= split;
            self.range = qe.into();
        } else {
            self.range = split;
        }
        let sign = *state & 128;
        if self.range < 32768 {
            *state = sign ^ if uncommon { lps } else { mps };
            while self.range < 32768 {
                self.range *= 2;
                self.shift();
            }
        }
        (sign >> 7) ^ u8::from(uncommon)
    }
    fn fixed(&mut self) -> u8 {
        let mut fixed = 113;
        self.decision(&mut fixed)
    }

    // Tables F.4 and F.5 assign one context to the magnitude tail of
    // each unary prefix. The leading one is implicit.
    fn magnitude(
        &mut self,
        stats: &mut [u8],
        start: usize,
        ac: Option<usize>,
    ) -> Result<(i32, u32)> {
        if self.decision(&mut stats[start]) == 0 {
            return Ok((1, 0));
        }
        let (mut index, mut leading) = if let Some(ac_start) = ac {
            if self.decision(&mut stats[start]) == 0 {
                return Ok((2, 1));
            }
            (ac_start, 2u32)
        } else {
            (20, 1)
        };
        while self.decision(&mut stats[index]) != 0 {
            leading *= 2;
            if leading >= 32768 {
                return Err(invalid());
            }
            index += 1;
        }
        let mut value = leading;
        let mut place = leading / 2;
        while place > 0 {
            if self.decision(&mut stats[index + 14]) != 0 {
                value += place;
            }
            place /= 2;
        }
        Ok((value as i32 + 1, leading))
    }
}

pub(super) struct Decoder<'a> {
    qm: Qm<'a>,
    tables: &'a Conditioning,
    dc: [[u8; 64]; 4],
    ac: [[u8; 256]; 4],
    category: [usize; 4],
}

impl<'a> Decoder<'a> {
    pub(super) fn new(bytes: &'a [u8], tables: &'a Conditioning) -> Self {
        Self {
            qm: Qm::new(bytes),
            tables,
            dc: [[0; 64]; 4],
            ac: [[0; 256]; 4],
            category: [0; 4],
        }
    }
    fn dc(&mut self, c: Channel) -> Result<i32> {
        let bins = &mut self.dc[c.dc];
        let ctx = self.category[c.slot];
        if self.qm.decision(&mut bins[ctx]) == 0 {
            self.category[c.slot] = 0;
            return Ok(0);
        }
        let negative = self.qm.decision(&mut bins[ctx + 1]);
        let (v, m) = self
            .qm
            .magnitude(bins, ctx + 2 + usize::from(negative), None)?;
        let limits = self.tables.dc[c.dc];
        self.category[c.slot] = if m < ((1 << (limits & 15)) >> 1) {
            0
        } else {
            let category = if m > ((1 << (limits >> 4)) >> 1) {
                3
            } else {
                1
            };
            (category + usize::from(negative)) * 4
        };
        Ok(if negative == 1 { -v } else { v })
    }
    pub(super) fn block(&mut self, b: &mut Block, c: Channel, band: Band) -> Result<()> {
        if band.start == 0 {
            if band.refine {
                b[0] |= i32::from(self.qm.fixed()) << band.low;
            } else {
                b[0] = self.dc(c)? << band.low;
            }
        }
        let bins = &mut self.ac[c.ac];
        let mut k = band.start.max(1);
        let last = if band.refine {
            b[..=band.end].iter().rposition(|v| *v != 0).unwrap_or(0)
        } else {
            0
        };
        while k <= band.end {
            if k > last && self.qm.decision(&mut bins[3 * (k - 1)]) != 0 {
                break;
            }
            loop {
                let idx = 3 * (k - 1);
                if b[k] != 0 {
                    if self.qm.decision(&mut bins[idx + 2]) != 0 {
                        b[k] += b[k].signum() << band.low;
                    }
                    break;
                }
                if self.qm.decision(&mut bins[idx + 1]) != 0 {
                    let negative = self.qm.fixed() != 0;
                    let value = if band.refine {
                        1
                    } else {
                        let start = if k <= usize::from(self.tables.ac[c.ac]) {
                            189
                        } else {
                            217
                        };
                        self.qm.magnitude(bins, idx + 2, Some(start))?.0
                    };
                    b[k] = (if negative { -value } else { value }) << band.low;
                    break;
                }
                k += 1;
                if k > band.end {
                    return Err(invalid());
                }
            }
            k += 1;
        }
        Ok(())
    }
}

// T.81 Table D.3. Qe, next MPS, next LPS with bit 7 indicating exchange.
// Entry 113 is the non-adaptive probability used for sign and refinement.
#[rustfmt::skip]
pub(in crate::jpeg_extended) const TRANSITIONS:[(u16,u8,u8);114]=[
    (0x5a1d,   1, 129), (0x2586,   2,  14), (0x1114,   3,  16), (0x080b,   4,  18),
    (0x03d8,   5,  20), (0x01da,   6,  23), (0x00e5,   7,  25), (0x006f,   8,  28),
    (0x0036,   9,  30), (0x001a,  10,  33), (0x000d,  11,  35), (0x0006,  12,   9),
    (0x0003,  13,  10), (0x0001,  13,  12), (0x5a7f,  15, 143), (0x3f25,  16,  36),
    (0x2cf2,  17,  38), (0x207c,  18,  39), (0x17b9,  19,  40), (0x1182,  20,  42),
    (0x0cef,  21,  43), (0x09a1,  22,  45), (0x072f,  23,  46), (0x055c,  24,  48),
    (0x0406,  25,  49), (0x0303,  26,  51), (0x0240,  27,  52), (0x01b1,  28,  54),
    (0x0144,  29,  56), (0x00f5,  30,  57), (0x00b7,  31,  59), (0x008a,  32,  60),
    (0x0068,  33,  62), (0x004e,  34,  63), (0x003b,  35,  32), (0x002c,   9,  33),
    (0x5ae1,  37, 165), (0x484c,  38,  64), (0x3a0d,  39,  65), (0x2ef1,  40,  67),
    (0x261f,  41,  68), (0x1f33,  42,  69), (0x19a8,  43,  70), (0x1518,  44,  72),
    (0x1177,  45,  73), (0x0e74,  46,  74), (0x0bfb,  47,  75), (0x09f8,  48,  77),
    (0x0861,  49,  78), (0x0706,  50,  79), (0x05cd,  51,  48), (0x04de,  52,  50),
    (0x040f,  53,  50), (0x0363,  54,  51), (0x02d4,  55,  52), (0x025c,  56,  53),
    (0x01f8,  57,  54), (0x01a4,  58,  55), (0x0160,  59,  56), (0x0125,  60,  57),
    (0x00f6,  61,  58), (0x00cb,  62,  59), (0x00ab,  63,  61), (0x008f,  32,  61),
    (0x5b12,  65, 193), (0x4d04,  66,  80), (0x412c,  67,  81), (0x37d8,  68,  82),
    (0x2fe8,  69,  83), (0x293c,  70,  84), (0x2379,  71,  86), (0x1edf,  72,  87),
    (0x1aa9,  73,  87), (0x174e,  74,  72), (0x1424,  75,  72), (0x119c,  76,  74),
    (0x0f6b,  77,  74), (0x0d51,  78,  75), (0x0bb6,  79,  77), (0x0a40,  48,  77),
    (0x5832,  81, 208), (0x4d1c,  82,  88), (0x438e,  83,  89), (0x3bdd,  84,  90),
    (0x34ee,  85,  91), (0x2eae,  86,  92), (0x299a,  87,  93), (0x2516,  71,  86),
    (0x5570,  89, 216), (0x4ca9,  90,  95), (0x44d9,  91,  96), (0x3e22,  92,  97),
    (0x3824,  93,  99), (0x32b4,  94,  99), (0x2e17,  86,  93), (0x56a8,  96, 223),
    (0x4f46,  97, 101), (0x47e5,  98, 102), (0x41cf,  99, 103), (0x3c3d, 100, 104),
    (0x375e,  93,  99), (0x5231, 102, 105), (0x4c0f, 103, 106), (0x4639, 104, 107),
    (0x415e,  99, 103), (0x5627, 106, 233), (0x50e7, 107, 108), (0x4b85, 103, 109),
    (0x5597, 109, 110), (0x504f, 107, 111), (0x5a10, 111, 238), (0x5522, 109, 112),
    (0x59eb, 111, 240), (0x5a1d, 113, 113),
];
