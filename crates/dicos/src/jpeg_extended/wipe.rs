use super::coefficient_writer::{factors, max_factors};
use super::{validate_planes, DctCrop, DctFill, DctPlane};
use crate::{jpeg_markers::Header, CodecError};

/// Zero quantized DCT blocks in a rectangle, matching jpegtran's default wipe.
/// The rectangle expands outwards to complete iMCUs, clipped at image edges.
/// Zero coefficients represent mid-level samples in each component.
/// Empty or out-of-bounds rectangles leave the planes unchanged and return an error.
pub fn wipe_coefficients(
    header: &Header,
    planes: &mut [DctPlane],
    rect: DctCrop,
) -> Result<(), CodecError> {
    DctFill::Zero.wipe(header, planes, rect)
}

impl DctFill {
    /// Wipe complete iMCUs. Flat uses the mean of neighboring horizontal
    /// DC coefficients, or the sole neighbor at an edge. Reflect mirrors
    /// the retained blocks for full-height left or right strips. Otherwise
    /// it falls back to neutral gray, as in jpegtran.
    pub fn wipe(
        self,
        header: &Header,
        planes: &mut [DctPlane],
        rect: DctCrop,
    ) -> Result<(), CodecError> {
        validate_planes(header, planes)?;
        if rect.width == 0
            || rect.height == 0
            || rect.width > header.width.saturating_sub(rect.x)
            || rect.height > header.height.saturating_sub(rect.y)
        {
            return Err(CodecError::InvalidData(
                "invalid JPEG wipe rectangle".into(),
            ));
        }
        let (max_h, max_v) = max_factors(header);
        let left = usize::from(rect.x) / (8 * max_h);
        let top = usize::from(rect.y) / (8 * max_v);
        let right = usize::from(rect.x + rect.width).div_ceil(8 * max_h);
        let bottom = usize::from(rect.y + rect.height).div_ceil(8 * max_v);
        let reflect = self == Self::Reflect
            && top == 0
            && bottom * 8 * max_v >= usize::from(header.height)
            && ((left == 0) != (right * 8 * max_h >= usize::from(header.width)));
        if reflect
            && planes.iter().any(|p| {
                p.blocks
                    .iter()
                    .any(|b| b.iter().skip(1).step_by(2).any(|&v| v == i32::MIN))
            })
        {
            return Err(CodecError::InvalidData(
                "JPEG coefficient cannot be negated".into(),
            ));
        }
        for (c, p) in header.components.iter().zip(planes) {
            let (h, v) = factors(header, c);
            let stride = p.width.div_ceil(8);
            let end = (right * h).min(stride);
            for row in top * v..(bottom * v).min(p.height.div_ceil(8)) {
                let start = row * stride;
                let row = &mut p.blocks[start..start + stride];
                let begin = left * h;
                if reflect {
                    let (dst, src) = if begin == 0 {
                        row.split_at_mut(end)
                    } else {
                        let (src, dst) = row.split_at_mut(begin);
                        (dst, src)
                    };
                    for i in 0..dst.len() {
                        let reverse = (i / src.len()) % 2 == 0;
                        let j = i % src.len();
                        let block = &mut dst[if begin == 0 { dst.len() - 1 - i } else { i }];
                        *block = src[if reverse == (begin == 0) {
                            j
                        } else {
                            src.len() - 1 - j
                        }];
                        if reverse {
                            for ac in block.iter_mut().skip(1).step_by(2) {
                                *ac = -*ac;
                            }
                        }
                    }
                } else {
                    let mut block = [0; 64];
                    if self == Self::Flat {
                        block[0] = match (begin.checked_sub(1), row.get(end)) {
                            (Some(l), Some(r)) => {
                                ((i64::from(row[l][0]) + i64::from(r[0])) >> 1) as i32
                            }
                            (Some(l), None) => row[l][0],
                            (None, Some(r)) => r[0],
                            _ => 0,
                        };
                    }
                    row[begin..end].fill(block);
                }
            }
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "jpeg-extended"))]
mod tests {
    use super::*;
    use crate::{
        jpeg_extended::{encode_rgb, read_coefficients, Color},
        jpeg_markers::read_header,
        RgbImage,
    };

