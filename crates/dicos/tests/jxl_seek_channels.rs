#![cfg(feature = "jpeg-xl-reference")]

use dicos::{decode_jpeg_xl_frame, img::Image, JpegXlAnimation, JpegXlFrameIndex};

#[test]
fn seek_alpha_across_output_modes() {
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let layer = |v| Image::new(13, 7, [42, 121u8, 175, v]);
    let data = timing
        .encode_rgba(&[(&layer(23), 1), (&layer(109), 2), (&layer(251), 3)], 8)
        .unwrap();
    let parts = dicos::with_jpeg_xl_parts(&data, 13).unwrap();
    let mut index = JpegXlFrameIndex::new(&parts).unwrap();
    assert!(index.frame(3).is_err());
    for i in [2, 0, 2, 2, 1, 0] {
        let expected = decode_jpeg_xl_frame(&data, i).unwrap();
        let got = index.frame(i).unwrap();
        assert_eq!(got.rgba, expected.rgba);
        assert_eq!(got.extras.len(), 1);
        assert_eq!(got.extras, expected.extras);
        if i == 1 {
            assert_eq!(index.rgba_frame(i).unwrap(), expected.rgba);
        }
    }
}

#[test]
fn seek_keeps_spot_ink_separate() {
    let p = |v| Image::new(4, 2, v);
    let data = dicos::encode_jpeg_xl_planar(
        &[p(0u16), p(255), p(0), p(255)],
        8,
        &[dicos::JpegXlExtraChannelType::SpotColour {
            red: 1.,
            green: 0.,
            blue: 0.,
            solidity: 1.,
        }],
    )
    .unwrap();
    let mut index = JpegXlFrameIndex::new(&data).unwrap();
    for _ in 0..2 {
        let frame = index.frame(0).unwrap();
        assert_eq!(frame.rgba.data()[0], [0., 1., 0., 1.]);
        assert_eq!(frame.extras[0].data()[0], 1.);
        assert_eq!(index.rgba_frame(0).unwrap().data()[0], [1., 0., 0., 1.]);
    }
}
