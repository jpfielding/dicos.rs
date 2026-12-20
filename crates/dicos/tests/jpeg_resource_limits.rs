#![cfg(feature = "jpeg-extended")]

use dicos::{
    jpeg_extended::{
        Color, DctCrop, DctDecodeOptions, DctOptions, DctRegion, DctTransformOptions, PackedRgb,
        RgbFormat,
    },
    transfer::{JPEG_EXTENDED, JPEG_FULL_PROGRESSION},
    RgbImage,
};

const PIXELS: u64 = 65 * 49;

fn sources(mut check: impl FnMut(&[u8], usize)) {
    let image = RgbImage::new(65, 49, [31, 133, 190]);
    let encoder = DctOptions::new(8, 90);
    for uid in [JPEG_EXTENDED, JPEG_FULL_PROGRESSION] {
        // 4:2:0 has six blocks per padded 16x16 MCU. Direct RGB has three
        // blocks per 8x8 MCU. Neither layout ends on an MCU boundary.
        for (color, blocks) in [(Color::Ycbcr420, 5 * 4 * 6), (Color::Rgb, 9 * 7 * 3)] {
            check(&encoder.encode_rgb(&image, uid, color).unwrap(), blocks);
        }
    }
}

#[test]
fn source_limits_precede_scale_and_region_selection() {
    let region = DctRegion {
        x: 8,
        y: 8,
        width: 4,
        height: 4,
    };
    let layout = PackedRgb {
        format: RgbFormat::Rgba,
        stride: 0,
        bottom_up: false,
    };
    sources(|data, blocks| {
        let exact = DctDecodeOptions {
            scale_eighths: 4,
            max_pixels: PIXELS,
            max_blocks: blocks,
            ..Default::default()
        };
        let full = exact.decode_rgb(data, 65, 49).unwrap();
        assert_eq!((full.width(), full.height()), (33, 25));
        exact.decode_rgb_region(data, 65, 49, region).unwrap();
        let mut packed = [17u8; 64];
        exact
            .decode_packed_rgb_into(data, (65, 49), Some(region), layout, &mut packed)
            .unwrap();
        assert_ne!(packed, [17; 64]);
        for (max_pixels, max_blocks) in [(PIXELS - 1, 0), (0, blocks - 1)] {
            let limited = DctDecodeOptions {
                max_pixels,
                max_blocks,
                ..exact
            };
            assert!(limited.decode_rgb(data, 65, 49).is_err());
            assert!(limited.decode_rgb_region(data, 65, 49, region).is_err());
            assert!(limited.decode_luma_region(data, 65, 49, region).is_err());
            packed.fill(17);
            assert!(limited
                .decode_packed_rgb_into(data, (65, 49), Some(region), layout, &mut packed)
                .is_err());
            assert_eq!(packed, [17; 64]);
        }
        // Enlargement increases output size only.
        let enlarged = DctDecodeOptions {
            scale_eighths: 16,
            ..exact
        };
        let result = enlarged.decode_rgb(data, 65, 49).unwrap();
        assert_eq!((result.width(), result.height()), (130, 98));
    });
}

#[test]
fn transform_checks_entire_source_before_edit_callback() {
    let crop = DctCrop {
        x: 16,
        y: 16,
        width: 16,
        height: 16,
    };
    sources(|data, blocks| {
        for crop in [None, Some(crop)] {
            let exact = DctTransformOptions {
                max_pixels: PIXELS,
                max_blocks: blocks,
                crop,
                ..Default::default()
            };
            assert_eq!(
                exact.apply(data).unwrap(),
                DctTransformOptions {
                    crop,
                    ..Default::default()
                }
                .apply(data)
                .unwrap()
            );
            for (max_pixels, max_blocks) in [(PIXELS - 1, 0), (0, blocks - 1)] {
                let limited = DctTransformOptions {
                    max_pixels,
                    max_blocks,
                    ..exact
                };
                assert!(limited
                    .apply_with(data, |_, _| panic!("edit callback ran over budget"))
                    .is_err());
                assert!(limited.apply_with_scan_limit(data, 0).is_err());
            }
        }
    });
}
