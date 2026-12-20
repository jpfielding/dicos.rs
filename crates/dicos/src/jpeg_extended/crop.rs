use super::coefficient_writer::{factors, max_factors};
use super::{validate_planes, DctPlane};
use crate::{jpeg_markers::Header, CodecError};

/// A rectangle in full-resolution JPEG pixels, measured from the top left.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DctCrop {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

impl DctCrop {
    /// Align the origin down to an iMCU boundary, preserving each requested
    /// dimension marked true (jpegtran crop suffix f). Other dimensions
    /// expand to preserve the original right or bottom edge.
    pub fn with_forced_dimensions(
        self,
        header: &Header,
        width: bool,
        height: bool,
    ) -> Result<Self, CodecError> {
        let mut crop = self.aligned(header)?;
        if width {
            crop.width = self.width;
        }
        if height {
            crop.height = self.height;
        }
        Ok(crop)
    }

    pub(super) fn aligned(self, header: &Header) -> Result<Self, CodecError> {
        if self.width == 0
            || self.height == 0
            || self.width > header.width.saturating_sub(self.x)
            || self.height > header.height.saturating_sub(self.y)
        {
            return Err(CodecError::InvalidData(
                "invalid JPEG crop rectangle".into(),
            ));
        }
        let (h, v) = max_factors(header);
        let x = self.x - self.x % (8 * h as u16);
        let y = self.y - self.y % (8 * v as u16);
        Ok(Self {
            x,
            y,
            width: self.x + self.width - x,
            height: self.y + self.height - y,
        })
    }
}

/// Crop quantized blocks in place without recompressing samples.
/// Like jpegtran's default crop, the top left rounds down to a whole iMCU
/// boundary. The requested right and bottom edges stay fixed. The updated
/// header contains the resulting size. Empty or out-of-bounds rectangles
/// and invalid plane layouts leave all inputs unchanged.
pub fn crop_coefficients(
    header: &mut Header,
    planes: &mut [DctPlane],
    crop: DctCrop,
) -> Result<(), CodecError> {
    validate_planes(header, planes)?;
    let crop = crop.aligned(header)?;
    let (max_h, max_v) = max_factors(header);
    let left = usize::from(crop.x) / (8 * max_h);
    let top = usize::from(crop.y) / (8 * max_v);
    header.width = crop.width;
    header.height = crop.height;
    for (c, p) in header.components.iter().zip(planes) {
        let (h, v) = factors(header, c);
        let stride = p.width.div_ceil(8);
        p.width = (usize::from(header.width) * h).div_ceil(max_h);
        p.height = (usize::from(header.height) * v).div_ceil(max_v);
        let cols = p.width.div_ceil(8);
        let rows = p.height.div_ceil(8);
        for row in 0..rows {
            let start = (top * v + row) * stride + left * h;
            p.blocks.copy_within(start..start + cols, row * cols);
        }
        p.blocks.truncate(rows * cols);
    }
    Ok(())
}

/// Horizontal padding used by jpegtran crop extension. Vertical padding
/// always contains zero coefficients (neutral gray).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DctFill {
    /// Neutral gray.
    #[default]
    Zero,
    /// Repeat the closest block's DC value, discarding AC terms (width suffix f).
    Flat,
    /// Repeatedly mirror complete blocks (width suffix r).
    Reflect,
}

/// Resize a JPEG directly from the compressed stream, retaining coded
/// dummy blocks that can become visible when extending a partial iMCU.
/// Geometry and fill follow [extend_coefficients]. Output is sequential
/// Huffman JPEG with the default marker policy of [super::DctTransformOptions].
/// Embedded thumbnails and metadata dimensions are not updated.
pub fn extend_jpeg(
    data: &[u8],
    canvas: DctCrop,
    fill: DctFill,
    trim: bool,
) -> Result<Vec<u8>, CodecError> {
    let resolved = crate::jpeg_header::resolve_heights(data)?;
    let mut header = crate::jpeg_markers::read_header(&resolved)?;
    let mut planes = super::hierarchy::dct::read_coefficients_impl(&resolved, true)?;
    resize(&mut header, &mut planes, canvas, fill, trim, true)?;
    super::DctTransformOptions::default().write_edited(data, &header, &planes, false)
}

/// Resize a quantized JPEG canvas. On each enlarged axis, the offset places
/// the source within the canvas and `trim` discards partial source iMCUs.
/// Without trimming, visible edge blocks are retained and missing dummy
/// blocks are zero-filled because [DctPlane] excludes encoder padding.
/// On other axes offsets select a crop as in [crop_coefficients]. All offsets
/// round down to whole iMCUs. Errors leave the inputs unchanged.
pub fn extend_coefficients(
    header: &mut Header,
    planes: &mut [DctPlane],
    canvas: DctCrop,
    fill: DctFill,
    trim: bool,
) -> Result<(), CodecError> {
    resize(header, planes, canvas, fill, trim, false)
}

