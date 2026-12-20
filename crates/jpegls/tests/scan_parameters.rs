#![cfg(feature = "encode")]
use jpegls::{
    decode, decode_mapped_image, decode_sampled_image, encode_image, EncodeOptions, InterleaveMode,
    MappingTable, PresetParameters, ScanParameters, ScanSpec,
};

fn parameters(max_value: u16, reset: u16, restart_interval_rows: u32) -> ScanParameters {
    ScanParameters {
        presets: PresetParameters {
            max_value,
            reset,
            ..Default::default()
        },
        restart_interval_rows,
    }
}

#[test]
fn explicit_zero_reset_is_the_default() {
    let samples: Vec<u16> = (0..8192).map(|i| (i % 207) as u16).collect();
    let encode = |reset| {
        let mut opts = EncodeOptions::default();
        opts.presets = Some(parameters(0, reset, 0).presets);
        let mut data = Vec::new();
        encode_image(&samples, 128, 64, 1, &opts, &mut data).unwrap();
        data
    };
    let mut explicit = encode(64);
    let last = explicit
        .windows(5)
        .position(|p| p == [0xff, 0xf8, 0, 13, 1])
        .unwrap()
        + 14;
    assert_eq!(explicit[last], 64);
    explicit[last] = 0;
    assert_eq!(encode(0), explicit);
    assert_eq!(decode(&explicit, 128, 64).unwrap().0, samples);
    assert_eq!(
        decode_sampled_image(&explicit).unwrap().scan_parameters[0]
            .presets
            .reset,
        0
    );
}

#[test]
fn changes_apply_in_scan_order_and_can_return_to_defaults() {
    let mut opts = EncodeOptions::default();
    opts.defer_height = true;
    opts.restart_interval_rows = 3;
    opts.presets = Some(parameters(7, 3, 0).presets);
    opts.scans = [2, 0, 1]
        .map(|c| ScanSpec {
            components: vec![c],
            interleave_mode: InterleaveMode::Planar,
            near: 0,
            point_transform: 0,
        })
        .to_vec();
    opts.scan_parameters = vec![
        parameters(255, 31, 2),
        parameters(1023, 0, 1),
        ScanParameters::default(),
    ];
    let samples: Vec<u16> = (0..3 * 77)
        .map(|i| if i < 77 { i * 13 } else { i })
        .collect();
    let mut data = Vec::new();
    encode_image(&samples, 7, 11, 3, &opts, &mut data).unwrap();
    assert!(data.windows(6).any(|w| w == [0xff, 0xdd, 0, 4, 0, 0]));
    let decoded = decode_sampled_image(&data).unwrap();
    assert_eq!(decoded.bits_per_sample, 10);
    assert_eq!(decoded.scans, opts.scans);
    assert_eq!(decoded.scan_parameters, opts.scan_parameters);
    assert_eq!(decoded.samples, samples);
}

#[test]
fn wide_restart_intervals_use_the_shortest_allowed_length() {
    let samples: Vec<u16> = (0..65538).map(|i| (i % 251) as u16).collect();
    for (rows, len) in [
        (65535, 2),
        (65536, 3),
        (0xffffff, 3),
        (0x1000000, 4),
        (u32::MAX, 4),
    ] {
        let mut opts = EncodeOptions::default();
        opts.scan_parameters = vec![parameters(0, 64, rows)];
        let mut data = Vec::new();
        encode_image(&samples, 1, 65538, 1, &opts, &mut data).unwrap();
        let pos = data.windows(2).position(|w| w == [0xff, 0xdd]).unwrap();
        assert_eq!(data[pos + 3] as usize, len + 2);
        assert_eq!(
            &data[pos + 4..pos + 4 + len],
            &rows.to_be_bytes()[4 - len..]
        );
        assert_eq!(data.windows(2).any(|w| w == [0xff, 0xd0]), rows < 65538);
        let decoded = decode_sampled_image(&data).unwrap();
        assert_eq!(decoded.scan_parameters, opts.scan_parameters);
        assert!(decoded.samples == samples);
    }
}

#[test]
fn mapping_and_sample_bounds_follow_each_scans_maxval() {
    let mut opts = EncodeOptions::default();
    opts.scan_parameters = vec![parameters(3, 64, 0), parameters(7, 64, 0)];
    let mut data = Vec::new();
    for second_id in [2, 1] {
        opts.mapping_tables = vec![
            Some(MappingTable::new(1, 1, vec![0; 4]).unwrap()),
            Some(MappingTable::new(second_id, 1, vec![1; 8]).unwrap()),
        ];
        encode_image(&[3, 7], 1, 1, 2, &opts, &mut data).unwrap();
        let decoded = decode_mapped_image(&data).unwrap();
        assert_eq!(decoded.image().samples, [3, 7]);
        assert_eq!(decoded.tables(), opts.mapping_tables);
        data.clear();
    }
    assert!(encode_image(&[3, 8], 1, 1, 2, &opts, &mut data).is_err());
    opts.mapping_tables.swap(0, 1);
    assert!(encode_image(&[3, 7], 1, 1, 2, &opts, &mut data).is_err());
    opts.mapping_tables.clear();
    opts.scan_parameters[1].presets.reset = 1;
    assert!(encode_image(&[3, 7], 1, 1, 2, &opts, &mut data).is_err());
    opts.scan_parameters.pop();
    assert!(encode_image(&[3, 7], 1, 1, 2, &opts, &mut data).is_err());
    assert!(data.is_empty());
}
