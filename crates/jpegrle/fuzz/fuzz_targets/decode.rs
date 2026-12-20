#![no_main]

//! Fuzz target: the DICOM RLE decoder must never panic on arbitrary input.
//!
//! The first 4 bytes are consumed as two little-endian `u16` dimensions, each
//! clamped to `1..=512`, and the remainder is fed to `jpegrle::decode` at those
//! dimensions. Region decoders must preserve their destination on error
//! and match strict segment decoding on success.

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

    // Read the first sample so even corruption in the last row must
    // prevent an early write. Exercise both standard and reversed order.
    let strict = jpegrle::decode_byte_planes_strict(frame, width, height);
    for order in [
        jpegrle::SegmentOrder::MsbFirst,
        jpegrle::SegmentOrder::LsbFirst,
    ] {
        let mut pixel = [0xa55a];
        let result =
            order.decode_gray_region_into(frame, (width, height), 0..1, 0..1, 16, 1, &mut pixel);
        match &strict {
            Ok(planes) if planes.len() == 2 => {
                result.unwrap();
                let bytes = [planes[0][0], planes[1][0]];
                assert_eq!(
                    pixel[0],
                    match order {
                        jpegrle::SegmentOrder::MsbFirst => u16::from_be_bytes(bytes),
                        jpegrle::SegmentOrder::LsbFirst => u16::from_le_bytes(bytes),
                    }
                );
            }
            _ => {
                assert!(result.is_err());
                assert_eq!(pixel, [0xa55a]);
            }
        }
    }
});
