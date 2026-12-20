#![cfg(feature = "encode")]
use jpegls::{
    decode_image, decode_mapped_image, decode_mapped_image_with_options, decode_mapping_tables,
    encode_image, encode_mapping_tables, DecodeImageOptions, EncodeOptions, InterleaveMode,
    MappingTable, PresetParameters, ScanSpec,
};

fn table(id: u8, width: u8, entries: usize) -> MappingTable {
    let bytes = (0..entries * usize::from(width))
        .map(|i| (i * 13) as u8)
        .collect();
    MappingTable::new(id, width, bytes).unwrap()
}

fn encode(opts: &EncodeOptions) -> Vec<u8> {
    let mut data = Vec::new();
    encode_image(&[3, 0, 2, 1], 2, 2, 1, opts, &mut data).unwrap();
    data
}

#[test]
#[cfg(feature = "part2")]
fn mapped_strips_keep_the_table_selected_at_scan_start() {
    use jpegls::NearChange;
    for arithmetic in [false, true] {
        for external in [false, true] {
            let mut opts = EncodeOptions::default();
            opts.arithmetic = arithmetic;
            opts.external_mapping_tables = external;
            opts.presets = Some(PresetParameters {
                max_value: 128,
                ..Default::default()
            });
            let palette = table(3, 2, 129);
            opts.mapping_tables = vec![Some(palette.clone())];
            for (row, max_value) in [(1, 63), (2, 255)] {
                opts.near_changes.push(NearChange {
                    row,
                    near: 0,
                    near_run: 0,
                    presets: Some((
                        PresetParameters {
                            max_value,
                            ..Default::default()
                        },
                        0,
                    )),
                });
            }
            let mut bytes = vec![];
            encode_image(&[0, 0, 128], 1, 3, 1, &opts, &mut bytes).unwrap();
            let tables = if external {
                std::slice::from_ref(&palette)
            } else {
                &[]
            };
            let mapped =
                decode_mapped_image_with_options(&bytes, &Default::default(), tables).unwrap();
            assert_eq!(mapped.image().samples, [0, 0, 128]);
            assert_eq!(mapped.entries(0).unwrap().last(), palette.entry(128));
            bytes.clear();
            assert!(encode_image(&[0, 0, 129], 1, 3, 1, &opts, &mut bytes).is_err());
            assert!(bytes.is_empty());
            opts.near_changes[1].near = 2;
            opts.near_changes[1].near_run = 2;
            // 128 rounds up to 130, which has no entry in this palette.
            let mut plain = opts.clone();
            plain.mapping_tables.clear();
            plain.external_mapping_tables = false;
            encode_image(&[0, 0, 128], 1, 3, 1, &plain, &mut bytes).unwrap();
            assert_eq!(decode_image(&bytes).unwrap().samples, [0, 0, 130]);
            bytes.clear();
            assert!(encode_image(&[0, 0, 128], 1, 3, 1, &opts, &mut bytes).is_err());
            assert!(bytes.is_empty());
            encode_image(&[0, 0, 125], 1, 3, 1, &opts, &mut bytes).unwrap();
            let mapped =
                decode_mapped_image_with_options(&bytes, &Default::default(), tables).unwrap();
            assert_eq!(mapped.image().samples, [0, 0, 125]);
        }
    }
}

#[test]
fn selectors_preserve_native_indices_and_opaque_bytes() {
    for mode in [
        InterleaveMode::Planar,
        InterleaveMode::Line,
        InterleaveMode::Sample,
    ] {
        let mut opts = EncodeOptions::default();
        opts.precision = Some(8);
        opts.presets = Some(PresetParameters {
            max_value: 127,
            ..Default::default()
        });
        opts.restart_interval_rows = 2;
        opts.defer_height = true;
        opts.interleave_mode = mode;
        let a = table(255, 3, 128);
        let b = table(1, 5, 128);
        opts.mapping_tables = vec![Some(a.clone()), None, Some(b), Some(a.clone()), None];
        let samples: Vec<_> = (0..100).collect();
        let mut data = Vec::new();
        encode_image(&samples, 4, 5, 5, &opts, &mut data).unwrap();
        assert!(decode_image(&data).is_err());
        let mapped = decode_mapped_image(&data).unwrap();
        assert_eq!(mapped.image().samples, samples);
        assert_eq!(mapped.tables(), opts.mapping_tables);
        assert!(mapped.entries(1).is_none());
        assert!(mapped.entries(5).is_none());
        assert!(mapped
            .entries(3)
            .unwrap()
            .eq((60..80).map(|i| a.entry(i).unwrap())));
        assert_eq!(a.entry(128), None);
        assert!(decode_mapped_image_with_options(
            &data,
            &DecodeImageOptions {
                max_decoded_bytes: 199
            },
            &[]
        )
        .is_err());
    }
}

