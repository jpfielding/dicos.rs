//! Scan history and MCU traversal shared by coefficient encoders.
use super::{
    coefficient_writer::{factors, max_factors},
    CoefficientCoding, DctPlane, ScanSpec,
};
use crate::{jpeg_markers::Header, CodecError};

fn units(header: &Header, components: &[usize]) -> usize {
    components
        .iter()
        .map(|&i| {
            let (h, v) = factors(header, &header.components[i]);
            h * v
        })
        .sum()
}

pub(super) fn defaults(header: &Header, coding: CoefficientCoding) -> Vec<ScanSpec> {
    use CoefficientCoding::*;
    let ids: Vec<_> = (0..header.components.len()).collect();
    if matches!(coding, Sequential | Arithmetic) {
        let group = if coding == Sequential && units(header, &ids) <= 10 {
            ids.len()
        } else {
            1
        };
        return ids
            .chunks(group)
            .map(|chunk| ScanSpec {
                spectral_end: 63,
                ..ScanSpec::dc(chunk.to_vec(), 0, 0)
            })
            .collect();
    }
    let refine = matches!(coding, Progressive | ProgressiveArithmetic);
    let low = u8::from(refine);
    let mut scans = Vec::new();
    for i in ids {
        scans.push(ScanSpec::dc(vec![i], 0, low));
        scans.push(ScanSpec::ac(i, 1, 63, 0, low));
        if refine {
            scans.push(ScanSpec::dc(vec![i], 1, 0));
            scans.push(ScanSpec::ac(i, 1, 63, 1, 0));
        }
    }
    scans
}

// A coefficient rewrite must transmit every bit of every band. A scan
// may combine bands previously sent separately at the same approximation.
pub(super) fn validate(
    header: &Header,
    coding: CoefficientCoding,
    scans: &[ScanSpec],
    require_complete: bool,
) -> Result<(), CodecError> {
    use CoefficientCoding::*;
    let sequential = matches!(coding, Sequential | Arithmetic);
    let invalid = || CodecError::InvalidData("invalid JPEG coefficient scan schedule".into());
    if scans.is_empty() || scans.len() > super::MAX_PROGRESSIVE_SCANS {
        return Err(invalid());
    }
    let mut history = [[u8::MAX; 64]; 4];
    let mut refined = false;
    for scan in scans {
        let (ss, se) = (scan.spectral_start, scan.spectral_end);
        let (ah, al) = (scan.approx_high, scan.approx_low);
        let ids = &scan.components;
        if ids.is_empty()
            || ids.len() > header.components.len()
            || ids.iter().any(|&i| i >= header.components.len())
            || ids.windows(2).any(|p| p[0] >= p[1])
            || (ids.len() > 1 && units(header, ids) > 10)
            || ss > se
            || se > 63
            || ah > 13
            || al > 13
            || (ah != 0 && ah != al + 1)
            || if sequential {
                (ss, se, ah, al) != (0, 63, 0, 0)
            } else if ss == 0 {
                se != 0
            } else {
                ids.len() != 1
            }
        {
            return Err(invalid());
        }
        refined |= ah != 0;
        for &i in ids {
            if ss != 0 && history[i][0] == u8::MAX {
                return Err(invalid());
            }
            let expected = if ah == 0 { u8::MAX } else { ah };
            for prev in &mut history[i][usize::from(ss)..=usize::from(se)] {
                if *prev != expected {
                    return Err(invalid());
                }
                *prev = al;
            }
        }
    }
    // Pixel encoders may deliberately omit high frequencies or low bits.
    // Every component still needs an initial DC scan.
    let components = &history[..header.components.len()];
    if refined != matches!(coding, Progressive | ProgressiveArithmetic)
        || components.iter().any(|band| band[0] == u8::MAX)
        || (require_complete && components.iter().flatten().any(|&al| al != 0))
    {
        return Err(CodecError::InvalidData(
            "incomplete coefficient schedule or incompatible JPEG process".into(),
        ));
    }
    Ok(())
}

pub(super) fn sos(out: &mut Vec<u8>, planes: &[DctPlane], scan: &ScanSpec, selectors: &[(u8, u8)]) {
    let n = scan.components.len() as u8;
    out.extend([255, 218, 0, 6 + 2 * n, n]);
    for &i in &scan.components {
        let (dc, ac) = selectors[i];
        // Unused destinations in progressive scans must be zero.
        let dc = if scan.spectral_start == 0 && scan.approx_high == 0 {
            dc
        } else {
            0
        };
        let ac = if scan.spectral_end != 0 { ac } else { 0 };
        out.extend([planes[i].id, dc << 4 | ac]);
    }
    out.extend([
        scan.spectral_start,
        scan.spectral_end,
        scan.approx_high << 4 | scan.approx_low,
    ]);
}

