#![cfg(feature = "jpeg-xl-reference")]
use dicos::{
    encode_jpeg_xl_planar, GrayImage, JpegXlAlphaMode, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Add, Multiply, Replace},
    JpegXlExtraChannel,
    JpegXlExtraChannelType::{Alpha, SpotColour},
    JpegXlLayer, JpegXlProgressiveDecoder,
};

fn reset(decoder: &mut JpegXlProgressiveDecoder) {
    decoder.reset();
    assert_eq!(decoder.dimensions(), None);
    assert_eq!(decoder.frame_name(), None);
    assert_eq!(decoder.frame_duration(), None);
    assert!(decoder.image().is_none());
    assert!(!decoder.frame_complete());
    assert!(!decoder.is_finished());
    assert!(!decoder.flush().unwrap());
    assert!(decoder.finish().is_err());
}

#[test]
fn reset_preserves_output_after_partial_failed_and_complete_streams() {
    let p = |v| GrayImage::new(3, 2, v);
    let data = encode_jpeg_xl_planar(
        &[p(0u16), p(255), p(0), p(128), p(255)],
        8,
        &[
            Alpha {
                alpha_associated: false,
            },
            SpotColour {
                red: 1.,
                green: 0.,
                blue: 0.,
                solidity: 1.,
            },
        ],
    )
    .unwrap();
    let mut decoder = JpegXlProgressiveDecoder::with_output(JpegXlAlphaMode::Premultiplied, false);
    decoder.feed(&data[..data.len() - 1]).unwrap();
    assert_eq!(decoder.dimensions(), Some((3, 2)));
    reset(&mut decoder);
    assert!(decoder.feed(&[0; 128]).is_err());
    reset(&mut decoder);
    for _ in 0..2 {
        decoder.feed(&data).unwrap();
        decoder.finish().unwrap();
        for &[r, g, b, a] in decoder.image().unwrap().data() {
            assert_eq!([r, b], [0., 0.]);
            assert!((a - 128. / 255.).abs() < 1e-6 && (g - a).abs() < 1e-6);
        }
        reset(&mut decoder);
    }
}

#[test]
fn reset_restarts_modular_corrections_at_first_frame() {
    let extras = [JpegXlExtraChannel {
        ty: Alpha {
            alpha_associated: false,
        },
        bit_depth: JpegXlBitDepth::FloatSample {
            bits_per_sample: 32,
            exp_bits: 8,
        },
        ..Default::default()
    }];
    let planes = |a: f32| {
        [
            GrayImage::new(2, 2, 32u32),
            GrayImage::new(2, 2, a.to_bits()),
        ]
    };
    let base = JpegXlLayer {
        planes: &planes(0.5),
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0u32.into(),
    };
    let overlay = JpegXlLayer {
        planes: &planes(1.5),
        blend: Add,
        extra_blends: &[Multiply { clamp: true }],
        info: 1u32.into(),
        ..base
    };
    let data = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    }
    .encode_layers(
        (2, 2),
        &[base, overlay, overlay],
        JpegXlBitDepth::IntegerSample { bits_per_sample: 8 },
        &extras,
    )
    .unwrap();
    let mut decoder = JpegXlProgressiveDecoder::with_modular_replay();
    for complete in [false, true, true] {
        let used = decoder.feed(&data).unwrap();
        assert!(decoder.frame_duration().is_some());
        assert!(decoder.image().unwrap().data().iter().all(|p| p[3] == 0.5));
        if complete {
            decoder.feed(&data[used..]).unwrap();
            decoder.finish().unwrap();
        }
        reset(&mut decoder);
    }
}
