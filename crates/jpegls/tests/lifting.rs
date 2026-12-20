#![cfg(feature = "encode")]
#![cfg(feature = "part2")]
mod annex_i;
use jpegls::{decode_image, encode_image, EncodeOptions, LiftingStep, LiftingTransform};

fn options() -> EncodeOptions {
    let mut opts = EncodeOptions::default();
    opts.lifting_transform = Some(LiftingTransform {
        maximum: 255,
        steps: [
            (2, true, 2, vec![1, 1]),
            (1, false, 0, vec![1, 0]),
            (3, false, 0, vec![1, 0]),
        ]
        .map(|(component, centered, shift, weights)| LiftingStep {
            component,
            centered,
            shift,
            weights,
        })
        .into(),
    });
    opts
}

#[test]
fn point_transform_is_local_to_unlifted_components() {
    use jpegls::{InterleaveMode, ScanSpec};
    let mut opts = options();
    opts.scans = (0..4)
        .map(|component| ScanSpec {
            components: vec![component],
            interleave_mode: InterleaveMode::Planar,
            point_transform: u8::from(component == 3),
            near: 0,
        })
        .collect();
    let mut bytes = vec![];
    encode_image(&[9; 4], 1, 1, 4, &opts, &mut bytes).unwrap();
    assert_eq!(decode_image(&bytes).unwrap().samples, [9, 9, 9, 8]);
    let sos = bytes.windows(2).position(|w| w == [255, 218]).unwrap();
    bytes[sos + 9] = 1;
    assert!(decode_image(&bytes).is_err());
    opts.scans[0].point_transform = 1;
    bytes.clear();
    assert!(encode_image(&[9; 4], 1, 1, 4, &opts, &mut bytes).is_err());
    assert!(bytes.is_empty());
}

#[test]
fn mapping_uses_restored_component_order() {
    use jpegls::{decode_mapped_image, decode_mapped_image_with_options, MappingTable};
    let mut opts = options();
    let table = MappingTable::new(7, 2, (0..=255u8).flat_map(|i| [i, !i]).collect()).unwrap();
    opts.mapping_tables = vec![Some(table.clone()), None, None, Some(table.clone())];
    let input: Vec<_> = (0..64).map(|i| (i * 37) % 256).collect();
    for external in [false, true] {
        opts.external_mapping_tables = external;
        let mut out = vec![];
        encode_image(&input, 4, 4, 4, &opts, &mut out).unwrap();
        let mapped = if external {
            assert!(decode_mapped_image(&out).is_err());
            decode_mapped_image_with_options(
                &out,
                &Default::default(),
                std::slice::from_ref(&table),
            )
            .unwrap()
        } else {
            decode_mapped_image(&out).unwrap()
        };
        assert_eq!(mapped.image().samples, input);
        assert_eq!(mapped.tables(), opts.mapping_tables);
        for component in [0, 3] {
            assert!(mapped.entries(component).unwrap().eq(input
                .chunks_exact(16)
                .nth(component)
                .unwrap()
                .iter()
                .map(|&i| table.entry(i).unwrap())));
        }
    }
}

#[test]
fn mapped_lifting_rejects_invalid_restored_indices_before_output() {
    use jpegls::{MappingTable, PresetParameters};
    let mut opts = options();
    opts.presets = Some(PresetParameters {
        max_value: 178,
        ..Default::default()
    });
    opts.mapping_tables = vec![
        Some(MappingTable::new(1, 1, vec![0; 179]).unwrap()),
        None,
        None,
    ];
    let mut bytes = vec![];
    // Residuals fit 178, but the original red index exceeds the table.
    assert!(encode_image(&[200, 150, 150], 1, 1, 3, &opts, &mut bytes).is_err());
    assert!(bytes.is_empty());
    encode_image(&[150; 3], 1, 1, 3, &opts, &mut bytes).unwrap();
    assert_eq!(
        jpegls::decode_mapped_image(&bytes).unwrap().image().samples,
        [150; 3]
    );
}

