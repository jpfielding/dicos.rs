use super::super::{decode_gray, decode_quads, decode_triplets};
use crate::{error::CodecError, DecodeOptions};

fn copy_rows<P: Copy>(
    (pixels, width, height): (Vec<P>, u32, u32),
    output: &mut [P],
    stride: usize,
) -> Result<(u32, u32), CodecError> {
    let expected = super::required(width, height, stride)?;
    if output.len() < expected {
        return Err(CodecError::DimensionMismatch {
            expected,
            actual: output.len(),
        });
    }
    // The validated extent also bounds the packed length.
    let row = width as usize;
    if pixels.len() != row * height as usize {
        return Err(CodecError::InvalidData(
            "unexpected decoded pixel count".into(),
        ));
    }
    for (dst, src) in output[..expected]
        .chunks_mut(stride)
        .zip(pixels.chunks_exact(row))
    {
        dst[..row].copy_from_slice(src);
    }
    Ok((width, height))
}

macro_rules! decoder {
    ($name:ident, $packed:ident, $pixel:ty, $description:literal) => {
        #[doc = $description]
        ///
        /// Width and height check the original dimensions (zero accepts any).
        /// Returns the decoded dimensions after resolution reduction. Stride
        /// counts output pixels. The final row needs no trailing padding.
        /// Padding is untouched and errors leave the entire output unchanged.
        pub fn $name(
            data: &[u8],
            width: u32,
            height: u32,
            opts: DecodeOptions,
            output: &mut [$pixel],
            stride: usize,
        ) -> Result<(u32, u32), CodecError> {
            copy_rows($packed(data, width, height, opts)?, output, stride)
        }
    };
}

decoder!(
    decode,
    decode_gray,
    u16,
    "Decode grayscale into 16-bit words."
);
decoder!(
    decode_gray32,
    decode_gray,
    u32,
    "Decode grayscale into 32-bit words."
);
decoder!(
    decode_gray64,
    decode_gray,
    u64,
    "Decode grayscale into 64-bit words."
);
decoder!(
    decode_rgb,
    decode_triplets,
    [u16; 3],
    "Decode RGB into 16-bit triplets."
);
decoder!(
    decode_rgb32,
    decode_triplets,
    [u32; 3],
    "Decode RGB into 32-bit triplets."
);
decoder!(
    decode_rgb64,
    decode_triplets,
    [u64; 3],
    "Decode RGB into 64-bit triplets."
);
decoder!(
    decode_rgba,
    decode_quads,
    [u16; 4],
    "Decode straight RGBA into 16-bit quadruplets."
);
decoder!(
    decode_rgba32,
    decode_quads,
    [u32; 4],
    "Decode straight RGBA into 32-bit quadruplets."
);
decoder!(
    decode_rgba64,
    decode_quads,
    [u64; 4],
    "Decode straight RGBA into 64-bit quadruplets."
);
