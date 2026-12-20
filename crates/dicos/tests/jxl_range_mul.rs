#![cfg(feature = "jpeg-xl-reference")]
use dicos::{
    decode_jpeg_xl_frame, decode_jpeg_xl_frames, GrayImage, JpegXlAnimation, JpegXlBitDepth,
    JpegXlBlend::{Add, Multiply, Replace},
    JpegXlExtraChannel, JpegXlExtraChannelType, JpegXlLayer, JpegXlReferences,
};

#[test]
fn clamped_range_follows_saved_planes_across_overwrites() {
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let depth = JpegXlBitDepth::FloatSample {
        bits_per_sample: 32,
        exp_bits: 8,
    };
    let extras = [JpegXlExtraChannel {
        ty: JpegXlExtraChannelType::Depth,
        bit_depth: depth,
        ..Default::default()
    }];
    let samples = [
        [2f32, 0.5],
        [0.25, 1.5],
        [0.125, 0.25],
        [0.75, 0.25],
        [0.25, 0.125],
        [0.125, 0.25],
    ];
    let planes = samples.map(|pair| pair.map(|v| GrayImage::new(3, 2, v.to_bits())));
    let layer = |i: usize, blend, source, extra_sources, save_as| JpegXlLayer {
        planes: &planes[i],
        origin: (0, 0),
        blend,
        extra_blends: &[],
        references: JpegXlReferences {
            source,
            extra_sources,
            save_as,
        },
        info: 1.into(),
    };
    let layers = [
        layer(0, Replace, 0, &[], 1),
        layer(1, Multiply { clamp: true }, 1, &[1], 2),
        layer(2, Add, 2, &[1], 3),
        // Reset slot 2. Slot 3 still carries the corrected gray.
        layer(3, Replace, 0, &[], 2),
        layer(4, Add, 2, &[3], 2),
        layer(5, Add, 3, &[2], 0),
    ];
    let data = timing
        .encode_layers((3, 2), &layers, depth, &extras)
        .unwrap();
    let expected = [
        [2., 0.5],
        [0.5, 0.5],
        [0.625, 0.75],
        [0.75, 0.25],
        [1., 0.875],
        [0.75, 1.125],
    ];
    for range in [0..6, 1..4, 2..6, 4..6, 5..6] {
        let frames = decode_jpeg_xl_frames(&data, range.clone()).unwrap();
        assert_eq!(frames.len(), range.len());
        for (index, frame) in range.zip(frames) {
            let single = decode_jpeg_xl_frame(&data, index).unwrap();
            let [gray, depth] = expected[index];
            for output in [&frame, &single] {
                assert_eq!(
                    output.rgba.data(),
                    &[[gray, gray, gray, 1.]; 6],
                    "frame {index}"
                );
                assert_eq!(output.extras[0].data(), &[depth; 6], "frame {index}");
            }
        }
    }
}
