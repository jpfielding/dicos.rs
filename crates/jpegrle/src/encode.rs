use std::io::Write;

use crate::error::CodecError;
use crate::packbits::encode_row;

/// DICOM RLE header size in bytes.
/// 4 bytes for segment count + 15 * 4 bytes for offsets = 64 bytes.
const HEADER_SIZE: u32 = 64;

/// Encode a 16-bit grayscale image into DICOM RLE format.
///
/// `pixels` is a row-major pixel buffer of length `width * height`.
/// 16-bit images are split into high-byte and low-byte segments
/// which are independently PackBits-compressed. This byte-plane
/// separation improves compression since adjacent high bytes (or
/// low bytes) are often similar.
///
/// The output format is:
/// - 64-byte header: segment count (u32 LE) + 15 offset slots (u32 LE)
/// - Segment data: PackBits-compressed byte planes, each padded to even length
pub fn encode(
    pixels: &[u16],
    width: u32,
    height: u32,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_gray(pixels, width, height, 16, w)
}

/// Encode 1-, 8- or 16-bit grayscale samples. A binary sample occupies the
/// low bit of a padded byte before PackBits compression (PS3.5 Annex G).
pub fn encode_gray(
    pixels: &[u16],
    width: u32,
    height: u32,
    bits: u16,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    if !matches!(bits, 1 | 8 | 16) || (bits < 16 && pixels.iter().any(|&p| p >= (1 << bits))) {
        return Err(CodecError::InvalidData(
            "invalid grayscale sample precision".into(),
        ));
    }
    encode_planes(
        pixels,
        width,
        height,
        1,
        bits.div_ceil(8),
        |&v, _| u32::from(v),
        w,
    )
}

/// Four byte planes for 32-bit monochrome data.
pub fn encode_gray32(
    pixels: &[u32],
    width: u32,
    height: u32,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_planes(pixels, width, height, 1, 4, |&v, _| v, w)
}

/// Encode row-major RGB triplets as three or six DICOM RLE segments.
pub fn encode_rgb(
    pixels: &[[u16; 3]],
    width: u32,
    height: u32,
    bits: u16,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    if !matches!(bits, 8 | 16) || (bits == 8 && pixels.iter().flatten().any(|&v| v > 255)) {
        return Err(CodecError::InvalidData(
            "invalid RGB sample precision".into(),
        ));
    }
    encode_planes(
        pixels,
        width,
        height,
        3,
        bits / 8,
        |p, c| u32::from(p[c]),
        w,
    )
}

/// Encode twelve byte planes, four per RGB component.
pub fn encode_rgb32(
    pixels: &[[u32; 3]],
    width: u32,
    height: u32,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_planes(pixels, width, height, 3, 4, |p, c| p[c], w)
}

/// Encode 1–15 raw byte planes in DICOM RLE segment order (PS3.5 G.2).
///
/// Each plane contains one byte per pixel in row-major order. Supply the
/// most significant byte of the first component first, then its remaining
/// bytes, then the next component. The caller owns the sample interpretation.
pub fn encode_byte_planes(
    planes: &[impl AsRef<[u8]>],
    width: u32,
    height: u32,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    if !(1..=15).contains(&planes.len()) {
        return Err(CodecError::InvalidData(
            "expected 1–15 RLE byte planes".into(),
        ));
    }
    let expected = pixel_count(width, height)?;
    let mut segments = Vec::with_capacity(planes.len());
    for plane in planes {
        let plane = plane.as_ref();
        if plane.len() != expected {
            return Err(CodecError::DimensionMismatch {
                expected,
                actual: plane.len(),
            });
        }
        let mut segment = Vec::new();
        for row in plane.chunks_exact(width.max(1) as usize) {
            encode_row(row, &mut segment);
        }
        segments.push(segment);
    }
    write_segments(segments, w)
}

fn pixel_count(width: u32, height: u32) -> Result<usize, CodecError> {
    (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| CodecError::InvalidData("RLE dimensions overflow".into()))
}

fn encode_planes<T>(
    pixels: &[T],
    width: u32,
    height: u32,
    channels: usize,
    bytes: u16,
    sample: impl Fn(&T, usize) -> u32,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    let expected = pixel_count(width, height)?;
    if expected != pixels.len() || (expected == 0 && channels != 1) {
        return Err(CodecError::DimensionMismatch {
            expected,
            actual: pixels.len(),
        });
    }
    let mut segments = Vec::with_capacity(channels * usize::from(bytes));
    let mut row_bytes = Vec::new();
    for c in 0..channels {
        for byte in (0..bytes).rev() {
            let mut segment = Vec::new();
            // Each row is an independent PackBits stream. Pad only the segment.
            for row in pixels.chunks_exact(width.max(1) as usize) {
                row_bytes.clear();
                row_bytes.extend(row.iter().map(|p| (sample(p, c) >> (byte * 8)) as u8));
                encode_row(&row_bytes, &mut segment);
            }
            segments.push(segment);
        }
    }
    write_segments(segments, w)
}

