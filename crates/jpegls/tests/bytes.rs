#![cfg(feature = "encode")]
use jpegls::{
    decode_into_u8, encode_from_u8, encode_image, encode_sampled_image, EncodeOptions,
    InterleaveMode::*,
};

#[test]
fn byte_layouts_and_padding_are_independent_of_wire_layout() {
    let pixels = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
    for interleave_mode in [Planar, Line, Sample] {
        let mut opts = EncodeOptions::default();
        opts.interleave_mode = interleave_mode;
        for precision in [Some(4), None] {
            opts.precision = precision;
            let mut expected = Vec::new();
            encode_image(&pixels, 2, 2, 3, &opts, &mut expected).unwrap();
            for (layout, stride, bytes) in [
                (
                    Planar,
                    3,
                    vec![
                        1, 2, 255, 3, 4, 255, 5, 6, 255, 7, 8, 255, 9, 10, 255, 11, 12,
                    ],
                ),
                (Line, 7, vec![1, 2, 5, 6, 9, 10, 255, 3, 4, 7, 8, 11, 12]),
                (Sample, 7, vec![1, 5, 9, 2, 6, 10, 255, 3, 7, 11, 4, 8, 12]),
            ] {
                let mut data = Vec::new();
                encode_from_u8(&bytes, 2, 2, 3, stride, layout, &opts, &mut data).unwrap();
                assert_eq!(data, expected);
                let mut decoded = vec![255; bytes.len()];
                decode_into_u8(&data, &mut decoded, stride, layout).unwrap();
                assert_eq!(decoded, bytes);
                decoded.pop();
                decoded.fill(99);
                assert!(decode_into_u8(&data, &mut decoded, stride, layout).is_err());
                assert!(decoded.iter().all(|&v| v == 99));
                assert!(
                    encode_from_u8(&decoded, 2, 2, 3, stride, layout, &opts, &mut Vec::new())
                        .is_err()
                );
            }
        }
    }
}

#[test]
fn native_subsampling_expands_with_no_scaling() {
    let mut data = Vec::new();
    encode_sampled_image(
        &[1, 2, 3, 4, 5, 255, 7, 8],
        3,
        2,
        &[(2, 2), (1, 1)],
        &Default::default(),
        &mut data,
    )
    .unwrap();
    let mut decoded = [99; 14];
    decode_into_u8(&data, &mut decoded, 7, Sample).unwrap();
    assert_eq!(decoded, [1, 7, 2, 7, 3, 8, 99, 4, 7, 5, 7, 255, 8, 99]);
}

#[test]
fn reject_wide_precision_overflow_and_truncation_before_writing() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(9);
    let mut data = Vec::new();
    assert!(encode_from_u8(&[0, 1], 1, 2, 1, 1, Planar, &opts, &mut data).is_err());
    assert!(data.is_empty());
    encode_image(&[0, 1], 1, 2, 1, &opts, &mut data).unwrap();
    let mut decoded = [99; 2];
    assert!(decode_into_u8(&data, &mut decoded, 1, Planar).is_err());
    data.clear();
    opts.precision = Some(8);
    assert!(encode_from_u8(&[0, 1], 1, 2, 1, usize::MAX, Planar, &opts, &mut data).is_err());
    encode_from_u8(&[0, 1], 1, 2, 1, 1, Planar, &opts, &mut data).unwrap();
    assert!(decode_into_u8(&data, &mut decoded, usize::MAX, Planar).is_err());
    data.pop();
    assert!(decode_into_u8(&data, &mut decoded, 1, Planar).is_err());
    assert_eq!(decoded, [99; 2]);
}

#[test]
fn implicit_byte_precision_cannot_be_widened_by_maxval() {
    let mut opts = EncodeOptions::default();
    opts.presets = Some(jpegls::PresetParameters {
        max_value: 256,
        ..Default::default()
    });
    let mut data = Vec::new();
    assert!(encode_from_u8(&[0, 255], 2, 1, 1, 2, Planar, &opts, &mut data).is_err());
    assert!(data.is_empty());
    opts.presets.as_mut().unwrap().max_value = 255;
    encode_from_u8(&[0, 255], 2, 1, 1, 2, Planar, &opts, &mut data).unwrap();
    assert_eq!(jpegls::read_header(&data).unwrap().bits_per_sample, 8);
}
