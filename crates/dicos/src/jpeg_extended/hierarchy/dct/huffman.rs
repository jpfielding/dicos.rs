//! T.81 F.2 and G.1, including EOB runs spanning blocks.
use super::{invalid, Band, Block, Channel, Result};

struct Codes {
    first: [u32; 16],
    offset: [usize; 16],
    count: [u8; 16],
    symbols: Vec<u8>,
}

#[derive(Default)]
pub(super) struct Tables([Option<Codes>; 8]);

impl Tables {
    pub(super) fn define(&mut self, mut data: &[u8]) -> Result<()> {
        while !data.is_empty() {
            if data.len() < 17 || data[0] & 0xec != 0 {
                return Err(invalid());
            }
            let slot = usize::from((data[0] >> 4) * 4 + (data[0] & 3));
            let mut first = [0; 16];
            let mut offset = [0; 16];
            let mut code = 0;
            let mut total = 0;
            for (i, &count) in data[1..17].iter().enumerate() {
                first[i] = code;
                offset[i] = total;
                total += usize::from(count);
                code += u32::from(count);
                if code >= 1 << (i + 1) {
                    return Err(invalid());
                }
                code *= 2;
            }
            if total == 0 || total > 256 || data.len() < 17 + total {
                return Err(invalid());
            }
            self.0[slot] = Some(Codes {
                first,
                offset,
                count: data[1..17].try_into().map_err(|_| invalid())?,
                symbols: data[17..17 + total].to_vec(),
            });
            data = &data[17 + total..];
        }
        Ok(())
    }
}

pub(super) struct Decoder<'a> {
    tables: &'a Tables,
    bytes: &'a [u8],
    byte: u8,
    left: u8,
    eob: usize,
}

impl<'a> Decoder<'a> {
    pub(super) fn new(bytes: &'a [u8], tables: &'a Tables) -> Self {
        Self {
            tables,
            bytes,
            byte: 0,
            left: 0,
            eob: 0,
        }
    }
    pub(super) fn finish(&self) -> Result<()> {
        if self.eob != 0 || !self.bytes.is_empty() {
            return Err(invalid());
        }
        Ok(())
    }
    fn bit(&mut self) -> Result<u8> {
        if self.left == 0 {
            let (&byte, rest) = self.bytes.split_first().ok_or_else(invalid)?;
            self.byte = byte;
            self.left = 8;
            self.bytes = if byte == 255 {
                rest.strip_prefix(&[0]).ok_or_else(invalid)?
            } else {
                rest
            };
        }
        self.left -= 1;
        Ok((self.byte >> self.left) & 1)
    }
    fn bits(&mut self, size: u8) -> Result<i32> {
        let mut value = 0;
        for _ in 0..size {
            value = value * 2 + i32::from(self.bit()?);
        }
        Ok(value)
    }
    fn signed(&mut self, size: u8) -> Result<i32> {
        if size > 15 {
            return Err(invalid());
        }
        if size == 0 {
            return Ok(0);
        }
        let value = self.bits(size)?;
        Ok(if value < 1 << (size - 1) {
            value + 1 - (1 << size)
        } else {
            value
        })
    }
    fn symbol(&mut self, slot: usize) -> Result<u8> {
        let t = self.tables.0[slot].as_ref().ok_or_else(invalid)?;
        let mut code = 0;
        for i in 0..16 {
            code = 2 * code + u32::from(self.bit()?);
            let delta = code.wrapping_sub(t.first[i]);
            if delta < u32::from(t.count[i]) {
                return Ok(t.symbols[t.offset[i] + delta as usize]);
            }
        }
        Err(invalid())
    }
    fn refine(&mut self, value: &mut i32, bit: i32) -> Result<()> {
        if *value != 0 && self.bit()? != 0 {
            *value += value.signum() * bit;
        }
        Ok(())
    }
    pub(super) fn block(&mut self, b: &mut Block, c: Channel, band: Band) -> Result<()> {
        if band.start == 0 {
            if band.refine {
                b[0] |= i32::from(self.bit()?) << band.low;
            } else {
                let s = self.symbol(c.dc)?;
                b[0] = self.signed(s)? << band.low;
            }
        }
        let mut k = band.start.max(1);
        let step = 1 << band.low;
        while k <= band.end {
            if self.eob != 0 {
                if band.refine {
                    for v in &mut b[k..=band.end] {
                        self.refine(v, step)?;
                    }
                }
                self.eob -= 1;
                break;
            }
            let rs = self.symbol(4 + c.ac)?;
            let (r, s) = (rs >> 4, rs & 15);
            if s == 0 && r != 15 {
                if band.start == 0 && r != 0 {
                    return Err(invalid());
                }
                self.eob = (1 << r) + self.bits(r)? as usize;
                continue;
            }
            if band.refine && s > 1 {
                return Err(invalid());
            }
            let value = self.signed(s)? << band.low;
            let mut skip = r;
            loop {
                if k > band.end {
                    return Err(invalid());
                }
                let v = &mut b[k];
                k += 1;
                if *v != 0 {
                    self.refine(v, step)?;
                } else if skip == 0 {
                    *v = value;
                    break;
                } else {
                    skip -= 1;
                }
            }
        }
        Ok(())
    }
}
