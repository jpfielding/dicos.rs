#![cfg(feature = "encode")]
use jpegls::{decode_image, encode_image, EncodeOptions, PlanarEncoder};

#[test]
fn matches_one_shot() {
    for bits in [8, 16] {
        for near in [0, 2] {
            let mut opts = EncodeOptions::default();
            opts.precision = Some(bits);
            opts.near = near;
            opts.include_version = true;
            opts.even_destination_size = true;
            opts.jai_presets = true;
            opts.component_ids = vec![4, 0, 7];
            opts.restart_interval_rows = 2;
            opts.defer_height = bits == 8;
            opts.defer_height_lse = bits == 16;
            let pixels: Vec<u16> = (0..105).map(|i| (i * 73 % 256) << (bits - 8)).collect();
            let mut expected = vec![];
            encode_image(&pixels, 7, 5, 3, &opts, &mut expected).unwrap();
            let mut actual = vec![];
            let mut enc = PlanarEncoder::new(7, 5, 3, &opts, &mut actual).unwrap();
            for plane in pixels.chunks_exact(35) {
                enc.encode_plane(plane).unwrap();
            }
            enc.finish().unwrap();
            assert_eq!(actual, expected);
            let decoded = decode_image(&actual).unwrap();
            assert!(decoded
                .samples
                .iter()
                .zip(pixels)
                .all(|(a, b)| a.abs_diff(b) <= near.into()));
        }
    }
}

#[test]
fn validation_and_completion() {
    let mut opts = EncodeOptions::default();
    let mut out = vec![];
    assert!(PlanarEncoder::new(1, 1, 1, &opts, &mut out).is_err());
    opts.precision = Some(8);
    opts.arithmetic = true;
    opts.extended_golomb = true;
    assert!(PlanarEncoder::new(1, 1, 1, &opts, &mut out).is_err());
    assert!(out.is_empty());
    opts.arithmetic = false;
    opts.extended_golomb = false;
    let mut enc = PlanarEncoder::new(1, 1, 1, &opts, &mut out).unwrap();
    assert!(enc.encode_plane(&[]).is_err());
    assert!(enc.encode_plane(&[256]).is_err());
    enc.encode_plane(&[42]).unwrap();
    assert!(enc.encode_plane(&[1]).is_err());
    enc.finish().unwrap();
    assert_eq!(decode_image(&out).unwrap().samples, [42]);
    out.clear();
    let mut enc = PlanarEncoder::new(1, 1, 2, &opts, &mut out).unwrap();
    enc.encode_plane(&[1]).unwrap();
    assert!(enc.finish().is_err());
    assert!(!out.ends_with(&[255, 217]));
}

#[test]
fn partial_write_invalidates_encoder() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    let mut buf = [0; 20];
    let mut dest = &mut buf[..];
    let mut enc = PlanarEncoder::new(1, 1, 1, &opts, &mut dest).unwrap();
    assert!(enc.encode_plane(&[1]).is_err());
    assert!(enc.encode_plane(&[1]).is_err());
    assert!(enc.finish().is_err());
}

#[test]
fn plane_parameters_replace_and_reset() {
    use jpegls::{PresetParameters, ScanParameters};
    let custom = ScanParameters {
        presets: PresetParameters {
            max_value: 200,
            reset: 31,
            thresholds: [0; 3],
        },
        restart_interval_rows: 1,
    };
    for bits in [8, 16] {
        let mut opts = EncodeOptions::default();
        opts.precision = Some(bits);
        opts.jai_presets = true;
        opts.restart_interval_rows = 4;
        opts.scan_parameters = vec![custom, custom, ScanParameters::default()];
        let pixels = [0, 200, 199, 18, 100, 90, 1, 2, 245, 250, 255, 125];
        let mut expected = vec![];
        encode_image(&pixels, 2, 2, 3, &opts, &mut expected).unwrap();
        let mut actual = vec![];
        let mut encoder = PlanarEncoder::new(2, 2, 3, &opts, &mut actual).unwrap();
        assert!(encoder.encode_plane(&[201; 4]).is_err());
        for plane in pixels.chunks_exact(4) {
            encoder.encode_plane(plane).unwrap();
        }
        encoder.finish().unwrap();
        assert_eq!(actual, expected);
        assert_eq!(decode_image(&actual).unwrap().samples, pixels);
        actual.clear();
        assert!(PlanarEncoder::new(2, 2, 2, &opts, &mut actual).is_err());
        opts.scan_parameters[2].presets.reset = 1;
        assert!(PlanarEncoder::new(2, 2, 3, &opts, &mut actual).is_err());
        assert!(actual.is_empty());
    }
}

