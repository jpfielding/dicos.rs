#![cfg(feature = "encode")]
use jpegls::{
    encode_image, encode_sampled_image, ColorTransform, EncodeOptions, InterleaveMode,
    PlanarEncoder, ScanSpec,
};

fn padded<'a>(rows: impl Iterator<Item = &'a [u16]>, stride: usize) -> Vec<u16> {
    let mut data = Vec::new();
    for (i, row) in rows.enumerate() {
        data.resize(i * stride, u16::MAX);
        data.extend_from_slice(row);
    }
    data
}

#[test]
fn reordered_sampled_scans_use_native_widths() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.scans = [
        (vec![1, 0], InterleaveMode::Line),
        (vec![2], InterleaveMode::Planar),
    ]
    .into_iter()
    .map(|(components, interleave_mode)| ScanSpec {
        components,
        interleave_mode,
        near: 0,
        point_transform: 0,
    })
    .collect();
    let factors = [(2, 2), (1, 1), (1, 2)];
    let pixels: Vec<u16> = (0..67).map(|n| n * 73 % 256).collect();
    let mut expected = Vec::new();
    encode_sampled_image(&pixels, 7, 5, &factors, &opts, &mut expected).unwrap();
    for stride in [0, 7, 11] {
        let mut output = Vec::new();
        let mut encoder = PlanarEncoder::new_sampled(7, 5, &factors, &opts, &mut output).unwrap();
        let first = if stride == 0 {
            [&pixels[35..47], &pixels[..35]].concat()
        } else {
            padded(
                pixels[35..47].chunks(4).chain(pixels[..35].chunks(7)),
                stride,
            )
        };
        for invalid in [6, usize::MAX, usize::MAX / 7] {
            assert!(encoder.encode_scan_strided(&first, invalid).is_err());
        }
        assert!(encoder
            .encode_scan_strided(&first[..first.len() - 1], stride)
            .is_err());
        encoder.encode_scan_strided(&first, stride).unwrap();
        let second = padded(pixels[47..].chunks(4), 5);
        encoder.encode_scan_strided(&second, 5).unwrap();
        assert!(encoder.encode_scan_strided(&second, 5).is_err());
        encoder.finish().unwrap();
        assert_eq!(output, expected);
    }
}

#[test]
fn coupled_scan_skips_padding_and_retries_invalid_samples() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.color_transform = ColorTransform::Hp3;
    opts.interleave_mode = InterleaveMode::Sample;
    let pixels: Vec<u16> = (0..45).map(|n| n * 17 % 256).collect();
    let mut expected = Vec::new();
    encode_image(&pixels, 5, 3, 3, &opts, &mut expected).unwrap();
    let mut output = Vec::new();
    let mut encoder = PlanarEncoder::new(5, 3, 3, &opts, &mut output).unwrap();
    let mut data = padded(pixels.chunks(5), 9);
    assert!(encoder.encode_scan_strided(&data, usize::MAX).is_err());
    data[72] = 256;
    assert!(encoder.encode_scan_strided(&data, 9).is_err());
    data[72] = pixels[40];
    encoder.encode_scan_strided(&data, 9).unwrap();
    encoder.finish().unwrap();
    assert_eq!(output, expected);
}

#[test]
fn byte_scans_enforce_precision_and_preserve_retry_state() {
    for bits in [7, 8, 9] {
        let mut opts = EncodeOptions::default();
        opts.precision = Some(bits);
        let pixels = [1, 2, 3, 4, 5, 6];
        let mut expected = Vec::new();
        encode_image(&pixels, 3, 2, 1, &opts, &mut expected).unwrap();
        let mut output = Vec::new();
        let mut encoder = PlanarEncoder::new(3, 2, 1, &opts, &mut output).unwrap();
        let bytes = [1, 2, 3, 255, 4, 5, 6];
        assert!(encoder.encode_scan_strided_u8(&bytes, usize::MAX).is_err());
        assert!(encoder.encode_scan_strided_u8(&bytes[..6], 4).is_err());
        match bits {
            7 => {
                assert!(encoder.encode_scan_strided_u8(&bytes[..6], 0).is_err());
                encoder.encode_scan_strided_u8(&bytes, 4).unwrap();
            }
            8 => encoder
                .encode_scan_strided_u8(&[1, 2, 3, 4, 5, 6], 0)
                .unwrap(),
            _ => {
                assert!(encoder.encode_scan_strided_u8(&bytes, 4).is_err());
                encoder.encode_scan(&pixels).unwrap();
            }
        }
        encoder.finish().unwrap();
        assert_eq!(output, expected);
    }
}
