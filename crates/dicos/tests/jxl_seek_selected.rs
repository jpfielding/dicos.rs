#![cfg(feature = "jpeg-xl-reference")]

use dicos::{
    decode_jpeg_xl_frame, GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Add, Multiply, Replace},
    JpegXlExtraChannel,
    JpegXlExtraChannelType::{Alpha, Depth, Thermal},
    JpegXlFrameIndex, JpegXlLayer,
};

fn animation() -> Vec<u8> {
    let depth = JpegXlBitDepth::FloatSample {
        bits_per_sample: 32,
        exp_bits: 8,
    };
    let mut extras = [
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
    extras[2].name.push_str("Thermal map");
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
fn sparse_seeks_switch_output_planes_and_replay_clamped_blends() {
    let data = dicos::with_jpeg_xl_parts(&animation(), 5).unwrap();
    let mut index = JpegXlFrameIndex::new(&data).unwrap();
    assert_eq!(index.len(), 3);
    assert!(matches!(index.extra_channel_info(0).unwrap().ty, Depth));
    let thermal = index.extra_channel_info(2).unwrap();
    assert!(matches!(thermal.ty, Thermal));
    assert_eq!(thermal.name.as_str(), "Thermal map");
    assert!(index.extra_channel_info(3).is_none());
    for (frame, channels) in [
        (2, &[0, 2][..]),
        (0, &[1, 2]),
        (1, &[0, 1]),
        (1, &[2]),
        (2, &[0]),
        (0, &[]),
        (2, &[1]),
        (0, &[1]),
    ] {
        let expected = decode_jpeg_xl_frame(&data, frame).unwrap();
        let output = index
            .frame_with_selected_extra_channels(frame, channels)
            .unwrap();
        assert_eq!(output.rgba, expected.rgba);
        assert_eq!(output.rgba.data()[0][3], 0.5);
        assert_eq!(output.extras.len(), channels.len());
        for (&source, plane) in channels.iter().zip(output.extras) {
            assert_eq!(plane, expected.extras[source]);
            let value = match source {
                0 => (frame + 2) as f32 / 8.,
                1 => 0.5,
                2 => 0.75,
                _ => unreachable!(),
            };
            assert_eq!(plane.data(), &[value; 6]);
        }
    }
}

#[test]
fn rejected_selection_keeps_seek_state_usable() {
    let data = animation();
    let mut index = JpegXlFrameIndex::new(&data).unwrap();
    let expected = index.frame(1).unwrap();
    for (frame, invalid) in [(2, &[2, 0][..]), (0, &[1, 1]), (1, &[3]), (3, &[1])] {
        assert!(index
            .frame_with_selected_extra_channels(frame, invalid)
            .is_err());
        let output = index.frame_with_selected_extra_channels(1, &[2]).unwrap();
        assert_eq!(output.extras, expected.extras[2..]);
        assert_eq!(output.rgba, expected.rgba);
    }
    assert_eq!(index.rgba_frame(1).unwrap(), expected.rgba);
    assert_eq!(index.frame(1).unwrap().extras, expected.extras);
}
