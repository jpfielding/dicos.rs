#![cfg(feature = "jpeg-xl-reference")]
use dicos::{
    GrayImage,
    JpegXlAlphaMode::*,
    JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Multiply, Replace},
    JpegXlExtraChannel,
    JpegXlExtraChannelType::{Alpha, SpotColour},
    JpegXlLayer, JpegXlProgressiveDecoder,
};

#[test]
fn corrected_alpha_and_spot_are_applied_before_output_conversion() {
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    for alpha_associated in [false, true] {
        let extras = [
            Alpha { alpha_associated },
            SpotColour {
                red: 1.,
                green: 0.,
                blue: 0.,
                solidity: 1.,
            },
        ]
        .map(|ty| JpegXlExtraChannel {
            ty,
            bit_depth: JpegXlBitDepth::FloatSample {
                bits_per_sample: 32,
                exp_bits: 8,
            },
            ..Default::default()
        });
        let p = |v| GrayImage::new(2, 2, v);
        let planes = |a: f32| [p(0), p(51), p(0), p(a.to_bits()), p(a.to_bits())];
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
            extra_blends: &[Multiply { clamp: true }; 2],
            info: 1u32.into(),
            ..base
        };
        let data = timing
            .encode_layers(
                (2, 2),
                &[base, overlay, overlay],
                JpegXlBitDepth::IntegerSample { bits_per_sample: 8 },
                &extras,
            )
            .unwrap();
        for mode in [Straight, Premultiplied, AsEncoded] {
            for spots in [true, false] {
                let factor = match (alpha_associated, mode) {
                    (true, Straight) => 2.,
                    (false, Premultiplied) => 0.5,
                    _ => 1.,
                };
                let expected = if spots {
                    [0.5 * factor, 0.1 * factor, 0., 0.5]
                } else {
                    [0., 0.2 * factor, 0., 0.5]
                };
                let mut decoder = JpegXlProgressiveDecoder::with_replay_output(mode, spots);
                decoder.reset();
                let mut frames = 0;
                for byte in &data {
                    decoder.feed(std::slice::from_ref(byte)).unwrap();
                    if decoder.frame_complete() {
                        frames += 1;
                        for pixel in decoder.image().unwrap().data() {
                            for (v, w) in pixel.iter().zip(expected) {
                                assert!((v - w).abs() < 1e-5, "{pixel:?} vs {expected:?}");
                            }
                        }
                    }
                }
                decoder.finish().unwrap();
                assert_eq!(frames, 2);
            }
        }
    }
}
