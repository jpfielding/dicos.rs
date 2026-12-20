//! Arithmetic coding of non-differential DCT scans (T.81 Annexes D, F and G).
use super::{hierarchy::dct::arithmetic::TRANSITIONS, DctPlane};
use crate::{jpeg_markers::Header, CodecError};
use oxiarc_jpeg::tables::ZIGZAG_TO_NATURAL;

/// JPEG DAC conditioning values for one pair of DC and AC slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArithmeticConditioning {
    /// Lower DC exponent L, at most U.
    pub dc_lower: u8,
    /// Upper DC exponent U, at most 15.
    pub dc_upper: u8,
    /// Last spectral index using the low-frequency AC context, 0 through 63.
    pub ac_k: u8,
}

impl Default for ArithmeticConditioning {
    fn default() -> Self {
        Self {
            dc_lower: 0,
            dc_upper: 1,
            ac_k: 5,
        }
    }
}

/// Arithmetic conditioning and statistics destinations for a DCT frame.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComponentConditioning {
    /// Each index supplies DC bounds and an independent AC threshold.
    pub slots: [ArithmeticConditioning; 4],
    /// One (DC, AC) pair per plane in frame order. Empty selects slot zero
    /// for both classes on all planes. A shared slot shares statistics.
    pub selectors: Vec<(u8, u8)>,
}

struct Qm {
    range: u32,
    low: u32,
    pending: u32,
    bytes: Vec<u8>,
}

impl Qm {
    fn new() -> Self {
        Self {
            range: 65536,
            low: 0,
            pending: 0,
            bytes: Vec::new(),
        }
    }

    // Keep unstuffed bytes until all carries have been resolved.
    fn flush_byte(&mut self) {
        if self.low >= 1 << 24 {
            for byte in self.bytes.iter_mut().rev() {
                *byte = byte.wrapping_add(1);
                if *byte != 0 {
                    break;
                }
            }
        }
        self.bytes.push((self.low >> 16) as u8);
        self.low &= 65535;
    }

    fn decision(&mut self, state: &mut u8, bit: bool) {
        let (qe, mps, lps) = TRANSITIONS[usize::from(*state & 127)];
        let split = self.range - u32::from(qe);
        let uncommon = bit != (*state >= 128);
        if uncommon ^ (split < u32::from(qe)) {
            self.low += split;
            self.range = u32::from(qe);
        } else {
            self.range = split;
        }
        if self.range < 32768 {
            *state = (*state & 128) ^ if uncommon { lps } else { mps };
            while self.range < 32768 {
                self.low *= 2;
                self.range *= 2;
                self.pending += 1;
                if self.pending == 8 {
                    self.flush_byte();
                    self.pending = 0;
                }
            }
        }
    }

    fn fixed(&mut self, bit: bool) {
        self.decision(&mut 113, bit);
    }

    fn finish(&mut self, out: &mut Vec<u8>) {
        // Select a multiple of 32768 in the final interval. The decoder
        // supplies zero bits after the marker, so trailing zeros are free.
        self.low = self.low.next_multiple_of(32768);
        if self.pending != 0 {
            self.low <<= 8 - self.pending;
            self.flush_byte();
        }
        self.low <<= 8;
        self.flush_byte();
        while self.bytes.last() == Some(&0) {
            self.bytes.pop();
        }
        for byte in self.bytes.drain(..) {
            out.push(byte);
            if byte == 255 {
                out.push(0);
            }
        }
        self.low = 0;
        self.pending = 0;
        self.range = 65536;
    }

    // Encode magnitude minus one. DC and AC have different contexts for
    // the first unary decisions. The suffix shares a bin for each length.
    fn magnitude(&mut self, bins: &mut [u8], start: usize, ac: Option<usize>, value: u32) -> u32 {
        let m = value - 1;
        self.decision(&mut bins[start], m != 0);
        if m == 0 {
            return 0;
        }
        let (mut idx, mut leading) = if let Some(base) = ac {
            self.decision(&mut bins[start], m >= 2);
            if m == 1 {
                return 1;
            }
            (base, 2)
        } else {
            (20, 1)
        };
        while m >= 2 * leading {
            self.decision(&mut bins[idx], true);
            idx += 1;
            leading *= 2;
        }
        self.decision(&mut bins[idx], false);
        let mut bit = leading / 2;
        while bit != 0 {
            self.decision(&mut bins[idx + 14], m & bit != 0);
            bit /= 2;
        }
        leading
    }