#[test]
fn near_lossless_lifting_checks_indices_after_modular_wrap() {
    use jpegls::{MappingTable, PresetParameters};
    let mut opts = options();
    opts.near = 2;
    opts.presets = Some(PresetParameters {
        max_value: 178,
        ..Default::default()
    });
    let mut bytes = vec![];
    // The biased residuals round from 128 to 130. Inverse lifting wraps
    // green from zero to 255, beyond the 179-entry table.
    encode_image(&[0; 3], 1, 1, 3, &opts, &mut bytes).unwrap();
    assert_eq!(decode_image(&bytes).unwrap().samples[1], 255);
    opts.mapping_tables = vec![
        None,
        Some(MappingTable::new(2, 1, vec![0; 179]).unwrap()),
        None,
    ];
    for external in [false, true] {
        opts.external_mapping_tables = external;
        bytes.clear();
        assert!(encode_image(&[0; 3], 1, 1, 3, &opts, &mut bytes).is_err());
        assert!(bytes.is_empty());
        encode_image(&[150; 3], 1, 1, 3, &opts, &mut bytes).unwrap();
        assert!(!bytes.is_empty());
    }
}

#[test]
fn late_lifting_marker_checks_previous_scans() {
    use jpegls::{NearChange, PresetParameters};
    for arithmetic in [false, true] {
        let mut opts = options();
        opts.arithmetic = arithmetic;
        opts.presets = Some(PresetParameters {
            max_value: 178,
            ..Default::default()
        });
        opts.near_changes.push(NearChange {
            row: 1,
            near: 0,
            near_run: 0,
            presets: Some((
                PresetParameters {
                    max_value: 255,
                    ..Default::default()
                },
                0,
            )),
        });
        let mut bytes = vec![];
        encode_image(&[150; 16], 2, 2, 4, &opts, &mut bytes).unwrap();
        let marker = bytes
            .windows(5)
            .position(|w| w == [255, 248, 0, 24, 13])
            .unwrap();
        let transform: Vec<_> = bytes.drain(marker..marker + 26).collect();
        let last = bytes.windows(2).rposition(|w| w == [255, 218]).unwrap();
        bytes.splice(last..last, transform);
        assert_eq!(decode_image(&bytes).unwrap().samples, [150; 16]);
        let region = jpegls::Region {
            x: 1,
            y: 1,
            width: 1,
            height: 1,
        };
        let mut pixel = [0; 4];
        jpegls::decode_region_into(
            &bytes,
            region,
            &mut pixel,
            4,
            jpegls::InterleaveMode::Sample,
        )
        .unwrap();
        assert_eq!(pixel, [150; 4]);
        bytes[last + 6] = 240;
        assert!(decode_image(&bytes).is_err());
        assert!(jpegls::decode_region_into(
            &bytes,
            region,
            &mut pixel,
            4,
            jpegls::InterleaveMode::Sample
        )
        .is_err());
        assert_eq!(pixel, [150; 4]);
    }
}