#[test]
fn mapping_selectors_and_redefinitions() {
    use jpegls::{decode_mapped_image_with_options, MappingTable};
    let table = |id, byte| MappingTable::new(id, 1, vec![byte; 256]).unwrap();
    let a = table(9, 1);
    let b = table(2, 2);
    let c = table(9, 3);
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.even_destination_size = true;
    let samples = [0, 255, 17, 49, 33, 3, 101, 54];
    for mode in 0..3 {
        opts.external_mapping_tables = mode == 2;
        opts.external_mapping_table_ids = if mode == 1 { vec![2] } else { vec![] };
        opts.mapping_tables = vec![
            Some(a.clone()),
            None,
            Some(b.clone()),
            Some(if mode == 2 { a.clone() } else { c.clone() }),
        ];
        let mut expected = vec![];
        encode_image(&samples, 2, 1, 4, &opts, &mut expected).unwrap();
        let mut actual = vec![];
        let mut enc = PlanarEncoder::new(2, 1, 4, &opts, &mut actual).unwrap();
        for plane in samples.chunks_exact(2) {
            enc.encode_plane(plane).unwrap();
        }
        enc.finish().unwrap();
        assert_eq!(actual, expected);
        let external = [b.clone(), a.clone()];
        let decoded =
            decode_mapped_image_with_options(&actual, &Default::default(), &external[..mode])
                .unwrap();
        assert_eq!(decoded.tables(), opts.mapping_tables);
        assert_eq!(decoded.image().samples, samples);
    }
}

#[test]
fn invalid_mappings_fail_before_output() {
    use jpegls::MappingTable;
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    let reject = |opts: &EncodeOptions| {
        let mut out = vec![];
        assert!(PlanarEncoder::new(1, 1, 2, opts, &mut out).is_err());
        assert!(out.is_empty());
        assert!(encode_image(&[1, 2], 1, 1, 2, opts, &mut out).is_err());
    };
    opts.mapping_tables = vec![Some(MappingTable::new(1, 1, vec![1; 256]).unwrap())];
    reject(&opts);
    opts.mapping_tables
        .push(Some(MappingTable::new(1, 1, vec![2; 255]).unwrap()));
    reject(&opts);
    opts.mapping_tables[1] = Some(MappingTable::new(1, 1, vec![2; 256]).unwrap());
    opts.external_mapping_tables = true;
    reject(&opts);
    opts.external_mapping_table_ids = vec![1];
    reject(&opts);
    opts.external_mapping_tables = false;
    opts.external_mapping_table_ids = vec![2];
    reject(&opts);
    opts.external_mapping_table_ids.clear();
    opts.point_transform = 1;
    reject(&opts);
}

#[test]
fn custom_scan_order_and_settings() {
    use jpegls::{InterleaveMode, MappingTable, ScanSpec};
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.component_ids = vec![0, 77, 4];
    opts.scans = [(2, 1, 0), (0, 0, 2), (1, 0, 0)]
        .into_iter()
        .map(|(c, near, point_transform)| ScanSpec {
            components: vec![c],
            near,
            point_transform,
            interleave_mode: InterleaveMode::Planar,
        })
        .collect();
    let table = |v| Some(MappingTable::new(5, 1, vec![v; 256]).unwrap());
    opts.mapping_tables = vec![None, table(33), table(77)];
    let pixels: Vec<u16> = (0..105).map(|i| i * 17 % 256).collect();
    let mut expected = vec![];
    encode_image(&pixels, 7, 5, 3, &opts, &mut expected).unwrap();
    let mut actual = vec![];
    let mut enc = PlanarEncoder::new(7, 5, 3, &opts, &mut actual).unwrap();
    for c in [2, 0, 1] {
        assert!(enc.encode_plane(&[256; 35]).is_err());
        enc.encode_plane(&pixels[35 * c..35 * c + 35]).unwrap();
    }
    enc.finish().unwrap();
    assert_eq!(actual, expected);
    for invalid in [vec![], vec![0], vec![3], vec![0, 1]] {
        opts.scans[2].components = invalid;
        let mut out = vec![];
        assert!(PlanarEncoder::new(7, 5, 3, &opts, &mut out).is_err());
        assert!(out.is_empty());
    }
}

