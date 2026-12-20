#![cfg(feature = "jpeg-xl")]
use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Add, Replace},
    JpegXlDecoder, JpegXlExtraChannel, JpegXlExtraChannelType, JpegXlLayer, JpegXlReferences,
};

#[test]
fn replace_color_preserves_negative_zero() {
    check(0);
}

#[test]
fn replace_depth_preserves_negative_zero() {
    check(1);
}

fn check(replaced: usize) {
    let depth = JpegXlBitDepth::FloatSample {
        bits_per_sample: 32,
        exp_bits: 8,
    };
    let extras = [JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::Depth,
        bit_depth: depth,
        ..Default::default()
    }];
    let background = [0.25f32, 0.5].map(|x| GrayImage::new(3, 2, x.to_bits()));
    let mut foreground = [0.125f32; 2].map(|x| GrayImage::new(3, 2, x.to_bits()));
    foreground[replaced] = GrayImage::new(3, 2, (-0.0f32).to_bits());
    let base = JpegXlLayer {
        planes: &background,
        origin: (0, 0),
        blend: Replace,
        extra_blends: &[],
        references: JpegXlReferences::default(),
        info: 0.into(),
    };
    let layers = [
        base,
        JpegXlLayer {
            planes: &foreground,
            blend: if replaced == 0 { Replace } else { Add },
            extra_blends: if replaced == 1 { &[Replace] } else { &[Add] },
            info: 1.into(),
            ..base
        },
    ];
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let bytes = timing
        .encode_layers((3, 2), &layers, depth, &extras)
        .unwrap();
    let raw = jxl_oxide::JxlImage::builder()
        .read(bytes.as_slice())
        .unwrap();
    let decoded = raw.render_frame(0).unwrap().image_planar();
    let planes = JpegXlDecoder::new_checked(&bytes)
        .unwrap()
        .planar_frame(0)
        .unwrap();
    let mut expected = [0.375f32, 0.625];
    expected[replaced] = -0.0;
    for (c, value) in expected.into_iter().enumerate() {
        for pixels in [decoded[c].buf(), planes[c].data()] {
            assert_eq!(pixels.len(), 6);
            for sample in pixels {
                assert_eq!(sample.to_bits(), value.to_bits(), "channel {c}");
            }
        }
    }
    #[cfg(feature = "jpeg-xl-reference")]
    {
        let reference = dicos::decode_jpeg_xl_frame(&bytes, 0).unwrap();
        for sample in reference.extras[0].data() {
            assert_eq!(sample.to_bits(), expected[1].to_bits());
        }
        for pixel in reference.rgba.data() {
            assert_eq!(pixel[0].to_bits(), expected[0].to_bits());
        }
    }
}

#[test]
fn replay_preserves_binary16_zero_sign() {
    use dicos::JpegXlBlend::Multiply;
    let depth = JpegXlBitDepth::FloatSample {
        bits_per_sample: 16,
        exp_bits: 5,
    };
    let extra = JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::Depth,
        bit_depth: depth,
        ..Default::default()
    };
    let pixels = [0x3800u32, 0x8000].map(|x| GrayImage::new(3, 2, x));
    let unit = [0x3c00u32; 2].map(|x| GrayImage::new(3, 2, x));
    let layer = |slot, ticks: u32| JpegXlLayer {
        planes: &pixels,
        origin: (0, 0),
        blend: Add,
        extra_blends: &[],
        references: JpegXlReferences {
            source: slot,
            save_as: slot,
            extra_sources: &[],
        },
        info: ticks.into(),
    };
    let read = |source| JpegXlLayer {
        planes: &unit,
        blend: Multiply { clamp: false },
        references: JpegXlReferences {
            source,
            save_as: 0,
            extra_sources: &[],
        },
        ..layer(0, 1)
    };
    let layers = [
        layer(0, 0),
        JpegXlLayer {
            extra_blends: &[Replace],
            ..layer(1, 1)
        },
        layer(2, 1),
        layer(3, 1),
        JpegXlLayer {
            extra_blends: &[Replace],
            ..layer(0, 1)
        },
        read(2),
        read(3),
        read(1),
    ];
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let bytes = timing
        .encode_layers((3, 2), &layers, depth, &[extra])
        .unwrap();
    let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
    assert_eq!(decoder.frame_count(), 7);
    for index in [6, 0, 3] {
        let pixels = decoder.planar_frame(index).unwrap();
        assert!(
            pixels[1]
                .data()
                .iter()
                .all(|v| v.to_bits() == (-0.0f32).to_bits()),
            "frame {index}"
        );
        #[cfg(feature = "jpeg-xl-reference")]
        assert!(
            dicos::decode_jpeg_xl_frame(&bytes, index).unwrap().extras[0]
                .data()
                .iter()
                .all(|v| v.to_bits() == (-0.0f32).to_bits())
        );
    }
}
