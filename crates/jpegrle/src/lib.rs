//! DICOM RLE PackBits lossless codec.
//!
//! Implements DICOM PS3.5 Annex G Run Length Encoding.
//! 16-bit images are split into high-byte and low-byte segments
//! for improved compression.

pub mod error;

mod decode;
mod encode;
mod packbits;

pub use decode::{
    decode, decode_byte_planes, decode_byte_planes_strict, decode_gray, decode_gray32, decode_rgb,
    decode_rgb32,
};
pub use encode::{
    encode, encode_byte_planes, encode_gray, encode_gray32, encode_rgb, encode_rgb32,
};

/// DICOM Transfer Syntax UID for RLE Lossless.
pub const TRANSFER_SYNTAX_UID: &str = "1.2.840.10008.1.2.5";