#[test]
fn mixed_scan_groups() {
    use jpegls::{InterleaveMode::*, ScanSpec};
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.restart_interval_rows = 2;
    opts.scans = [
        (vec![5, 2], Line, 2),
        (vec![4], Planar, 0),
        (vec![1, 3, 0], Sample, 1),
    ]
    .into_iter()
    .map(|(components, interleave_mode, near)| ScanSpec {
        components,
        interleave_mode,
        near,
        point_transform: 0,
    })
    .collect();
    let pixels: Vec<u16> = (0..210).map(|i| i * 73 % 256).collect();
    let mut expected = vec![];
    encode_image(&pixels, 7, 5, 6, &opts, &mut expected).unwrap();
    let mut actual = vec![];
    let mut encoder = PlanarEncoder::new(7, 5, 6, &opts, &mut actual).unwrap();
    for scan in &opts.scans {
        let input: Vec<_> = scan
            .components
            .iter()
            .flat_map(|&c| pixels[35 * c..35 * c + 35].iter().copied())
            .collect();
        if scan.components.len() == 1 {
            encoder.encode_plane(&input).unwrap();
        } else {
            assert!(encoder.encode_plane(&input).is_err());
            assert!(encoder.encode_scan(&input[..35]).is_err());
            encoder.encode_scan(&input).unwrap();
        }
    }
    encoder.finish().unwrap();
    assert_eq!(actual, expected);
    let decoded = decode_image(&actual).unwrap();
    for scan in &opts.scans {
        for &c in &scan.components {
            assert!((35 * c..35 * c + 35)
                .all(|i| decoded.samples[i].abs_diff(pixels[i]) <= scan.near.into()));
        }
    }
}

#[test]
fn default_interleaved_groups() {
    for mode in [jpegls::InterleaveMode::Line, jpegls::InterleaveMode::Sample] {
        let mut opts = EncodeOptions::default();
        opts.precision = Some(16);
        opts.interleave_mode = mode;
        let pixels: Vec<u16> = (0..175).map(|i| i * 239).collect();
        let mut expected = vec![];
        encode_image(&pixels, 7, 5, 5, &opts, &mut expected).unwrap();
        let mut actual = vec![];
        let mut encoder = PlanarEncoder::new(7, 5, 5, &opts, &mut actual).unwrap();
        encoder.encode_scan(&pixels[..105]).unwrap();
        encoder.encode_scan(&pixels[105..]).unwrap();
        encoder.finish().unwrap();
        assert_eq!(actual, expected);
    }
}

#[test]
fn odd_native_planes_in_scan_order() {
    use jpegls::{decode_sampled_image, encode_sampled_image, InterleaveMode::*, ScanSpec};
    let factors = [(2, 2), (1, 1), (1, 2)];
    let pixels: Vec<u16> = (0..67).map(|i| i * 73 % 256).collect();
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.restart_interval_rows = 1;
    opts.defer_height = true;
    opts.scans = [(vec![1, 0], Line), (vec![2], Planar)]
        .into_iter()
        .map(|(components, interleave_mode)| ScanSpec {
            components,
            interleave_mode,
            near: 0,
            point_transform: 0,
        })
        .collect();
    let mut expected = vec![];
    encode_sampled_image(&pixels, 7, 5, &factors, &opts, &mut expected).unwrap();
    let mut actual = vec![];
    let mut encoder = PlanarEncoder::new_sampled(7, 5, &factors, &opts, &mut actual).unwrap();
    assert!(encoder.encode_scan(&pixels[..48]).is_err());
    encoder
        .encode_scan(&[&pixels[35..47], &pixels[..35]].concat())
        .unwrap();
    encoder.encode_plane(&pixels[47..]).unwrap();
    encoder.finish().unwrap();
    assert_eq!(actual, expected);
    assert_eq!(decode_sampled_image(&actual).unwrap().samples, pixels);
    opts.scans[0].interleave_mode = Sample;
    let mut out = vec![];
    assert!(PlanarEncoder::new_sampled(7, 5, &factors, &opts, &mut out).is_err());
    opts.scans.clear();
    for invalid in [&[][..], &[(0, 2)], &[(1, 1); 256]] {
        assert!(PlanarEncoder::new_sampled(7, 5, invalid, &opts, &mut out).is_err());
    }
    assert!(out.is_empty());
}
