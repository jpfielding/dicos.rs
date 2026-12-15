#![no_main]

//! Fuzz target: the DICOM RLE decoder must never panic on arbitrary input.
//!
//! The first 4 bytes are consumed as two little-endian `u16` dimensions, each
//! clamped to `1..=512`, and the remainder is fed to `jpegrle::decode` at those
//! dimensions. Any `Err` is an acceptable, well-typed rejection; only a panic
//! is a finding.

use libfuzzer_sys::fuzz_target;

fn clamp_dim(bytes: [u8; 2]) -> u32 {
    u32::from(u16::from_le_bytes(bytes)).clamp(1, 512)
}

fuzz_target!(|data: &[u8]| {
    if data.len() < 4 {
        return;
    }
    let width = clamp_dim([data[0], data[1]]);
    let height = clamp_dim([data[2], data[3]]);
    let frame = &data[4..];
    let _ = jpegrle::decode_byte_planes(frame, width, height);
    let _ = jpegrle::decode(frame, width, height);
    let _ = jpegrle::decode_gray(frame, width, height, 1);
    let _ = jpegrle::decode_gray32(frame, width, height);
    let _ = jpegrle::decode_rgb(frame, width, height, 8);
    let _ = jpegrle::decode_rgb(frame, width, height, 16);
    let _ = jpegrle::decode_rgb32(frame, width, height);
});
