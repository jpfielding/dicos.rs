//! ITU-T T.870 Annex B adaptive binary arithmetic coding.
//! The code register uses radix 255 so FF is reserved for marker prefixes
//! except for the explicit carry pair FF 00.

use crate::CodecError;

const RADIX: u32 = 255;
const FULL: u32 = RADIX * RADIX;

// T.870 B.1.2.1, interval estimates and descending probability thresholds.
const AV: [u32; 31] = [
    0x7ab6, 0x7068, 0x6678, 0x5ce2, 0x53a6, 0x4ac0, 0x4230, 0x39f4, 0x33fc, 0x301a, 0x2c4c, 0x2892,
    0x24ea, 0x2156, 0x1dd6, 0x1a66, 0x170a, 0x13c0, 0x1086, 0x0d60, 0x0b0e, 0x0986, 0x0804, 0x0686,
    0x050a, 0x0394, 0x027e, 0x01c6, 0x013e, 0x0100, 0x0000,
];
const TH: [u32; 30] = [
    0x7800, 0x7000, 0x6800, 0x6000, 0x5800, 0x5000, 0x4800, 0x4000, 0x3c00, 0x3800, 0x3400, 0x3000,
    0x2c00, 0x2800, 0x2400, 0x2000, 0x1c00, 0x1800, 0x1400, 0x1000, 0x0e00, 0x0c00, 0x0a00, 0x0800,
    0x0600, 0x0400, 0x0300, 0x0200, 0x0180, 0x0001,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Context {
    lps: u8,
    total: u8,
    mps: bool,
}

impl Context {
    pub(crate) const fn new(lps: u8, total: u8) -> Self {
        Self {
            lps,
            total,
            mps: false,
        }
    }

    // Figures B.2 and B.3. Scale the estimate to the current interval and
    // allocate half of any shortfall below its leading power of two to MPS.
    fn split(self, range: u32) -> u32 {
        let shift = range.leading_zeros() - 16;
        let half = 0x8000 >> shift;
        let estimate = if self.total == 255 && self.lps == 1 {
            2
        } else {
            let prob = (u32::from(self.lps) << 16) / u32::from(self.total);
            AV[TH.partition_point(|&t| t >= prob)] >> shift
        };
        let mps = range - estimate;
        if mps < half {
            (mps + half) / 2
        } else {
            mps
        }
    }

    // Figure B.4. At minimum nonzero probability the counters freeze
    // until another less probable symbol occurs.
    fn update(&mut self, bit: bool) {
        let rare = bit != self.mps;
        if self.total == 255 {
            if self.lps == 1 && !rare {
                return;
            }
            self.total = 129;
            self.lps = self.lps.div_ceil(2);
        } else {
            self.total += 1;
        }
        self.lps += u8::from(rare);
        if self.lps > self.total / 2 {
            self.lps = self.total - self.lps;
            self.mps = !self.mps;
        }
    }
}

#[cfg(any(test, feature = "encode"))]
pub(crate) struct Encoder {
    range: u32,
    code: u32,
    bytes: Vec<u8>,
}

#[cfg(any(test, feature = "encode"))]
impl Encoder {
    pub(crate) fn new() -> Self {
        Self {
            range: FULL,
            code: 0,
            bytes: vec![0, 0],
        }
    }

    pub(crate) fn encode(&mut self, context: &mut Context, bit: bool) -> Result<(), CodecError> {
        let split = context.split(self.range);
        if bit == context.mps {
            self.range = split;
        } else {
            if split == self.range {
                return Err(CodecError::InvalidData(
                    "impossible JPEG-LS binary decision".into(),
                ));
            }
            self.code += split;
            self.range -= split;
        }
        context.update(bit);
        if self.range < 256 {
            self.emit();
            self.range *= RADIX;
        }
        Ok(())
    }

    // Figure B.5. The last two digits remain mutable. Carry propagation
    // stops at the second one, even if that turns FE FE into FF 00.
    fn emit(&mut self) {
        if self.code >= FULL {
            self.code -= FULL;
            let last = self.bytes.len() - 1;
            self.bytes[last] += 1;
            if self.bytes[last] == 255 {
                self.bytes[last] = 0;
                self.bytes[last - 1] += 1;
            }
        }
        self.bytes.push((self.code / RADIX) as u8);
        self.code = (self.code % RADIX) * RADIX;
    }

    #[cfg(feature = "encode")]
    pub(crate) fn restart(&mut self, marker: &[u8]) {
        self.emit();
        self.emit();
        self.bytes.extend_from_slice(marker);
        self.bytes.extend_from_slice(&[0, 0]);
        self.range = FULL;
        self.code = 0;
    }

    pub(crate) fn finish(mut self) -> Vec<u8> {
        self.emit();
        self.emit();
        self.bytes
    }
}

pub(crate) struct Decoder<'a> {
    range: u32,
    code: u32,
    data: &'a [u8],
    pos: usize,
}

