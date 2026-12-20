#![cfg(feature = "jpeg-xl-reference")]

use dicos::{
    GrayImage, JpegXlAlphaMode, JpegXlAnimation, JpegXlBitDepth, JpegXlBlend, JpegXlFrameIndex,
    JpegXlLayer, JpegXlModularOptions,
};

#[test]
fn oversized_seek_retains_extras_alpha_and_later_frames() {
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
        Channel::Depth,
    ]
    .map(|ty| JpegXlExtraChannel {
        ty,
        bit_depth: depth,
        ..Default::default()
    });
    let saved = [12, 60, 90]
        .map(|base| GrayImage::from_data(13, 9, (0..117u32).map(|i| base + i).collect()).unwrap());
    let delta = [21, 17, 11].map(|v| GrayImage::new(9, 6, v));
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
    assert_eq!(index.len(), 2);
    assert_eq!(index.is_keyframe(0), Some(true));
    assert_eq!(index.is_keyframe(1), Some(false));
    assert_eq!(index.is_keyframe(2), None);
    for i in 0..2 {
        assert_eq!(index.is_keyframe(i), expected.is_keyframe(i));
    }
    // Replacing the only saved slot between displays breaks the dependency.
    let reset = [hidden, add, hidden, add];
    let encoded = writer
        .encode_layers_with_references(timing, (9, 6), &reset, depth, &extras)
        .unwrap();
    let ordinary = writer
        .encode_layers(timing, (9, 6), &reset, depth, &extras)
        .unwrap();
    let recovered = JpegXlFrameIndex::new(&encoded).unwrap();
    let peer = JpegXlFrameIndex::new(&ordinary).unwrap();
    assert_eq!(peer.is_keyframe(1), Some(true));
    assert_eq!(recovered.is_keyframe(1), peer.is_keyframe(1));
    assert_eq!(index.duration_ticks(1), Some(1));
    assert_eq!(index.frame_name(0), Some(""));
    assert_eq!(index.animation(), Some(timing));
    assert!(index.frame(2).is_err());
    let start = data.windows(4).position(|w| w == b"jxlc").unwrap() + 4;
    let raw = &data[start..];
    let split = dicos::with_jpeg_xl_parts(&data, 13).unwrap();
    let raw_index = JpegXlFrameIndex::new(raw).unwrap();
    let split_index = JpegXlFrameIndex::new(&split).unwrap();
    for i in 0..2 {
        let offset = raw_index.file_offset(i).unwrap();
        assert_eq!(index.file_offset(i), Some(start as u64 + offset));
        assert_eq!(
            split_index.file_offset(i),
            Some(start as u64 + 4 + offset + 12 * (offset / 13))
        );
    }
    assert!(JpegXlFrameIndex::new(&data[..data.len() - 1]).is_err());
    let mode = JpegXlAlphaMode::Premultiplied;
    for stream in [raw, split.as_slice()] {
        let mut decoder = dicos::JpegXlProgressiveDecoder::with_replay_output(mode, false);
        let mut input = stream;
        for i in 0..2 {
            let consumed = decoder.feed(input).unwrap();
            input = &input[consumed..];
            assert!(decoder.frame_complete());
            assert_eq!(
                decoder.frame_duration(),
                Some(std::time::Duration::from_millis(100))
            );
            let actual = decoder.image().unwrap();
            let reference = expected.rgba_frame_with_alpha(i, mode).unwrap();
            for (a, b) in actual
                .data()
                .as_flattened()
                .iter()
                .zip(reference.data().as_flattened())
            {
                assert!((a - b).abs() < 1e-5);
            }
        }
        decoder.finish().unwrap();
    }
    for i in [1, 0, 1] {
        // Request depth first, then switch same-sized buffers to alpha.
        // Invalid source indices must leave the cached canvas usable.
        let depth_only = index.frame_with_selected_extra_channels(i, &[1]).unwrap();
        assert!(index.frame_with_selected_extra_channels(i, &[2]).is_err());
        let alpha_only = index.frame_with_selected_extra_channels(i, &[0]).unwrap();
        let complete = index.frame(i).unwrap();
        assert_eq!(depth_only.rgba, complete.rgba);
        assert_eq!(alpha_only.rgba, complete.rgba);
        assert_eq!(depth_only.extras, complete.extras[1..]);
        assert_eq!(alpha_only.extras, complete.extras[..1]);
        for mode in [JpegXlAlphaMode::AsEncoded, JpegXlAlphaMode::Premultiplied] {
            let frame = index.frame_with_alpha(i, mode).unwrap();
            let other = expected.frame_with_alpha(i, mode).unwrap();
            assert_eq!(index.rgba_frame_with_alpha(i, mode).unwrap(), frame.rgba);
            assert_eq!(frame.extras.len(), 2);
            for (&a, &b) in frame
                .rgba
                .data()
                .as_flattened()
                .iter()
                .zip(other.rgba.data().as_flattened())
            {
                assert!((a - b).abs() < 1e-5);
            }
            for (a, b) in frame.extras.iter().zip(&other.extras) {
                for (x, y) in a.data().iter().zip(b.data()) {
                    assert!((x - y).abs() < 1e-5);
                }
            }
        }
    }
}
