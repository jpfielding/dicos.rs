#![cfg(feature = "encode")]
use jpegli::{
    decode, decode_image, decode_rgb, encode_planes, encode_rgb, encode_with_options, Component,
    EncodeOptions, ScanSpec,
};

fn selectors(data: &[u8]) -> Vec<u8> {
    let start = data.windows(2).position(|w| w == [0xff, 0xda]).unwrap();
    (0..data[start + 4] as usize)
        .map(|i| data[start + 6 + i * 2])
        .collect()
}

#[test]
fn table_selection_includes_header_cost() {
    let mut opts = EncodeOptions::default();
    opts.optimize_huffman = true;
    let mut data = Vec::new();
    encode_rgb(&[[0, 1, 2]], 1, 1, &opts, &mut data).unwrap();
    assert_eq!(selectors(&data), [0, 0, 0]);
    assert_eq!(decode_rgb(&data, 1, 1).unwrap(), [[0, 1, 2]]);
    let pixels: Vec<_> = (0..64 * 64u16)
        .map(|i| [32768, i, i.wrapping_mul(32768)])
        .collect();
    data.clear();
    encode_rgb(&pixels, 64, 64, &opts, &mut data).unwrap();
    assert_eq!(selectors(&data), [0, 16, 32]);
    assert!(decode_rgb(&data, 64, 64).unwrap() == pixels);
    opts.optimize_huffman = false;
    let mut fixed = Vec::new();
    encode_rgb(&pixels, 64, 64, &opts, &mut fixed).unwrap();
    assert!(data.len() < fixed.len());
}

#[test]
fn adaptive_tables_follow_mixed_sampled_scans_and_dnl() {
    let plane = |id, sampling, n| Component {
        id,
        sampling,
        samples: (0..n).map(|i: u16| i.wrapping_mul(3137)).collect(),
    };
    let mut planes = [
        plane(19, (2, 2), 13 * 19),
        plane(20, (1, 1), 7 * 10),
        plane(21, (1, 1), 7 * 10),
    ];
    let mut opts = EncodeOptions::default();
    opts.optimize_huffman = true;
    opts.defer_height = true;
    opts.scans = vec![
        ScanSpec {
            components: vec![0, 2],
            predictor: 4,
            point_transform: 1,
            restart_interval_rows: 1,
        },
        ScanSpec {
            components: vec![1],
            predictor: 7,
            point_transform: 0,
            restart_interval_rows: 0,
        },
    ];
    let mut data = Vec::new();
    encode_planes(&planes, 13, 19, &opts, &mut data).unwrap();
    assert_eq!(data.windows(2).filter(|m| *m == [0xff, 0xc4]).count(), 2);
    for c in [0, 2] {
        for v in &mut planes[c].samples {
            *v &= !1;
        }
    }
    let decoded = decode_image(&data, 13, 19).unwrap();
    assert_eq!(decoded.planes, planes);
    assert_eq!(decoded.scans, opts.scans);
}

#[test]
fn all_precisions_predictors_and_single_category_streams() {
    let mut opts = EncodeOptions::default();
    opts.optimize_huffman = true;
    for precision in 2..=16 {
        let mask = u16::MAX >> (16 - precision);
        opts.precision = precision;
        let flat = vec![1 << (precision - 1); 17 * 11];
        let varied: Vec<_> = (0..17 * 11u16)
            .map(|i| i.wrapping_mul(35113) & mask)
            .collect();
        for predictor in 1..=7 {
            opts.predictor = predictor;
            opts.restart_interval_rows = u16::from(predictor % 3);
            for pixels in [&flat, &varied] {
                let mut stream = Vec::new();
                encode_with_options(pixels, 17, 11, &opts, &mut stream).unwrap();
                assert_eq!(&decode(&stream, 17, 11).unwrap().0, pixels);
            }
        }
    }
}