    fn dc(
        &mut self,
        bins: &mut [u8; 64],
        ctx: usize,
        diff: i32,
        conditioning: ArithmeticConditioning,
    ) -> usize {
        self.decision(&mut bins[ctx], diff != 0);
        if diff == 0 {
            return 0;
        }
        let neg = diff < 0;
        self.decision(&mut bins[ctx + 1], neg);
        let m = self.magnitude(bins, ctx + 2 + usize::from(neg), None, diff.unsigned_abs());
        let lower = (1u32 << conditioning.dc_lower) >> 1;
        let upper = (1u32 << conditioning.dc_upper) >> 1;
        if m < lower {
            return 0;
        }
        (if m > upper { 12 } else { 4 }) + 4 * usize::from(neg)
    }

    fn ac(
        &mut self,
        bins: &mut [u8; 256],
        block: &[i32; 64],
        precision: u8,
        scan: &super::ScanSpec,
        ac_k: u8,
    ) -> Result<(), CodecError> {
        let refining = scan.approx_high != 0;
        let low = scan.approx_low;
        let start = usize::from(scan.spectral_start.max(1));
        let band = &ZIGZAG_TO_NATURAL[..=usize::from(scan.spectral_end)];
        // During refinement the decoder knows the last previously
        // significant coefficient. No EOB decision occurs before it.
        let old_last = if refining {
            band.iter()
                .rposition(|&i| block[i].unsigned_abs() >> scan.approx_high != 0)
                .unwrap_or(0)
        } else {
            0
        };
        let last = band
            .iter()
            .rposition(|&i| block[i].unsigned_abs() >> low != 0)
            .unwrap_or(0);
        let mut eob = true;
        for (k, &i) in band.iter().enumerate().skip(start) {
            let ctx = 3 * (k - 1);
            if eob && k > old_last {
                self.decision(&mut bins[ctx], k > last);
                if k > last {
                    break;
                }
            }
            let v = block[i];
            if v.unsigned_abs() >= 1 << (precision + 2) {
                return Err(invalid());
            }
            let magnitude = v.unsigned_abs() >> low;
            eob = magnitude != 0;
            if refining && magnitude >= 2 {
                self.decision(&mut bins[ctx + 2], magnitude & 1 != 0);
                continue;
            }
            self.decision(&mut bins[ctx + 1], magnitude != 0);
            if magnitude != 0 {
                self.fixed(v < 0);
                if refining {
                    continue;
                }
                self.magnitude(
                    bins,
                    ctx + 2,
                    Some(if k <= usize::from(ac_k) { 189 } else { 217 }),
                    magnitude,
                );
            }
        }
        Ok(())
    }
}

fn invalid() -> CodecError {
    CodecError::InvalidData("JPEG arithmetic coefficient exceeds coding range".into())
}

pub(super) fn write_scans(
    out: &mut Vec<u8>,
    header: &Header,
    planes: &[DctPlane],
    scans: &[super::ScanSpec],
    mut restarts: super::schedule::Restarts,
    tables: &ComponentConditioning,
) -> Result<(), CodecError> {
    let selectors = if tables.selectors.is_empty() {
        &[(0, 0); 4][..planes.len()]
    } else {
        tables.selectors.as_slice()
    };
    if selectors.len() != planes.len() || selectors.iter().any(|&(d, a)| d > 3 || a > 3) {
        return Err(CodecError::InvalidData(
            "invalid JPEG arithmetic selectors".into(),
        ));
    }
    let start = out.len();
    out.extend([255, 204, 0, 0]);
    for (
        i,
        &ArithmeticConditioning {
            dc_lower,
            dc_upper,
            ac_k,
        },
    ) in tables.slots.iter().enumerate()
    {
        if dc_lower > dc_upper || dc_upper > 15 || ac_k > 63 {
            return Err(CodecError::InvalidData(
                "invalid JPEG arithmetic conditioning".into(),
            ));
        }
        let i = i as u8;
        if selectors.iter().any(|&(d, _)| d == i) {
            out.extend([i, dc_upper << 4 | dc_lower]);
        }
        if selectors.iter().any(|&(_, a)| a == i) {
            out.extend([0x10 | i, ac_k]);
        }
    }
    out[start + 3] = (out.len() - start - 2) as u8;
    for scan in scans {
        let restart = restarts.begin(out, header, planes, scan);
        super::schedule::sos(out, planes, scan, selectors);
        let mut qm = Qm::new();
        let mut dc = [[0; 64]; 4];
        let mut ac = [[0; 256]; 4];
        let mut prev = [0; 4];
        let mut ctx = [0; 4];
        super::schedule::walk(header, planes, scan, restart, |component, block, rst| {
            if let Some(marker) = rst {
                qm.finish(out);
                out.extend([255, marker]);
                dc.fill([0; 64]);
                ac.fill([0; 256]);
                prev.fill(0);
                ctx.fill(0);
            }
            let (d, a) = selectors[component];
            if scan.spectral_start == 0 {
                let value = block.map_or(prev[component], |b| b[0]);
                if scan.approx_high != 0 {
                    qm.fixed((value >> scan.approx_low) & 1 != 0);
                } else {
                    let diff = (value >> scan.approx_low)
                        .checked_sub(prev[component] >> scan.approx_low)
                        .ok_or_else(invalid)?;
                    if diff.unsigned_abs() >= 1 << (header.precision + 3) {
                        return Err(invalid());
                    }
                    ctx[component] = qm.dc(
                        &mut dc[d as usize],
                        ctx[component],
                        diff,
                        tables.slots[d as usize],
                    );
                }
                prev[component] = value;
            }
            if scan.spectral_end != 0 {
                qm.ac(
                    &mut ac[a as usize],
                    block.unwrap_or(&[0; 64]),
                    header.precision,
                    scan,
                    tables.slots[a as usize].ac_k,
                )?;
            }
            Ok(())
        })?;
        qm.finish(out);
    }
    Ok(())
}

