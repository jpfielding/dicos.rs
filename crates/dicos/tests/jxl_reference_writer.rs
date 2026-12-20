#![cfg(feature = "jpeg-xl")]

use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth, JpegXlBlend, JpegXlDecoder, JpegXlExtraChannel,
    JpegXlExtraChannelType, JpegXlLayer, JpegXlModularOptions,
};
use jxl_frame::header::FrameType;

#[test]
fn hidden_replacement_supplies_a_post_transform_background() {
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::Alpha {
            alpha_associated: false,
        },
        bit_depth: depth,
        dim_shift: 3,
        ..Default::default()
    }];
    let planes = |gray, alpha| [GrayImage::new(7, 19, gray), GrayImage::new(1, 3, alpha)];
    let saved = planes(224, 255);
    let displayed = planes(32, 255);
    let foreground = planes(80, 85);
    let base = JpegXlLayer {
        planes: &displayed,
        origin: (0, 0),
        blend: JpegXlBlend::Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 1u32.into(),
    };
    let mut hidden = JpegXlLayer {
        planes: &saved,
        info: 0u32.into(),
        ..base
    };
    hidden.references.save_as = 2;
    let mut top = JpegXlLayer {
        planes: &foreground,
        blend: JpegXlBlend::Over {
            alpha: 0,
            clamp: true,
        },
        ..base
    };
    top.references.source = 2;
    let layers = [hidden, base, top];
    let bytes = JpegXlModularOptions::default()
        .encode_layers_with_references(timing, (7, 19), &layers, depth, &extras)
        .unwrap();
    let image = jxl_oxide::JxlImage::builder()
        .read(bytes.as_slice())
        .unwrap();
    let first = image.frame(0).unwrap().header();
    assert_eq!(first.frame_type, FrameType::ReferenceOnly);
    assert!(!first.save_before_ct);
    assert_eq!(first.save_as_reference, 2);
    for i in 1..=2 {
        assert_eq!(
            image.frame(i).unwrap().header().frame_type,
            FrameType::RegularFrame
        );
    }
    let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
    assert_eq!(decoder.frame_count(), 2);
    // Top alpha is one third. It blends against 224 in slot 2, not the displayed 32.
    for (index, gray) in [32., 176.].into_iter().enumerate() {
        let actual = decoder.rgba_frame(index).unwrap();
        for &[r, g, b, a] in actual.data() {
            for channel in [r, g, b] {
                assert!((channel - gray / 255.).abs() < 1e-5);
            }
            assert!((a - 1.).abs() < 1e-5);
        }
        #[cfg(feature = "jpeg-xl-reference")]
        {
            let peer = dicos::decode_jpeg_xl_rgba(&bytes, index).unwrap();
            for (a, b) in actual
                .data()
                .as_flattened()
                .iter()
                .zip(peer.data().as_flattened())
            {
                assert!((a - b).abs() < 1e-5);
            }
        }
    }
}

#[test]
fn only_complete_hidden_replacements_use_reference_headers() {
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let planes = [GrayImage::new(8, 4, 40)];
    let mut hidden = JpegXlLayer {
        planes: &planes,
        origin: (0, 0),
        blend: JpegXlBlend::Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0u32.into(),
    };
    hidden.info.name = "background";
    hidden.references.save_as = 0;
    let crop = JpegXlLayer {
        origin: (1, 0),
        ..hidden
    };
    let add = JpegXlLayer {
        blend: JpegXlBlend::Add,
        ..hidden
    };
    let layers = [hidden, crop, add, hidden];
    let bytes = JpegXlModularOptions::default()
        .encode_layers_with_references(timing, (8, 4), &layers, depth, &[])
        .unwrap();
    let image = jxl_oxide::JxlImage::builder()
        .read(bytes.as_slice())
        .unwrap();
    let first = image.frame(0).unwrap().header();
    assert_eq!(first.frame_type, FrameType::ReferenceOnly);
    assert_eq!(first.save_as_reference, 0);
    assert_eq!(first.name.as_str(), "background");
    for i in 1..4 {
        assert_eq!(
            image.frame(i).unwrap().header().frame_type,
            FrameType::RegularFrame
        );
    }
    let decoder = JpegXlDecoder::new_checked(&bytes).unwrap();
    assert_eq!(decoder.frame_count(), 1);
    assert!(decoder
        .rgba_frame(0)
        .unwrap()
        .data()
        .iter()
        .all(|p| (p[0] * 255.).round() == 40.));
}
