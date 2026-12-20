//! Interleaved RGB input and output with optional row padding.
use super::CodecError;

mod decode;
#[cfg(feature = "jpeg-extended")]
mod encode;

/// Channel order in memory. The fourth channel can also be unused padding.
/// Encoding ignores alpha and decoding sets it to the maximum sample value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RgbFormat {
    #[default]
    Rgb,
    Bgr,
    Rgba,
    Bgra,
    Argb,
    Abgr,
}

impl RgbFormat {
    /// Number of consecutive samples occupied by each pixel.
    pub const fn channels(self) -> usize {
        match self {
            Self::Rgb | Self::Bgr => 3,
            _ => 4,
        }
    }

    fn rgb_offsets(self) -> [usize; 3] {
        match self {
            Self::Rgb | Self::Rgba => [0, 1, 2],
            Self::Bgr | Self::Bgra => [2, 1, 0],
            Self::Argb => [1, 2, 3],
            Self::Abgr => [3, 2, 1],
        }
    }
}

/// Packed buffer layout. Defaults to tightly packed, top-down RGB.
///
/// Decode directly into the active part of a padded BGR buffer.
///
/// ```
/// # #[cfg(feature = "jpeg-extended")] {
/// use dicos::jpeg_extended::{Color, DctDecodeOptions, DctOptions, PackedRgb, RgbFormat};
/// use dicos::transfer::JPEG_BASELINE;
///
/// let layout = PackedRgb { format: RgbFormat::Bgr, stride: 4, bottom_up: true };
/// let input = [0u8, 0, 255, 0, 255, 0, 0];
/// let jpeg = DctOptions::new(8, 95).encode_packed_rgb(
///     &input, (1, 2), layout, JPEG_BASELINE, Color::Ycbcr444,
/// )?;
/// let mut output = [42u8; 7];
/// DctDecodeOptions::default().decode_packed_rgb_into(
///     &jpeg, (1, 2), None, layout, &mut output,
/// )?;
/// assert_eq!(output[3], 42); // Row padding stays untouched.
/// # }
/// # Ok::<(), dicos::CodecError>(())
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PackedRgb {
    pub format: RgbFormat,
    /// Distance in samples between rows. Zero uses the active row width.
    /// No trailing padding is required after the last row in memory.
    pub stride: usize,
    /// Store the bottom row first in memory.
    pub bottom_up: bool,
}

impl PackedRgb {
    fn rows(
        self,
        width: u32,
        height: u32,
        len: usize,
    ) -> Result<impl Iterator<Item = usize>, CodecError> {
        let invalid = || {
            CodecError::InvalidData("invalid packed RGB dimensions, stride or buffer length".into())
        };
        let active = (width as usize)
            .checked_mul(self.format.channels())
            .ok_or_else(invalid)?;
        let last = (height as usize).checked_sub(1).ok_or_else(invalid)?;
        let stride = if self.stride == 0 {
            active
        } else {
            self.stride
        };
        if active == 0
            || stride < active
            || last > len.checked_sub(active).ok_or_else(invalid)? / stride
        {
            return Err(invalid());
        }
        Ok((0..=last).map(move |y| (if self.bottom_up { last - y } else { y }) * stride))
    }
}
