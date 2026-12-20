use crate::error::CodecError;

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

    pub(crate) fn rgb_offsets(self) -> [usize; 3] {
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
/// Input alpha is ignored. Output alpha is opaque at the encoded precision.
/// The three JPEG planes are interpreted in RGB order without color conversion.
/// Grayscale output is replicated into all three color lanes.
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
    fn stride_for(self, width: u32) -> Option<usize> {
        if self.stride == 0 {
            (width as usize).checked_mul(self.format.channels())
        } else {
            Some(self.stride)
        }
    }

    /// Minimum number of samples for a packed frame or output rectangle.
    /// Returns `None` for empty dimensions, short rows or arithmetic overflow.
    pub fn required_samples(self, width: u32, height: u32) -> Option<usize> {
        crate::strided_len(
            width as usize,
            height as usize,
            self.format.channels(),
            self.stride_for(width)?,
        )
    }

    pub(crate) fn checked_stride(
        self,
        width: u32,
        height: u32,
        len: usize,
    ) -> Result<usize, CodecError> {
        self.required_samples(width, height)
            .filter(|&n| n <= len)
            .and_then(|_| self.stride_for(width))
            .ok_or_else(|| {
                CodecError::InvalidData(
                    "invalid packed RGB dimensions, stride or buffer length".into(),
                )
            })
    }

    pub(crate) fn row_start(self, y: usize, height: usize, stride: usize) -> usize {
        (if self.bottom_up { height - 1 - y } else { y }) * stride
    }
}
