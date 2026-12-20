//! Coefficient-domain insertion following jpegtran's drop geometry.
use super::coefficient_writer::{factors, max_factors};
use super::{validate_planes, DctPlane};
use crate::{jpeg_markers::Header, CodecError};

/// How to reconcile the two images' quantization tables.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InsertMode {
    /// Preserve dequantized coefficients using a per-frequency common divisor.
    #[default]
    Exact,
    /// Keep the destination tables and round inserted coefficients to nearest,
    /// with halfway cases rounded away from zero.
    Requantize,
}

fn invalid() -> CodecError {
    CodecError::InvalidData("incompatible JPEG insertion geometry or coefficient overflow".into())
}

fn span(
    origin: u16,
    size: u16,
    limit: u16,
    step: usize,
) -> Result<std::ops::Range<usize>, CodecError> {
    let end = origin
        .checked_add(size)
        .filter(|&v| v <= limit)
        .ok_or_else(invalid)?;
    let last = if end == limit {
        usize::from(end).div_ceil(step)
    } else {
        usize::from(end) / step
    };
    Ok(usize::from(origin).div_ceil(step)..last)
}

fn gcd(mut a: u16, mut b: u16) -> u16 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

fn rescale(value: i32, from: u16, to: u16) -> Result<i32, CodecError> {
    let v = i64::from(value) * i64::from(from);
    let q = i64::from(to);
    i32::try_from((v + v.signum() * (q / 2)) / q).map_err(|_| invalid())
}

/// Insert the top-left blocks of another JPEG at a pixel origin, without IDCT.
///
/// The source rectangle must fit. Its origin rounds inward to the next
/// destination MCU boundary. Only whole MCUs fit unless the rectangle ends
/// at the right or bottom image edge. An empty effective region is a no-op.
/// Components match by position and relative sampling. Missing components
/// become zero coefficients (neutral chroma), and excess ones are ignored.
/// On error the destination is unchanged. The resulting coefficients may
/// still exceed the entropy coding limits of a particular JPEG process.
pub fn insert_coefficients(
    header: &Header,
    planes: &mut [DctPlane],
    source: &Header,
    src: &[DctPlane],
    origin: (u16, u16),
    mode: InsertMode,
) -> Result<(), CodecError> {
    validate_planes(header, planes)?;
    validate_planes(source, src)?;
    if source.precision != header.precision {
        return Err(invalid());
    }
    let (mx, my) = max_factors(header);
    let (sx, sy) = max_factors(source);
    let x = span(origin.0, source.width, header.width, 8 * mx)?;
    let y = span(origin.1, source.height, header.height, 8 * my)?;
    if x.is_empty() || y.is_empty() {
        return Ok(());
    }
    for (c, s) in header.components.iter().zip(&source.components) {
        let (h, v) = factors(header, c);
        let (sh, sv) = factors(source, s);
        if h * sx != sh * mx || v * sy != sv * my {
            return Err(invalid());
        }
    }

    // Preflight the exact output before writing any component, without
    // allocating a second image or rejecting overwritten destination blocks.
    for write in [false, true] {
        for (i, (c, p)) in header.components.iter().zip(planes.iter_mut()).enumerate() {
            let mut q = p.quantization;
            let input = src.get(i);
            if let (InsertMode::Exact, Some(s)) = (mode, input) {
                for (v, other) in q.iter_mut().zip(s.quantization) {
                    *v = gcd(*v, other);
                }
            }
            let (h, v) = factors(header, c);
            let stride = p.width.div_ceil(8);
            let left = x.start * h;
            let top = y.start * v;
            let right = (x.end * h).min(stride);
            let bottom = (y.end * v).min(p.height.div_ceil(8));
            let changed = q != p.quantization;
            for (row, line) in p.blocks.chunks_exact_mut(stride).enumerate() {
                let inside = row >= top && row < bottom;
                if !inside && !changed {
                    continue;
                }
                for (col, block) in line.iter_mut().enumerate() {
                    let (values, old) = if inside && col >= left && col < right {
                        let Some(s) = input else {
                            if write {
                                *block = [0; 64];
                            }
                            continue;
                        };
                        let idx = (row - top) * s.width.div_ceil(8) + col - left;
                        (&s.blocks[idx], &s.quantization)
                    } else if changed {
                        (&*block, &p.quantization)
                    } else {
                        continue;
                    };
                    let mut next = *values;
                    if old != &q {
                        for k in 0..64 {
                            next[k] = rescale(next[k], old[k], q[k])?;
                        }
                    }
                    if write {
                        *block = next;
                    }
                }
            }
            if write {
                p.quantization = q;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jpeg_markers::Component;

    fn gray(width: u16, q: u16, dc: i32) -> (Header, [DctPlane; 1]) {
        let header = Header {
            marker: 0xc1,
            width,
            height: 8,
            precision: 8,
            components: vec![Component {
                id: 1,
                horizontal_sampling: 1,
                vertical_sampling: 1,
                quantization_table: 0,
            }],
        };
        let mut block = [0; 64];
        block[0] = dc;
        let plane = DctPlane {
            id: 1,
            width: width.into(),
            height: 8,
            quantization: [q; 64],
            blocks: vec![block; usize::from(width).div_ceil(8)],
        };
        (header, [plane])
    }

    #[test]
    fn unaligned_origin_and_partial_edge() {
        let (header, mut planes) = gray(19, 6, 2);
        let (source, mut src) = gray(16, 4, -3);
        src[0].blocks[1][0] = 5;
        insert_coefficients(
            &header,
            &mut planes,
            &source,
            &src,
            (3, 0),
            InsertMode::Exact,
        )
        .unwrap();
        assert_eq!(planes[0].quantization, [2; 64]);
        assert_eq!(
            planes[0].blocks.iter().map(|b| b[0]).collect::<Vec<_>>(),
            [6, -6, 10]
        );
    }

    #[test]
    fn requantize_rounds_both_signs() {
        let (header, mut planes) = gray(16, 6, 2);
        let (source, mut src) = gray(16, 3, -3);
        src[0].blocks[1][0] = 3;
        insert_coefficients(
            &header,
            &mut planes,
            &source,
            &src,
            (0, 0),
            InsertMode::Requantize,
        )
        .unwrap();
        assert_eq!(planes[0].quantization, [6; 64]);
        assert_eq!(planes[0].blocks[0][0], -2);
        assert_eq!(planes[0].blocks[1][0], 2);
    }

    #[test]
    fn overflow_does_not_change_earlier_blocks() {
        let (header, mut planes) = gray(16, 6, i32::MAX);
        let (source, src) = gray(8, 5, 1);
        for x in [0, u16::MAX] {
            assert!(insert_coefficients(
                &header,
                &mut planes,
                &source,
                &src,
                (x, 0),
                InsertMode::Exact
            )
            .is_err());
            assert_eq!(planes, gray(16, 6, i32::MAX).1);
        }
    }
}
