use super::coefficient_writer::{factors, max_factors};
use super::{validate_planes, DctPlane};
use crate::{jpeg_markers::Header, CodecError};

/// A JPEG coefficient transform. Rotations are clockwise.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DctTransform {
    #[default]
    Identity,
    FlipHorizontal,
    FlipVertical,
    Rotate90,
    Rotate180,
    Rotate270,
    /// Reflect across the main diagonal.
    Transpose,
    /// Reflect across the opposite diagonal.
    Transverse,
}

/// Treatment of incomplete MCU columns and rows on reflected axes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DctEdge {
    /// Keep partial edge strips in place.
    #[default]
    Preserve,
    /// Drop partial edge strips unless doing so would leave an empty image.
    Trim,
    /// Reject a reflection that cannot move an entire edge strip.
    Perfect,
}

/// Rearrange quantized blocks in place without decoding or requantizing.
///
/// Like jpegtran without trimming, each reflection moves only whole MCU
/// columns or rows. A partial right column stays in place for horizontal
/// reflection and a partial bottom row stays in place for vertical reflection.
/// Axis exchange always transposes the entire image before any reflections.
/// The header and planes are unchanged on validation errors. Update any
/// orientation metadata separately.
pub fn transform_coefficients(
    header: &mut Header,
    planes: &mut [DctPlane],
    transform: DctTransform,
) -> Result<(), CodecError> {
    transform_coefficients_with_edge(header, planes, transform, DctEdge::Preserve)
}