#[cfg(all(test, feature = "jpeg-extended"))]
mod tests {
    use crate::{
        jpeg_extended::{read_coefficients, CoefficientCoding::*, DctPlane},
        jpeg_markers::{visit_scans, Component, Header},
    };
    #[test]
    fn split_and_merge_refinement_bands_across_restarts() {
        use crate::{
            jpeg_extended::{encode_rgb, Color, ScanSpec},
            jpeg_markers::read_header,
            RgbImage,
        };
        let image = RgbImage::from_data(
            59,
            37,
            (0..59 * 37u16)
                .map(|i| [i % 256, i * 7 % 256, i * 13 % 256])
                .collect(),
        )
        .unwrap();
        let source = encode_rgb(&image, 8, 95, Color::Ycbcr420).unwrap();
        let header = read_header(&source).unwrap();
        let planes = read_coefficients(&source).unwrap();
        let mut scans = vec![
            ScanSpec::dc(vec![0, 1, 2], 0, 2),
            ScanSpec::dc(vec![0], 2, 1),
            ScanSpec::dc(vec![1, 2], 2, 1),
            ScanSpec::dc(vec![0, 1, 2], 1, 0),
        ];
        for c in 0..3 {
            scans.extend([
                ScanSpec::ac(c, 1, 5, 0, 2),
                ScanSpec::ac(c, 6, 63, 0, 2),
                ScanSpec::ac(c, 1, 63, 2, 1),
                ScanSpec::ac(c, 1, 16, 1, 0),
                ScanSpec::ac(c, 17, 63, 1, 0),
            ]);
        }
        let frame = ProgressiveArithmetic
            .write_with_options(&header, &planes, Some(&scans), 2)
            .unwrap();
        assert!(read_coefficients(&frame).unwrap() == planes);
    }

    #[test]
    fn arithmetic_limits_and_refinement() {
        for precision in [8, 12] {
            let header = Header {
                width: 256,
                height: 64,
                precision,
                marker: 0xc9,
                components: vec![Component {
                    id: 1,
                    horizontal_sampling: 1,
                    vertical_sampling: 1,
                    quantization_table: 0,
                }],
            };
            let limit = 1i32 << (precision + 2);
            let mut planes = [DctPlane {
                id: 1,
                width: 256,
                height: 64,
                quantization: [1; 64],
                blocks: vec![[0; 64]; 256],
            }];
            let mut seed = 7u32;
            for (i, b) in planes[0].blocks.iter_mut().enumerate().skip(1) {
                for v in b.iter_mut() {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    *v = match seed >> 29 {
                        0 => 1,
                        1 => -1,
                        2 => 0,
                        3 => limit - 1,
                        4 => 1 - limit,
                        _ => seed as i32 % limit,
                    };
                }
                b[0] = if i % 2 == 1 { -limit } else { limit - 1 };
            }
            for coding in [Arithmetic, SpectralArithmetic, ProgressiveArithmetic] {
                let bytes = coding.write(&header, &planes).unwrap();
                let mut ac_refines = false;
                visit_scans(&bytes, |scan| {
                    ac_refines |= scan.spectral_start > 0 && scan.approximation_high > 0
                })
                .unwrap();
                assert_eq!(ac_refines, matches!(coding, ProgressiveArithmetic));
                assert!(read_coefficients(&bytes).unwrap() == planes);
            }
            planes[0].blocks[0][63] = limit;
            assert!(ProgressiveArithmetic.write(&header, &planes).is_err());
        }
    }
}
