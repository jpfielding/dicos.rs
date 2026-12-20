#![cfg(feature = "jpeg-extended")]

use dicos::{
    jpeg_extended::{
        decode_hierarchical_planes, encode_hierarchical_planes_with_expansions,
        encode_hierarchical_planes_with_metadata, encode_hierarchical_ybr_with_expansions,
        encode_hierarchical_ybr_with_metadata, Color,
    },
    jpeg_markers::{read_icc_profile, write_icc_profile, write_marker, Metadata},
    transfer::*,
    GrayImage,
};

fn compare(uid: &str, plain: &[u8], encode: impl Fn(&Metadata) -> Vec<u8>) {
    let mut metadata = Metadata::default();
    assert_eq!(encode(&metadata), plain);
    let profile: Vec<_> = (0..70_000).map(|i| i as u8).collect();
    let comment = b"embedded markers \xff\xde\xff\xd9";
    metadata.add_marker(0xe1, b"Exif\0\0").unwrap();
    metadata.add_icc_profile(&profile).unwrap();
    metadata.add_marker(0xfe, comment).unwrap();

    let expected = write_marker(plain, 0xe1, b"Exif\0\0").unwrap();
    let expected = write_icc_profile(&expected, &profile).unwrap();
    let expected = write_marker(&expected, 0xfe, comment).unwrap();
    let encoded = encode(&metadata);
    assert!(encoded == expected, "marker placement differs for {uid}");
    assert!(read_icc_profile(&encoded).unwrap().as_deref() == Some(profile.as_slice()));

    let reference = decode_hierarchical_planes(plain, 17, 11).unwrap();
    let decoded = decode_hierarchical_planes(&encoded, 17, 11).unwrap();
    assert_eq!(decoded.len(), reference.len());
    for (actual, expected) in decoded.iter().zip(reference) {
        assert_eq!(actual.data(), expected.data(), "{uid}");
    }
}

#[test]
fn hierarchical_metadata_matches_postprocessing() {
    let gray = [GrayImage::from_data(17, 11, (0..187).map(|i| i * 19).collect()).unwrap()];
    let y = GrayImage::from_data(17, 11, (0..187).collect()).unwrap();
    let cb = GrayImage::new(9, 6, 79u16);
    let cr = GrayImage::new(9, 6, 183u16);
    let planes = [&y, &cb, &cr];
    let color = Color::Ycbcr420;
    let steps = &[0x10, 0x01];
    for uid in [
        JPEG_EXTENDED_HIERARCHICAL,
        JPEG_EXTENDED_HIERARCHICAL_ARITHMETIC,
        JPEG_SPECTRAL_SELECTION_HIERARCHICAL,
        JPEG_SPECTRAL_SELECTION_HIERARCHICAL_ARITHMETIC,
        JPEG_FULL_PROGRESSION_HIERARCHICAL,
        JPEG_FULL_PROGRESSION_HIERARCHICAL_ARITHMETIC,
        JPEG_LOSSLESS_HIERARCHICAL,
        JPEG_LOSSLESS_HIERARCHICAL_ARITHMETIC,
    ] {
        let plain =
            encode_hierarchical_planes_with_expansions(&gray, 12, 90, uid, steps, false).unwrap();
        compare(uid, &plain, |metadata| {
            encode_hierarchical_planes_with_metadata(&gray, 12, 90, uid, steps, false, metadata)
                .unwrap()
        });
        let plain =
            encode_hierarchical_ybr_with_expansions(planes, 8, 90, color, uid, steps, false)
                .unwrap();
        compare(uid, &plain, |metadata| {
            encode_hierarchical_ybr_with_metadata(planes, 8, 90, color, uid, steps, false, metadata)
                .unwrap()
        });
    }
}
