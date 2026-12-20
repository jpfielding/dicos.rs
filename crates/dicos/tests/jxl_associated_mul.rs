#![cfg(feature = "jpeg-xl-reference")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Multiply, Replace},
    JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType::Alpha,
    JpegXlLayer,
};

#[test]
fn associated_multiply_preserves_premultiplied_samples() {
    let depth = JpegXlBitDepth::FloatSample {
        bits_per_sample: 32,
        exp_bits: 8,
    };
    let extras = [JpegXlExtraChannel {
        ty: Alpha {
            alpha_associated: true,
        },
        bit_depth: depth,
        ..Default::default()
    }];
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    for clamp in [false, true] {
        for width in [2, 6] {
            let bg = [0.25f32, 0.5].map(|v| GrayImage::new(width, 2, v.to_bits()));
            let fg = [1.25f32, 1.5].map(|v| GrayImage::new(2, 2, v.to_bits()));
            let base = JpegXlLayer {
                planes: &bg,
                origin: (0, 0),
                blend: Replace,
                extra_blends: &[],
                references: Default::default(),
                info: 0u32.into(),
            };
            let op = Multiply { clamp };
            let layer = JpegXlLayer {
                planes: &fg,
                origin: ((width as i32 - 2) / 2, 0),
                blend: op,
                extra_blends: &[op],
                info: 1u32.into(),
                ..base
            };
            let data = timing
                .encode_layers((width, 2), &[base, layer], depth, &extras)
                .unwrap();
            let primary = JpegXlDecoder::new_checked(&data).unwrap();
            assert_eq!(primary.alpha_associated(), Some(true));
            let planes = primary.planar_frame(0).unwrap();
            let reference = dicos::decode_jpeg_xl_frame(&data, 0).unwrap();
            let rgba = primary.rgba_frame(0).unwrap();
            let alpha = dicos::decode_jpeg_xl_extra_channel(&data, 0, 0).unwrap();
            let start = (width as usize - 2) / 2;
            for i in 0..width as usize * 2 {
                // The source is premultiplied. Clamp each foreground sample before
                // multiplying, without dividing the color by the resulting alpha.
                let inside = (start..start + 2).contains(&(i % width as usize));
                let (g, a) = if inside && !clamp {
                    (0.3125, 0.75)
                } else {
                    (0.25, 0.5)
                };
                assert_eq!([planes[0].data()[i], planes[1].data()[i]], [g, a]);
                assert_eq!(rgba.data()[i], [g, g, g, a]);
                assert_eq!(reference.rgba.data()[i], [g, g, g, a]);
                assert_eq!(reference.extras[0].data()[i], a);
                assert_eq!(alpha.data()[i], a);
            }
        }
    }
}
