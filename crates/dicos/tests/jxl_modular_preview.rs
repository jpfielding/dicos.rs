#![cfg(feature = "jpeg-xl-reference")]

use dicos::{
    decode_jpeg_xl_preview, decode_jpeg_xl_rgba, img::Image, JpegXlAnimation, JpegXlBitDepth,
    JpegXlDecoder, JpegXlFrameInfo, JpegXlModularOptions,
};

#[test]
fn preview_and_display_frames_have_independent_pixels() {
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 2,
    };
    for bits in [8, 12] {
        let depth = JpegXlBitDepth::IntegerSample {
            bits_per_sample: bits,
        };
        let max = (1u32 << bits) - 1;
        for (canvas, w, h) in [
            (41, 1, 1),
            (41, 9, 5),
            (41, 17, 12),
            (350, 1, 1),
            (350, 65, 1),
            (2051, 1345, 1),
            (350, 257, 7),
            (350, 321, 3),
        ] {
            let blue = [0, 0, max].map(|v| Image::new(canvas, 27, v));
            let green = [0, max, 0].map(|v| Image::new(canvas, 27, v));
            let frames = [
                (&blue[..], JpegXlFrameInfo::from(1)),
                (&green[..], JpegXlFrameInfo::from(2)),
            ];

            let planes = [73, 31, 17].map(|step| {
                let samples = (0..w * h).map(|i| (step * (i + 1)) & max).collect();
                Image::from_data(w, h, samples).unwrap()
            });
            let opts = JpegXlModularOptions {
                preview: Some(&planes),
                ..Default::default()
            };
            let still = opts.encode(&blue, depth, &[]).unwrap();
            let animation = opts.encode_animation(timing, &frames, depth, &[]).unwrap();
            for (bytes, count) in [(&still, 1), (&animation, 2)] {
                {
                    let decoder = JpegXlDecoder::new(bytes).unwrap();
                    assert_eq!(decoder.preview_dimensions(), Some((w, h)));
                    assert_eq!(decoder.frame_count(), count);
                    assert_eq!(
                        decoder.rgba_frame(0).unwrap(),
                        Image::new(canvas, 27, [0., 0., 1., 1.])
                    );
                    if count == 2 {
                        assert_eq!(
                            decoder.rgba_frame(1).unwrap(),
                            Image::new(canvas, 27, [0., 1., 0., 1.])
                        );
                    }
                }
                let preview = decode_jpeg_xl_preview(bytes).unwrap().unwrap();
                assert_eq!((preview.width(), preview.height()), (w, h));
                for (i, pixel) in preview.data().iter().enumerate() {
                    for c in 0..3 {
                        assert_eq!((pixel[c] * max as f32).round() as u32, planes[c].data()[i]);
                    }
                    assert_eq!(pixel[3], 1.);
                }
                assert_eq!(
                    decode_jpeg_xl_rgba(bytes, 0).unwrap(),
                    Image::new(canvas, 27, [0., 0., 1., 1.])
                );
            }
            assert_eq!(
                decode_jpeg_xl_rgba(&animation, 1).unwrap(),
                Image::new(canvas, 27, [0., 1., 0., 1.])
            );
        }
    }
}

#[test]
fn preview_requires_matching_channels_depth_and_geometry() {
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let source = vec![Image::new(8, 6, 0); 3];
    let plane = Image::new(3, 2, 42);
    for preview in [
        vec![],
        vec![plane.clone()],
        vec![plane.clone(), plane.clone(), Image::new(2, 3, 0)],
        vec![plane.clone(), plane, Image::new(3, 2, 256)],
    ] {
        assert!(JpegXlModularOptions {
            preview: Some(&preview),
            ..Default::default()
        }
        .encode(&source, depth, &[])
        .is_err());
    }
}

#[test]
fn preview_in_fragmented_profiled_animation() {
    let color = jxl_color::EnumColourEncoding::srgb(jxl_color::RenderingIntent::Relative);
    let icc = jxl_color::icc::colour_encoding_to_icc(&color);
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let red = [255, 0, 0].map(|v| Image::new(513, 9, v));
    let preview = [0, 255, 0].map(|v| Image::new(17, 5, v));
    let opts = JpegXlModularOptions {
        icc: Some(&icc),
        preview: Some(&preview),
        orientation: 6,
        ..Default::default()
    };
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let first = JpegXlFrameInfo {
        duration_ticks: 1,
        name: "a",
        timecode: 1,
    };
    let second = JpegXlFrameInfo {
        duration_ticks: 1,
        name: "b",
        timecode: 2,
    };
    let bytes = opts
        .encode_animation(timing, &[(&red, first), (&red, second)], depth, &[])
        .unwrap();
    let boxed = dicos::with_jpeg_xl_metadata(&bytes, None, Some(b"<xmp/>")).unwrap();
    let parts = dicos::with_jpeg_xl_parts(&boxed, 13).unwrap();
    let decoder = JpegXlDecoder::new(&parts).unwrap();
    assert_eq!(decoder.original_icc(), Some(icc.as_slice()));
    assert_eq!(decoder.xml(), Some(&b"<xmp/>"[..]));
    assert_eq!(decoder.frame_count(), 2);
    assert_eq!(
        decoder.rgba_frame(1).unwrap(),
        Image::new(9, 513, [1., 0., 0., 1.])
    );
    let mut progressive = dicos::JpegXlProgressiveDecoder::with_preview();
    progressive.feed(&parts).unwrap();
    let index = dicos::JpegXlFrameIndex::new(&parts).unwrap();
    for info in [&progressive.basic_info().unwrap(), index.basic_info()] {
        assert_eq!(info.orientation, 6);
        assert_eq!(info.encoded_dimensions, (513, 9));
        assert_eq!(info.preview_dimensions, Some((17, 5)));
        assert_eq!(
            info.tone_mapping.intensity_target,
            decoder.tone_mapping().intensity_target
        );
    }
    assert_eq!(
        progressive.preview(),
        decode_jpeg_xl_preview(&parts).unwrap().as_ref()
    );
    assert_eq!(
        decode_jpeg_xl_preview(&parts).unwrap().unwrap(),
        Image::new(5, 17, [0., 1., 0., 1.])
    );
}
