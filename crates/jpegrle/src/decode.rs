use crate::error::CodecError;
use crate::packbits::{decode_segment, PackBitsError};

/// DICOM RLE header size in bytes.
const HEADER_SIZE: usize = 64;

/// Maximum expanded frame size in 16-bit words.
const MAX_WORDS: usize = 1 << 28;

/// Decode all 1–15 byte planes in DICOM RLE segment order (PS3.5 G.2).
///
/// Each output plane contains one byte per pixel in row-major order.
/// Use a typed decoder when the sample layout is known to enforce the
/// expected number of planes and, for binary images, the padding bits.
pub fn decode_byte_planes(
    data: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<Vec<u8>>, CodecError> {
    decode_segments(data, width, height, 1..=15, false)
}

/// Decode byte planes with positive dimensions and even-length segments.
/// As in [`decode_byte_planes`], the only permitted trailing byte is a zero pad.
pub fn decode_byte_planes_strict(
    data: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<Vec<u8>>, CodecError> {
    decode_segments(data, width, height, 1..=15, true)
}

/// Decode DICOM RLE compressed data into a 16-bit grayscale pixel buffer.
///
/// The input `data` contains the 64-byte RLE header followed by
/// PackBits-compressed byte-plane segments. For 16-bit images,
/// segment 1 is the high-byte plane and segment 2 is the low-byte plane.
///
/// `width` and `height` must be provided since RLE streams do not
/// encode image dimensions.
///
/// Returns `(pixels, width, height)` where pixels is a row-major `Vec<u16>`.
pub fn decode(data: &[u8], width: u32, height: u32) -> Result<(Vec<u16>, u32, u32), CodecError> {
    Ok((gray_samples(data, width, height, 0)?, width, height))
}

/// Decode monochrome or palette samples with the dataset's Bits Allocated.
/// A binary image has one padded byte per sample before PackBits coding.
pub fn decode_gray(
    data: &[u8],
    width: u32,
    height: u32,
    bits: u16,
) -> Result<Vec<u16>, CodecError> {
    if !matches!(bits, 1 | 8 | 16) {
        return Err(CodecError::Unsupported(
            "expected 1, 8 or 16 bits allocated".into(),
        ));
    }
    gray_samples(data, width, height, bits)
}

fn gray_samples(data: &[u8], width: u32, height: u32, bits: u16) -> Result<Vec<u16>, CodecError> {
    let expected = match bits {
        0 => 1..=2,
        16 => 2..=2,
        _ => 1..=1,
    };
    let segments = decode_segments(data, width, height, expected, false)?;
    if bits == 1 && segments[0].iter().any(|&v| v > 1) {
        return Err(CodecError::InvalidData(
            "nonzero binary sample padding".into(),
        ));
    }
    Ok((0..segments[0].len())
        .map(|i| sample(&segments, i))
        .collect())
}

/// Decode RGB byte planes to row-major triplets, most significant byte first.
pub fn decode_rgb(
    data: &[u8],
    width: u32,
    height: u32,
    bits: u16,
) -> Result<Vec<[u16; 3]>, CodecError> {
    if !matches!(bits, 8 | 16) {
        return Err(CodecError::Unsupported(
            "RGB requires 8 or 16 bits per sample".into(),
        ));
    }
    let stride = usize::from(bits / 8);
    let count = 3 * stride;
    let segments = decode_segments(data, width, height, count..=count, false)?;
    Ok((0..segments[0].len())
        .map(|i| std::array::from_fn(|channel| sample(&segments[channel * stride..][..stride], i)))
        .collect())
}

/// Decode four most-significant-byte-first monochrome planes.
pub fn decode_gray32(data: &[u8], width: u32, height: u32) -> Result<Vec<u32>, CodecError> {
    let planes = decode_segments(data, width, height, 4..=4, false)?;
    Ok((0..planes[0].len())
        .map(|i| u32::from_be_bytes(std::array::from_fn(|b| planes[b][i])))
        .collect())
}

/// Decode twelve byte planes, most significant byte first per channel.
pub fn decode_rgb32(data: &[u8], width: u32, height: u32) -> Result<Vec<[u32; 3]>, CodecError> {
    let planes = decode_segments(data, width, height, 12..=12, false)?;
    Ok((0..planes[0].len())
        .map(|i| {
            std::array::from_fn(|c| {
                u32::from_be_bytes(std::array::from_fn(|b| planes[c * 4 + b][i]))
            })
        })
        .collect())
}

fn sample(planes: &[Vec<u8>], i: usize) -> u16 {
    if planes.len() == 1 {
        u16::from(planes[0][i])
    } else {
        u16::from_be_bytes([planes[0][i], planes[1][i]])
    }
}

fn decode_segments(
    data: &[u8],
    width: u32,
    height: u32,
    expected: std::ops::RangeInclusive<usize>,
    strict: bool,
) -> Result<Vec<Vec<u8>>, CodecError> {
    if data.len() < HEADER_SIZE {
        return Err(CodecError::Truncated {
            offset: data.len(),
            context: "RLE header",
        });
    }

    // Parse header
    let num_segments = u32::from_le_bytes(data[0..4].try_into().unwrap()) as usize;
    if num_segments == 0 {
        return Err(CodecError::InvalidData("RLE: zero segments".into()));
    }
    if num_segments > 15 {
        return Err(CodecError::InvalidData(format!(
            "RLE: invalid segment count {num_segments}"
        )));
    }

    if !expected.contains(&num_segments) {
        return Err(CodecError::Unsupported(format!(
            "RLE: unsupported segment count {num_segments}"
        )));
    }
    let mut offsets = [0u32; 15];
    for (i, offset) in offsets.iter_mut().enumerate() {
        let start = 4 + i * 4;
        *offset = u32::from_le_bytes(data[start..start + 4].try_into().unwrap());
    }

    // The RGB8 decoder expands three byte planes into three u16s.
    let words_per_pixel = match num_segments {
        3 => 3,
        n => n.div_ceil(2),
    };
    let num_pixels = (width as usize)
        .checked_mul(height as usize)
        .filter(|&n| n <= MAX_WORDS / words_per_pixel)
        .ok_or(CodecError::InvalidParameter {
            name: "width*height",
            value: (width as i64).saturating_mul(height as i64),
            allowed: "expanded frame <= 268435456 16-bit words",
        })?;

    if strict && num_pixels == 0 {
        return Err(CodecError::InvalidData("empty RLE image".into()));
    }
    if offsets[0] != HEADER_SIZE as u32 || offsets[num_segments..].iter().any(|&v| v != 0) {
        return Err(CodecError::InvalidData(
            "invalid first or unused RLE segment offset".into(),
        ));
    }
    // Some encoders (including pydicom's multi-frame rtdose_rle.dcm)
    // pad only the frame. Trust segment offsets and validate exact output.
    if data.len() % 2 != 0 {
        return Err(CodecError::InvalidData("odd RLE frame length".into()));
    }
    // Decode each segment
    let mut segments = Vec::with_capacity(num_segments);
    for i in 0..num_segments {
        let start = offsets[i] as usize;
        let end = if i < num_segments - 1 {
            offsets[i + 1] as usize
        } else {
            data.len()
        };

        if start < HEADER_SIZE || start > data.len() || end > data.len() || start > end {
            return Err(CodecError::Truncated {
                offset: start.min(data.len()),
                context: "RLE segment offsets",
            });
        }

        let seg_data = &data[start..end];
        if strict && seg_data.len() % 2 != 0 {
            return Err(CodecError::InvalidData(format!(
                "odd length for RLE segment {}",
                i + 1
            )));
        }
        // PackBits uses a zero output limit to mean unbounded decoding.
        if num_pixels == 0 && !seg_data.is_empty() {
            return Err(CodecError::InvalidData(
                "nonempty RLE segment for an empty image".into(),
            ));
        }

        let decoded = decode_segment(seg_data, num_pixels, width as usize).map_err(|e| {
            let rel_offset = match e {
                PackBitsError::TruncatedLiteral { offset, .. } => offset,
                PackBitsError::TruncatedRun { offset } => offset,
                PackBitsError::RowOverflow | PackBitsError::TrailingData => {
                    return CodecError::InvalidData(e.to_string())
                }
            };
            CodecError::Truncated {
                offset: start + rel_offset,
                context: "RLE PackBits segment",
            }
        })?;

        if decoded.len() != num_pixels {
            return Err(CodecError::DimensionMismatch {
                expected: num_pixels,
                actual: decoded.len(),
            });
        }

        segments.push(decoded);
    }

    Ok(segments)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode::encode;

    #[test]
    fn decode_too_short() {
        let result = decode(&[0u8; 10], 1, 1);
        assert!(result.is_err());
    }

    #[test]
    fn decode_huge_dims_rejected_not_abort() {
        // A well-formed 1-segment header, but width*height would otherwise
        // force a multi-exabyte allocation. Must return an error, not abort.
        let mut data = vec![0u8; 64];
        data[0..4].copy_from_slice(&1u32.to_le_bytes());
        let result = decode(&data, 0xFFFF_FFFF, 0xFFFF_FFFF);
        assert!(matches!(
            result,
            Err(CodecError::InvalidParameter {
                name: "width*height",
                ..
            })
        ));
    }

    #[test]
    fn reject_nonempty_segment_for_empty_image() {
        let mut data = vec![0u8; HEADER_SIZE];
        data[0] = 1;
        data[4] = HEADER_SIZE as u8;
        assert!(decode(&data, 0, 0).is_ok());
        data.extend_from_slice(&[0x81, 0]);
        assert!(decode(&data, 0, 0).is_err());
    }

    #[test]
    fn decode_zero_segments() {
        let mut data = vec![0u8; 64];
        data[0..4].copy_from_slice(&0u32.to_le_bytes());
        let result = decode(&data, 1, 1);
        assert!(result.is_err());
    }

    #[test]
    fn decode_too_many_segments() {
        let mut data = vec![0u8; 64];
        data[0..4].copy_from_slice(&16u32.to_le_bytes());
        let result = decode(&data, 1, 1);
        assert!(result.is_err());
    }

    #[test]
    fn roundtrip_small() {
        let original = vec![100u16, 200, 300, 400, 500, 600];
        let mut buf = Vec::new();
        encode(&original, 3, 2, &mut buf).unwrap();
        let (decoded, w, h) = decode(&buf, 3, 2).unwrap();
        assert_eq!(w, 3);
        assert_eq!(h, 2);
        assert_eq!(original, decoded);
    }

    #[test]
    fn roundtrip_uniform() {
        let original = vec![0x1234u16; 50 * 50];
        let mut buf = Vec::new();
        encode(&original, 50, 50, &mut buf).unwrap();
        let (decoded, _, _) = decode(&buf, 50, 50).unwrap();
        assert_eq!(original, decoded);
    }

    #[test]
    fn roundtrip_gradient() {
        let pixels: Vec<u16> = (0..256).collect();
        let mut buf = Vec::new();
        encode(&pixels, 16, 16, &mut buf).unwrap();
        let (decoded, _, _) = decode(&buf, 16, 16).unwrap();
        assert_eq!(pixels, decoded);
    }

    #[test]
    fn roundtrip_max_values() {
        let original = vec![u16::MAX; 10 * 10];
        let mut buf = Vec::new();
        encode(&original, 10, 10, &mut buf).unwrap();
        let (decoded, _, _) = decode(&buf, 10, 10).unwrap();
        assert_eq!(original, decoded);
    }

    #[test]
    fn roundtrip_alternating() {
        let pixels: Vec<u16> = (0..100)
            .map(|i| if i % 2 == 0 { 0x0000 } else { 0xFFFF })
            .collect();
        let mut buf = Vec::new();
        encode(&pixels, 10, 10, &mut buf).unwrap();
        let (decoded, _, _) = decode(&buf, 10, 10).unwrap();
        assert_eq!(pixels, decoded);
    }

    #[test]
    fn roundtrip_large_image() {
        // 512x512 gradient -- realistic CT slice size
        let pixels: Vec<u16> = (0..512 * 512).map(|i| (i % 65536) as u16).collect();
        let mut buf = Vec::new();
        encode(&pixels, 512, 512, &mut buf).unwrap();
        let (decoded, _, _) = decode(&buf, 512, 512).unwrap();
        assert_eq!(pixels, decoded);
    }

    #[test]
    fn roundtrip_odd_dimensions() {
        let pixels: Vec<u16> = (0..7 * 13).map(|i| (i * 137) as u16).collect();
        let mut buf = Vec::new();
        encode(&pixels, 7, 13, &mut buf).unwrap();
        let (decoded, _, _) = decode(&buf, 7, 13).unwrap();
        assert_eq!(pixels, decoded);
    }

    #[test]
    fn roundtrip_single_pixel() {
        let original = vec![0xABCDu16];
        let mut buf = Vec::new();
        encode(&original, 1, 1, &mut buf).unwrap();
        let (decoded, _, _) = decode(&buf, 1, 1).unwrap();
        assert_eq!(original, decoded);
    }
}
