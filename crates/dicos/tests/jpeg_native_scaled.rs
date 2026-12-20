#![cfg(feature = "jpeg-extended")]

use dicos::{
    jpeg_extended::{
        decode_native_planes_with_method, Color, DctDecodeOptions, DctMethod, DctOptions,
    },
    transfer::{JPEG_BASELINE, JPEG_FULL_PROGRESSION, JPEG_FULL_PROGRESSION_ARITHMETIC},
    GrayImage,
};

#[test]
fn scaled_native_planes_match_separate_gray_transforms() {
    for (bits, uid) in [(8, JPEG_BASELINE), (12, JPEG_FULL_PROGRESSION_ARITHMETIC)] {
        let mut enc = DctOptions::new(bits, 87);
        enc.quant_tables = Some([[7; 64]; 2]);
        enc.restart_interval = 3;
        let make = |w, h, k| {
            let data = (0..w * h)
                .map(|i: u32| ((i * k + i / 5) % (1 << bits)) as u16)
                .collect();
            GrayImage::from_data(w, h, data).unwrap()
        };
        let y = make(35, 19, 37u32);
        for (color, sx, sy) in [
            (Color::Ycbcr420, 2, 2),
            (Color::Ycbcr422, 2, 1),
            (Color::Ycbcr410, 4, 2),
            (Color::Ycbcr24, 2, 4),
        ] {
            let cb = make(35u32.div_ceil(sx), 19u32.div_ceil(sy), 83);
            let cr = make(35u32.div_ceil(sx), 19u32.div_ceil(sy), 119);
            let planes = [&y, &cb, &cr];
            let jpeg = enc.encode_ycbcr_planes(planes, uid, color).unwrap();
            let gray = planes.map(|p| enc.encode_gray(p, uid).unwrap());
            for scale_eighths in 1..=16 {
                let opts = DctDecodeOptions {
                    scale_eighths,
                    ..Default::default()
                };
                let decoded = opts.decode_native_planes(&jpeg).unwrap();
                assert_eq!(decoded.len(), 3);
                if scale_eighths == 8 {
                    assert_eq!(
                        decoded,
                        decode_native_planes_with_method(&jpeg, DctMethod::Integer, 64).unwrap()
                    );
                }
                for (i, actual) in decoded.iter().enumerate() {
                    // Both axes must allow doubling the IDCT size. At 4:2:0
                    // this includes 5/8 through 7/8, yielding blocks larger than 8.
                    let block = if i != 0 && sy >= 2 && scale_eighths < 8 {
                        2 * scale_eighths
                    } else {
                        scale_eighths
                    };
                    let (sx, sy) = if i == 0 { (1, 1) } else { (sx, sy) };
                    let w = (35 * u32::from(block)).div_ceil(8 * sx);
                    let h = (19 * u32::from(block)).div_ceil(8 * sy);
                    assert_eq!(
                        (actual.width(), actual.height()),
                        (w, h),
                        "{bits} {color:?} {scale_eighths} {i}"
                    );
                    let expected = DctDecodeOptions {
                        scale_eighths: block,
                        ..opts
                    }
                    .decode_gray(&gray[i], planes[i].width(), planes[i].height())
                    .unwrap();
                    // Rounding the native dimensions before scaling leaves
                    // extra edge samples in the standalone grayscale image.
                    for row in 0..h {
                        assert_eq!(
                            actual.row(row),
                            &expected.row(row)[..w as usize],
                            "{bits} {color:?} {scale_eighths} {i} row {row}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn native_limits_apply_before_reduction() {
    let y = GrayImage::new(35, 19, 120);
    let c = GrayImage::new(18, 10, 128);
    let jpeg = DctOptions::new(8, 90)
        .encode_ycbcr_planes([&y, &c, &c], JPEG_FULL_PROGRESSION, Color::Ycbcr420)
        .unwrap();
    // Six padded MCUs, each with four luma and two chroma blocks.
    let opts = DctDecodeOptions {
        scale_eighths: 1,
        max_pixels: 35 * 19,
        max_blocks: 36,
        ..Default::default()
    };
    assert!(opts.decode_native_planes(&jpeg).is_ok());
    for invalid in [
        DctDecodeOptions {
            max_pixels: 35 * 19 - 1,
            ..opts
        },
        DctDecodeOptions {
            max_blocks: 35,
            ..opts
        },
        DctDecodeOptions {
            max_scans: 1,
            ..opts
        },
        DctDecodeOptions {
            scale_eighths: 0,
            ..opts
        },
        DctDecodeOptions {
            scale_eighths: 17,
            ..opts
        },
    ] {
        assert!(invalid.decode_native_planes(&jpeg).is_err(), "{invalid:?}");
    }
    for data in [
        &jpeg[..0],
        &jpeg[..2],
        &jpeg[..jpeg.len() / 2],
        &jpeg[..jpeg.len() - 2],
    ] {
        assert!(opts.decode_native_planes(data).is_err());
    }
}
