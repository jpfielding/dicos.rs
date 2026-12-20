#![cfg(feature = "jpeg-xl-reference")]

use dicos::{
    decode_jpeg_xl_frame, GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Add, Multiply, Replace},
    JpegXlExtraChannel,
    JpegXlExtraChannelType::{Alpha, Depth, Thermal},
    JpegXlLayer, JpegXlProgressiveDecoder,
};

fn animation() -> Vec<u8> {
    let depth = JpegXlBitDepth::FloatSample {
        bits_per_sample: 32,
        exp_bits: 8,
    };
    let extras = [
        Depth,
        Alpha {
            alpha_associated: false,
        },
        Thermal,
    ]
    .map(|ty| JpegXlExtraChannel {
        ty,
        bit_depth: depth,
        ..Default::default()
    });
    let planes = |values: [f32; 4]| values.map(|v| GrayImage::new(3, 2, v.to_bits()));
    let base = JpegXlLayer {
        planes: &planes([0.25, 0.125, 0.5, 0.75]),
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0.into(),
    };
    let overlay = JpegXlLayer {
        planes: &planes([0.125, 0.125, 1.5, 2.0]),
        blend: Add,
        extra_blends: &[Add, Multiply { clamp: true }, Multiply { clamp: true }],
        info: 1.into(),
        ..base
    };
    JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    }
    .encode_layers((3, 2), &[base, overlay, overlay], depth, &extras)
    .unwrap()
}

#[test]
fn selected_planes_follow_codestream_order_and_reset() {
    let data = animation();
    for selection in [&[0, 2][..], &[2], &[1], &[]] {
        let mut decoder =
            JpegXlProgressiveDecoder::with_selected_extra_channels(selection).unwrap();
        for _ in 0..2 {
            let mut offset = 0;
            let mut frame = 0;
            for end in 1..=data.len() {
                offset += decoder.feed(&data[offset..end]).unwrap();
                if decoder.frame_complete() {
                    let expected = decode_jpeg_xl_frame(&data, frame).unwrap();
                    assert_eq!(decoder.image().unwrap(), &expected.rgba);
                    assert_eq!(expected.rgba.data()[0][3], 0.5);
                    assert_eq!(decoder.extra_channels().len(), selection.len());
                    assert!(matches!(
                        decoder.extra_channel_info(1).unwrap().ty,
                        Alpha { .. }
                    ));
                    assert!(matches!(decoder.extra_channel_info(2).unwrap().ty, Thermal));
                    for (&index, plane) in selection.iter().zip(decoder.extra_channels()) {
                        assert_eq!(plane, &expected.extras[index]);
                        if index == 2 {
                            assert_eq!(plane.data(), &[0.75; 6]);
                        }
                    }
                    frame += 1;
                }
                if decoder.is_finished() {
                    break;
                }
            }
            decoder.finish().unwrap();
            assert_eq!(frame, 2);
            decoder.reset();
            assert!(decoder.extra_channels().is_empty());
        }
    }
}

#[test]
fn rejects_invalid_selection_before_returning_frames() {
    for indices in [[1, 1], [2, 0]] {
        assert!(JpegXlProgressiveDecoder::with_selected_extra_channels(&indices).is_err());
    }
    let mut decoder = JpegXlProgressiveDecoder::with_selected_extra_channels(&[0, 3]).unwrap();
    assert!(decoder.feed(&animation()).is_err());
    assert!(decoder.image().is_none());
    assert!(decoder.extra_channels().is_empty());
}
