use super::{gray_or_color, CodecError, ColorSpace, DctDecodeOptions, DctRegion, Image};

/// Dithering for packed RGB565 output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Rgb565Dither {
    #[default]
    None,
    /// libjpeg-turbo's 4×4 ordered pattern.
    Ordered,
}

impl DctDecodeOptions {
    /// Decode 8-bit grayscale, RGB or YCbCr to packed words (red in bits
    /// 15–11, green in 10–5, blue in 4–0). Dithering uses scaled coordinates.
    pub fn decode_rgb565(
        self,
        data: &[u8],
        width: u32,
        height: u32,
        dither: Rgb565Dither,
    ) -> Result<Image<u16>, CodecError> {
        self.decode_rgb565_region(
            data,
            width,
            height,
            self.full_region(width, height)?,
            dither,
        )
    }

    /// Pack an exact scaled rectangle. Ordered dithering uses absolute scaled
    /// coordinates, so adjacent regions match a single full-frame decode.
    pub fn decode_rgb565_region(
        self,
        data: &[u8],
        width: u32,
        height: u32,
        region: DctRegion,
        dither: Rgb565Dither,
    ) -> Result<Image<u16>, CodecError> {
        const MATRIX: [[u16; 4]; 4] =
            [[10, 2, 8, 0], [6, 14, 4, 12], [9, 1, 11, 3], [5, 13, 7, 15]];
        let (bits, n) = gray_or_color(data)?;
        if bits != 8 {
            return Err(CodecError::Unsupported("RGB565 requires 8-bit JPEG".into()));
        }
        let (w, h) = (region.width, region.height);
        let mut samples = self.region_samples(
            data,
            width,
            height,
            region,
            n,
            (n == 3).then_some(ColorSpace::Rgb),
        )?;
        let stride = usize::from(n);
        let count = samples.len() / stride;
        for i in 0..count {
            let d = match dither {
                Rgb565Dither::None => 0,
                Rgb565Dither::Ordered => {
                    MATRIX[(region.y as usize + i / w as usize) % 4]
                        [(region.x as usize + i % w as usize) % 4]
                }
            };
            // Grayscale dithers one value before replication. Color applies
            // half the offset to the extra bit of green precision.
            let r = (samples[i * stride] + d).min(255);
            let (g, b) = if n == 1 {
                (r, r)
            } else {
                (
                    (samples[i * stride + 1] + d / 2).min(255),
                    (samples[i * stride + 2] + d).min(255),
                )
            };
            samples[i] = ((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3);
        }
        samples.truncate(count);
        Image::from_data(w, h, samples).ok_or_else(super::sample_count_error)
    }
}
