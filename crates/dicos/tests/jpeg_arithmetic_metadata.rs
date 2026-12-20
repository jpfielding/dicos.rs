#![cfg(feature = "jpeg-extended")]

use dicos::{
    codec_registry::decode_frame,
    img::Image,
    jpeg_extended::{decode_cmyk, decode_pair, decode_rgb, LosslessOptions},
    jpeg_markers::{write_icc_profile, write_marker, Metadata},
    transfer::JPEG_LOSSLESS_ARITHMETIC,
    GrayImage,
};

#[test]
fn arithmetic_lossless_metadata_matches_post_encoding_insertion() {
    let profile: Vec<_> = (0..65_520).map(|i| (i % 251) as u8).collect();
    let comment = b"binary\0\xff\xd9comment";
    let mut metadata = Metadata::new();
    metadata.add_marker(0xe1, b"Exif\0\0test").unwrap();
    metadata.add_icc_profile(&profile).unwrap();
    metadata.add_marker(0xfe, comment).unwrap();
    let check = |plain: Vec<u8>, marked: Vec<u8>| {
        let app = write_marker(&plain, 0xe1, b"Exif\0\0test").unwrap();
        let icc = write_icc_profile(&app, &profile).unwrap();
        let expected = write_marker(&icc, 0xfe, comment).unwrap();
        assert!(
            marked == expected,
            "metadata insertion changed the codestream"
        );
        marked
    };
    for precision in [8, 12, 16] {
        let mut opts = LosslessOptions::new(precision);
        opts.predictor = 6;
        opts.restart_rows = 2;
        opts.point_transform = 1;
        let mask = (u16::MAX >> (16 - precision)) & !1;
        let values = (0..19 * 7u16).map(|i| i.wrapping_mul(1046) & mask);
        let gray = GrayImage::from_data(19, 7, values.clone().collect()).unwrap();
        let pair =
            Image::from_data(19, 7, values.clone().map(|v| [v, mask - v]).collect()).unwrap();
        let rgb =
            Image::from_data(19, 7, values.clone().map(|v| [v, mask - v, 0]).collect()).unwrap();
        let cmyk =
            Image::from_data(19, 7, values.map(|v| [v, mask - v, 0, mask]).collect()).unwrap();
        let empty = Metadata::new();
        let frame = check(
            opts.with_metadata(&empty).encode_gray(&gray).unwrap(),
            opts.with_metadata(&metadata).encode_gray(&gray).unwrap(),
        );
        assert_eq!(
            decode_frame(&frame, 19, 7, JPEG_LOSSLESS_ARITHMETIC).unwrap(),
            gray.data()
        );
        let frame = check(
            opts.encode_pair(&pair).unwrap(),
            opts.with_metadata(&metadata).encode_pair(&pair).unwrap(),
        );
        assert_eq!(decode_pair(&frame, 19, 7).unwrap(), pair);
        let frame = check(
            opts.with_metadata(&empty).encode_rgb(&rgb).unwrap(),
            opts.with_metadata(&metadata).encode_rgb(&rgb).unwrap(),
        );
        assert_eq!(decode_rgb(&frame, 19, 7).unwrap(), rgb);
        let frame = check(
            opts.encode_cmyk(&cmyk).unwrap(),
            opts.with_metadata(&metadata).encode_cmyk(&cmyk).unwrap(),
        );
        assert_eq!(decode_cmyk(&frame, 19, 7).unwrap(), cmyk);
    }
}
