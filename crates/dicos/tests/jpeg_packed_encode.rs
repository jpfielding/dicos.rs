#![cfg(feature = "jpeg-extended")]

use dicos::{
    jpeg_extended::{Color, DctOptions, PackedRgb, RgbFormat},
    transfer::{JPEG_BASELINE, JPEG_EXTENDED},
    RgbImage,
};

#[test]
fn bottom_up_padded_bytes_match_rgb() {
    let opts = DctOptions::new(8, 91);
    let pixels: Vec<_> = (0..17 * 9u16).map(|i| [i, 253 - i, i * 31 % 256]).collect();
    let rgb = RgbImage::from_data(17, 9, pixels).unwrap();
    let expected = opts
        .encode_rgb(&rgb, JPEG_BASELINE, Color::Ycbcr420)
        .unwrap();
    for format in [RgbFormat::Bgr, RgbFormat::Bgra] {
        let channels = format.channels();
        let stride = 17 * channels + 5;
        let mut bytes = vec![0xeeu8; 8 * stride + 17 * channels];
        for (row, pixels) in bytes.chunks_mut(stride).zip(rgb.data().rchunks(17)) {
            for (pixel, &[r, g, b]) in row.chunks_exact_mut(channels).zip(pixels) {
                pixel[..3].copy_from_slice(&[b as u8, g as u8, r as u8]);
            }
        }
        let layout = PackedRgb {
            format,
            stride,
            bottom_up: true,
        };
        let encode = |input: &[u8]| {
            opts.encode_packed_rgb(input, (17, 9), layout, JPEG_BASELINE, Color::Ycbcr420)
        };
        assert_eq!(encode(&bytes).unwrap(), expected);
        assert!(encode(&bytes[..bytes.len() - 1]).is_err());
    }
}

#[test]
fn twelve_bit_alpha_and_layout_validation() {
    let opts = DctOptions::new(12, 92);
    let layout = PackedRgb {
        format: RgbFormat::Argb,
        stride: 0,
        bottom_up: false,
    };
    let rgb = RgbImage::from_data(1, 2, vec![[4095, 9, 1000], [15, 3000, 4001]]).unwrap();
    let samples = [65535u16, 4095, 9, 1000, 0, 15, 3000, 4001];
    let encode = |input: &[u16], dims, layout| {
        opts.encode_packed_rgb(input, dims, layout, JPEG_EXTENDED, Color::Rgb)
    };
    assert_eq!(
        encode(&samples, (1, 2), layout).unwrap(),
        opts.encode_rgb(&rgb, JPEG_EXTENDED, Color::Rgb).unwrap()
    );
    for stride in [3, usize::MAX] {
        assert!(encode(&samples, (1, 2), PackedRgb { stride, ..layout }).is_err());
    }
    for dims in [(0, 1), (1, 0), (u32::MAX, u32::MAX)] {
        assert!(encode(&samples, dims, layout).is_err());
    }
    let mut invalid = samples;
    invalid[2] = 4096;
    assert!(encode(&invalid, (1, 2), layout).is_err());
}
