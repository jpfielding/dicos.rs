#![cfg(feature = "jpeg-xl-reference")]

use dicos::{
    decode_jpeg_xl_frame, encode_jpeg_xl_planar_f16, GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Add, Multiply, Replace},
    JpegXlExtraChannel,
    JpegXlExtraChannelType::{Alpha, Depth, Thermal},
    JpegXlLayer, JpegXlProgressiveDecoder,
};
use half::f16;

fn check_frames(decoder: &mut JpegXlProgressiveDecoder, data: &[u8], count: usize) {
    assert!(decoder.extra_channels().is_empty());
    let mut pos = 0;
    let mut index = 0;
    let mut end = 0;
    while !decoder.is_finished() {
        end = (end + 7).min(data.len());
        let n = decoder.feed(&data[pos..end]).unwrap();
        pos += n;
        if decoder.frame_complete() {
            assert!(index < count);
            let expected = decode_jpeg_xl_frame(data, index).unwrap();
            assert_eq!(decoder.image().unwrap(), &expected.rgba);
            assert_eq!(decoder.extra_channels(), expected.extras);
            index += 1;
        } else {
            assert!(decoder.extra_channels().is_empty());
            assert!(end < data.len() || n != 0);
        }
    }
    decoder.finish().unwrap();
    assert_eq!(index, count);
}

#[test]
fn binary16_planes_are_opt_in_and_survive_reset() {
    let values = [0, 0x8000, 1, 0x8001, 0x03ff, 0x83ff].map(f16::from_bits);
    let planes = [
        GrayImage::new(3, 2, f16::ONE),
        GrayImage::from_data(3, 2, values.to_vec()).unwrap(),
        GrayImage::new(3, 2, f16::from_f32(0.5)),
    ];
    let data = encode_jpeg_xl_planar_f16(&planes, &[Depth, Thermal]).unwrap();
    let mut default = JpegXlProgressiveDecoder::new();
    default.feed(&data).unwrap();
    default.finish().unwrap();
    assert!(default.extra_channels().is_empty());

    let mut decoder = JpegXlProgressiveDecoder::with_extra_channels();
    for _ in 0..2 {
        check_frames(&mut decoder, &data, 1);
        for (&actual, v) in decoder.extra_channels()[0].data().iter().zip(values) {
            assert_eq!(actual.to_bits(), v.to_f32().to_bits());
        }
        assert_eq!(decoder.extra_channels()[1].data(), &[0.5; 6]);
        decoder.reset();
        assert!(decoder.extra_channels().is_empty());
    }
}

#[test]
fn replay_updates_alpha_and_auxiliary_planes_at_each_visible_frame() {
    let depth = JpegXlBitDepth::FloatSample {
        bits_per_sample: 32,
        exp_bits: 8,
    };
    let extras = [
        Depth,
        Alpha {
            alpha_associated: false,
        },
    ]
    .map(|ty| JpegXlExtraChannel {
        ty,
        bit_depth: depth,
        ..Default::default()
    });
    let planes = |values: [f32; 3]| values.map(|v| GrayImage::new(3, 2, v.to_bits()));
    let base = JpegXlLayer {
        planes: &planes([0.25, 0.125, 0.5]),
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0.into(),
    };
    let overlay = JpegXlLayer {
        planes: &planes([0.125, 0.25, 1.5]),
        blend: Add,
        extra_blends: &[Add, Multiply { clamp: true }],
        info: 1.into(),
        ..base
    };
    let data = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    }
    .encode_layers((3, 2), &[base, overlay, overlay], depth, &extras)
    .unwrap();
    let mut decoder = JpegXlProgressiveDecoder::with_extra_channels();
    check_frames(&mut decoder, &data, 2);
    assert_eq!(decoder.extra_channels()[0].data(), &[0.625; 6]);
    assert_eq!(decoder.extra_channels()[1].data(), &[0.5; 6]);
}
