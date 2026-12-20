#![cfg(feature = "jpeg-xl")]

use dicos::{img::Image, JpegXlBitDepth, JpegXlDecoder, JpegXlModularOptions};

const DEPTH: JpegXlBitDepth = JpegXlBitDepth::IntegerSample { bits_per_sample: 8 };

fn check(canvas: (u32, u32), factor: u32, colors: u32) {
    let w = canvas.0.div_ceil(factor);
    let h = canvas.1.div_ceil(factor);
    let planes: Vec<_> = (0..colors)
        .map(|c| {
            let values = (0..w * h).map(|i| (i * 17 + c * 53) % 256).collect();
            Image::from_data(w, h, values).unwrap()
        })
        .collect();
    let data = JpegXlModularOptions::default()
        .encode_resampled(canvas, factor, &planes, DEPTH, &[])
        .unwrap();
    if factor == 1 {
        assert_eq!(
            data,
            JpegXlModularOptions::default()
                .encode(&planes, DEPTH, &[])
                .unwrap()
        );
    }
    let decoder = JpegXlDecoder::new_checked(&data).unwrap();
    assert_eq!(decoder.dimensions(), canvas);
    let actual = decoder.rgba_frame(0).unwrap();
    assert_eq!((actual.width(), actual.height()), canvas);
    assert!(actual.data().iter().any(|v| v != &actual.data()[0]));
    #[cfg(feature = "jpeg-xl-reference")]
    {
        let expected = dicos::decode_jpeg_xl_frame(&data, 0).unwrap().rgba;
        assert_eq!((expected.width(), expected.height()), canvas);
        for (i, (a, b)) in actual.data().iter().zip(expected.data()).enumerate() {
            for c in 0..4 {
                assert!(
                    (a[c] - b[c]).abs() < 1e-5,
                    "{canvas:?} {factor}x {colors} channels pixel {i}: {a:?} vs {b:?}"
                );
            }
        }
    }
}

#[test]
fn odd_canvas_gray_and_rgb() {
    for factor in [1, 2, 4, 8] {
        for colors in [1, 3] {
            check((49, 35), factor, colors);
        }
    }
}

#[test]
fn partial_last_group_on_reduced_grid() {
    check((2053, 17), 2, 3);
}

#[test]
fn reject_invalid_factor_canvas_and_plane_geometry() {
    let gray = [Image::new(4, 3, 50)];
    for factor in [0u32, 3, 5, 16, u32::MAX] {
        let scale = factor.clamp(1, 16);
        assert!(JpegXlModularOptions::default()
            .encode_resampled((4 * scale, 3 * scale), factor, &gray, DEPTH, &[])
            .is_err());
    }
    for canvas in [(0, 5), (7, 0), (6, 5), (9, 5), (7, 4), (7, 7)] {
        assert!(JpegXlModularOptions::default()
            .encode_resampled(canvas, 2, &gray, DEPTH, &[])
            .is_err());
    }
}

#[cfg(feature = "jpeg-xl-reference")]
#[test]
fn preview_keeps_its_own_grid() {
    let preview = [Image::new(7, 3, 255)];
    let options = JpegXlModularOptions {
        preview: Some(&preview),
        ..Default::default()
    };
    let data = options
        .encode_resampled((49, 35), 4, &[Image::new(13, 9, 0)], DEPTH, &[])
        .unwrap();
    let small = dicos::decode_jpeg_xl_preview(&data).unwrap().unwrap();
    assert_eq!((small.width(), small.height()), (7, 3));
    assert_eq!(small.data()[0][0], 1.0);
    let main = dicos::decode_jpeg_xl_frame(&data, 0).unwrap().rgba;
    assert_eq!((main.width(), main.height()), (49, 35));
    assert_eq!(main.data()[0][0], 0.0);
}