impl<'a> Decoder<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Result<Self, CodecError> {
        let mut decoder = Self {
            range: FULL,
            code: 0,
            data,
            pos: 0,
        };
        if decoder.digit()? != 0 || decoder.digit()? != 0 {
            return Err(CodecError::InvalidData(
                "invalid JPEG-LS arithmetic prefix".into(),
            ));
        }
        decoder.code = decoder.digit()? * RADIX + decoder.digit()?;
        decoder.check_range()?;
        Ok(decoder)
    }

    fn check_range(&self) -> Result<(), CodecError> {
        if self.code >= self.range {
            return Err(CodecError::InvalidData(
                "JPEG-LS arithmetic code outside interval".into(),
            ));
        }
        Ok(())
    }

    fn digit(&mut self) -> Result<u32, CodecError> {
        let truncated = || CodecError::Truncated {
            offset: self.pos,
            context: "JPEG-LS arithmetic segment",
        };
        let byte = *self.data.get(self.pos).ok_or_else(truncated)?;
        if byte == 0xff {
            let next = *self.data.get(self.pos + 1).ok_or_else(truncated)?;
            if next != 0 {
                return Err(CodecError::Marker(0xff00 | u16::from(next)));
            }
        }
        self.pos += 1;
        Ok(u32::from(byte))
    }

    pub(crate) fn decode(&mut self, context: &mut Context) -> Result<bool, CodecError> {
        let split = context.split(self.range);
        let bit = if self.code < split {
            self.range = split;
            context.mps
        } else {
            self.code -= split;
            self.range -= split;
            !context.mps
        };
        context.update(bit);
        if self.range < 256 {
            self.code = self.code * RADIX + self.digit()?;
            self.range *= RADIX;
            self.check_range()?;
        }
        Ok(bit)
    }

    pub(crate) fn restart(&mut self, marker: [u8; 2]) -> Result<(), CodecError> {
        let mut reader = crate::bitstream::BitReader::new(&self.data[self.pos..]);
        reader.restart(u16::from_be_bytes(marker))?;
        self.resume(reader.pos())
    }

    /// Skip fill only for a floating NEAR marker. The outer parser needs
    /// the original start offset of a deferred height marker.
    pub(crate) fn near_marker(&mut self, rows: usize) -> Option<&'a [u8]> {
        let mut pos = self.pos;
        while self.data.get(pos..)?.starts_with(&[0xff, 0xff]) {
            pos += 1;
        }
        let marker = &self.data[pos..];
        let [0xff, 0xf8, 0, 9, 6, _, _, a, b, c, d, ..] = marker else {
            return None;
        };
        self.pos = pos;
        // Two radix digits of lookahead can expose the next marker early.
        let target = u32::from_be_bytes([*a, *b, *c, *d]) as usize;
        (target <= rows).then_some(marker)
    }

    pub(crate) fn resume(&mut self, skip: usize) -> Result<(), CodecError> {
        let offset = self.pos + skip;
        let next = Self::new(&self.data[offset..])?;
        self.range = next.range;
        self.code = next.code;
        self.pos = offset + next.pos;
        Ok(())
    }

    pub(crate) fn consumed(&self) -> usize {
        self.pos
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_decisions_and_termination() {
        // A first LPS starts at 255² - 0x7ab6 = 33611 = 131×255 + 206.
        for (bit, digits) in [(false, [0, 0, 0, 0]), (true, [0, 0, 131, 206])] {
            let mut encoder = Encoder::new();
            let mut ctx = Context::new(2, 4);
            encoder.encode(&mut ctx, bit).unwrap();
            assert_eq!(encoder.finish(), digits);
            let mut decoder = Decoder::new(&digits).unwrap();
            let mut read = Context::new(2, 4);
            assert_eq!(decoder.decode(&mut read).unwrap(), bit);
            assert_eq!(read, ctx);
            assert_eq!(decoder.consumed(), 4);
        }
    }

    #[test]
    fn context_switch_and_saturation() {
        let mut ctx = Context::new(2, 4);
        ctx.update(true);
        assert!(ctx.mps);
        assert_eq!((ctx.lps, ctx.total), (2, 5));
        for _ in 0..1000 {
            ctx.update(true);
        }
        assert_eq!((ctx.lps, ctx.total), (1, 255));
        assert_eq!(ctx.split(FULL), FULL - 2);
        ctx.update(false);
        assert_eq!((ctx.lps, ctx.total), (2, 129));
        let mut coder = Encoder::new();
        let mut certain = Context::new(0, 1);
        for _ in 0..256 {
            coder.encode(&mut certain, false).unwrap();
        }
        assert!(coder.encode(&mut certain, true).is_err());
        assert_eq!(coder.finish(), [0; 4]);
    }

    #[test]
    fn radix_carry_and_scan_boundary() {
        let mut encoder = Encoder::new();
        let initial = [Context::new(2, 4), Context::new(4, 8), Context::new(2, 4)];
        let mut write = initial;
        let mut state = 17u32;
        let decisions = (0..500_000).map(move |i| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let index = i % 3;
            let bit = match index {
                0 => state > u32::MAX / 2,
                1 => state > u32::MAX / 8,
                _ => i % 5000 == 0,
            };
            (index, bit)
        });
        for (index, bit) in decisions.clone() {
            encoder.encode(&mut write[index], bit).unwrap();
        }
        let mut data = encoder.finish();
        assert!(data.windows(2).any(|s| s == [0xff, 0]));
        assert!(data.windows(2).all(|s| s[0] != 0xff || s[1] == 0));
        let end = data.len();
        data.extend([0xff, 0xd0]);
        let mut decoder = Decoder::new(&data).unwrap();
        let mut read = initial;
        for (index, bit) in decisions {
            assert_eq!(decoder.decode(&mut read[index]).unwrap(), bit);
        }
        assert_eq!(read, write);
        assert_eq!(decoder.consumed(), end);
    }

    #[test]
    fn malformed_and_short_segments() {
        for n in 0..4 {
            assert!(Decoder::new(&[0; 4][..n]).is_err());
        }
        assert!(Decoder::new(&[1, 0, 0, 0]).is_err());
        assert!(Decoder::new(&[0, 0, 255, 0]).is_err());
        let mut decoder = Decoder::new(&[0, 0, 0, 0, 0xff, 0xd9]).unwrap();
        for _ in 0..16 {
            match decoder.decode(&mut Context::new(2, 4)) {
                Ok(false) => {}
                Err(CodecError::Marker(0xffd9)) => return,
                other => panic!("{other:?}"),
            }
        }
        panic!("read past the image marker");
    }
}