#[test]
fn four_component_scan_uses_all_dc_table_slots() {
    let planes: Vec<_> = [0u16, 1, 128, 32768]
        .into_iter()
        .enumerate()
        .map(|(id, step)| Component {
            id: id as u8 + 1,
            sampling: (1, 1),
            samples: (0..4096u16)
                .map(|i| 32768u16.wrapping_add(i.wrapping_mul(step)))
                .collect(),
        })
        .collect();
    let mut opts = EncodeOptions::default();
    opts.optimize_huffman = true;
    let mut data = Vec::new();
    encode_planes(&planes, 64, 64, &opts, &mut data).unwrap();
    assert_eq!(selectors(&data), [0, 16, 32, 48]);
    assert_eq!(decode_image(&data, 64, 64).unwrap().planes, planes);
}

#[test]
fn abbreviated_scans_use_external_then_inline_tables() {
    use jpegli::{encode_abbreviated, HuffmanTables};
    let planes: Vec<_> = [0u16, 1, 128, 32768]
        .into_iter()
        .enumerate()
        .map(|(id, step)| Component {
            id: id as u8,
            sampling: (1, 1),
            samples: (0..4096u16)
                .map(|i| 32768u16.wrapping_add(i.wrapping_mul(step)))
                .collect(),
        })
        .collect();
    let mut opts = EncodeOptions::default();
    opts.defer_height = true;
    opts.restart_interval_rows = 3;
    for (optimize, separate) in [(false, false), (true, false), (true, true)] {
        opts.optimize_huffman = optimize;
        opts.separate_scans = separate;
        let (mut tables, mut image) = (vec![], vec![]);
        encode_abbreviated(&planes, 64, 64, &opts, &mut tables, &mut image).unwrap();
        assert!(tables.starts_with(&[0xff, 0xd8, 0xff, 0xc4]));
        assert!(tables.ends_with(&[0xff, 0xd9]));
        assert!(decode_image(&image, 64, 64).is_err());
        let mut decoder = HuffmanTables::default();
        decoder.install(&tables).unwrap();
        let initial = decoder.clone();
        let marked = jpegli::write_marker(&image, 0xfe, b"preserve").unwrap();
        let joined = decoder.join_image(&marked, 64, 64).unwrap();
        assert_eq!(decoder, initial);
        assert!(HuffmanTables::default()
            .join_image(&marked, 64, 64)
            .is_err());
        assert!(decoder
            .join_image(&marked[..marked.len() - 2], 64, 64)
            .is_err());
        assert!(decoder.join_image(&marked, 64, 65).is_err());
        let offset = marked.windows(8).position(|w| w == b"preserve").unwrap() + 8;
        assert!(joined.starts_with(&marked[..offset]));
        assert!(joined.ends_with(&marked[offset..]));
        assert_eq!(decoder.join_image(&joined, 64, 64).unwrap(), joined);
        let (decoded, history) = decoder.decode_image_with_history(&image, 64, 64).unwrap();
        assert_eq!(decode_image(&joined, 64, 64).unwrap(), decoded);
        let mut strict = initial.clone();
        let (sv1, snapshots) = strict
            .decode_image_sv1_with_history(&image, 64, 64)
            .unwrap();
        assert_eq!(sv1, decoded);
        assert_eq!(snapshots, history);
        assert_eq!(strict, decoder);
        assert_eq!(
            initial.clone().decode_image_sv1(&image, 64, 64).unwrap(),
            decoded
        );
        assert_eq!(history[0].tables, initial);
        assert_eq!(history.last().map(|s| &s.tables), Some(&decoder));
        if separate {
            assert_eq!(history.len(), 4);
            assert!(history.iter().all(|s| s.selectors == [0]));
            for pair in history.windows(2) {
                assert_ne!(pair[0].tables, pair[1].tables);
            }
            let mut historical = vec![];
            history[0].tables.write_tables(&mut historical).unwrap();
            assert_eq!(historical, tables);
            // A later scan redefines destination zero before the SV1 violation.
            let mut bad = image.clone();
            let sos = bad.windows(2).rposition(|s| s == [255, 218]).unwrap();
            bad[sos + 7] = 2;
            let mut strict = initial.clone();
            let err = strict.decode_image_sv1(&bad, 64, 64).unwrap_err();
            assert!(err.to_string().contains("scan 4"));
            assert_eq!(strict, initial);
            let err = strict
                .decode_image_sv1_with_history(&bad, 64, 64)
                .unwrap_err();
            assert!(err.to_string().contains("scan 4"));
            assert_eq!(strict, initial);
            assert!(strict.decode_image(&bad, 64, 64).is_ok());
        }
        assert!(decoded.planes == planes);
        let mut complete = vec![];
        encode_planes(&planes, 64, 64, &opts, &mut complete).unwrap();
        assert_eq!(
            jpegli::decode_image_sv1(&complete, 64, 64).unwrap(),
            decoded
        );
        assert_eq!(
            jpegli::decode_planes_sv1(&complete, 64, 64).unwrap(),
            planes
        );
        if separate {
            let sos = complete.windows(2).rposition(|s| s == [255, 218]).unwrap();
            let mut bad = complete.clone();
            bad[sos + 7] = 2;
            assert!(jpegli::decode_planes_sv1(&bad, 64, 64).is_err());
            assert!(jpegli::decode_image_sv1(&bad, 64, 64).is_err());
        }
        let mut restored = image;
        let start = restored.windows(2).position(|s| s == [0xff, 0xdd]).unwrap();
        restored.splice(start..start, tables[2..tables.len() - 2].iter().copied());
        assert!(restored == complete);
    }
}