#[test]
fn standalone_and_abbreviated_images_use_whole_entries() {
    for width in [1, 3, 17, 255] {
        let t = table(9, width, 65536);
        let mut data = Vec::new();
        encode_mapping_tables(std::slice::from_ref(&t), &mut data).unwrap();
        let chunk = 65530 / usize::from(width) * usize::from(width);
        assert_eq!(
            &data[9 + chunk..12 + chunk],
            &[
                255,
                248,
                ((5 + (t.as_bytes().len() - chunk).min(chunk)) >> 8) as u8
            ]
        );
        assert_eq!(&data[13 + chunk..16 + chunk], &[3, 9, width]);
        let tables = decode_mapping_tables(&data).unwrap();
        assert!(tables == [t.clone()]);
        let mut opts = EncodeOptions::default();
        opts.precision = Some(16);
        opts.mapping_tables = vec![Some(t)];
        opts.external_mapping_tables = true;
        let stream = encode(&opts);
        assert!(decode_mapped_image(&stream).is_err());
        let img = decode_mapped_image_with_options(&stream, &Default::default(), &tables).unwrap();
        assert_eq!(img.tables(), opts.mapping_tables);
        assert_eq!(img.entries(0).unwrap().len(), 4);
    }
}

#[test]
fn redefinition_between_scans_keeps_original_table() {
    let a = table(7, 1, 256);
    let b = table(7, 2, 256);
    let mut opts = EncodeOptions::default();
    opts.mapping_tables = vec![Some(a.clone()), Some(a.clone())];
    let mut data = Vec::new();
    encode_image(&[1, 2, 3, 4], 2, 1, 2, &opts, &mut data).unwrap();
    let pos = data
        .windows(2)
        .enumerate()
        .filter(|(_, m)| *m == [255, 218])
        .nth(1)
        .unwrap()
        .0;
    let mut extra = Vec::new();
    encode_mapping_tables(std::slice::from_ref(&b), &mut extra).unwrap();
    data.splice(pos..pos, extra[2..extra.len() - 2].iter().copied());
    let mapped = decode_mapped_image(&data).unwrap();
    assert_eq!(mapped.tables(), &[Some(a), Some(b)]);

    // Encoding the decoded planes must place the replacement at the
    // same scan boundary as the hand-assembled reference above.
    let (image, tables) = mapped.into_parts();
    opts.mapping_tables = tables;
    let mut encoded = Vec::new();
    encode_image(&image.samples, 2, 1, 2, &opts, &mut encoded).unwrap();
    assert_eq!(encoded, data);
}

#[test]
fn reject_bad_segments_and_unresolved_selectors() {
    for (id, width, len) in [(0, 1, 4), (1, 0, 4), (1, 3, 4), (1, 1, 0), (1, 1, 65537)] {
        assert!(MappingTable::new(id, width, vec![0; len]).is_err());
    }
    let mut opts = EncodeOptions::default();
    opts.mapping_tables = vec![Some(table(7, 1, 256))];
    let stream = encode(&opts);
    for end in 0..stream.len() {
        assert!(decode_mapped_image(&stream[..end]).is_err());
    }
    let mut bad = stream.clone();
    let pos = stream.windows(2).position(|m| m == [255, 218]).unwrap();
    bad[pos + 6] = 8;
    assert!(decode_mapped_image(&bad).is_err());
    let mut data = Vec::new();
    encode_mapping_tables(&[table(2, 3, 65536)], &mut data).unwrap();
    let pos = 9 + 65529;
    for (offset, value) in [
        (4, 3),
        (5, 0),
        (6, 0),
        (pos + 5, 1),
        (pos + 6, 4),
        (pos + 3, 5),
    ] {
        let mut bad = data.clone();
        bad[offset] = value;
        assert!(decode_mapping_tables(&bad).is_err());
    }
    data.splice(pos..pos, [255, 254, 0, 2]);
    assert!(decode_mapping_tables(&data).is_err());
    opts.mapping_tables = vec![Some(table(1, 1, 255))];
    let mut output = Vec::new();
    assert!(encode_image(&[1], 1, 1, 1, &opts, &mut output).is_err());
    opts.mapping_tables = vec![Some(table(1, 1, 256)), Some(table(1, 2, 256))];
    for mode in [InterleaveMode::Line, InterleaveMode::Sample] {
        opts.interleave_mode = mode;
        assert!(encode_image(&[1, 2], 1, 1, 2, &opts, &mut output).is_err());
    }
    opts.interleave_mode = InterleaveMode::Planar;
    opts.external_mapping_tables = true;
    assert!(encode_image(&[1, 2], 1, 1, 2, &opts, &mut output).is_err());
    assert!(output.is_empty());
}

