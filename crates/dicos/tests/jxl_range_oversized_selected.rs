#![cfg(feature = "jpeg-xl-reference")]

use dicos::{
    decode_jpeg_xl_frames_with_selected_extra_channels as selected, GrayImage, JpegXlAnimation,
    JpegXlBitDepth, JpegXlBlend, JpegXlExtraChannel, JpegXlExtraChannelType as Channel,
    JpegXlLayer, JpegXlModularOptions,
};

#[test]
fn oversized_hidden_reference_preserves_selected_subrange() {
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
        Channel::Depth,
    ]
    .map(|ty| JpegXlExtraChannel {
        ty,
        bit_depth: depth,
        ..Default::default()
    });
    let saved = [12, 60, 90]
        .map(|base| GrayImage::from_data(13, 9, (0..117u32).map(|i| base + i).collect()).unwrap());
    let hidden = JpegXlLayer {
        planes: &saved,
        origin: (0, 0),
        blend: JpegXlBlend::Replace,
        extra_blends: &[],
        references: Default::default(),
        info: 0u32.into(),
    };
    let delta = [21, 17, 11].map(|v| GrayImage::new(9, 6, v));
    let add = JpegXlLayer {
        planes: &delta,
        blend: JpegXlBlend::Add,
        info: 1u32.into(),
        ..hidden
    };
    let last = [3, 5, 7].map(|v| GrayImage::new(9, 6, v));
    let layers = [
        hidden,
        add,
        add,
        JpegXlLayer {
            planes: &last,
            ..add
        },
    ];
    let data = JpegXlModularOptions::default()
        .encode_layers_with_references(timing, (9, 6), &layers, depth, &extras)
        .unwrap();
    let split = dicos::with_jpeg_xl_parts(&data, 13).unwrap();
    for bytes in [&data, &split] {
        let frames = selected(bytes, 1..3, &[1]).unwrap();
        let rgba_only = selected(bytes, 1..3, &[]).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(rgba_only.len(), 2);
        for (i, frame) in frames.iter().enumerate() {
            assert_eq!(frame.extras.len(), 1);
            assert_eq!(rgba_only[i].rgba, frame.rgba);
            assert!(rgba_only[i].extras.is_empty());
            // Visible updates accumulate in slot zero. Check the cropped
            // 13-wide reference directly, including alpha omitted from extras.
            let [gray, alpha, depth] = [[54, 94, 112], [57, 99, 119]][i];
            for (j, pixel) in frame.rgba.data().iter().enumerate() {
                let offset = (j / 9 * 13 + j % 9) as i32;
                let sample = |v: f32| (v * 255.).round() as i32 - offset;
                assert_eq!(pixel.map(sample), [gray, gray, gray, alpha]);
                assert_eq!(sample(frame.extras[0].data()[j]), depth);
            }
        }
        assert!(selected(bytes, 1..4, &[1]).is_err());
    }
}
