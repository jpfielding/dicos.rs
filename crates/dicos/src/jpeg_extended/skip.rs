use super::{sample_count_error, CodecError, DctDecodeOptions, DctRegion, Image};
use std::ops::Range;

impl DctDecodeOptions {
    /// Decode grayscale, omitting a half-open range of scaled output rows.
    /// The range must be in bounds and leave at least one row. For example,
    /// `3..8` corresponds to `djpeg -skip 3,7`. Skips touching either edge
    /// use the region decoder. Interior skips omit complete iMCU rows
    /// when possible, retaining neighbors for chroma interpolation. Unsupported
    /// coefficient rewrites fall back to full reconstruction.
    pub fn decode_gray_skip_rows(
        self,
        data: &[u8],
        width: u32,
        height: u32,
        rows: Range<u32>,
    ) -> Result<Image<u16>, CodecError> {
        self.skip(data, width, height, rows, |bytes, h, r| {
            self.decode_gray_region(bytes, width, h, r)
        })
    }

    /// Like [Self::decode_gray_skip_rows], accepting color input and returning luma.
    pub fn decode_luma_skip_rows(
        self,
        data: &[u8],
        width: u32,
        height: u32,
        rows: Range<u32>,
    ) -> Result<Image<u16>, CodecError> {
        self.skip(data, width, height, rows, |bytes, h, r| {
            self.decode_luma_region(bytes, width, h, r)
        })
    }

    /// Like [Self::decode_gray_skip_rows], returning RGB from RGB or YCbCr.
    pub fn decode_rgb_skip_rows(
        self,
        data: &[u8],
        width: u32,
        height: u32,
        rows: Range<u32>,
    ) -> Result<Image<[u16; 3]>, CodecError> {
        self.skip(data, width, height, rows, |bytes, h, r| {
            self.decode_rgb_region(bytes, width, h, r)
        })
    }

    /// Like [Self::decode_gray_skip_rows], returning CMYK from CMYK or YCCK.
    pub fn decode_cmyk_skip_rows(
        self,
        data: &[u8],
        width: u32,
        height: u32,
        rows: Range<u32>,
    ) -> Result<Image<[u16; 4]>, CodecError> {
        self.skip(data, width, height, rows, |bytes, h, r| {
            self.decode_cmyk_region(bytes, width, h, r)
        })
    }

    /// Like [Self::decode_gray_skip_rows], returning two independent channels.
    pub fn decode_pair_skip_rows(
        self,
        data: &[u8],
        width: u32,
        height: u32,
        rows: Range<u32>,
    ) -> Result<Image<[u16; 2]>, CodecError> {
        self.skip(data, width, height, rows, |bytes, h, r| {
            self.decode_pair_region(bytes, width, h, r)
        })
    }

    fn skip<T: Copy>(
        self,
        data: &[u8],
        width: u32,
        height: u32,
        rows: Range<u32>,
        decode: impl FnOnce(&[u8], u32, DctRegion) -> Result<Image<T>, CodecError>,
    ) -> Result<Image<T>, CodecError> {
        let full = self.full_region(width, height)?;
        if rows.start > rows.end
            || rows.end > full.height
            || (rows.start == 0 && rows.end == full.height)
        {
            return Err(CodecError::InvalidData(
                "invalid scaled JPEG row skip".into(),
            ));
        }
        if rows.is_empty() {
            return decode(data, height, full);
        }
        let kept = full.height - (rows.end - rows.start);
        if rows.start == 0 || rows.end == full.height {
            return decode(
                data,
                height,
                DctRegion {
                    y: if rows.start == 0 { rows.end } else { 0 },
                    height: kept,
                    ..full
                },
            );
        }
        let image = match self.omit_blocks(data, width, height, &rows) {
            Some((bytes, h)) => decode(&bytes, h, self.full_region(width, h)?)?,
            None => decode(data, height, full)?,
        };
        let stride = full.width as usize;
        let tail = (full.height - rows.end) as usize * stride;
        let mut pixels = image.into_data();
        let src = pixels.len() - tail;
        pixels.copy_within(src.., rows.start as usize * stride);
        pixels.truncate(kept as usize * stride);
        Image::from_data(full.width, kept, pixels).ok_or_else(sample_count_error)
    }

    fn omit_blocks(
        self,
        data: &[u8],
        width: u32,
        height: u32,
        rows: &Range<u32>,
    ) -> Option<(Vec<u8>, u32)> {
        use super::coefficient_writer::{check_source_blocks, max_factors, validate_planes};
        let mut header = self.rewrite_header(data, width, height)?;
        let v = max_factors(&header).1 as u32;
        // Keep one full iMCU on either side of the join so interpolation
        // cannot use samples across the gap. Alignment preserves IDCT phase.
        let scaled = u32::from(self.scale_eighths) * v;
        let first = rows.start.div_ceil(scaled) + 1;
        let end = (rows.end / scaled).checked_sub(1)?;
        if first >= end {
            return None;
        }
        check_source_blocks(&header, self.max_blocks).ok()?;
        let start = (first * 8 * v) as u16;
        let end = (end * 8 * v) as u16;
        let planes =
            super::hierarchy::dct::read_skipped_coefficients(data, start..end, self.max_scans)
                .ok()?;
        header.height -= end - start;
        validate_planes(&header, &planes).ok()?;
        let bytes = super::DctTransformOptions {
            markers: super::MarkerCopy::None,
            ..Default::default()
        }
        .write_edited(data, &header, &planes, false)
        .ok()?;
        Some((bytes, header.height.into()))
    }
}