#[test]
fn full_length_charls_segments_can_split_an_entry() {
    let t = table(7, 17, 4096);
    let mut stream = vec![255, 216];
    for (i, data) in t.as_bytes().chunks(65530).enumerate() {
        stream.extend([255, 248]);
        stream.extend(((data.len() + 5) as u16).to_be_bytes());
        stream.extend([2 + i as u8, 7, 17]);
        stream.extend_from_slice(data);
    }
    stream.extend([255, 217]);
    assert!(decode_mapping_tables(&stream).unwrap() == [t]);
    let mut incomplete = stream;
    incomplete.drain(65539..incomplete.len() - 2);
    assert!(decode_mapping_tables(&incomplete).is_err());
}

#[test]
fn later_scan_can_change_presets_and_restart_interval() {
    let mut opts = EncodeOptions::default();
    opts.mapping_tables = vec![Some(table(7, 1, 256)), None];
    let mut data = Vec::new();
    let src: Vec<_> = (0..32).collect();
    encode_image(&src, 4, 4, 2, &opts, &mut data).unwrap();
    let pos = data
        .windows(2)
        .enumerate()
        .filter(|(_, m)| *m == [255, 218])
        .nth(1)
        .unwrap()
        .0;
    data.truncate(pos);
    data.extend([255, 254, 0, 3, 0]);
    opts.mapping_tables = vec![Some(table(7, 2, 128))];
    opts.restart_interval_rows = 1;
    opts.presets = Some(PresetParameters {
        max_value: 127,
        ..Default::default()
    });
    let mut second = Vec::new();
    encode_image(&src[16..], 4, 4, 1, &opts, &mut second).unwrap();
    let lse = second.windows(2).position(|m| m == [255, 248]).unwrap();
    let sos = second.windows(2).position(|m| m == [255, 218]).unwrap();
    second[sos + 5] = 2;
    data.extend_from_slice(&second[lse..]);
    let mapped = decode_mapped_image(&data).unwrap();
    assert_eq!(mapped.image().samples, src);
    assert_eq!(
        mapped.tables(),
        &[Some(table(7, 1, 256)), Some(table(7, 2, 128))]
    );
}

#[test]
fn mapping_changes_follow_wire_order_and_restore_prior_bytes() {
    let a = table(8, 1, 256);
    let b = MappingTable::new(8, 1, vec![31; 256]).unwrap();
    let mut opts = EncodeOptions::default();
    opts.mapping_tables = vec![
        Some(b.clone()),
        Some(a.clone()),
        Some(a.clone()),
        Some(a.clone()),
        Some(b),
    ];
    opts.defer_height = true;
    opts.scans = [vec![2, 3], vec![0, 4], vec![1]]
        .map(|components| ScanSpec {
            interleave_mode: if components.len() == 1 {
                InterleaveMode::Planar
            } else {
                InterleaveMode::Line
            },
            components,
            near: 0,
            point_transform: 0,
        })
        .to_vec();
    let mut bytes = Vec::new();
    let samples: Vec<_> = (0..40).collect();
    encode_image(&samples, 4, 2, 5, &opts, &mut bytes).unwrap();
    assert_eq!(
        bytes
            .windows(7)
            .filter(|m| *m == [255, 248, 1, 5, 2, 8, 1])
            .count(),
        3
    );
    let mapped = decode_mapped_image(&bytes).unwrap();
    assert_eq!(mapped.image().samples, samples);
    assert_eq!(mapped.tables(), opts.mapping_tables);
    assert_eq!(mapped.entries(0).unwrap().next(), Some(&[31][..]));
    assert_eq!(mapped.entries(1).unwrap().next(), a.entry(8));

    // A conflict in a later scan must fail before writing even the SOI.
    opts.mapping_tables[4] = Some(a);
    bytes.clear();
    assert!(encode_image(&samples, 4, 2, 5, &opts, &mut bytes).is_err());
    assert!(bytes.is_empty());
}

