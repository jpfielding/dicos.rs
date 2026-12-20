//! DICOM RLE PackBits lossless codec.
//!
//! Implements DICOM PS3.5 Annex G Run Length Encoding.
//! 16-bit images are split into high-byte and low-byte segments
//! for improved compression.

pub mod error;

mod decode;
#[cfg(feature = "encode")]
mod encode;
mod packbits;

pub use decode::{
    decode, decode_byte_planes, decode_byte_planes_strict, decode_gray, decode_gray32,
    decode_region_into, decode_rgb, decode_rgb32, SegmentOrder,
};
#[cfg(feature = "encode")]
pub use encode::{
    encode, encode_byte_planes, encode_byte_planes_strided, encode_gray, encode_gray32,
    encode_gray32_strided, encode_gray_strided, encode_rgb, encode_rgb32, encode_rgb32_strided,
    encode_rgb_strided,
};
pub use packbits::decode_segment_into;

/// DICOM Transfer Syntax UID for RLE Lossless.
pub const TRANSFER_SYNTAX_UID: &str = "1.2.840.10008.1.2.5";
