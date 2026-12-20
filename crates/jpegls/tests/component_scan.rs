#![cfg(feature = "encode")]
use jpegls::{encode_image, read_stream_info, EncodeOptions, InterleaveMode, ScanSpec};

#[test]
fn frame_indices_resolve_mixed_scan_settings_and_mapping_ids() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.component_ids = vec![8, 3, 21];
    opts.external_mapping_selectors = vec![5, 0, 7];
    opts.scans = vec![
        ScanSpec {
            components: vec![2, 0],
            interleave_mode: InterleaveMode::Line,
            point_transform: 0,
            near: 0,
        },
        ScanSpec {
            components: vec![1],
            interleave_mode: InterleaveMode::Planar,
            point_transform: 0,
            near: 2,
        },
    ];
    let mut data = Vec::new();
    encode_image(&[1; 12], 2, 2, 3, &opts, &mut data).unwrap();
    let info = read_stream_info(&data).unwrap();
    for (index, expected) in [
        (0, (InterleaveMode::Line, 0, 5)),
        (1, (InterleaveMode::Planar, 2, 0)),
        (2, (InterleaveMode::Line, 0, 7)),
    ] {
        let (scan, id) = info.component_scan(index).unwrap();
        assert_eq!((scan.spec.interleave_mode, scan.spec.near, id), expected);
    }
    assert_eq!(info.component_scan(3), None);
    assert_eq!(info.component_scan(21), None);
}