#[test]
fn partial_abbreviation_omits_only_selected_tables() {
    let mut opts = EncodeOptions::default();
    let shared = table(7, 3, 256);
    let first = table(1, 1, 256);
    let second = table(1, 2, 256);
    opts.mapping_tables = vec![
        Some(first),
        Some(shared.clone()),
        Some(second.clone()),
        Some(shared.clone()),
    ];
    opts.external_mapping_table_ids = vec![7];
    let samples: Vec<_> = (0..32).collect();
    let mut data = Vec::new();
    encode_image(&samples, 4, 2, 4, &opts, &mut data).unwrap();
    assert!(decode_mapped_image(&data).is_err());
    let decoded =
        decode_mapped_image_with_options(&data, &Default::default(), &[shared, second]).unwrap();
    assert_eq!(decoded.tables(), opts.mapping_tables);
    assert_eq!(decoded.image().samples, samples);

    // Unknown IDs, an external ID with two definitions, and combining
    // partial and global omission are configuration errors.
    for (id, all) in [(0, false), (8, false), (1, false), (7, true)] {
        opts.external_mapping_table_ids = vec![id];
        opts.external_mapping_tables = all;
        data.clear();
        assert!(encode_image(&samples, 4, 2, 4, &opts, &mut data).is_err());
        assert!(data.is_empty());
    }
}

#[test]
fn annex_h_palette_indices_match_the_reference_entropy_bytes() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(2);
    opts.mapping_tables = vec![Some(
        MappingTable::new(5, 3, vec![255, 255, 255, 255, 0, 0, 0, 255, 0, 0, 0, 255]).unwrap(),
    )];
    let indices = [0, 0, 1, 1, 1, 2, 2, 2, 3, 3, 3, 3];
    let mut data = Vec::new();
    encode_image(&indices, 3, 4, 1, &opts, &mut data).unwrap();
    // T.87 Figure H.13, 3 entropy bytes followed by EOI.
    assert!(data.ends_with(&[0xdb, 0x95, 0xf0, 0xff, 0xd9]));
    let mapped = decode_mapped_image(&data).unwrap();
    assert_eq!(mapped.image().samples, indices);
    assert_eq!(mapped.tables(), opts.mapping_tables);
}

#[test]
fn unused_mapping_definitions_preserve_samples() {
    let mut tables = Vec::new();
    encode_mapping_tables(&[table(7, 3, 65536)], &mut tables).unwrap();
    let definitions = &tables[2..tables.len() - 2];
    for channels in [1, 3] {
        let samples = [1, 3, 0, 2].repeat(channels);
        let mut data = Vec::new();
        encode_image(
            &samples,
            2,
            2,
            channels as u8,
            &EncodeOptions::default(),
            &mut data,
        )
        .unwrap();
        let sos = data.windows(2).position(|w| w == [255, 218]).unwrap();
        data.splice(sos..sos, definitions.iter().copied());
        assert_eq!(decode_image(&data).unwrap().samples, samples);
        assert_eq!(
            jpegls::decode_sampled_image(&data).unwrap().samples,
            samples
        );
        assert!(decode_mapped_image(&data)
            .unwrap()
            .tables()
            .iter()
            .all(Option::is_none));
        if channels == 1 {
            assert_eq!(jpegls::decode_lossless(&data, 2, 2).unwrap().0, samples);
        }
        let continuation = sos + 7 + 65530 / 3 * 3;
        assert_eq!(data[continuation + 4], 3);
        data[continuation + 5] = 8;
        assert!(decode_image(&data).is_err());
    }
}

#[test]
fn hp_mapping_must_cover_restored_rgb_indices() {
    let mut opts = EncodeOptions::default();
    opts.color_transform = jpegls::ColorTransform::Hp1;
    opts.interleave_mode = InterleaveMode::Line;
    opts.presets = Some(PresetParameters {
        max_value: 127,
        ..Default::default()
    });
    opts.mapping_tables = vec![Some(table(1, 1, 128)), None, None];
    // All coded indices are zero, but the restored red index is 128.
    let mut bytes = Vec::new();
    assert!(encode_image(&[128, 0, 128], 1, 1, 3, &opts, &mut bytes).is_err());
    assert!(bytes.is_empty());
}
