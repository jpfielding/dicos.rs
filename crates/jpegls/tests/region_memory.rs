#![cfg(feature = "encode")]
use jpegls::{
    decode_region_into, decode_sampled_image, CodecError, EncodeOptions, InterleaveMode,
    PlanarEncoder, Region,
};

#[test]
fn tiny_crop_exceeds_full_frame_budget_and_still_checks_eoi() {
    // 33 native planes × 2 MiB each. Reuse one plane during encoding.
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    let mut bytes = Vec::new();
    let mut encoder = PlanarEncoder::new(1024, 1024, 33, &opts, &mut bytes).unwrap();
    let mut plane = vec![0; 1024 * 1024];
    for component in 1..=33 {
        plane[1] = component;
        encoder.encode_plane(&plane).unwrap();
    }
    encoder.finish().unwrap();
    assert!(matches!(
        decode_sampled_image(&bytes),
        Err(CodecError::InvalidData(reason)) if reason.contains("limit")
    ));

    let region = Region {
        x: 1,
        y: 0,
        width: 1,
        height: 1,
    };
    let crop = |data: &[u8], out: &mut [u16]| {
        decode_region_into(data, region, out, 1, InterleaveMode::Planar)
    };
    let mut out = [0; 33];
    crop(&bytes, &mut out).unwrap();
    assert!(out.into_iter().eq(1..=33));

    // Every requested pixel is available before the missing EOI.
    out.fill(255);
    crop(bytes.strip_suffix(&[0xff, 0xd9]).unwrap(), &mut out).unwrap_err();
    assert_eq!(out, [255; 33]);
}
