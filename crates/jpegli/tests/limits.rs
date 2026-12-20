#![cfg(feature = "encode")]
use jpegli::{encode_planes, Component, DecodeOptions, EncodeOptions, ScanSpec};

// 7x5 pixels, 35 + 2 * (4x3) native samples, without interleaved MCU padding.
fn fixture(defer_height: bool, last_predictor: u8) -> (Vec<Component>, Vec<u8>) {
    let planes = [(2, 2), (1, 1), (1, 1)]
        .into_iter()
        .enumerate()
        .map(|(i, sampling)| Component {
            id: i as u8 + 1,
            sampling,
            samples: (0..if i == 0 { 35 } else { 12 })
                .map(|n| n * 17 + i as u16)
                .collect(),
        })
        .collect::<Vec<_>>();
    let mut encoder = EncodeOptions::default();
    encoder.defer_height = defer_height;
    encoder.scans = [(vec![0, 1], 1), (vec![2], last_predictor)]
        .into_iter()
        .map(|(components, predictor)| ScanSpec {
            components,
            predictor,
            point_transform: 0,
            restart_interval_rows: 0,
        })
        .collect();
    let mut data = Vec::new();
    encode_planes(&planes, 7, 5, &encoder, &mut data).unwrap();
    (planes, data)
}

fn limits(pixels: u64, samples: u64) -> DecodeOptions {
    let mut opts = DecodeOptions::default();
    opts.max_pixels = pixels;
    opts.max_samples = samples;
    opts
}

#[test]
fn native_limits_use_resolved_height_and_all_planes() {
    for height in [None, Some(0), Some(1), Some(8)] {
        let (planes, mut data) = fixture(height.is_some(), 1);
        if let Some(h) = height {
            // The DNL after the first scan overrides the SOF3 height.
            let sof = data.windows(2).position(|m| m == [255, 195]).unwrap();
            data[sof + 6] = h;
        }
        for options in [limits(0, 0), limits(35, 59)] {
            assert_eq!(options.decode_image(&data, 7, 5).unwrap().planes, planes);
            assert_eq!(
                options.decode_image_sv1(&data, 7, 5).unwrap().planes,
                planes
            );
            for preview in [
                options.decode_preview(&data, 7, 5).unwrap(),
                options.decode_preview_sv1(&data, 7, 5).unwrap(),
            ] {
                assert!(!preview.incomplete);
                assert_eq!(preview.image.planes, planes);
            }
        }
        for options in [limits(34, 0), limits(0, 58)] {
            assert!(options.decode_image(&data, 7, 5).is_err());
            assert!(options.decode_image_sv1(&data, 7, 5).is_err());
            assert!(options.decode_preview(&data, 7, 5).is_err());
            assert!(options.decode_preview_sv1(&data, 7, 5).is_err());
        }
    }
}

#[test]
fn strict_preview_checks_later_scan_predictors() {
    let (planes, data) = fixture(true, 7);
    let opts = limits(35, 59);
    assert_eq!(opts.decode_image(&data, 7, 5).unwrap().planes, planes);
    assert_eq!(
        opts.decode_preview(&data, 7, 5).unwrap().image.planes,
        planes
    );
    assert!(opts.decode_image_sv1(&data, 7, 5).is_err());
    assert!(opts.decode_preview_sv1(&data, 7, 5).is_err());
}

#[test]
fn preview_budget_includes_unreached_scan() {
    let (_, data) = fixture(false, 1);
    let second = data
        .windows(2)
        .enumerate()
        .filter(|(_, m)| *m == [255, 218])
        .nth(1)
        .unwrap()
        .0;
    let truncated = &data[..second];
    let preview = limits(35, 59).decode_preview_sv1(truncated, 7, 5).unwrap();
    assert!(preview.incomplete);
    assert!(preview.valid[2].iter().all(|&ok| !ok));
    assert!(limits(35, 58).decode_preview_sv1(truncated, 7, 5).is_err());
}

#[test]
fn history_and_join_apply_the_same_source_policy() {
    let (planes, data) = fixture(true, 4);
    let (tables, image) = jpegli::split_jpeg_tables(&data).unwrap();
    let mut installed = jpegli::HuffmanTables::default();
    installed.install(&tables).unwrap();
    let previous = installed.clone();
    let mut strict = limits(35, 59);
    strict.require_sv1 = true;
    for opts in [limits(34, 59), limits(35, 58), strict] {
        assert!(installed
            .join_image_with_options(&image, 7, 5, opts)
            .is_err());
        assert!(installed
            .decode_image_with_history_and_options(&image, 7, 5, opts)
            .is_err());
        assert_eq!(installed, previous);
        assert!(opts.decode_image(&data, 7, 5).is_err());
        assert!(opts.decode_preview(&data, 7, 5).is_err());
    }
    let opts = limits(35, 59);
    let joined = installed
        .join_image_with_options(&image, 7, 5, opts)
        .unwrap();
    assert_eq!(opts.decode_image(&joined, 7, 5).unwrap().planes, planes);
    let (decoded, history) = installed
        .decode_image_with_history_and_options(&image, 7, 5, opts)
        .unwrap();
    assert_eq!(decoded.planes, planes);
    assert_eq!(history.len(), 2);
}
