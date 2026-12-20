#![allow(dead_code)]
//! JPEG Lossless codec (ITU-T T.81 Annex H).
//!
//! Implements Process 14 with seven DPCM predictors and Huffman coding.
//! Grayscale, RGB and native sampled planes support mixed interleaved and separate scans (precision
//! `2..=16`), with point transform and row-aligned restart intervals
//! (H.1.1). Verified against libjpeg-turbo >= 3.0.
//!
//! # Overview
//!
//! This crate provides a pure-Rust implementation of the JPEG Lossless
//! compression standard as used in DICOM medical imaging. The codec uses
//! differential pulse-code modulation (DPCM) with selectable predictors
//! and Huffman entropy coding.
//!
//! # Predictors
//!
//! | Selection | Formula               | Name        |
//! |-----------|-----------------------|-------------|
//! | 1         | Ra                    | Left        |
//! | 2         | Rb                    | Above       |
//! | 3         | Rc                    | Above-left  |
//! | 4         | Ra + Rb - Rc          | Linear      |
//! | 5         | Ra + (Rb - Rc) / 2    |             |
//! | 6         | Rb + (Ra - Rc) / 2    |             |
//! | 7         | (Ra + Rb) / 2         | Average     |
//!
//! # Example
//!
//! ```
//! # #[cfg(feature = "encode")]
//! # {
//! use jpegli::{encode, decode};
//!
//! let pixels = vec![100u16, 200, 300, 400];
//! let mut buf = Vec::new();
//! encode(&pixels, 2, 2, &mut buf).unwrap();
//!
//! let (decoded, _, _) = decode(&buf, 2, 2).unwrap();
//! assert_eq!(decoded, pixels);
//! # }
//! ```

pub mod error;

mod decode;
#[cfg(feature = "encode")]
mod encode;
mod huffman;
mod legacy_predict;
mod markers;
mod packed;
pub use packed::{PackedRgb, RgbFormat};
mod scan;
pub use markers::{
    read_adobe_header, read_icc_profile, read_jfif_header, split_jpeg_tables, visit_markers,
    AdobeHeader, JfifHeader,
};
#[cfg(feature = "encode")]
pub use markers::{replace_icc_profile, write_icc_profile, write_jfif_header, write_marker};

pub use decode::{
    decode, decode_image, decode_image_sv1, decode_into, decode_into_u8, decode_planes,
    decode_planes_sv1, decode_region_into, decode_region_into_u8, decode_rgb, decode_rgb_sv1,
    decode_sv1, decode_sv1_into, decode_sv1_into_u8, decode_sv1_region_into,
    decode_sv1_region_into_u8, read_header, DecodeOptions, DecodedImage, Header, HuffmanTables,
    Preview, Region, ScanTables,
};
#[cfg(feature = "encode")]
pub use encode::{
    encode, encode_abbreviated, encode_planes, encode_rgb, encode_strided, encode_strided_u8,
    encode_with_options, ColorMarker, EncodeOptions,
};

fn strided_len(width: usize, height: usize, components: usize, stride: usize) -> Option<usize> {
    if width == 0 || height == 0 || !(1..=255).contains(&components) {
        return None;
    }
    let row = width.checked_mul(components)?;
    if stride < row {
        return None;
    }
    stride.checked_mul(height - 1)?.checked_add(row)
}

/// DICOM Transfer Syntax UID for JPEG Lossless, Non-Hierarchical (Process 14, SV1).
pub const TRANSFER_SYNTAX_UID: &str = "1.2.840.10008.1.2.4.70";

/// One JPEG Lossless component at its native resolution, without MCU padding.
/// The width is the frame width times the horizontal sampling factor divided
/// by the largest horizontal factor, rounded up. Height follows the same rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Component {
    /// Component identifier in SOF3 and SOS.
    pub id: u8,
    /// Horizontal and vertical sampling factors, each in 1..=4.
    pub sampling: (u8, u8),
    /// Row-major unsigned samples at the frame's precision.
    pub samples: Vec<u16>,
}
/// One JPEG Lossless scan. Components are zero-based indices into the
/// frame, in increasing order within each scan (T.81 A.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanSpec {
    pub components: Vec<usize>,
    /// Predictor selection value from 1 through 7.
    pub predictor: u8,
    /// Low bits to discard before prediction. Must be below the frame precision.
    pub point_transform: u8,
    /// MCU rows per restart interval. Zero disables restarts.
    pub restart_interval_rows: u16,
}
