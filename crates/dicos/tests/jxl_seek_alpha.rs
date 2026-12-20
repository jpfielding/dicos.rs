#![cfg(feature = "jpeg-xl-reference")]

use dicos::{
    encode_jpeg_xl_planar, GrayImage, JpegXlAlphaMode::*, JpegXlExtraChannelType::Alpha,
    JpegXlFrameIndex,
};

#[test]
fn seek_alpha_preserves_extra_planes_and_cached_pixels() {
    for alpha_associated in [false, true] {
        let gray = GrayImage::from_data(4, 1, vec![0u16, 21, 43, 177]).unwrap();
        let alpha = GrayImage::from_data(4, 1, vec![0u16, 32, 128, 255]).unwrap();
        let data = encode_jpeg_xl_planar(&[gray, alpha], 8, &[Alpha { alpha_associated }]).unwrap();
        let mut index = JpegXlFrameIndex::new(&data).unwrap();
        let native = index.frame(0).unwrap();
        for mode in [Straight, Premultiplied, AsEncoded] {
            let frame = index.frame_with_alpha(0, mode).unwrap();
            assert_eq!(frame.extras, native.extras);
            assert_eq!(frame.rgba, index.rgba_frame_with_alpha(0, mode).unwrap());
            for (src, dst) in native.rgba.data().iter().zip(frame.rgba.data()) {
                assert_eq!(src[3], dst[3]);
                let expected = match (mode, alpha_associated) {
                    (Straight, true) if src[3] > 0. => src[0] / src[3],
                    (Premultiplied, false) => src[0] * src[3],
                    _ => src[0],
                };
                assert!(dst[..3].iter().all(|v| (v - expected).abs() < 1e-6));
            }
        }
    }
}

#[test]
fn seek_converts_after_reordering_frames() {
    let timing = dicos::JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let layer = |a| dicos::img::Image::new(5, 3, [255u8, 0, 255, a]);
    let data = timing
        .encode_rgba(&[(&layer(0), 1), (&layer(125), 1), (&layer(255), 1)], 8)
        .unwrap();
    let mut index = JpegXlFrameIndex::new(&data).unwrap();
    for i in [2, 0, 1, 2, 1] {
        let frame = index.frame_with_alpha(i, Premultiplied).unwrap();
        let a = [0., 125. / 255., 1.][i];
        assert_eq!(
            frame.rgba,
            index.rgba_frame_with_alpha(i, Premultiplied).unwrap()
        );
        for p in frame.rgba.data() {
            assert!((p[3] - a).abs() < 1e-6);
            assert_eq!(*p, [p[3], 0., p[3], p[3]]);
        }
    }
}
