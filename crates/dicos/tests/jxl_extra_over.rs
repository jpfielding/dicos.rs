#![cfg(feature = "jpeg-xl")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Add, Over, Replace},
    JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType::{Alpha, Depth},
    JpegXlLayer, JpegXlReferences,
};

#[test]
fn extra_over_reads_replaced_alpha_source() {
    check(Alpha {
        alpha_associated: false,
    });
    check(Depth);
}

fn check(selector: dicos::JpegXlExtraChannelType) {
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [Depth, selector].map(|ty| JpegXlExtraChannel {
        ty,
        bit_depth: depth,
        dim_shift: 1,
        ..Default::default()
    });
    let animation = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let planes = |v| {
        [
            GrayImage::new(2, 8, v),
            GrayImage::new(1, 4, v),
            GrayImage::new(1, 4, v),
        ]
    };
    let back = planes(128u32);
    let front = planes(64u32);
    let base = JpegXlLayer {
        planes: &back,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: JpegXlReferences {
            save_as: 0,
            ..Default::default()
        },
        info: 0u32.into(),
    };
    for blend in [Add, Replace] {
        let overlay = JpegXlLayer {
            planes: &front,
            blend,
            extra_blends: &[
                Over {
                    alpha: 1,
                    clamp: false,
                },
                Replace,
            ],
            references: JpegXlReferences {
                source: 1,
                ..Default::default()
            },
            info: 1u32.into(),
            ..base
        };
        let data = animation
            .encode_layers((2, 8), &[base, overlay], depth, &extras)
            .unwrap();
        let decoded = JpegXlDecoder::new_checked(&data)
            .unwrap()
            .planar_frame(0)
            .unwrap();
        let fg = 64.0f32 / 255.;
        let bg = 128.0f32 / 255.;
        // Slot 1 is blank for depth and color. Slot 0 supplies background opacity.
        let expected = fg * fg / (fg + bg * (1. - fg));
        #[cfg(feature = "jpeg-xl-reference")]
        {
            let reference = dicos::decode_jpeg_xl_frame(&data, 0).unwrap();
            assert!(
                (reference.extras[0].data()[0] - expected).abs() < 1e-5,
                "{}",
                reference.extras[0].data()[0]
            );
        }
        assert_eq!(decoded.len(), 3);
        for (plane, value) in decoded.iter().zip([fg, expected, fg]) {
            for &sample in plane.data() {
                assert!((sample - value).abs() < 1e-5, "{sample} vs {value}");
            }
        }
    }
}