#[test]
fn table_updates_are_atomic_and_reset_image_state() {
    use jpegli::{encode_abbreviated, HuffmanTables};
    let mut decoder = HuffmanTables::default();
    let mut opts = EncodeOptions::default();
    opts.optimize_huffman = true;
    let mut external = vec![];
    let mut image = vec![];
    let mut input = Component {
        id: 4,
        sampling: (1, 1),
        samples: vec![32768; 16],
    };
    encode_abbreviated(
        std::slice::from_ref(&input),
        4,
        4,
        &opts,
        &mut external,
        &mut image,
    )
    .unwrap();
    decoder.install(&external).unwrap();
    let mut updated = vec![];
    let mut other = vec![];
    input.samples = (0..16).map(|i| i * 11).collect();
    encode_abbreviated(
        std::slice::from_ref(&input),
        4,
        4,
        &opts,
        &mut updated,
        &mut other,
    )
    .unwrap();
    for n in 0..updated.len() {
        assert!(decoder.install(&updated[..n]).is_err());
    }
    assert!(decoder.install(&image).is_err());
    let mut complete = vec![];
    encode_planes(std::slice::from_ref(&input), 4, 4, &opts, &mut complete).unwrap();
    assert!(decoder.decode_image(&complete, 4, 3).is_err());
    assert_eq!(
        decoder.decode_image(&image, 4, 4).unwrap().planes[0].samples,
        [32768; 16]
    );
    decoder.decode_image(&complete, 4, 4).unwrap();
    assert_eq!(decoder.decode_image(&other, 4, 4).unwrap().planes, [input]);
}

#[test]
fn lossless_rejects_quantizer_and_ac_selectors() {
    let mut bytes = Vec::new();
    jpegli::encode(&[1, 2, 3, 4], 2, 2, &mut bytes).unwrap();
    for (marker, offset) in [(0xc3, 12), (0xda, 6)] {
        let mut bad = bytes.clone();
        let start = bad.windows(2).position(|w| w == [0xff, marker]).unwrap();
        bad[start + offset] |= 1;
        assert!(decode(&bad, 2, 2).is_err());
        assert!(decode_image(&bad, 2, 2).is_err());
    }
}

