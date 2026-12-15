//! T.814 §§7.4–7.5, Annex F.4. A refinement segment contains two
//! least-significant-bit-first streams read from opposite ends.

#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    partial: u8,
    count: u8,
}

impl Bits {
    fn push(&mut self, bit: bool, reverse: bool) {
        self.partial |= u8::from(bit) << self.count;
        self.count += 1;
        // SigProp stuffs after FF. MagRef avoids FF before a byte above
        // 8F, treating the end of the segment as a virtual FF.
        let stuff = if reverse {
            self.partial == 0x7f && self.bytes.last().copied().unwrap_or(0xff) > 0x8f
        } else {
            self.count == 7 && self.bytes.last() == Some(&0xff)
        };
        if self.count == 8 || stuff {
            self.bytes.push(self.partial);
            self.partial = 0;
            self.count = 0;
        }
    }

    fn join(mut self, mr: Self) -> Vec<u8> {
        // Pad each stream independently. A terminal FF in the forward
        // stream needs a stuffed zero even when it ended on a byte boundary.
        if self.count > 0 || self.bytes.last() == Some(&0xff) {
            self.bytes.push(self.partial);
        }
        if mr.count > 0 {
            self.bytes.push(mr.partial);
        }
        self.bytes.extend(mr.bytes.into_iter().rev());
        self.bytes
    }
}

/// Refine a cleanup that discarded one low bit. Newly significant samples
/// must be reachable from the cleanup or earlier samples in the stripe scan.
/// Otherwise a fresh cleanup is required to preserve the exact coefficients.
pub(super) fn encode(coeffs: &[i128], w: usize, h: usize, causal: bool) -> Option<Vec<u8>> {
    let mut significant: Vec<_> = coeffs.iter().map(|v| v.unsigned_abs() >= 2).collect();
    let mut sp = Bits::default();
    let mut mr = Bits::default();
    for stripe in (0..h).step_by(4) {
        let bottom = (stripe + 4).min(h);
        let limit = if causal { bottom } else { h };
        for left in (0..w).step_by(4) {
            let mut signs = [false; 16];
            let mut count = 0;
            for x in left..(left + 4).min(w) {
                for y in stripe..bottom {
                    let i = y * w + x;
                    let v = coeffs[i];
                    if significant[i] {
                        mr.push(v & 1 != 0, true);
                        continue;
                    }
                    let adjacent = (y.saturating_sub(1)..(y + 2).min(limit)).any(|row| {
                        let start = row * w;
                        significant[start + x.saturating_sub(1)..start + (x + 2).min(w)]
                            .contains(&true)
                    });
                    if adjacent {
                        sp.push(v != 0, false);
                        if v != 0 {
                            significant[i] = true;
                            signs[count] = v < 0;
                            count += 1;
                        }
                    } else if v != 0 {
                        return None;
                    }
                }
            }
            // Each four-column group emits all magnitudes before signs.
            for &sign in &signs[..count] {
                sp.push(sign, false);
            }
        }
    }
    let bytes = sp.join(mr);
    (1..2047).contains(&bytes.len()).then_some(bytes)
}
