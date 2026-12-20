#![cfg(feature = "jpeg-xl-reference")]

use dicos::{
    decode_jpeg_xl_frames_with_selected_extra_channels as read, GrayImage, JpegXlAnimation,
    JpegXlBitDepth,
    JpegXlBlend::{Add, Multiply, Replace},
    JpegXlExtraChannel,
    JpegXlExtraChannelType::{Alpha, Depth, Thermal},
    JpegXlLayer,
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
        references: dicos::JpegXlReferences {
            source: 1,
            save_as: 1,
            extra_sources: &[],
        },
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
    .encode_layers((3, 2), &[base, overlay, overlay, overlay], depth, &extras)
    .unwrap()
}

#[test]
fn selected_ranges_preserve_hidden_dependencies_and_omitted_alpha() {
    let data = dicos::with_jpeg_xl_parts(&animation(), 5).unwrap();
    for range in [1..3, 2..3, 0..3] {
        for selection in [&[0, 2][..], &[2], &[1], &[], &[0, 1, 2]] {
            let frames = read(&data, range.clone(), selection).unwrap();
            assert_eq!(frames.len(), range.len());
            for (i, frame) in range.clone().zip(frames) {
                // Alpha and thermal multiply by values above one. Both
                // must clamp even when the output omits the alpha plane.
                let color = (3 + i) as f32 / 8.;
                let depth = (2 + i) as f32 / 8.;
                assert_eq!(frame.rgba.data(), &[[color, color, color, 0.5]; 6]);
                assert_eq!(frame.extras.len(), selection.len());
                for (&source, plane) in selection.iter().zip(frame.extras) {
                    assert_eq!(plane.data(), &[[depth, 0.5, 0.75][source]; 6]);
                }
            }
        }
    }
}

#[test]
fn invalid_selections_and_ranges_fail() {
    let data = animation();
    for channels in [&[0, 0][..], &[2, 1], &[3], &[0, usize::MAX]] {
        assert!(read(&data, 0..1, channels).is_err());
    }
    for range in [0..0, 1..4, 3..4, 0..usize::MAX] {
        assert!(read(&data, range, &[1]).is_err());
    }
}