#[test]
fn every_four_component_table_partition() {
    use jpegli::{encode_abbreviated, HuffmanTables};
    let mut opts = EncodeOptions::default();
    opts.optimize_huffman = true;
    opts.restart_interval_rows = 7;
    let mut count = 0;
    // First-use numbering enumerates each partition exactly once.
    for b in 0u8..=1 {
        for c in 0..=b + 1 {
            for d in 0..=b.max(c) + 1 {
                let groups = [0, b, c, d];
                let planes: Vec<_> = groups
                    .iter()
                    .enumerate()
                    .map(|(i, &group)| {
                        let step = [0, 1, 128, 32768][group as usize];
                        Component {
                            id: i as u8 + 1,
                            sampling: (1, 1),
                            samples: (0..4096u16)
                                .map(|i| 32768u16.wrapping_add(i.wrapping_mul(step)))
                                .collect(),
                        }
                    })
                    .collect();
                let (mut tables, mut image) = (vec![], vec![]);
                encode_abbreviated(&planes, 64, 64, &opts, &mut tables, &mut image).unwrap();
                assert_eq!(selectors(&image), groups.map(|g| g << 4));
                let mut decoder = HuffmanTables::default();
                decoder.install(&tables).unwrap();
                assert!(decoder.decode_image(&image, 64, 64).unwrap().planes == planes);
                count += 1;
            }
        }
    }
    assert_eq!(count, 15);
}

#[test]
fn reuse_sparse_dc_tables_across_images() {
    use jpegli::HuffmanTables;
    // Slots 1 and 3 can both encode categories 0 and 1 but assign
    // their one-bit code to different categories.
    let mut definitions = vec![255, 216, 255, 196, 0, 40];
    for (id, values) in [(1, [1, 0]), (3, [0, 1])] {
        definitions.extend([id, 1, 1]);
        definitions.extend([0; 14]);
        definitions.extend(values);
    }
    definitions.extend([255, 217]);
    let mut tables = HuffmanTables::default();
    tables.install(&definitions).unwrap();
    let mut snapshot = vec![];
    tables.write_tables(&mut snapshot).unwrap();
    assert_eq!(snapshot, definitions);
    let mut opts = EncodeOptions::default();
    opts.precision = 8;
    let mut planes = [
        Component {
            id: 7,
            sampling: (1, 1),
            samples: vec![128; 64],
        },
        Component {
            id: 0,
            sampling: (1, 1),
            samples: (128..136).cycle().take(64).collect(),
        },
    ];
    for expected in [[48, 16], [16, 48]] {
        let mut image = vec![];
        tables
            .encode_image(&planes, 8, 8, &opts, &mut image)
            .unwrap();
        assert_eq!(selectors(&image), expected);
        assert!(!image.windows(2).any(|s| s == [255, 196]));
        let (decoded, history) = tables.decode_image_with_history(&image, 8, 8).unwrap();
        assert_eq!(history[0].selectors, expected.map(|v| v >> 4));
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].tables, tables);
        assert_eq!(decoded.planes, planes);
        planes.swap(0, 1);
    }
    opts.separate_scans = true;
    planes[1].samples[63] = 0;
    let mut image = vec![];
    assert!(tables
        .encode_image(&planes, 8, 8, &opts, &mut image)
        .is_err());
    assert!(image.is_empty());
}

#[test]
fn installed_decoder_tables_must_be_encodable() {
    let plane = Component {
        id: 1,
        sampling: (1, 1),
        samples: vec![32768; 16],
    };
    let mut tables = jpegli::HuffmanTables::default();
    let mut output = vec![];
    assert!(tables.write_tables(&mut output).is_err());
    assert!(output.is_empty());
    for (counts, values) in [([1, 1], [0, 255]), ([1, 1], [0, 0]), ([2, 0], [0, 1])] {
        let mut definitions = vec![255, 216, 255, 196, 0, 21, 0];
        definitions.extend(counts);
        definitions.extend([0; 14]);
        definitions.extend(values);
        definitions.extend([255, 217]);
        tables.install(&definitions).unwrap();
        assert!(tables.write_tables(&mut output).is_err());
        assert!(tables
            .encode_image(
                std::slice::from_ref(&plane),
                4,
                4,
                &EncodeOptions::default(),
                &mut output
            )
            .is_err());
        assert!(output.is_empty());
    }
}
