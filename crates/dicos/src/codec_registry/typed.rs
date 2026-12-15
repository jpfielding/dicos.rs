//! Dataset-aware integer dispatch. A raw transfer syntax UID alone cannot
//! distinguish sample width, signedness or planar configuration.
use crate::{img::Image, tag, Dataset, DicosError, GrayImage, RgbImage, RgbImage32, RgbImage64};

/// An integer frame in its smallest supported allocation class.
/// Palette and YBR images are rendered as RGB. Monochrome values retain
/// stored polarity, without a modality or presentation transform.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Frame {
    Gray(GrayImage<u16>),
    SignedGray(GrayImage<i16>),
    Gray32(GrayImage<u32>),
    SignedGray32(GrayImage<i32>),
    Gray64(GrayImage<u64>),
    SignedGray64(GrayImage<i64>),
    Rgb(RgbImage),
    Rgb32(RgbImage32),
    Rgb64(RgbImage64),
}

/// Decode a zero-based frame using the dataset's pixel metadata and syntax.
/// For floating-point pixels use [Dataset::float_frame] or
/// [Dataset::double_float_frame].
pub fn decode_typed_frame(ds: &Dataset, index: usize) -> Result<Frame, DicosError> {
    let bits = ds
        .bits_allocated()
        .ok_or_else(|| DicosError::InvalidFile("missing Bits Allocated".into()))?;
    let photo = ds.get_string(tag::PHOTOMETRIC_INTERPRETATION);
    if !matches!(photo, Some("MONOCHROME1" | "MONOCHROME2")) {
        return match bits {
            1..=16 => ds.rgb_frame(index).map(Frame::Rgb),
            17..=32 => ds.rgb32_frame(index).map(Frame::Rgb32),
            _ => ds.rgb64_frame(index).map(Frame::Rgb64),
        };
    }
    // The grayscale readers sign-extend stored two's-complement samples.
    macro_rules! gray {
        ($image:expr, $unsigned:ident, $signed:ident, $ty:ty) => {{
            let image = $image?;
            if ds.pixel_representation() == Some(1) {
                let (w, h) = (image.width(), image.height());
                let pixels = image.into_data().into_iter().map(|x| x as $ty).collect();
                Frame::$signed(Image::from_data(w, h, pixels).expect("one output per input sample"))
            } else {
                Frame::$unsigned(image)
            }
        }};
    }
    Ok(match bits {
        1..=16 => gray!(ds.gray_frame(index), Gray, SignedGray, i16),
        17..=32 => gray!(ds.gray32_frame(index), Gray32, SignedGray32, i32),
        _ if ds.unknown_j2k_word_size() => Frame::Gray(ds.gray_frame(index)?),
        _ => gray!(ds.gray64_frame(index), Gray64, SignedGray64, i64),
    })
}

/// Sample type accepted by [encode_typed_frames].
pub trait FrameSample: Copy {
    #[doc(hidden)]
    fn store(
        ds: &mut Dataset,
        frames: &[Image<Self>],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError>;
}

/// Store one or more integer images and their pixel metadata. Use u16/i16
/// for 1–16 stored bits, u32/i32 for 17–32, and u64/i64 for 33–64.
/// Unsigned triples select RGB. The transfer syntax must support the layout.
/// DCT JPEG uses quality 90. Use the dedicated setters for other qualities.
pub fn encode_typed_frames<T: FrameSample>(
    ds: &mut Dataset,
    frames: &[Image<T>],
    bits: u16,
    uid: &str,
) -> Result<(), DicosError> {
    T::store(ds, frames, bits, uid)
}

macro_rules! samples {
    ($ty:ty, $setter:ident) => {
        impl FrameSample for $ty {
            fn store(
                ds: &mut Dataset,
                frames: &[Image<Self>],
                bits: u16,
                uid: &str,
            ) -> Result<(), DicosError> {
                ds.$setter(frames, bits, uid)
            }
        }
    };
}

samples!(i16, set_signed_gray_frames);
samples!(u32, set_gray32_frames_with_precision);
samples!(i32, set_signed_gray32_frames_with_precision);
samples!(u64, set_gray64_frames_with_precision);
samples!(i64, set_signed_gray64_frames_with_precision);
samples!([u32; 3], set_rgb32_frames_with_precision);
samples!([u64; 3], set_rgb64_frames_with_precision);

impl FrameSample for u16 {
    fn store(
        ds: &mut Dataset,
        frames: &[Image<Self>],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError> {
        #[cfg(feature = "color-jpeg")]
        if uid == crate::transfer::JPEG_BASELINE && bits == 8 {
            return ds.set_jpeg_baseline_frames(frames, 90);
        }
        #[cfg(feature = "jpeg-extended")]
        if matches!(bits, 8 | 12) && crate::transfer::TransferSyntax::from(uid).is_jpeg_dct() {
            return ds.set_jpeg_dct_frames(frames, bits as u8, 90, uid);
        }
        ds.set_gray_frames(frames, bits, uid)
    }
}
impl FrameSample for [u16; 3] {
    fn store(
        ds: &mut Dataset,
        frames: &[Image<Self>],
        bits: u16,
        uid: &str,
    ) -> Result<(), DicosError> {
        #[cfg(feature = "color-jpeg")]
        if uid == crate::transfer::JPEG_BASELINE && bits == 8 {
            return ds.set_jpeg_baseline_rgb_frames(frames, 90);
        }
        #[cfg(feature = "jpeg-extended")]
        if matches!(bits, 8 | 12) && crate::transfer::TransferSyntax::from(uid).is_jpeg_dct() {
            return ds.set_legacy_jpeg_rgb_frames(frames, bits as u8, 90, uid);
        }
        if bits == 1 {
            return ds.set_binary_color_frames(frames, crate::BinaryColorLayout::Rgb, uid);
        }
        ds.set_rgb_frames(frames, bits, uid)
    }
}
