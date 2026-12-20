#![cfg(feature = "jpeg-xl")]

use dicos::{
    GrayImage, JpegXlAnimation, JpegXlBitDepth, JpegXlBlend, JpegXlDecoder, JpegXlLayer,
    JpegXlModularOptions, JpegXlReferences,
};

fn texture(width: u32, height: u32, offset: u32) -> GrayImage<u32> {
    let samples = (0..width * height).map(|i| offset + i).collect();
    GrayImage::from_data(width, height, samples).unwrap()
}

#[test]
fn clipped_cells_keep_crop_phase_and_saved_backgrounds() {
    let timing = JpegXlAnimation {
        ticks_per_second_numerator: 24,
        ticks_per_second_denominator: 1,
        loop_count: 0,
    };
    let canvas = (35, 27);
    let base = JpegXlLayer {
        planes: &[texture(9, 7, 1)],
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
        planes: &[texture(9, 7, 80)],
        origin: (21, 5),
        references: JpegXlReferences {
            source: 1,
            save_as: 2,
            extra_sources: &[],
        },
        info: 1u32.into(),
        ..base
    };
    let overlay = JpegXlLayer {
        planes: &[texture(4, 3, 200)],
        origin: (-3, 13),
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
        ..overlay
    };
    let layers = [
        (base, canvas, 4),
        (patch, (17, 13), 2),
        (overlay, (29, 17), 8),
        (replay, (29, 17), 8),
    ];
    let depth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };
    let data = JpegXlModularOptions::default()
        .encode_layers_nearest(timing, canvas, &layers, depth, &[])
        .unwrap();
    let decoder = JpegXlDecoder::new_checked(&data).unwrap();
    assert_eq!(decoder.frame_count(), 3);
    for frame in [2, 0, 1] {
        let check = |image: dicos::img::Image<[f32; 4]>| {
            assert_eq!((image.width(), image.height()), canvas);
            for (i, pixel) in image.data().iter().enumerate() {
                let (x, y) = (i % 35, i / 35);
                // Frame 1 uses the base, frame 2 restores the patched canvas.
                let expected = if frame != 0 && x < 26 && y >= 13 {
                    200 + (y - 13) / 8 * 4 + (x + 3) / 8
                } else if frame != 1 && x >= 21 && (5..18).contains(&y) {
                    80 + (y - 5) / 2 * 9 + (x - 21) / 2
                } else {
                    1 + y / 4 * 9 + x / 4
                };
                assert_eq!(
                    pixel.map(|v| (v * 255.).round() as usize),
                    [expected, expected, expected, 255],
                    "frame {frame} ({x}, {y})"
                );
            }
        };
        check(decoder.rgba_frame(frame).unwrap());
        #[cfg(feature = "jpeg-xl-reference")]
        check(dicos::decode_jpeg_xl_frame(&data, frame).unwrap().rgba);
    }
}