#[test]
fn lifting_checks_residual_ranges_per_strip() {
    use jpegls::{NearChange, PresetParameters};
    let mut opts = options();
    opts.near_changes.push(NearChange {
        row: 2,
        near: 0,
        near_run: 0,
        presets: Some((
            PresetParameters {
                max_value: 128,
                ..Default::default()
            },
            0,
        )),
    });
    // Zero RGB produces biased residuals of 128 in the last two planes.
    let input = [0; 3 * 4 * 4];
    let mut bytes = vec![];
    encode_image(&input, 4, 4, 3, &opts, &mut bytes).unwrap();
    assert_eq!(decode_image(&bytes).unwrap().samples, input);
    opts.near_changes[0].presets.as_mut().unwrap().0.max_value = 127;
    bytes.clear();
    assert!(encode_image(&input, 4, 4, 3, &opts, &mut bytes).is_err());
    assert!(bytes.is_empty());

    // The first strip fits 178 after lifting even though red is 200.
    opts.presets = Some(PresetParameters {
        max_value: 178,
        ..Default::default()
    });
    opts.near_changes[0].presets.as_mut().unwrap().0.max_value = 255;
    let mut input = [150; 3 * 4 * 4];
    input[..8].fill(200);
    input[8..16].fill(250);
    opts.near_changes.insert(
        0,
        NearChange {
            row: 1,
            near: 0,
            near_run: 0,
            presets: None,
        },
    );
    encode_image(&input, 4, 4, 3, &opts, &mut bytes).unwrap();
    assert_eq!(decode_image(&bytes).unwrap().samples, input);

    // All residuals fit 240, but the second strip declares MAXVAL 255.
    let marker = bytes
        .windows(5)
        .position(|w| w == [0xff, 0xf8, 0, 24, 13])
        .unwrap();
    bytes[marker + 6] = 240;
    assert!(decode_image(&bytes).is_err());
}

#[test]
fn component_lifting() {
    let samples: Vec<_> = (0..4 * 257)
        .map(|i| ((i * 73 + i / 13) % 256) as u16)
        .collect();
    let mut opts = options();
    for bits in [8, 12, 16] {
        opts.precision = Some(bits);
        let t = opts.lifting_transform.as_mut().unwrap();
        t.maximum = u16::MAX >> (16 - bits);
        t.steps[0].shift = if bits == 8 { 2 } else { 127 };
        let mut out = vec![];
        encode_image(&samples, 257, 1, 4, &opts, &mut out).unwrap();
        assert_eq!(out[3], 0xf9);
        assert!(decode_image(&out).unwrap().samples == samples);
        out[3] = 0xf7;
        assert!(decode_image(&out).is_err());
    }
    let t = opts.lifting_transform.as_mut().unwrap();
    t.steps[0].component = 1;
    assert!(encode_image(&samples, 257, 1, 4, &opts, &mut vec![]).is_err());
}

#[test]
#[ignore = "requires ITU T.870 Annex I test images"]
fn itu_color_transform() {
    let path = std::path::PathBuf::from(std::env::var_os("T870_FIXTURES").unwrap());
    let data = std::fs::read(path.join("T8C0CT.JLS")).unwrap();
    let ppm = std::fs::read(path.join("TEST8.PPM")).unwrap();
    let rgb = ppm.strip_prefix(b"P6\n256 256\n255\n").unwrap();
    let planes: Vec<_> = (0..3)
        .flat_map(|c| rgb.iter().skip(c).step_by(3).copied().map(u16::from))
        .collect();
    let decoded = decode_image(&data).unwrap();
    assert!(decoded.samples == planes);
    let mut out = vec![];
    encode_image(&planes, 256, 256, 3, &options(), &mut out).unwrap();
    annex_i::check_incremental(&planes, &options(), &out);
    assert!(
        out == data,
        "first difference {:?}",
        out.iter().zip(data).position(|(a, b)| *a != b)
    );
}

#[test]
fn grayscale_entry_points_restore_single_component_lifting() {
    let pixels = [0, 127, 128, 255, 1, 254];
    for arithmetic in [false, true] {
        let mut opts = EncodeOptions::default();
        opts.precision = Some(8);
        opts.arithmetic = arithmetic;
        opts.lifting_transform = Some(LiftingTransform {
            maximum: 255,
            steps: vec![LiftingStep {
                component: 1,
                centered: false,
                shift: 0,
                weights: vec![],
            }],
        });
        let mut data = vec![];
        encode_image(&pixels, 3, 2, 1, &opts, &mut data).unwrap();
        assert_eq!(decode_image(&data).unwrap().samples, pixels);
        assert_eq!(jpegls::decode(&data, 3, 2).unwrap().0, pixels);
        assert_eq!(jpegls::decode_lossless(&data, 3, 2).unwrap().0, pixels);
        assert!(jpegls::decode(&data, 2, 3).is_err());
    }
}