fn write_segments(mut segments: Vec<Vec<u8>>, w: &mut dyn Write) -> Result<(), CodecError> {
    // Pad each segment to even length (DICOM RLE requirement)
    for seg in &mut segments {
        if seg.len() % 2 != 0 {
            seg.push(0x00);
        }
    }

    // Build the 64-byte header
    let num_segments = segments.len() as u32;
    let mut offsets = [0u32; 15];
    let mut current_offset = HEADER_SIZE;
    for (i, seg) in segments.iter().enumerate() {
        offsets[i] = current_offset;
        current_offset = u32::try_from(seg.len())
            .ok()
            .and_then(|n| current_offset.checked_add(n))
            .ok_or_else(|| CodecError::InvalidData("RLE offset overflow".into()))?;
    }

    // Write header: segment count
    w.write_all(&num_segments.to_le_bytes())?;
    // Write header: 15 offset slots
    for offset in &offsets {
        w.write_all(&offset.to_le_bytes())?;
    }

    // Write segment data
    for seg in &segments {
        w.write_all(seg)?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_small_image() {
        let pixels = vec![0x0102u16, 0x0304, 0x0506, 0x0708];
        let mut buf = Vec::new();
        encode(&pixels, 2, 2, &mut buf).unwrap();

        // Verify header
        assert!(buf.len() >= 64);
        let num_segments = u32::from_le_bytes(buf[0..4].try_into().unwrap());
        assert_eq!(num_segments, 2);

        // Verify segment offsets are valid
        let off1 = u32::from_le_bytes(buf[4..8].try_into().unwrap());
        let off2 = u32::from_le_bytes(buf[8..12].try_into().unwrap());
        assert_eq!(off1, 64);
        assert!(off2 > off1);
    }

    #[test]
    fn encode_uniform_image() {
        let pixels = vec![0x1234u16; 100 * 100];
        let mut buf = Vec::new();
        encode(&pixels, 100, 100, &mut buf).unwrap();
        // Two bytes per row for each plane, plus the 64-byte header.
        assert_eq!(buf.len(), 464);
        assert!(
            buf.len() < 1000,
            "uniform image should compress well, got {} bytes",
            buf.len()
        );
    }

    #[test]
    fn encode_zero_image() {
        let pixels: Vec<u16> = vec![];
        let mut buf = Vec::new();
        encode(&pixels, 0, 0, &mut buf).unwrap();
        assert!(buf.len() >= 64);
    }

    #[test]
    fn encode_single_pixel() {
        let pixels = vec![0xABCDu16];
        let mut buf = Vec::new();
        encode(&pixels, 1, 1, &mut buf).unwrap();
        let num_segments = u32::from_le_bytes(buf[0..4].try_into().unwrap());
        assert_eq!(num_segments, 2);
    }

    #[test]
    fn encode_dimension_mismatch() {
        let pixels = vec![0u16; 10];
        let mut buf = Vec::new();
        let result = encode(&pixels, 2, 2, &mut buf);
        assert!(result.is_err());
    }
}

#[cfg(test)]
mod precision_tests {
    use super::*;
    #[test]
    fn row_boundaries_and_precision() {
        let mut data = Vec::new();
        encode_gray(&[1; 6], 3, 2, 1, &mut data).unwrap();
        assert_eq!(&data[64..], &[254, 1, 254, 1]);
        assert_eq!(crate::decode(&data, 3, 2).unwrap().0, [1; 6]);
        data.clear();
        assert!(encode_gray(&[2], 1, 1, 1, &mut data).is_err());
        encode_gray(&[1, 245, 255], 3, 1, 8, &mut data).unwrap();
        assert_eq!(crate::decode(&data, 3, 1).unwrap().0, [1, 245, 255]);
        data.clear();
        let values = [0, 0x01020304, 0x80000001, u32::MAX];
        encode_gray32(&values, 2, 2, &mut data).unwrap();
        assert_eq!(crate::decode_gray32(&data, 2, 2).unwrap(), values);
        assert!(crate::decode(&data, 2, 2).is_err());
    }
}
