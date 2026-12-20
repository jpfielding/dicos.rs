#![cfg(feature = "jpeg-extended")]
use dicos::{
    img::Image,
    jpeg_extended::{Color, DctDecodeOptions, DctOptions, DctRegion, PackedRgb, RgbFormat::*},
    transfer::{JPEG_BASELINE, JPEG_EXTENDED},
};

#[test]
fn promoted_rgb_crops_keep_fractional_detail_and_padding() {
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
    let full = opts.decode_rgb12(&data, 19, 13).unwrap();
    assert!(full.data().as_flattened().iter().any(|v| v % 16 != 0));
    let region = DctRegion {
        x: 2,
        y: 1,
        width: 5,
        height: 3,
    };
    for format in [Rgb, Bgr, Rgba, Bgra, Argb, Abgr] {
        let layout = PackedRgb {
            format,
            stride: 23,
            bottom_up: true,
        };
        let mut out = [u16::MAX; 66];
        opts.decode_packed_rgb12_into(&data, (19, 13), Some(region), layout, &mut out)
            .unwrap();
        let mut expected = [u16::MAX; 66];
        for y in 0..3 {
            for x in 0..5 {
                let [r, g, b] = full.row(1 + y)[2 + x];
                let ordered = match format {
                    Rgb | Rgba => [r, g, b, 4095],
                    Bgr | Bgra => [b, g, r, 4095],
                    Argb => [4095, r, g, b],
                    Abgr => [4095, b, g, r],
                };
                let n = format.channels();
                let i = (2 - y as usize) * 23 + x * n;
                expected[i..i + n].copy_from_slice(&ordered[..n]);
            }
        }
        assert_eq!(out, expected);
    }
}

#[test]
fn packed_gray_promotes_only_eight_bit_input() {
    for (bits, uid) in [(8, JPEG_BASELINE), (12, JPEG_EXTENDED)] {
        let data = DctOptions::new(bits, 95)
            .encode_gray(&Image::new(4, 3, 121), uid)
            .unwrap();
        let opts = DctDecodeOptions::default();
        let layout = PackedRgb::default();
        let mut out = [0; 36];
        assert!(opts
            .decode_packed_rgb12_into(&data, (4, 3), None, layout, &mut out[..35])
            .is_err());
        assert_eq!(out, [0; 36]);
        opts.decode_packed_rgb12_into(&data, (4, 3), None, layout, &mut out)
            .unwrap();
        let full = opts.decode_gray12(&data, 4, 3).unwrap();
        for (pixel, &v) in out.chunks_exact(3).zip(full.data()) {
            assert_eq!(pixel, [v; 3]);
        }
    }
}