fn resize(
    header: &mut Header,
    planes: &mut [DctPlane],
    canvas: DctCrop,
    fill: DctFill,
    trim: bool,
    padded: bool,
) -> Result<(), CodecError> {
    super::coefficient_writer::validate_layout(header, planes, padded)?;
    let invalid = || CodecError::InvalidData("invalid JPEG canvas".into());
    let (mx, my) = max_factors(header);
    let axis = |src: u16, dst: u16, offset: u16, unit: usize| {
        if dst == 0 || offset > src.abs_diff(dst) {
            return Err(invalid());
        }
        let unit = unit as u16;
        let grow = dst > src;
        let size = if grow { dst } else { dst + offset % unit };
        Ok((
            grow,
            size,
            usize::from(offset / unit),
            usize::from(if trim { src / unit } else { src.div_ceil(unit) }),
        ))
    };
    let (wide, width, x, nx) = axis(header.width, canvas.width, canvas.x, 8 * mx)?;
    let (tall, height, y, ny) = axis(header.height, canvas.height, canvas.y, 8 * my)?;
    if wide && nx == 0 && fill != DctFill::Zero {
        return Err(invalid());
    }
    let mut output = header.clone();
    output.width = width;
    output.height = height;
    super::coefficient_writer::check_block_budget(&output, mx, my)?;
    let mut result = Vec::new();
    for (c, p) in header.components.iter().zip(planes.iter()) {
        let (h, v) = factors(header, c);
        let width = (usize::from(width) * h).div_ceil(mx);
        let height = (usize::from(height) * v).div_ceil(my);
        let cols = width.div_ceil(8);
        let stride = if padded {
            usize::from(header.width).div_ceil(8 * mx) * h
        } else {
            p.width.div_ceil(8)
        };
        let mut blocks = vec![[0; 64]; cols * height.div_ceil(8)];
        for (row, dst) in blocks.chunks_exact_mut(cols).enumerate() {
            let sy = if tall {
                if !(y * v..y * v + ny * v).contains(&row) {
                    continue;
                }
                row - y * v
            } else {
                row + y * v
            };
            let Some(src) = p.blocks.get(sy * stride..(sy + 1) * stride) else {
                continue;
            };
            let left = x * h;
            if !wide {
                dst.copy_from_slice(&src[left..left + cols]);
                continue;
            }
            let count = nx * h;
            let n = count.min(stride).min(cols - left);
            dst[left..left + n].copy_from_slice(&src[..n]);
            if fill == DctFill::Zero {
                continue;
            }
            for (i, b) in dst.iter_mut().enumerate() {
                if (left..left + count).contains(&i) {
                    continue;
                }
                if fill == DctFill::Flat {
                    if let Some(edge) = src.get(if i < left { 0 } else { count - 1 }) {
                        b[0] = edge[0];
                    }
                } else {
                    let phase =
                        (i as isize - left as isize).rem_euclid(2 * count as isize) as usize;
                    if phase < count {
                        if let Some(block) = src.get(phase) {
                            *b = *block;
                        }
                    } else {
                        let Some(block) = src.get(2 * count - 1 - phase) else {
                            continue;
                        };
                        *b = *block;
                        for ac in b.iter_mut().skip(1).step_by(2) {
                            *ac = ac.checked_neg().ok_or_else(invalid)?;
                        }
                    }
                }
            }
        }
        result.push(DctPlane {
            id: p.id,
            width,
            height,
            quantization: p.quantization,
            blocks,
        });
    }
    *header = output;
    for (dst, src) in planes.iter_mut().zip(result) {
        *dst = src;
    }
    Ok(())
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
    fn crop_rounds_each_axis_to_its_sampling_grid() {
        let image = RgbImage::new(64, 64, [0; 3]);
        for (color, expected) in [
            (Color::Ycbcr420, (26, 25)),
            (Color::Ycbcr411, (26, 17)),
            (Color::Ycbcr440, (18, 25)),
            (Color::Ycbcr444, (18, 17)),
            (Color::Ycbcr422, (26, 17)),
        ] {
            let bytes = encode_rgb(&image, 8, 90, color).unwrap();
            let mut header = read_header(&bytes).unwrap();
            let mut planes = read_coefficients(&bytes).unwrap();
            crop_coefficients(
                &mut header,
                &mut planes,
                DctCrop {
                    x: 43,
                    y: 27,
                    width: 15,
                    height: 14,
                },
            )
            .unwrap();
            assert_eq!((header.width, header.height), expected);
            validate_planes(&header, &planes).unwrap();
        }
    }

    #[test]
    fn crop_subsampled_blocks() {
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
            let mut header = read_header(&bytes).unwrap();
            let mut planes = read_coefficients(&bytes).unwrap();
            let crop = DctCrop {
                x: 35,
                y: 19,
                width: 23,
                height: 22,
            };
            for bad in [
                DctCrop { width: 0, ..crop },
                DctCrop { height: 29, ..crop },
                DctCrop {
                    x: u16::MAX,
                    ..crop
                },
            ] {
                assert!(crop_coefficients(&mut header, &mut planes, bad).is_err());
                assert_eq!(header, read_header(&bytes).unwrap());
                assert_eq!(planes, read_coefficients(&bytes).unwrap());
            }
            crop_coefficients(&mut header, &mut planes, crop).unwrap();
            assert_eq!((header.width, header.height), (26, 25));
            validate_planes(&header, &planes).unwrap();
            let original = read_coefficients(&bytes).unwrap();
            assert_eq!(planes[0].blocks[0], original[0].blocks[2 * 9 + 4]);
            assert_eq!(planes[0].blocks[15], original[0].blocks[5 * 9 + 7]);
            if std::env::var_os("DICOS_INTEROP").is_some() {
                use std::{
                    io::Write,
                    process::{Command, Stdio},
                };
                let mut child = Command::new("jpegtran")
                    .args(["-crop", "23x22+35+19"])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap();
                child.stdin.take().unwrap().write_all(&bytes).unwrap();
                let result = child.wait_with_output().unwrap();
                assert!(result.status.success());
                assert_eq!(planes, read_coefficients(&result.stdout).unwrap());
            }
        }
    }
}