// A single-component scan has one block per MCU, even for a sampled plane.
// Interleaved scans use the whole frame grid, including partial edge MCUs.
pub(super) fn walk(
    header: &Header,
    planes: &[DctPlane],
    scan: &ScanSpec,
    restart: u16,
    mut visit: impl FnMut(usize, Option<&[i32; 64]>, Option<u8>) -> Result<(), CodecError>,
) -> Result<(), CodecError> {
    let mut countdown = restart;
    let mut marker = 0xd0;
    let mut boundary = || {
        if restart == 0 {
            return None;
        }
        if countdown == 0 {
            countdown = restart - 1;
            let code = marker;
            marker = 0xd0 | ((marker + 1) & 7);
            Some(code)
        } else {
            countdown -= 1;
            None
        }
    };
    if let [i] = scan.components[..] {
        for block in &planes[i].blocks {
            visit(i, Some(block), boundary())?;
        }
        return Ok(());
    }
    let (mx, my) = max_factors(header);
    for y in 0..usize::from(header.height).div_ceil(8 * my) {
        for x in 0..usize::from(header.width).div_ceil(8 * mx) {
            let mut rst = boundary();
            for &i in &scan.components {
                let plane = &planes[i];
                let (h, v) = factors(header, &header.components[i]);
                let stride = plane.width.div_ceil(8);
                for row in y * v..(y + 1) * v {
                    for col in x * h..(x + 1) * h {
                        let block = if col < stride {
                            plane.blocks.get(row * stride + col)
                        } else {
                            None
                        };
                        visit(i, block, rst.take())?;
                    }
                }
            }
        }
    }
    Ok(())
}

#[test]
fn maximal_progressive_schedule_roundtrips() {
    use crate::jpeg_extended::read_coefficients_with_scan_limit;
    use crate::jpeg_markers::Component;

    let header = Header {
        marker: 0xc2,
        width: 8,
        height: 8,
        precision: 12,
        components: (1..=4)
            .map(|id| Component {
                id,
                horizontal_sampling: 1,
                vertical_sampling: 1,
                quantization_table: 0,
            })
            .collect(),
    };
    let planes: Vec<_> = (1..=4)
        .map(|id| DctPlane {
            id,
            width: 8,
            height: 8,
            quantization: [1; 64],
            blocks: vec![[i32::from(id); 64]],
        })
        .collect();
    // Transmit each component, coefficient and bit plane independently.
    let mut scans = Vec::new();
    for i in 0..4 {
        for low in (0..=13).rev() {
            let high = if low == 13 { 0 } else { low + 1 };
            scans.push(ScanSpec::dc(vec![i], high, low));
            scans.extend((1..=63).map(|k| ScanSpec::ac(i, k, k, high, low)));
        }
    }
    assert_eq!(scans.len(), super::MAX_PROGRESSIVE_SCANS);
    for coding in [
        CoefficientCoding::Progressive,
        CoefficientCoding::ProgressiveArithmetic,
    ] {
        let encoded = coding
            .write_with_options(&header, &planes, Some(&scans), 0)
            .unwrap();
        assert_eq!(
            read_coefficients_with_scan_limit(&encoded, 0).unwrap(),
            planes
        );
    }
}

pub(super) struct Restarts {
    rows: u16,
    current: u16,
}

impl Restarts {
    pub(super) fn new(current: u16, rows: u16) -> Result<Self, CodecError> {
        if current != 0 && rows != 0 {
            return Err(CodecError::InvalidData(
                "choose JPEG restart rows or MCUs, not both".into(),
            ));
        }
        Ok(Self { rows, current })
    }

    pub(super) fn interval(&self, header: &Header, planes: &[DctPlane], scan: &ScanSpec) -> u16 {
        if self.rows == 0 {
            return self.current;
        }
        let columns = if let [i] = scan.components[..] {
            planes[i].width.div_ceil(8)
        } else {
            usize::from(header.width).div_ceil(8 * max_factors(header).0)
        };
        self.rows.saturating_mul(columns as u16)
    }

    pub(super) fn begin(
        &mut self,
        out: &mut Vec<u8>,
        header: &Header,
        planes: &[DctPlane],
        scan: &ScanSpec,
    ) -> u16 {
        let interval = self.interval(header, planes, scan);
        if self.current != interval {
            super::coefficient_writer::segment(out, 0xdd, &interval.to_be_bytes());
            self.current = interval;
        }
        interval
    }
}