    #[test]
    fn wipe_one_pixel_in_partial_mcu() {
        let bytes = encode_rgb(
            &RgbImage::new(27, 19, [201, 17, 64]),
            8,
            90,
            Color::Ycbcr420,
        )
        .unwrap();
        let header = read_header(&bytes).unwrap();
        let mut planes = read_coefficients(&bytes).unwrap();
        wipe_coefficients(
            &header,
            &mut planes,
            DctCrop {
                x: 26,
                y: 18,
                width: 1,
                height: 1,
            },
        )
        .unwrap();
        for (i, plane) in planes.iter().enumerate() {
            let first = if i == 0 { 10 } else { 3 };
            assert!(plane.blocks[..first].iter().all(|b| b[0] != 0));
            assert!(plane.blocks[first..].iter().all(|b| *b == [0; 64]));
        }
    }

    #[test]
    fn wipe_subsampled_edges() {
        let image = RgbImage::from_data(
            67,
            47,
            (0..67 * 47u16)
                .map(|i| [i % 256, i * 7 % 256, i * 13 % 256])
                .collect(),
        )
        .unwrap();
        for color in [
            Color::Ycbcr420,
            Color::Ycbcr411,
            Color::Ycbcr440,
            Color::Ycbcr444,
            Color::Ycbcr422,
        ] {
            let bytes = encode_rgb(&image, 8, 91, color).unwrap();
            let header = read_header(&bytes).unwrap();
            let original = read_coefficients(&bytes).unwrap();
            for (x, y, width, height) in [
                (35, 19, 23, 22),
                (66, 46, 1, 1),
                (0, 0, 16, 16),
                (15, 15, 2, 2),
                (43, 27, 15, 14),
            ] {
                let mut planes = read_coefficients(&bytes).unwrap();
                wipe_coefficients(
                    &header,
                    &mut planes,
                    DctCrop {
                        x,
                        y,
                        width,
                        height,
                    },
                )
                .unwrap();
                for (p, q) in planes.iter().zip(&original) {
                    assert_ne!(p.blocks, q.blocks);
                    assert!(p
                        .blocks
                        .iter()
                        .zip(&q.blocks)
                        .all(|(a, b)| a == b || *a == [0; 64]));
                }
                if std::env::var_os("DICOS_INTEROP").is_some() {
                    use std::{
                        io::Write,
                        process::{Command, Stdio},
                    };
                    let mut child = Command::new("jpegtran")
                        .arg("-wipe")
                        .arg(format!("{width}x{height}+{x}+{y}"))
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .spawn()
                        .unwrap();
                    child.stdin.take().unwrap().write_all(&bytes).unwrap();
                    let result = child.wait_with_output().unwrap();
                    assert!(result.status.success());
                    let expected = read_coefficients(&result.stdout).unwrap();
                    for (p, q) in planes.iter().zip(&expected) {
                        for (i, (a, b)) in p.blocks.iter().zip(&q.blocks).enumerate() {
                            assert_eq!(
                                a, b,
                                "{color:?} {width}x{height}+{x}+{y} plane {} block {i}",
                                p.id
                            );
                        }
                    }
                }
            }
            for (x, width) in [(0, 0), (66, 2), (u16::MAX, 1)] {
                let mut planes = read_coefficients(&bytes).unwrap();
                assert!(wipe_coefficients(
                    &header,
                    &mut planes,
                    DctCrop {
                        x,
                        y: 0,
                        width,
                        height: 1
                    }
                )
                .is_err());
                assert_eq!(planes, original);
            }
        }
    }
}
