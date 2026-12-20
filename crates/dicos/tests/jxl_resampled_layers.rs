#![cfg(feature = "jpeg-xl-reference")]

use dicos::{
    decode_jpeg_xl_frame, GrayImage, JpegXlAnimation, JpegXlBitDepth, JpegXlBlend, JpegXlDecoder,
    JpegXlLayer, JpegXlModularOptions, JpegXlReferences,
};

#[test]
fn odd_crops_reuse_saved_full_resolution_backgrounds() {
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let canvas = (33, 25);
    let base = JpegXlLayer {
        planes: &[GrayImage::new(17, 13, 21)],
        origin: (0, 0),
        blend: JpegXlBlend::Replace,
        extra_blends: &[],
        references: JpegXlReferences {
            save_as: 1,
            ..Default::default()
        },
        info: 0u32.into(),
    };
    let patch = JpegXlLayer {
        planes: &[GrayImage::new(4, 3, 130)],
        origin: (5, 3),
        references: JpegXlReferences {
            source: 1,
            save_as: 2,
            extra_sources: &[],
        },
        info: 1u32.into(),
        ..base
    };
    let clipped = JpegXlLayer {
        planes: &[GrayImage::new(3, 2, 220)],
        origin: (-3, 14),
        references: JpegXlReferences {
            source: 1,
            ..Default::default()
        },
        ..patch
    };
    let replay = JpegXlLayer {
        references: JpegXlReferences {
            source: 2,
            ..Default::default()
        },
        ..clipped
    };
    let options = JpegXlModularOptions::default();
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let layers = [
        (base, canvas, 2),
        (patch, (13, 11), 4),
        (clipped, (17, 13), 8),
        (replay, (17, 13), 8),
    ];
    let data = options
        .encode_layers_resampled(timing, canvas, &layers, depth, &[])
        .unwrap();
    let decoder = JpegXlDecoder::new_checked(&data).unwrap();
    assert_eq!(decoder.frame_count(), 3);
    for i in [2, 0, 1] {
        let native = decoder.rgba_frame(i).unwrap();
        let peer = decode_jpeg_xl_frame(&data, i).unwrap().rgba;
        for image in [&native, &peer] {
            assert_eq!((image.width(), image.height()), canvas);
            for (p, rgba) in image.data().iter().enumerate() {
                let (x, y) = (p % 33, p / 33);
                let gray = if i != 0 && x < 14 && y >= 14 {
                    220
                } else if i != 1 && (5..18).contains(&x) && (3..14).contains(&y) {
                    130
                } else {
                    21
                };
                assert_eq!(
                    rgba.map(|v| (v * 255.).round() as u8),
                    [gray, gray, gray, 255],
                    "frame {i} ({x}, {y})"
                );
            }
        }
    }
    for invalid in [(patch, (17, 11), 4), (patch, (13, 11), 0)] {
        assert!(options
            .encode_layers_resampled(timing, canvas, &[layers[0], invalid], depth, &[])
            .is_err());
    }
}
