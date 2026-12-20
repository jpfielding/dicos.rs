#![cfg(feature = "encode")]
use jpegls::{
    decode_image, decode_region_into, encode_image, CodecError, ColorTransform, EncodeOptions,
    InterleaveMode, LiftingStep, LiftingTransform, Region,
};

const CROP: Region = Region {
    x: 1,
    y: 1,
    width: 3,
    height: 2,
};

#[test]
fn point_transform_overflow_outside_crop_still_rejects_frame() {
    for arithmetic in [false, true] {
        if arithmetic && !cfg!(feature = "part2") {
            continue;
        }
        let mut options = EncodeOptions::default();
        options.precision = Some(8);
        options.arithmetic = arithmetic;
        // Exercise both a discarded column on a retained row and a discarded row.
        for index in [9, 19] {
            let mut samples = [37; 20];
            samples[index] = 128;
            let mut bytes = Vec::new();
            encode_image(&samples, 5, 4, 1, &options, &mut bytes).unwrap();
            let sos = bytes.windows(2).position(|w| w == [0xff, 0xda]).unwrap();
            bytes[sos + 9] = 1; // 128 << 1 cannot fit in eight bits.
            let expected = decode_image(&bytes).unwrap_err();
            assert!(matches!(expected, CodecError::InvalidData(_)));
            let mut output = [999; 6];
            let error = decode_region_into(&bytes, CROP, &mut output, 3, InterleaveMode::Planar)
                .unwrap_err();
            assert_eq!(error.to_string(), expected.to_string());
            assert_eq!(output, [999; 6]);
        }
    }
}

#[test]
fn inverse_color_and_lifting_transforms_match_full_frame() {
    use ColorTransform::{Hp1, Hp2, Hp3};
    let samples: Vec<_> = (0..60).map(|i| (i * 79 + 11) % 256).collect();
    for transform in [Hp1, Hp2, Hp3, ColorTransform::None] {
        if transform == ColorTransform::None && !cfg!(feature = "part2") {
            continue;
        }
        let mut options = EncodeOptions::default();
        options.precision = Some(8);
        options.color_transform = transform;
        if transform == ColorTransform::None {
            options.lifting_transform = Some(LiftingTransform {
                maximum: 255,
                steps: [
                    (2, true, 2, vec![1, 1]),
                    (1, false, 0, vec![1, 0]),
                    (3, false, 0, vec![1, 0]),
                ]
                .map(|(component, centered, shift, weights)| LiftingStep {
                    component,
                    centered,
                    shift,
                    weights,
                })
                .into(),
            });
        } else {
            options.interleave_mode = InterleaveMode::Sample;
        }
        let mut bytes = Vec::new();
        encode_image(&samples, 5, 4, 3, &options, &mut bytes).unwrap();
        let full = decode_image(&bytes).unwrap();
        assert_eq!(full.samples, samples);
        let mut output = [999; 18];
        decode_region_into(&bytes, CROP, &mut output, 3, InterleaveMode::Planar).unwrap();
        for (plane, crop) in full.samples.chunks_exact(20).zip(output.chunks_exact(6)) {
            assert_eq!(&crop[..3], &plane[6..9]);
            assert_eq!(&crop[3..], &plane[11..14]);
        }
    }
}