/// Like [transform_coefficients], with explicit handling of partial MCUs.
/// A transpose alone is always perfect. A clockwise quarter turn needs
/// complete source rows, a counterclockwise turn needs complete columns.
pub fn transform_coefficients_with_edge(
    header: &mut Header,
    planes: &mut [DctPlane],
    transform: DctTransform,
    edge: DctEdge,
) -> Result<(), CodecError> {
    validate_planes(header, planes)?;
    use DctTransform::*;
    if transform == Identity {
        return Ok(());
    }
    let transpose = matches!(transform, Rotate90 | Rotate270 | Transpose | Transverse);
    let horizontal = matches!(
        transform,
        FlipHorizontal | Rotate90 | Rotate180 | Transverse
    );
    let vertical = matches!(transform, FlipVertical | Rotate270 | Rotate180 | Transverse);
    if (horizontal || vertical)
        && planes
            .iter()
            .any(|p| p.blocks.iter().flatten().any(|&v| v == i32::MIN))
    {
        return Err(CodecError::InvalidData(
            "JPEG coefficient cannot be negated".into(),
        ));
    }
    let (max_h, max_v) = max_factors(header);
    // Evaluate both axes in source coordinates before changing any metadata.
    let extent = |length: u16, factor: usize, reflect: bool| -> Result<u16, CodecError> {
        let unit = 8 * factor as u16;
        let remainder = length % unit;
        if reflect && remainder != 0 {
            match edge {
                DctEdge::Perfect => {
                    return Err(CodecError::InvalidData(
                        "JPEG transform requires complete MCUs on reflected axes".into(),
                    ))
                }
                DctEdge::Trim if length >= unit => return Ok(length - remainder),
                _ => (),
            }
        }
        Ok(length)
    };
    let new_width = extent(
        header.width,
        max_h,
        if transpose { vertical } else { horizontal },
    )?;
    let new_height = extent(
        header.height,
        max_v,
        if transpose { horizontal } else { vertical },
    )?;
    header.width = new_width;
    header.height = new_height;
    if transpose {
        std::mem::swap(&mut header.width, &mut header.height);
        for component in &mut header.components {
            std::mem::swap(
                &mut component.horizontal_sampling,
                &mut component.vertical_sampling,
            );
        }
    }
    let (max_h, max_v) = if transpose {
        (max_v, max_h)
    } else {
        (max_h, max_v)
    };
    let columns = usize::from(header.width) / (8 * max_h);
    let rows = usize::from(header.height) / (8 * max_v);
    for (plane, component) in planes.iter_mut().zip(&header.components) {
        let (h, v) = factors(header, component);
        let source_stride = plane.width.div_ceil(8);
        plane.width = (usize::from(header.width) * h).div_ceil(max_h);
        plane.height = (usize::from(header.height) * v).div_ceil(max_v);
        if transpose {
            let table = plane.quantization;
            plane.quantization = std::array::from_fn(|i| table[(i % 8) * 8 + i / 8]);
        }
        let width = plane.width.div_ceil(8);
        let height = plane.height.div_ceil(8);
        let full_x = columns * h;
        let full_y = rows * v;
        let mut blocks = Vec::with_capacity(width * height);
        for y in 0..height {
            let flip_y = vertical && y < full_y;
            let sy = if flip_y { full_y - 1 - y } else { y };
            for x in 0..width {
                let flip_x = horizontal && x < full_x;
                let sx = if flip_x { full_x - 1 - x } else { x };
                let src = &plane.blocks[if transpose {
                    sx * source_stride + sy
                } else {
                    sy * source_stride + sx
                }];
                // Reflecting a spatial axis negates its odd DCT frequencies.
                blocks.push(std::array::from_fn(|i| {
                    let (u, v) = (i % 8, i / 8);
                    let value = src[if transpose { u * 8 + v } else { i }];
                    if (flip_x && u % 2 == 1) ^ (flip_y && v % 2 == 1) {
                        -value
                    } else {
                        value
                    }
                }));
            }
        }
        plane.blocks = blocks;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{transform_coefficients, DctPlane, DctTransform::*, Header};
    use crate::jpeg_markers::Component;

    fn fixture() -> (Header, [DctPlane; 1]) {
        let header = Header {
            marker: 0xc1,
            width: 19,
            height: 10,
            precision: 8,
            components: vec![Component {
                id: 1,
                horizontal_sampling: 1,
                vertical_sampling: 1,
                quantization_table: 0,
            }],
        };
        let plane = DctPlane {
            id: 1,
            width: 19,
            height: 10,
            quantization: std::array::from_fn(|i| i as u16 + 1),
            blocks: (1..=6)
                .map(|dc| {
                    let mut b = [0; 64];
                    b[0] = dc;
                    b[1] = 7;
                    b[8] = 11;
                    b[9] = 19;
                    b
                })
                .collect(),
        };
        (header, [plane])
    }

    #[test]
    fn partial_edges_and_transposed_quantizers() {
        for (transform, expected) in [
            (Identity, [1, 2, 3, 4, 5, 6]),
            (FlipHorizontal, [2, 1, 3, 5, 4, 6]),
            (FlipVertical, [1, 2, 3, 4, 5, 6]),
            (Rotate180, [2, 1, 3, 5, 4, 6]),
            (Transpose, [1, 4, 2, 5, 3, 6]),
            (Rotate90, [1, 4, 2, 5, 3, 6]),
            (Rotate270, [2, 5, 1, 4, 3, 6]),
            (Transverse, [2, 5, 1, 4, 3, 6]),
        ] {
            let (mut header, mut planes) = fixture();
            transform_coefficients(&mut header, &mut planes, transform).unwrap();
            let plane = &planes[0];
            assert_eq!(
                plane.blocks.iter().map(|b| b[0]).collect::<Vec<_>>(),
                expected
            );
            assert_eq!(plane.quantization[1], if plane.width == 10 { 9 } else { 2 });
            if transform == FlipHorizontal {
                assert_eq!(plane.blocks[0][1], -7);
                assert_eq!(plane.blocks[2][1], 7);
            }
            if transform == Rotate270 {
                assert_eq!(plane.blocks[0][1], 11);
                assert_eq!(plane.blocks[0][8], -7);
            }
            let inverse = match transform {
                Rotate90 => Rotate270,
                Rotate270 => Rotate90,
                _ => transform,
            };
            transform_coefficients(&mut header, &mut planes, inverse).unwrap();
            assert_eq!((header, planes), fixture());
        }
    }

    #[test]
    fn subsampling_and_partial_mcu_columns() {
        let (mut header, [mut y]) = fixture();
        header.width = 24;
        header.height = 16;
        y.width = 24;
        y.height = 16;
        header.components[0].horizontal_sampling = 2;
        let chroma = |id| DctPlane {
            id,
            width: 12,
            height: 16,
            quantization: [1; 64],
            blocks: (1..=4).map(|dc| [dc; 64]).collect(),
        };
        for id in [2, 3] {
            header.components.push(Component {
                id,
                horizontal_sampling: 1,
                vertical_sampling: 1,
                quantization_table: 1,
            });
        }
        let mut planes = [y, chroma(2), chroma(3)];
        transform_coefficients(&mut header, &mut planes, Transverse).unwrap();
        assert_eq!((header.width, header.height), (16, 24));
        assert_eq!(header.components[0].vertical_sampling, 2);
        assert_eq!(header.components[0].horizontal_sampling, 1);
        let dc = |p: &DctPlane| p.blocks.iter().map(|b| b[0]).collect::<Vec<_>>();
        assert_eq!(dc(&planes[0]), [5, 2, 4, 1, 6, 3]);
        assert_eq!(dc(&planes[1]), [3, 1, 4, 2]);
        assert_eq!(planes[0].blocks[0][9], 19);
        assert_eq!(planes[0].blocks[4][9], -19);
    }

    #[test]
    fn trim_reflected_axes_only() {
        use super::{transform_coefficients_with_edge as apply, DctEdge::*};
        for (transform, size, blocks) in [
            (Identity, (19, 10), vec![1, 2, 3, 4, 5, 6]),
            (FlipHorizontal, (16, 10), vec![2, 1, 5, 4]),
            (FlipVertical, (19, 8), vec![1, 2, 3]),
            (Rotate180, (16, 8), vec![2, 1]),
            (Transpose, (10, 19), vec![1, 4, 2, 5, 3, 6]),
            (Rotate90, (8, 19), vec![1, 2, 3]),
            (Rotate270, (10, 16), vec![2, 5, 1, 4]),
            (Transverse, (8, 16), vec![2, 1]),
        ] {
            let (mut header, mut planes) = fixture();
            if !matches!(transform, Identity | Transpose) {
                assert!(apply(&mut header, &mut planes, transform, Perfect).is_err());
                assert_eq!((&header, &planes), (&fixture().0, &fixture().1));
            }
            apply(&mut header, &mut planes, transform, Trim).unwrap();
            assert_eq!((header.width, header.height), size);
            assert_eq!(
                planes[0].blocks.iter().map(|b| b[0]).collect::<Vec<_>>(),
                blocks
            );
            super::validate_planes(&header, &planes).unwrap();
            let inverse = match transform {
                Rotate90 => Rotate270,
                Rotate270 => Rotate90,
                _ => transform,
            };
            apply(&mut header, &mut planes, inverse, Perfect).unwrap();
        }
    }

    #[test]
    fn trim_keeps_sub_mcu_dimensions() {
        use super::{transform_coefficients_with_edge as apply, DctEdge::*};
        let (mut header, mut planes) = fixture();
        header.width = 3;
        header.height = 7;
        planes[0].width = 3;
        planes[0].height = 7;
        planes[0].blocks.truncate(1);
        assert!(apply(&mut header, &mut planes, Rotate90, Perfect).is_err());
        apply(&mut header, &mut planes, Rotate90, Trim).unwrap();
        assert_eq!((header.width, header.height), (7, 3));
        super::validate_planes(&header, &planes).unwrap();
    }

    #[test]
    fn rejects_overflow_before_mutation() {
        let (mut header, mut planes) = fixture();
        planes[0].blocks[4][8] = i32::MIN;
        assert!(transform_coefficients(&mut header, &mut planes, Rotate90).is_err());
        assert_eq!(planes[0].blocks[4][8], i32::MIN);
        planes[0].blocks[4][8] = 11;
        assert_eq!((header, planes), fixture());
    }
}
