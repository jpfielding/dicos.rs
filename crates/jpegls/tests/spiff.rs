//! Byte-exact SPIFF interoperability with CharLS 71019a64997c74654b2f5f6100a5ebb4ae270c69.
use jpegls::{decode, read_spiff, write_spiff, SpiffEntry, SpiffHeader};

// CharLS jpegls_encoder with frame_info({3,2,8,1}), followed by
// write_standard_spiff_header(grayscale, dots_per_inch, 300, 600),
// write_spiff_entry(image_title, "ABC", 3), then encode(PIXELS as bytes).
const PIXELS: [u16; 6] = [0, 1, 255, 99, 40, 128];
const CHARLS: &[u8] = &[
    255, 216, 255, 232, 0, 32, 83, 80, 73, 70, 70, 0, 2, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3, 8, 8, 6,
    1, 0, 0, 1, 44, 0, 0, 2, 88, 255, 232, 0, 9, 0, 0, 0, 6, 65, 66, 67, 255, 232, 0, 8, 0, 0, 0,
    1, 255, 216, 255, 247, 0, 11, 8, 0, 2, 0, 3, 1, 1, 17, 0, 255, 218, 0, 8, 1, 1, 0, 0, 0, 0,
    170, 0, 0, 0, 226, 128, 0, 0, 186, 0, 0, 0, 254, 0, 255, 217,
];
const HEADER: SpiffHeader = SpiffHeader {
    major_version: 2,
    minor_version: 0,
    profile_id: 0,
    component_count: 1,
    height: 2,
    width: 3,
    color_space: 8,
    bits_per_sample: 8,
    compression_type: 6,
    resolution_units: 1,
    vertical_resolution: 300,
    horizontal_resolution: 600,
};
const TITLE: SpiffEntry<'static> = SpiffEntry {
    tag: 6,
    data: b"ABC",
};

#[test]
fn read_charls_directory_and_pixels() {
    let spiff = read_spiff(CHARLS).unwrap().unwrap();
    assert_eq!(spiff.header, HEADER);
    assert_eq!(spiff.entries, [TITLE]);
    // The terminating directory entry contains the inner SOI.
    assert_eq!(spiff.image, &CHARLS[55..]);
    let (pixels, w, h) = decode(CHARLS, 3, 2).unwrap();
    assert_eq!((w, h), (3, 2));
    assert_eq!(pixels, PIXELS);
}

#[test]
fn wrapping_matches_charls() {
    let mut out = Vec::new();
    write_spiff(&CHARLS[55..], &HEADER, &[TITLE], &mut out).unwrap();
    assert_eq!(out, CHARLS);
}
