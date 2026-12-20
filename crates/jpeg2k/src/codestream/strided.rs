//! JPEG 2000 with caller-supplied row strides.
//!
//! Strides count pixels, including any padding between rows. An RGB triplet
//! or RGBA quadruplet counts as one pixel. No trailing padding is required.
//! Encoding reads only active pixels. Decoding stages the complete image
//! before copying active rows, leaving padding and failed outputs untouched.
//! For reduced decoding, width and height describe the original image
//! (zero accepts the stream dimension). The return value gives the output
//! dimensions after rounding both absolute grid endpoints.

use crate::error::CodecError;

#[cfg(feature = "encode")]
mod input;
mod output;
#[cfg(feature = "encode")]
pub use input::*;
pub use output::*;

fn required(width: u32, height: u32, stride: usize) -> Result<usize, CodecError> {
    let width = width as usize;
    if width == 0 || height == 0 || stride < width {
        return Err(CodecError::InvalidData(
            "invalid pixel dimensions or row stride".into(),
        ));
    }
    (height as usize - 1)
        .checked_mul(stride)
        .and_then(|offset| offset.checked_add(width))
        .ok_or_else(|| CodecError::InvalidData("strided pixel extent overflow".into()))
}
