//! Palette output for standalone JPEG frames.
use super::{gray_or_color, CodecError, DctDecodeOptions, DctRegion, Image};

mod map;
mod one;
mod two;

/// Choose a palette in the original sample precision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteMode<'a> {
    /// Uniform channel levels, up to the requested number of colors.
    OnePass(usize),
    /// Select colors from the decoded RGB histogram. Grayscale uses uniform levels.
    TwoPass(usize),
    /// Use the supplied RGB entries in order, including duplicates.
    External(&'a [[u16; 3]]),
}

/// Dithering applied during palette mapping.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PaletteDither {
    None,
    /// Ordered for uniform levels. Adaptive and external palettes use error diffusion.
    Ordered,
    #[default]
    FloydSteinberg,
}

/// Indexed pixels with RGB entries at the source JPEG precision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexedRgb {
    pub palette: Vec<[u16; 3]>,
    /// Zero-based, row-major indices into the palette.
    pub indices: Image<u16>,
}

impl DctDecodeOptions {
    /// Quantize scaled JPEG luma into uniform grayscale levels, including
    /// RGB and YCbCr input. Equivalent to djpeg's -grayscale -colors.
    pub fn decode_indexed_luma(
        self,
        data: &[u8],
        width: u32,
        height: u32,
        levels: usize,
        dither: PaletteDither,
    ) -> Result<IndexedRgb, CodecError> {
        self.decode_indexed_luma_region(
            data,
            width,
            height,
            self.full_region(width, height)?,
            levels,
            dither,
        )
    }

    /// Quantize a scaled luma rectangle with dithering starting at its
    /// top left. Accepts 2–256 levels at 8 bits and 2–4096 at 12 bits.
    pub fn decode_indexed_luma_region(
        self,
        data: &[u8],
        width: u32,
        height: u32,
        region: DctRegion,
        levels: usize,
        dither: PaletteDither,
    ) -> Result<IndexedRgb, CodecError> {
        let (bits, _) = gray_or_color(data)?;
        if !(2..=1usize << bits).contains(&levels) {
            return Err(CodecError::InvalidData("invalid JPEG palette size".into()));
        }
        let luma = self.decode_luma_region(data, width, height, region)?;
        Ok(one::gray(&luma, bits, levels, dither))
    }

    /// Quantize the scaled output of an 8- or 12-bit grayscale, RGB or YCbCr frame.
    /// Generated palettes require at least 2 grayscale or 8 RGB entries.
    /// The maximum palette size is 256 at 8 bits and 4096 at 12 bits.
    /// All modes reconstruct the full scaled image before quantization.
    pub fn decode_indexed(
        self,
        data: &[u8],
        width: u32,
        height: u32,
        mode: PaletteMode<'_>,
        dither: PaletteDither,
    ) -> Result<IndexedRgb, CodecError> {
        self.decode_indexed_region(
            data,
            width,
            height,
            self.full_region(width, height)?,
            mode,
            dither,
        )
    }

    /// Quantize an exact rectangle of the scaled image. Adaptive palettes and
    /// dithering use only pixels in the region, starting at its top left.
    pub fn decode_indexed_region(
        self,
        data: &[u8],
        width: u32,
        height: u32,
        region: DctRegion,
        mode: PaletteMode<'_>,
        dither: PaletteDither,
    ) -> Result<IndexedRgb, CodecError> {
        let (bits, components) = gray_or_color(data)?;
        let gray = components == 1;
        let limit = 1usize << bits;
        match mode {
            PaletteMode::External(entries) => {
                if entries.is_empty()
                    || entries.len() > limit
                    || entries.iter().flatten().any(|&v| usize::from(v) >= limit)
                {
                    return Err(CodecError::InvalidData(
                        "invalid external JPEG palette".into(),
                    ));
                }
            }
            PaletteMode::OnePass(count) | PaletteMode::TwoPass(count) => {
                if count < (if gray { 2 } else { 8 }) || count > limit {
                    return Err(CodecError::InvalidData("invalid JPEG palette size".into()));
                }
                if gray {
                    return Ok(one::gray(
                        &self.decode_gray_region(data, width, height, region)?,
                        bits,
                        count,
                        dither,
                    ));
                }
            }
        }
        let image = if gray {
            let mono = self.decode_gray_region(data, width, height, region)?;
            Image::from_data(
                mono.width(),
                mono.height(),
                mono.data().iter().map(|&v| [v; 3]).collect(),
            )
            .ok_or_else(super::sample_count_error)?
        } else {
            self.decode_rgb_region(data, width, height, region)?
        };
        let palette = match mode {
            PaletteMode::OnePass(count) => return Ok(one::quantize(&image, bits, count, dither)),
            PaletteMode::TwoPass(count) => two::select(&image, bits, count)?,
            PaletteMode::External(entries) => entries.to_vec(),
        };
        let indices = map::map(&image, bits, &palette, dither);
        Ok(IndexedRgb { palette, indices })
    }
}
