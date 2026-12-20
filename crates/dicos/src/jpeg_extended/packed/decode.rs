use super::super::{gray_or_color, CodecError, ColorSpace, DctDecodeOptions, DctRegion};
use super::PackedRgb;

impl DctDecodeOptions {
    /// Decode grayscale, RGB or YCbCr JPEG into packed RGB rows.
    /// Supply the original dimensions and optionally a rectangle in scaled
    /// output coordinates. Grayscale is repeated across all three channels.
    /// Samples retain their JPEG precision, so 12-bit frames require a
    /// destination such as `u16`. Alpha is opaque (255 or 4095) and row
    /// padding is left untouched.
    pub fn decode_packed_rgb_into<T: Copy + TryFrom<u16>>(
        self,
        data: &[u8],
        dimensions: (u32, u32),
        region: Option<DctRegion>,
        layout: PackedRgb,
        output: &mut [T],
    ) -> Result<(), CodecError> {
        let (width, height) = dimensions;
        let region = match region {
            Some(r) => r,
            None => self.full_region(width, height)?,
        };
        let (bits, n) = gray_or_color(data)?;
        let convert = |v| {
            T::try_from(v).map_err(|_| {
                CodecError::Unsupported("destination cannot represent JPEG sample precision".into())
            })
        };
        let opaque = convert((1u16 << bits) - 1)?;
        let rows = layout.rows(region.width, region.height, output.len())?;
        let samples = self.region_samples(
            data,
            width,
            height,
            region,
            n,
            (n == 3).then_some(ColorSpace::Rgb),
        )?;
        let channels = layout.format.channels();
        let offsets = layout.format.rgb_offsets();
        let w = region.width as usize;
        let n = usize::from(n);
        for (start, row) in rows.zip(samples.chunks_exact(w * n)) {
            let dest = &mut output[start..start + w * channels];
            for (pixel, rgb) in dest.chunks_exact_mut(channels).zip(row.chunks_exact(n)) {
                if channels == 4 {
                    pixel.fill(opaque);
                }
                for (i, offset) in offsets.into_iter().enumerate() {
                    pixel[offset] = convert(rgb[if n == 1 { 0 } else { i }])?;
                }
            }
        }
        Ok(())
    }

    /// Decode packed RGB at 12-bit precision, promoting 8-bit frames before
    /// the inverse transform. As in [Self::decode_packed_rgb_into], grayscale
    /// fills all color lanes and regions use scaled coordinates. Alpha is 4095.
    pub fn decode_packed_rgb12_into(
        self,
        data: &[u8],
        dimensions: (u32, u32),
        region: Option<DctRegion>,
        layout: PackedRgb,
        output: &mut [u16],
    ) -> Result<(), CodecError> {
        super::super::check_source_pixels(dimensions.0, dimensions.1, self.max_pixels)?;
        let data = super::super::precision::promote(data)?;
        self.decode_packed_rgb_into(&data, dimensions, region, layout, output)
    }
}
