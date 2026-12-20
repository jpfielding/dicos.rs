use super::super::encode_samples;
use crate::{error::CodecError, Jpeg2kOptions};
use std::io::Write;

fn active<T: Copy>(
    pixels: &[T],
    width: u32,
    height: u32,
    stride: usize,
) -> Result<impl ExactSizeIterator<Item = T> + '_, CodecError> {
    let expected = super::required(width, height, stride)?;
    if pixels.len() < expected {
        return Err(CodecError::DimensionMismatch {
            expected,
            actual: pixels.len(),
        });
    }
    // The checked strided extent bounds both the active count and every index.
    let width = width as usize;
    Ok((0..width * height as usize).map(move |i| pixels[i / width * stride + i % width]))
}

macro_rules! encoders {
    ($word:ty, $gray:ident, $rgb:ident, $rgba:ident) => {
        /// Encode grayscale words with a row stride in pixels.
        /// Signed words must be sign-extended to the input width.
        pub fn $gray(
            pixels: &[$word],
            width: u32,
            height: u32,
            stride: usize,
            options: &Jpeg2kOptions,
            writer: &mut dyn Write,
        ) -> Result<(), CodecError> {
            let samples = active(pixels, width, height, stride)?.map(|v| [v]);
            encode_samples(samples, width, height, options, writer)
        }

        /// Encode unsigned RGB with a row stride in triplets.
        pub fn $rgb(
            pixels: &[[$word; 3]],
            width: u32,
            height: u32,
            stride: usize,
            options: &Jpeg2kOptions,
            writer: &mut dyn Write,
        ) -> Result<(), CodecError> {
            let samples = active(pixels, width, height, stride)?;
            encode_samples(samples, width, height, options, writer)
        }

        /// Encode straight unsigned RGBA as JP2 or JPH with a stride in pixels.
        pub fn $rgba(
            pixels: &[[$word; 4]],
            width: u32,
            height: u32,
            stride: usize,
            options: &Jpeg2kOptions,
            writer: &mut dyn Write,
        ) -> Result<(), CodecError> {
            let samples = active(pixels, width, height, stride)?;
            super::super::jp2::encode_rgba(samples, width, height, options, writer)
        }
    };
}

encoders!(u16, encode, encode_rgb, encode_jp2_rgba);
encoders!(u32, encode_gray32, encode_rgb32, encode_jp2_rgba32);
encoders!(u64, encode_gray64, encode_rgb64, encode_jp2_rgba64);
