use super::{CodecError, DctDecodeOptions, DctRegion, GrayImage, RgbImage};
use crate::jpeg_header::{next, skip_fill};
use std::borrow::Cow;

impl DctDecodeOptions {
    /// Decode grayscale, YCbCr or direct RGB as 12-bit luma.
    pub fn decode_luma12(
        self,
        data: &[u8],
        width: u32,
        height: u32,
    ) -> Result<GrayImage<u16>, CodecError> {
        self.decode_luma12_region(data, width, height, self.full_region(width, height)?)
    }

    /// Reconstruct a grayscale rectangle at 12 bits in scaled output coordinates.
    pub fn decode_gray12_region(
        self,
        data: &[u8],
        width: u32,
        height: u32,
        region: DctRegion,
    ) -> Result<GrayImage<u16>, CodecError> {
        super::check_source_pixels(width, height, self.max_pixels)?;
        self.decode_gray_region(&promote(data)?, width, height, region)
    }

    /// Decode a scaled rectangle of grayscale, YCbCr or direct RGB as 12-bit luma.
    pub fn decode_luma12_region(
        self,
        data: &[u8],
        width: u32,
        height: u32,
        region: DctRegion,
    ) -> Result<GrayImage<u16>, CodecError> {
        super::check_source_pixels(width, height, self.max_pixels)?;
        self.decode_luma_region(&promote(data)?, width, height, region)
    }

    /// Reconstruct an RGB rectangle at 12 bits in scaled output coordinates.
    pub fn decode_rgb12_region(
        self,
        data: &[u8],
        width: u32,
        height: u32,
        region: DctRegion,
    ) -> Result<RgbImage, CodecError> {
        super::check_source_pixels(width, height, self.max_pixels)?;
        self.decode_rgb_region(&promote(data)?, width, height, region)
    }

    /// Reconstruct grayscale with a 12-bit IDCT, retaining fractional detail
    /// from 8-bit JPEGs before rounding. Native 12-bit frames pass through.
    pub fn decode_gray12(
        self,
        data: &[u8],
        width: u32,
        height: u32,
    ) -> Result<GrayImage<u16>, CodecError> {
        self.decode_gray12_region(data, width, height, self.full_region(width, height)?)
    }

    /// Reconstruct RGB at 12 bits, including chroma interpolation and color
    /// conversion. An 8-bit source is promoted before the IDCT.
    pub fn decode_rgb12(
        self,
        data: &[u8],
        width: u32,
        height: u32,
    ) -> Result<RgbImage, CodecError> {
        self.decode_rgb12_region(data, width, height, self.full_region(width, height)?)
    }
}

// A 12-bit IDCT has a center of 2048 instead of 128. Scaling dequantization
// by 16 preserves that ratio without changing entropy data or scan schedules.
pub(super) fn promote(data: &[u8]) -> Result<Cow<'_, [u8]>, CodecError> {
    let header = crate::jpeg_markers::read_header(data)?;
    if header.precision == 12 {
        return Ok(Cow::Borrowed(data));
    }
    if header.precision != 8 || !matches!(header.marker, 0xc0..=0xc2 | 0xc9 | 0xca) {
        return Err(CodecError::Unsupported(
            "expected 8- or 12-bit DCT JPEG".into(),
        ));
    }
    let invalid = || CodecError::InvalidData("invalid JPEG precision conversion".into());
    let mut rest = &skip_fill(data)[2..];
    let mut out = vec![255, 216];
    loop {
        let start = rest;
        let seg = next(&mut rest, false).ok_or_else(invalid)?;
        match seg.code {
            0xdb => super::hierarchy::dct::quantizers(seg.body, |id, table| {
                out.extend([255, 0xdb, 0, 131, id as u8 | 16]);
                for q in table {
                    let scaled = q.checked_mul(16).ok_or_else(|| {
                        CodecError::Unsupported(
                            "JPEG quantizer exceeds 12-bit promotion range".into(),
                        )
                    })?;
                    out.extend(scaled.to_be_bytes());
                }
                Ok(())
            })?,
            0xc0..=0xc2 | 0xc9 | 0xca => {
                let (&8, body) = seg.body.split_first().ok_or_else(invalid)? else {
                    return Err(invalid());
                };
                out.extend([255, seg.code.max(0xc1)]);
                out.extend(((seg.body.len() + 2) as u16).to_be_bytes());
                out.push(12);
                out.extend(body);
            }
            0xd9 => {
                out.extend(start);
                return Ok(Cow::Owned(out));
            }
            _ => out.extend(&start[..start.len() - rest.len()]),
        }
    }
}
