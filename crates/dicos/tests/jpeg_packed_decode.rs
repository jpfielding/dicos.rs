#![cfg(feature = "jpeg-extended")]
use dicos::{
    img::Image,
    jpeg_extended::{Color, DctDecodeOptions, DctOptions, DctRegion, PackedRgb, RgbFormat},
    transfer::{JPEG_BASELINE, JPEG_EXTENDED},
};

#[test]
fn scaled_crop_bottom_up_with_padding() {
    let pixels = (0..19 * 13u16).map(|i| [i, 255 - i, i / 3]).collect();
    let data = DctOptions::new(8, 92)
        .encode_rgb(
            &Image::from_data(19, 13, pixels).unwrap(),
            JPEG_BASELINE,
            Color::Ycbcr420,
        )
        .unwrap();
    let opts = DctDecodeOptions {
        scale_eighths: 4,
        ..Default::default()
    };
    let crop = DctRegion {
        x: 2,
        y: 1,
        width: 5,
        height: 3,
    };
    let layout = PackedRgb {
        format: RgbFormat::Bgra,
        stride: 23,
        bottom_up: true,
    };
    let mut out = [17u8; 66];
    assert!(opts
        .decode_packed_rgb_into(&data, (19, 13), Some(crop), layout, &mut out[..65])
        .is_err());
    assert_eq!(out, [17; 66]);
    opts.decode_packed_rgb_into(&data, (19, 13), Some(crop), layout, &mut out)
        .unwrap();
    let full = opts.decode_rgb(&data, 19, 13).unwrap();
    let mut expected = [17; 66];
    for y in 0..3 {
        for x in 0..5 {
            let [r, g, b] = full.data()[(1 + y) * 10 + 2 + x];
            let i = (2 - y) * 23 + 4 * x;
            expected[i..i + 4].copy_from_slice(&[b as u8, g as u8, r as u8, 255]);
        }
    }
    assert_eq!(out, expected);
}

#[test]
fn gray12_requires_wide_output_and_replicates_luma() {
    let data = DctOptions::new(12, 90)
        .encode_gray(&Image::new(3, 2, 127), JPEG_EXTENDED)
        .unwrap();
    let opts = DctDecodeOptions::default();
    let layout = PackedRgb {
        format: RgbFormat::Argb,
        stride: 0,
        bottom_up: false,
    };
    let mut narrow = [33u8; 24];
    assert!(opts
        .decode_packed_rgb_into(&data, (3, 2), None, layout, &mut narrow)
        .is_err());
    assert_eq!(narrow, [33; 24]);
    let mut wide = [0u16; 24];
    opts.decode_packed_rgb_into(&data, (3, 2), None, layout, &mut wide)
        .unwrap();
    let gray = opts.decode_gray(&data, 3, 2).unwrap();
    for (pixel, &g) in wide.chunks_exact(4).zip(gray.data()) {
        assert_eq!(pixel, [4095, g, g, g]);
    }
}

#[test]
fn all_orders_preserve_twelve_bit_color() {
    let data = DctOptions::new(12, 92)
        .encode_rgb(
            &Image::new(3, 2, [300, 1700, 3900]),
            JPEG_EXTENDED,
            Color::Ycbcr420,
        )
        .unwrap();
    let opts = DctDecodeOptions::default();
    let [r, g, b] = opts.decode_rgb(&data, 3, 2).unwrap().data()[0];
    for (format, expected) in [
        (RgbFormat::Rgb, &[r, g, b][..]),
        (RgbFormat::Bgr, &[b, g, r]),
        (RgbFormat::Rgba, &[r, g, b, 4095]),
        (RgbFormat::Bgra, &[b, g, r, 4095]),
        (RgbFormat::Argb, &[4095, r, g, b]),
        (RgbFormat::Abgr, &[4095, b, g, r]),
    ] {
        let layout = PackedRgb {
            format,
            ..Default::default()
        };
        let mut output = vec![0u16; expected.len() * 6];
        opts.decode_packed_rgb_into(&data, (3, 2), None, layout, &mut output)
            .unwrap();
        assert_eq!(output, expected.repeat(6));
    }
}
