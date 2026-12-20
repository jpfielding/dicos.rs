#![cfg(feature = "encode")]
use jpegls::{
    decode, decode_image, decode_lossless, decode_mapped_image, decode_sampled_image, encode_image,
    encode_with_options, ColorTransform, EncodeOptions, InterleaveMode::*, MappingTable,
    PresetParameters, Profile, ScanSpec,
};

fn encode(src: &[u16], opts: &EncodeOptions) -> Vec<u8> {
    let mut stream = Vec::new();
    encode_with_options(src, src.len() as u32, 1, opts, &mut stream).unwrap();
    stream
}

#[test]
fn transformed_scan_matches_independently_shifted_input() {
    for p in [2, 8, 12, 16] {
        let max = u16::MAX >> (16 - p);
        let mut src = vec![0, max, max - 1, 1, 0, 0, max, max];
        src.extend((0..257).map(|i| ((i * 1117) as u16) & max));
        for shift in 0..=15 {
            let mut opts = EncodeOptions::default();
            opts.precision = Some(p);
            let reduced: Vec<_> = src.iter().map(|v| v >> shift).collect();
            let mut expected = encode(&reduced, &opts);
            let sos = expected.windows(2).position(|b| b == [255, 218]).unwrap();
            expected[sos + 9] = shift;
            opts.point_transform = shift;
            let actual = encode(&src, &opts);
            assert_eq!(actual, expected);
            let restored: Vec<_> = reduced.iter().map(|v| v << shift).collect();
            assert_eq!(decode(&actual, src.len() as u32, 1).unwrap().0, restored);
            assert_eq!(decode_image(&actual).unwrap().samples, restored);
            assert_eq!(
                decode_lossless(&actual, src.len() as u32, 1).is_ok(),
                shift == 0
            );
        }
    }
}

#[test]
fn per_scan_shifts_survive_restarts_dnl_and_near_lossless_coding() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(12);
    opts.restart_interval_rows = 2;
    opts.defer_height = true;
    opts.scans = vec![
        ScanSpec {
            components: vec![2],
            interleave_mode: Planar,
            point_transform: 0,
            near: 0,
        },
        ScanSpec {
            components: vec![0, 4],
            interleave_mode: Sample,
            point_transform: 4,
            near: 2,
        },
        ScanSpec {
            components: vec![3, 1],
            interleave_mode: Line,
            point_transform: 2,
            near: 0,
        },
    ];
    assert_eq!(opts.scans[1].max_error(), 47);
    let src: Vec<_> = (0..5 * 17 * 13)
        .map(|i| {
            if i % 4 == 0 {
                4095
            } else {
                ((i * 1117) % 4096) as u16
            }
        })
        .collect();
    let mut bytes = Vec::new();
    encode_image(&src, 17, 13, 5, &opts, &mut bytes).unwrap();
    let img = decode_sampled_image(&bytes).unwrap();
    assert_eq!(img.scans, opts.scans);
    for scan in &img.scans {
        for &c in &scan.components {
            let r = c * 221..(c + 1) * 221;
            for (&input, &output) in src[r.clone()].iter().zip(&img.samples[r]) {
                if output != 4095 {
                    assert_eq!(output & ((1 << scan.point_transform) - 1), 0);
                }
                assert!(input.abs_diff(output) <= scan.max_error());
                assert!(output <= 4095);
            }
        }
    }
}

#[test]
fn preset_maxval_applies_after_shift_and_precision_before() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.point_transform = 2;
    opts.presets = Some(PresetParameters {
        max_value: 31,
        ..Default::default()
    });
    assert_eq!(
        decode_image(&encode(&[0, 127], &opts)).unwrap().samples,
        [0, 124]
    );
    let mut out = vec![];
    assert!(encode_with_options(&[128], 1, 1, &opts, &mut out).is_err());
    opts.presets = None;
    assert!(encode_with_options(&[256], 1, 1, &opts, &mut out).is_err());
    assert!(out.is_empty());
}

#[test]
fn incompatible_transforms_and_invalid_headers_are_rejected() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    let mut bytes = encode(&[255], &opts);
    let sos = bytes.windows(2).position(|b| b == [255, 218]).unwrap();
    bytes[sos + 9] = 1;
    assert!(decode_image(&bytes).is_err());
    bytes[sos + 9] = 16;
    assert!(decode(&bytes, 1, 1).is_err());
    let mut out = vec![];
    opts.point_transform = 16;
    assert!(encode_with_options(&[1], 1, 1, &opts, &mut out).is_err());
    opts.point_transform = 1;
    opts.profile = Profile::LegacyGo;
    assert!(encode_with_options(&[1], 1, 1, &opts, &mut out).is_err());
    opts.profile = Profile::T87;
    opts.color_transform = ColorTransform::Hp1;
    opts.interleave_mode = Sample;
    assert!(encode_image(&[1; 3], 1, 1, 3, &opts, &mut out).is_err());
    opts.color_transform = ColorTransform::None;
    opts.interleave_mode = Planar;
    opts.mapping_tables = vec![Some(MappingTable::new(1, 1, vec![0; 256]).unwrap())];
    assert!(encode_with_options(&[1], 1, 1, &opts, &mut out).is_err());
    assert!(out.is_empty());
    opts.point_transform = 0;
    let mut mapped = encode(&[1], &opts);
    let sos = mapped.windows(2).position(|b| b == [255, 218]).unwrap();
    mapped[sos + 9] = 1;
    assert!(decode_mapped_image(&mapped).is_err());
}

#[test]
fn near_lossless_overshoot_clips_after_inverse_transform() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.point_transform = 2;
    opts.near = 2;
    // Shifted 63 quantizes to 65. Restoring the scale yields 260.
    let bytes = encode(&[255], &opts);
    assert_eq!(decode_image(&bytes).unwrap().samples, [255]);
    assert_eq!(decode(&bytes, 1, 1).unwrap().0, [255]);
}
