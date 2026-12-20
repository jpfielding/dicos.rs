#![cfg(feature = "encode")]
use jpegli::{
    encode_planes, Component, DecodeOptions, EncodeOptions, PackedRgb, Region, RgbFormat, ScanSpec,
};

fn frame(predictor: u8) -> Vec<u8> {
    // 5x3 pixels with two 3x2 chroma planes, 27 native samples in all.
    let planes = [(2, 2), (1, 1), (1, 1)]
        .into_iter()
        .enumerate()
        .map(|(i, sampling)| Component {
            id: i as u8 + 1,
            sampling,
            samples: (0..if i == 0 { 15 } else { 6 })
                .map(|n| n + 20 * i as u16)
                .collect(),
        })
        .collect::<Vec<_>>();
    let mut options = EncodeOptions::default();
    options.precision = 8;
    options.defer_height = true;
    options.scans = [(vec![0, 1], 1), (vec![2], predictor)]
        .into_iter()
        .map(|(components, predictor)| ScanSpec {
            components,
            predictor,
            point_transform: 0,
            restart_interval_rows: 0,
        })
        .collect();
    let mut bytes = Vec::new();
    encode_planes(&planes, 5, 3, &options, &mut bytes).unwrap();
    bytes
}

fn check(data: &[u8], opts: DecodeOptions, accept: bool) {
    let crop = Region {
        x: 4,
        y: 1,
        width: 1,
        height: 2,
    };
    let layout = PackedRgb {
        format: RgbFormat::Bgra,
        stride: 5,
        bottom_up: true,
    };
    let mut words = [99u16; 10];
    let mut bytes = [99u8; 10];
    assert_eq!(
        opts.decode_region_into(data, (5, 3), crop, 3, &mut words, 5)
            .is_ok(),
        accept
    );
    assert_eq!(
        opts.decode_region_into_u8(data, (5, 3), crop, 3, &mut bytes, 5)
            .is_ok(),
        accept
    );
    assert_eq!(
        bytes,
        if accept {
            [9, 22, 42, 99, 99, 14, 25, 45, 99, 99]
        } else {
            [99; 10]
        }
    );
    assert_eq!(words, bytes.map(u16::from));

    words.fill(99);
    bytes.fill(99);
    assert_eq!(
        opts.decode_packed_into(layout, data, (5, 3), Some(crop), &mut words)
            .is_ok(),
        accept
    );
    assert_eq!(
        opts.decode_packed_into_u8(layout, data, (5, 3), Some(crop), &mut bytes)
            .is_ok(),
        accept
    );
    assert_eq!(
        bytes,
        if accept {
            [45, 25, 14, 255, 99, 42, 22, 9, 255, 99]
        } else {
            [99; 10]
        }
    );
    assert_eq!(words, bytes.map(u16::from));
}

#[test]
fn crop_limits_apply_to_whole_native_frame() {
    let data = frame(1);
    let mut opts = DecodeOptions::default();
    opts.require_sv1 = true;
    opts.max_pixels = 15;
    opts.max_samples = 27;
    check(&data, opts, true);
    opts.max_pixels = 14;
    check(&data, opts, false);
    opts.max_pixels = 15;
    opts.max_samples = 26;
    check(&data, opts, false);
}

#[test]
fn strict_crop_rejects_later_scan_without_writing() {
    let data = frame(4);
    let mut opts = DecodeOptions::default();
    check(&data, opts, true);
    opts.require_sv1 = true;
    check(&data, opts, false);
}
