#![cfg(feature = "jpeg-xl-reference")]

use dicos::{
    GrayImage, JpegXlAlphaMode, JpegXlAnimation, JpegXlBitDepth, JpegXlBlend, JpegXlFrameIndex,
    JpegXlLayer, JpegXlModularOptions,
};

#[test]
fn oversized_seek_composites_spot_before_alpha_conversion() {
    use dicos::{JpegXlExtraChannel, JpegXlExtraChannelType as Channel};
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 10,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let extras = [
        Channel::Alpha {
            alpha_associated: false,
        },
        Channel::SpotColour {
            red: 1.,
            green: 0.,
            blue: 0.,
            solidity: 0.5,
        },
    ]
    .map(|ty| JpegXlExtraChannel {
        ty,
        bit_depth: depth,
        ..Default::default()
    });
    let saved = [12, 32, 14, 60, 90]
        .map(|base| GrayImage::from_data(13, 9, (0..117u32).map(|i| base + i).collect()).unwrap());
    let delta = [21, 7, 3, 17, 11].map(|v| GrayImage::new(9, 6, v));
    let hidden = JpegXlLayer {
        planes: &saved,
        origin: (0, 0),
        blend: JpegXlBlend::Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0u32.into(),
    };
    let add = JpegXlLayer {
        planes: &delta,
        blend: JpegXlBlend::Add,
        info: 1u32.into(),
        ..hidden
    };
    let layers = [hidden, add, add];
    let writer = JpegXlModularOptions::default();
    let regular = writer
        .encode_layers(timing, (9, 6), &layers, depth, &extras)
        .unwrap();
    let data = writer
        .encode_layers_with_references(timing, (9, 6), &layers, depth, &extras)
        .unwrap();
    let mut index = JpegXlFrameIndex::new(&data).unwrap();
    let mut expected = JpegXlFrameIndex::new(&regular).unwrap();
    assert_ne!(regular, data);
    let close = |a: f32, b: f32| assert!((a - b).abs() < 1e-5, "{a} vs {b}");
    for i in [1, 0, 1] {
        // Omitting spot coverage from the output must keep the ink separate.
        let empty = index.frame_with_selected_extra_channels(i, &[]).unwrap();
        assert!(empty.extras.is_empty());
        assert_ne!(empty.rgba, index.rgba_frame(i).unwrap());
        let ink = index.frame_with_selected_extra_channels(i, &[1]).unwrap();
        let complete = index.frame(i).unwrap();
        assert_eq!(empty.rgba, complete.rgba);
        assert_eq!(ink.rgba, complete.rgba);
        assert_eq!(ink.extras, complete.extras[1..]);
        for mode in [JpegXlAlphaMode::AsEncoded, JpegXlAlphaMode::Premultiplied] {
            let frame = index.frame_with_alpha(i, mode).unwrap();
            let other = expected.frame_with_alpha(i, mode).unwrap();
            let rgba = index.rgba_frame_with_alpha(i, mode).unwrap();
            let peer = expected.rgba_frame_with_alpha(i, mode).unwrap();
            assert_eq!(frame.extras.len(), 2);
            assert_ne!(frame.rgba, rgba);
            for n in 0..54 {
                let alpha = frame.extras[0].data()[n];
                let spot = frame.extras[1].data()[n];
                close(alpha, other.extras[0].data()[n]);
                close(spot, other.extras[1].data()[n]);
                close(rgba.data()[n][3], alpha);
                let red = if matches!(mode, JpegXlAlphaMode::Premultiplied) {
                    alpha
                } else {
                    1.
                };
                close(
                    rgba.data()[n][0],
                    frame.rgba.data()[n][0] * (1. - 0.5 * spot) + red * 0.5 * spot,
                );
                for c in 0..4 {
                    close(frame.rgba.data()[n][c], other.rgba.data()[n][c]);
                    close(rgba.data()[n][c], peer.data()[n][c]);
                }
            }
        }
    }
}
