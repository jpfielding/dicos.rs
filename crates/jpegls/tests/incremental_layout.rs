#![cfg(feature = "encode")]
use jpegls::{
    encode_image, encode_sampled_image, ColorTransform, EncodeOptions,
    InterleaveMode::{Line, Planar, Sample},
    PlanarEncoder, ScanSpec,
};

#[test]
fn input_layout_can_change_independently_of_scan_order_and_coding() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(7);
    opts.scans = [(vec![2, 0], Line), (vec![3, 1], Sample)]
        .into_iter()
        .map(|(components, interleave_mode)| ScanSpec {
            components,
            interleave_mode,
            near: 0,
            point_transform: 0,
        })
        .collect();
    let mut expected = Vec::new();
    let pixels: Vec<u16> = (1..=24).collect();
    encode_image(&pixels, 3, 2, 4, &opts, &mut expected).unwrap();

    let mut output = Vec::new();
    let mut encoder = PlanarEncoder::new(3, 2, 4, &opts, &mut output).unwrap();
    let first = [13, 1, 14, 2, 15, 3, 255, 16, 4, 17, 5, 18, 6];
    let start = encoder.bytes_written();
    for stride in [5, 8, usize::MAX] {
        assert!(encoder.encode_scan_from_u8(&first, stride, Sample).is_err());
    }
    assert!(encoder.encode_scan_from_u8(&first, 0, Sample).is_err());
    assert_eq!(encoder.bytes_written(), start);
    encoder.encode_scan_from_u8(&first, 7, Sample).unwrap();

    let second = [19, 20, 21, 7, 8, 9, 22, 23, 24, 10, 11, 12];
    let pos = encoder.bytes_written();
    assert!(encoder.encode_scan_from(&second[..11], 0, Line).is_err());
    assert_eq!(encoder.bytes_written(), pos);
    encoder.encode_scan_from(&second, 0, Line).unwrap();
    assert!(encoder.encode_scan_from(&second, 0, Line).is_err());
    encoder.finish().unwrap();
    assert_eq!(output, expected);
}

#[test]
fn unequal_grids_require_planar_input() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.interleave_mode = Line;
    let factors = [(2, 1), (1, 1)];
    let pixels: Vec<u16> = (1..=16).collect();
    let mut expected = Vec::new();
    encode_sampled_image(&pixels, 5, 2, &factors, &opts, &mut expected).unwrap();
    let mut output = Vec::new();
    let mut encoder = PlanarEncoder::new_sampled(5, 2, &factors, &opts, &mut output).unwrap();
    for layout in [Line, Sample] {
        assert!(encoder.encode_scan_from(&[1; 20], 10, layout).is_err());
        assert!(encoder.encode_scan_from_u8(&[1; 20], 0, layout).is_err());
    }
    encoder.encode_scan_from(&pixels, 0, Planar).unwrap();
    encoder.finish().unwrap();
    assert_eq!(output, expected);
}

#[test]
fn high_precision_transform_accepts_padded_sample_rows_after_byte_rejection() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(16);
    opts.color_transform = ColorTransform::Hp1;
    opts.interleave_mode = Line;
    let pixels = [300, 400, 500, 600, 1, 2, 3, 4, 1000, 2000, 3000, 4000];
    let mut expected = Vec::new();
    encode_image(&pixels, 2, 2, 3, &opts, &mut expected).unwrap();
    let mut output = Vec::new();
    let mut encoder = PlanarEncoder::new(2, 2, 3, &opts, &mut output).unwrap();
    assert!(encoder.encode_scan_from_u8(&[1; 12], 0, Sample).is_err());
    let rows = [
        300, 1, 1000, 400, 2, 2000, 65535, 500, 3, 3000, 600, 4, 4000,
    ];
    encoder.encode_scan_from(&rows, 7, Sample).unwrap();
    encoder.finish().unwrap();
    assert_eq!(output, expected);
}