#[test]
fn wire_ids_are_independent_of_scan_order_and_mapping() {
    use jpegls::{decode_mapped_image, InterleaveMode, MappingTable, ScanSpec};
    let mut opts = options();
    opts.component_ids = vec![255, 0, 87, 1];
    for step in &mut opts.lifting_transform.as_mut().unwrap().steps {
        step.component = opts.component_ids[usize::from(step.component) - 1];
    }
    opts.scans = [3, 2, 0, 1]
        .map(|c| ScanSpec {
            components: vec![c],
            interleave_mode: InterleaveMode::Planar,
            near: 0,
            point_transform: u8::from(c == 3),
        })
        .into();
    let table = MappingTable::new(9, 1, (0..=255u8).rev().collect()).unwrap();
    opts.mapping_tables = vec![None, Some(table), None, None];
    let input: Vec<u16> = (0..64).map(|i| (i * 58) % 256).collect();
    let mut bytes = vec![];
    encode_image(&input, 4, 4, 4, &opts, &mut bytes).unwrap();
    let selectors: Vec<_> = bytes
        .windows(7)
        .filter(|s| s[..5] == [255, 218, 0, 8, 1])
        .map(|s| (s[5], s[6]))
        .collect();
    assert_eq!(selectors, [(1, 0), (87, 0), (255, 0), (0, 9)]);
    let mapped = decode_mapped_image(&bytes).unwrap();
    let image = mapped.image();
    assert_eq!(image.component_ids, opts.component_ids);
    assert_eq!(image.lifting_transform, opts.lifting_transform);
    assert_eq!(image.scans, opts.scans);
    assert_eq!(image.samples, input);
    opts.scans[2].point_transform = 1;
    bytes.clear();
    assert!(encode_image(&input, 4, 4, 4, &opts, &mut bytes).is_err());
    assert!(bytes.is_empty());
}

#[test]
fn invalid_wire_ids_fail_before_output() {
    for ids in [vec![0, 0, 2], vec![1, 2], vec![0, 1, 2, 3], vec![7, 8, 9]] {
        let mut opts = options();
        opts.component_ids = ids;
        let mut bytes = vec![];
        assert!(encode_image(&[1, 2, 3], 1, 1, 3, &opts, &mut bytes).is_err());
        assert!(bytes.is_empty());
    }
}

#[test]
#[ignore = "requires ITU T.870 Annex I test images"]
fn renamed_annex_i_components() {
    let root = std::path::PathBuf::from(std::env::var_os("T870_FIXTURES").unwrap());
    let mut data = std::fs::read(root.join("T8C0CT.JLS")).unwrap();
    let original = decode_image(&data).unwrap();
    // Change only the IDs in SOF57, the lifting table and the three SOS headers.
    let ids = [255, 0, 42];
    let mut offsets = vec![12, 15, 18, 29, 30, 31];
    offsets.extend(
        data.windows(2)
            .enumerate()
            .filter_map(|(i, m)| (m == [255, 218]).then_some(i + 5)),
    );
    assert_eq!(offsets.len(), 9);
    for offset in offsets {
        data[offset] = ids[usize::from(data[offset]) - 1];
    }
    let image = jpegls::decode_sampled_image(&data).unwrap();
    assert_eq!(image.component_ids, ids);
    assert!(image.samples == original.samples);
    let mut opts = EncodeOptions::default();
    opts.component_ids = image.component_ids;
    opts.lifting_transform = image.lifting_transform;
    opts.scans = image.scans;
    let mut encoded = vec![];
    encode_image(&image.samples, 256, 256, 3, &opts, &mut encoded).unwrap();
    annex_i::check_incremental(&image.samples, &opts, &encoded);
    assert!(encoded == data);
}
