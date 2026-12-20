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
    encode_planes(
        pixels,
        (width, height),
        None,
        1,
        checked_bits(bits, 1)?,
        |&v, _| u32::from(v),
        w,
    )
}

/// As [encode_gray], with a stride in pixels between row starts.
/// Dimensions must be positive and stride at least width. Padding and
/// trailing samples are ignored. The last row needs no padding.
pub fn encode_gray_strided(
    pixels: &[u16],
    width: u32,
    height: u32,
    bits: u16,
    stride: usize,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_planes(
        pixels,
        (width, height),
        Some(stride),
        1,
        checked_bits(bits, 1)?,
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
    encode_planes(pixels, (width, height), None, 1, 32, |&v, _| v, w)
}

/// As [encode_gray_strided], for 32-bit grayscale samples.
pub fn encode_gray32_strided(
    pixels: &[u32],
    width: u32,
    height: u32,
    stride: usize,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_planes(pixels, (width, height), Some(stride), 1, 32, |&v, _| v, w)
}

/// Encode row-major RGB triplets as three or six DICOM RLE segments.
pub fn encode_rgb(
    pixels: &[[u16; 3]],
    width: u32,
    height: u32,
    bits: u16,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_planes(
        pixels,
        (width, height),
        None,
        3,
        checked_bits(bits, 3)?,
        |p, c| u32::from(p[c]),
        w,
    )
}

/// As [encode_gray_strided], for 8- or 16-bit RGB. Stride counts triplets.
pub fn encode_rgb_strided(
    pixels: &[[u16; 3]],
    width: u32,
    height: u32,
    bits: u16,
    stride: usize,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_planes(
        pixels,
        (width, height),
        Some(stride),
        3,
        checked_bits(bits, 3)?,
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
    encode_planes(pixels, (width, height), None, 3, 32, |p, c| p[c], w)
}

/// As [encode_rgb_strided], for 32-bit RGB triplets.
pub fn encode_rgb32_strided(
    pixels: &[[u32; 3]],
    width: u32,
    height: u32,
    stride: usize,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    encode_planes(pixels, (width, height), Some(stride), 3, 32, |p, c| p[c], w)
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
    let mut sources = [&[][..]; 15];
    for (source, plane) in sources.iter_mut().zip(planes) {
        *source = plane.as_ref();
        if source.len() != expected {
            return Err(CodecError::DimensionMismatch {
                expected,
                actual: source.len(),
            });
        }
    }
    let width = width as usize;
    write_planes(&sources[..planes.len()], width, height, width, w)
}

/// Encode positive-sized raw byte planes with a shared byte stride.
/// The final row needs no trailing padding. As in [`encode_byte_planes`],
/// planes follow wire order. Padding and extra trailing bytes are ignored.
/// Two passes over the input allow a non-seekable writer and one row of scratch.
pub fn encode_byte_planes_strided(
    planes: &[impl AsRef<[u8]>],
    width: u32,
    height: u32,
    stride: usize,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    let width = width as usize;
    if !(1..=15).contains(&planes.len()) {
        return Err(CodecError::InvalidData("invalid RLE plane layout".into()));
    }
    let needed = strided_len(width, height, stride)?;
    let mut sources = [&[][..]; 15];
    for (source, plane) in sources.iter_mut().zip(planes) {
        let bytes = plane.as_ref();
        *source = bytes.get(..needed).ok_or(CodecError::DimensionMismatch {
            expected: needed,
            actual: bytes.len(),
        })?;
    }
    write_planes(&sources[..planes.len()], width, height, stride, w)
}

fn write_planes(
    planes: &[&[u8]],
    width: usize,
    height: u32,
    stride: usize,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    let rows = if width == 0 { 0 } else { height as usize };
    write_rows(planes.len(), rows, w, |plane, y, out| {
        let start = y * stride;
        encode_row(&planes[plane][start..start + width], out);
    })
}

// Measure all segments before writing the header so the sink need not seek.
// PackBits starts afresh on every row, but only complete segments are padded.
fn write_rows(
    count: usize,
    rows: usize,
    w: &mut dyn Write,
    mut pack: impl FnMut(usize, usize, &mut Vec<u8>),
) -> Result<(), CodecError> {
    let mut scratch = Vec::new();
    let mut offsets = [0; 15];
    let mut offset = HEADER_SIZE;
    for (plane, slot) in offsets[..count].iter_mut().enumerate() {
        *slot = offset;
        for y in 0..rows {
            scratch.clear();
            pack(plane, y, &mut scratch);
            offset = advance(offset, scratch.len())?;
        }
        offset = advance(offset, (offset % 2) as usize)?;
    }
    write_header(w, count, &offsets)?;
    for plane in 0..count {
        let mut odd = false;
        for y in 0..rows {
            scratch.clear();
            pack(plane, y, &mut scratch);
            odd ^= scratch.len() % 2 != 0;
            w.write_all(&scratch)?;
        }
        if odd {
            w.write_all(&[0])?;
        }
    }
    Ok(())
}

fn advance(offset: u32, len: usize) -> Result<u32, CodecError> {
    u32::try_from(len)
        .ok()
        .and_then(|n| offset.checked_add(n))
        .ok_or_else(|| CodecError::InvalidData("RLE offset overflow".into()))
}

fn write_header(w: &mut dyn Write, count: usize, offsets: &[u32; 15]) -> Result<(), CodecError> {
    w.write_all(&(count as u32).to_le_bytes())?;
    for offset in offsets {
        w.write_all(&offset.to_le_bytes())?;
    }
    Ok(())
}

fn pixel_count(width: u32, height: u32) -> Result<usize, CodecError> {
    (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| CodecError::InvalidData("RLE dimensions overflow".into()))
}

fn checked_bits(bits: u16, channels: usize) -> Result<u16, CodecError> {
    if matches!(bits, 8 | 16) || (bits == 1 && channels == 1) {
        Ok(bits)
    } else {
        Err(CodecError::InvalidData(
            "invalid RLE sample precision".into(),
        ))
    }
}

fn strided_len(width: usize, height: u32, stride: usize) -> Result<usize, CodecError> {
    if width == 0 || height == 0 || stride < width {
        return Err(CodecError::InvalidData("invalid RLE plane layout".into()));
    }
    (height as usize - 1)
        .checked_mul(stride)
        .and_then(|n| n.checked_add(width))
        .ok_or_else(|| CodecError::InvalidData("RLE stride overflow".into()))
}

fn encode_planes<T>(
    pixels: &[T],
    (width, height): (u32, u32),
    stride: Option<usize>,
    channels: usize,
    bits: u16,
    sample: impl Fn(&T, usize) -> u32,
    w: &mut dyn Write,
) -> Result<(), CodecError> {
    let expected = match stride {
        Some(s) => strided_len(width as usize, height, s)?,
        None => pixel_count(width, height)?,
    };
    if pixels.len() < expected || (stride.is_none() && pixels.len() != expected) {
        return Err(CodecError::DimensionMismatch {
            expected,
            actual: pixels.len(),
        });
    }
    let width = width as usize;
    let stride = stride.unwrap_or(width);
    let rows = if width == 0 { 0 } else { height as usize };
    let row = |y: usize| &pixels[y * stride..y * stride + width];
    if bits < 16
        && (0..rows).any(|y| {
            row(y)
                .iter()
                .any(|p| (0..channels).any(|c| sample(p, c) >= (1 << bits)))
        })
    {
        return Err(CodecError::InvalidData(
            "RLE sample exceeds precision".into(),
        ));
    }
    let bytes = usize::from(bits.div_ceil(8));
    let mut row_bytes = Vec::new();
    write_rows(channels * bytes, rows, w, |plane, y, out| {
        let c = plane / bytes;
        let shift = (bytes - 1 - plane % bytes) * 8;
        let row = row(y);
        row_bytes.clear();
        row_bytes.extend(row.iter().map(|p| (sample(p, c) >> shift) as u8));
        encode_row(&row_bytes, out);
    })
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
