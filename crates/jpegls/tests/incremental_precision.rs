#![cfg(feature = "encode")]
use jpegls::{encode_image, CodecError, EncodeOptions, PlanarEncoder};

#[test]
fn rejected_second_plane_matches_one_shot_and_can_be_retried() {
    for bits in [2, 8, 12, 15] {
        let mut opts = EncodeOptions::default();
        opts.precision = Some(bits);
        let limit = 1u16 << bits;
        let mut pixels = [1, 0, limit - 1, limit];
        let mut expected = Vec::new();
        let one_shot = encode_image(&pixels, 2, 1, 2, &opts, &mut expected).unwrap_err();
        assert!(expected.is_empty());

        let mut actual = Vec::new();
        let mut writer = PlanarEncoder::new(2, 1, 2, &opts, &mut actual).unwrap();
        writer.encode_plane(&pixels[..2]).unwrap();
        let before = writer.bytes_written();
        let incremental = writer.encode_plane(&pixels[2..]).unwrap_err();
        assert_eq!(writer.bytes_written(), before);
        for error in [one_shot, incremental] {
            assert!(
                matches!(error, CodecError::InvalidParameter {
                name: "precision", value, ..
            } if value == i64::from(bits)),
                "{error}"
            );
        }

        pixels[3] = 0;
        writer.encode_plane(&pixels[2..]).unwrap();
        writer.finish().unwrap();
        encode_image(&pixels, 2, 1, 2, &opts, &mut expected).unwrap();
        assert_eq!(actual, expected);
    }
}
