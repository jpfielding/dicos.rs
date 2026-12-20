#![cfg(feature = "encode")]
#![cfg(feature = "part2")]
mod annex_i;
use jpegls::{decode_image, encode_image, EncodeOptions};

#[test]
#[ignore = "requires the ITU-T T.870 Annex I files"]
fn annex_i_extended_scans() {
    use std::{env, fs, path::PathBuf};
    let root = PathBuf::from(env::var_os("T870_FIXTURES").expect("T.870 Sofware directory"));
    let pgm = fs::read(root.join("TEST8G.PGM")).unwrap();
    let samples: Vec<_> = pgm
        .strip_prefix(b"P5\n256 256\n255\n")
        .unwrap()
        .iter()
        .copied()
        .map(u16::from)
        .collect();
    for name in ["T8IEP", "T8IFL", "T8IEG", "T8IRS"] {
        let source = fs::read(root.join(format!("{name}.JLS"))).unwrap();
        let mut opts = EncodeOptions::default();
        match name {
            "T8IEP" => opts.extended_prediction = true,
            "T8IFL" => opts.fixed_length_rows.push(64..128),
            "T8IEG" => opts.extended_golomb = true,
            "T8IRS" => opts.near_changes.push(jpegls::NearChange {
                row: 128,
                near: 3,
                near_run: 2,
                presets: None,
            }),
            _ => unreachable!(),
        }
        let mut encoded = Vec::new();
        encode_image(&samples, 256, 256, 1, &opts, &mut encoded).unwrap();
        annex_i::check_incremental(&samples, &opts, &encoded);
        let mismatch = encoded.iter().zip(&source).position(|(a, b)| a != b);
        assert_eq!(
            mismatch,
            None,
            "{name}: encoded length {}, reference {}",
            encoded.len(),
            source.len()
        );
        assert_eq!(encoded.len(), source.len());
        let decoded = decode_image(&source).unwrap();
        assert_eq!((decoded.width, decoded.height), (256, 256));
        if name == "T8IRS" {
            assert_eq!(decoded.near, 3);
            assert!(decoded
                .samples
                .iter()
                .zip(&samples)
                .enumerate()
                .all(|(i, (a, b))| a.abs_diff(*b) <= if i < 128 * 256 { 0 } else { 3 }));
        } else {
            assert!(decoded.samples == samples, "{name}");
        }
    }
}

#[test]
fn mixed_extensions_keep_each_scans_bound() {
    use jpegls::{InterleaveMode::*, NearChange};
    for (components, mode) in [(1, Planar), (3, Planar), (3, Line), (3, Sample)] {
        for bits in [2, 5, 8, 12, 16] {
            let mut opts = EncodeOptions::default();
            opts.precision = Some(bits);
            opts.extended_prediction = true;
            opts.extended_golomb = true;
            opts.fixed_length_rows = vec![0..2, 5..7, 12..17];
            opts.near_changes = vec![
                NearChange {
                    row: 3,
                    near: 1,
                    near_run: 1,
                    presets: None,
                },
                NearChange {
                    row: 11,
                    near: 0,
                    near_run: 0,
                    presets: None,
                },
            ];
            opts.restart_interval_rows = 4;
            opts.defer_height = true;
            opts.interleave_mode = mode;
            let pixels: Vec<_> = (0..17 * 19 * u32::from(components))
                .map(|i| ((i * 297 + i / 11) & ((1 << bits) - 1)) as u16)
                .collect();
            let mut encoded = Vec::new();
            encode_image(&pixels, 19, 17, components, &opts, &mut encoded).unwrap();
            let img = decode_image(&encoded)
                .unwrap_or_else(|e| panic!("bits={bits}, mode={mode:?}: {e}"));
            assert_eq!(img.near, 1);
            assert_eq!(opts.max_near(), 1);
            assert!(!opts.is_lossless());
            for (i, (&actual, &source)) in img.samples.iter().zip(&pixels).enumerate() {
                let row = i / 19 % 17;
                assert!(
                    actual.abs_diff(source) <= u16::from((3..11).contains(&row)),
                    "bits={bits} mode={mode:?} pixel {i} source={source}, actual={actual}"
                );
            }
            assert!(
                jpegls::decode_lossless_image_with_options(&encoded, &Default::default()).is_err()
            );
        }
    }
}

#[test]
fn rejects_inconsistent_extension_markers() {
    let mut opts = EncodeOptions::default();
    opts.fixed_length_rows.push(3..5);
    let mut data = Vec::new();
    encode_image(&[7; 49], 7, 7, 1, &opts, &mut data).unwrap();
    let index = data
        .windows(5)
        .position(|w| w == [0xff, 0xf8, 0, 7, 9])
        .unwrap();
    for (idx, val) in [
        (3, 0xf7),
        (index + 3, 6),
        (index + 4, 10),
        (index + 8, 2),
        (index + 8, 5),
    ] {
        let mut bad = data.clone();
        bad[idx] = val;
        assert!(decode_image(&bad).is_err(), "at {idx}: {val}");
    }
    for invalid in [0..0, 2..5, 5..8, 6..8] {
        let mut bad = opts.clone();
        bad.fixed_length_rows.push(invalid);
        let mut out = Vec::new();
        assert!(encode_image(&[7; 49], 7, 7, 1, &bad, &mut out).is_err());
        assert!(out.is_empty());
    }
}

#[test]
fn independent_run_bounds_and_bilevel_golomb() {
    use jpegls::{NearChange, PresetParameters};
    for max in [1u16, 3, 7, 15, 31, 127, 255, 1023, 65535] {
        let pixels: Vec<_> = (0..31 * 46u32)
            .map(|i| {
                if i % 29 < 9 {
                    0
                } else {
                    ((i * 259 + i / 5 + 1) & u32::from(max)) as u16
                }
            })
            .collect();
        for (near, near_run) in [(0u8, 0u8), (0, 1), (1, 0), (1, 2), (2, 1)] {
            if u16::from(near.max(near_run)) > max / 2 {
                continue;
            }
            for ep in [false, true] {
                let mut opts = EncodeOptions::default();
                opts.presets = Some(PresetParameters {
                    max_value: max,
                    ..Default::default()
                });
                opts.extended_golomb = true;
                opts.extended_prediction = ep;
                opts.near_changes.push(NearChange {
                    row: 1,
                    near,
                    near_run,
                    presets: None,
                });
                let mut data = Vec::new();
                encode_image(&pixels, 31, 46, 1, &opts, &mut data).unwrap();
                let img = decode_image(&data).unwrap_or_else(|e| {
                    panic!("max={max} near={near} run={near_run} ep={ep}: {e}")
                });
                assert_eq!(img.near, near.max(near_run));
                for (i, (&actual, &source)) in img.samples.iter().zip(&pixels).enumerate() {
                    assert!(
                        actual.abs_diff(source) <= u16::from(img.near),
                        "max={max} near={near} run={near_run} ep={ep} {i}: {actual} {source}"
                    );
                }
            }
        }
    }
}

#[test]
fn strict_decoders_check_visual_and_run_bounds() {
    for (threshold, expected) in [(None, 0), (Some(13), 0), (Some(12), 1), (Some(0), 1)] {
        let mut opts = EncodeOptions::default();
        opts.visual_threshold = threshold;
        let mut data = Vec::new();
        encode_image(&[71; 49], 7, 7, 1, &opts, &mut data).unwrap();
        assert_eq!(opts.max_near(), expected);
        assert_eq!(decode_image(&data).unwrap().near, expected);
        assert_eq!(jpegls::decode_lossless(&data, 7, 7).is_ok(), expected == 0);
        assert_eq!(
            jpegls::decode_lossless_image_with_options(&data, &Default::default()).is_ok(),
            expected == 0
        );
    }
    let mut opts = EncodeOptions::default();
    opts.near_changes.push(jpegls::NearChange {
        row: 3,
        near: 0,
        near_run: 2,
        presets: None,
    });
    let mut data = Vec::new();
    encode_image(&[71; 49], 7, 7, 1, &opts, &mut data).unwrap();
    assert_eq!(decode_image(&data).unwrap().near, 2);
    assert!(jpegls::decode_lossless(&data, 7, 7).is_err());
    let index = data
        .windows(5)
        .position(|w| w == [0xff, 0xf8, 0, 9, 6])
        .unwrap();
    for (offset, value) in [(3, 8), (5, 128), (6, 128), (10, 7)] {
        let mut malformed = data.clone();
        malformed[index + offset] = value;
        assert!(decode_image(&malformed).is_err(), "offset {offset}");
    }
}

#[test]
fn near_before_sos_overrides_header_and_resets_thresholds() {
    let samples: Vec<_> = (0..1024u16).map(|i| ((i / 5) * 91) % 256).collect();
    for (near, near_run) in [(3, 1), (0, 2)] {
        let mut opts = EncodeOptions::default();
        opts.extended_prediction = true;
        opts.near_changes.push(jpegls::NearChange {
            row: 0,
            near,
            near_run,
            presets: None,
        });
        opts.presets = Some(jpegls::PresetParameters {
            thresholds: [1, 1, 1],
            ..Default::default()
        });
        let mut data = Vec::new();
        encode_image(&samples, 32, 32, 1, &opts, &mut data).unwrap();
        let expected = decode_image(&data).unwrap();
        let sos = data.windows(2).position(|w| w == [0xff, 0xda]).unwrap();
        // Move LSE6 from the first MCU boundary to immediately before SOS.
        data[sos..sos + 21].rotate_left(10);
        let native = jpegls::decode_sampled_image(&data).unwrap();
        assert_eq!(native.scan_extensions[0].initial_near_run, Some(near_run));
        assert!(native.scan_extensions[0].near_changes.is_empty());
        opts.near_changes.clear();
        opts.presets = None;
        opts.scans = native.scans;
        opts.scan_extensions = native.scan_extensions;
        let mut rebuilt = Vec::new();
        encode_image(&samples, 32, 32, 1, &opts, &mut rebuilt).unwrap();
        let entropy = |bytes: &[u8]| bytes.windows(2).position(|w| w == [255, 218]).unwrap() + 10;
        assert_eq!(&rebuilt[entropy(&rebuilt)..], &data[entropy(&data)..]);
        let image = decode_image(&data).unwrap();
        assert_eq!(image.near, near.max(near_run));
        assert_eq!(image.samples, expected.samples);
        assert_eq!(jpegls::decode(&data, 32, 32).unwrap().0, expected.samples);
        assert!(jpegls::decode_lossless(&data, 32, 32).is_err());
        data[sos + 10] = 1;
        assert!(decode_image(&data).is_err());
    }
}

#[test]
fn hp_transform_uses_frame_precision_across_model_resets() {
    use jpegls::{InterleaveMode, NearChange, PresetParameters};
    for arithmetic in [false, true] {
        let mut opts = EncodeOptions::default();
        opts.interleave_mode = InterleaveMode::Line;
        opts.arithmetic = arithmetic;
        for row in [1, 2] {
            opts.near_changes.push(NearChange {
                row,
                near: 0,
                near_run: 0,
                presets: (row == 2).then_some((
                    PresetParameters {
                        max_value: 127,
                        ..Default::default()
                    },
                    0,
                )),
            });
        }
        let mut bytes = vec![];
        encode_image(&[0; 48], 4, 4, 3, &opts, &mut bytes).unwrap();
        assert_eq!(decode_image(&bytes).unwrap().samples, [0; 48]);
        let sos = bytes.windows(2).position(|w| w == [0xff, 0xda]).unwrap();
        bytes.splice(sos..sos, *b"\xff\xe8\x00\x07mrfx\x01");
        // Coded (0, 0, 0) inverts to (128, 0, 128) even after MAXVAL drops.
        let mut rgb = [128; 48];
        rgb[16..32].fill(0);
        assert_eq!(decode_image(&bytes).unwrap().samples, rgb);

        opts.color_transform = jpegls::ColorTransform::Hp1;
        let mut encoded = Vec::new();
        encode_image(&rgb, 4, 4, 3, &opts, &mut encoded).unwrap();
        assert_eq!(decode_image(&encoded).unwrap().samples, rgb);
        // Black transforms to (128, 0, 128), outside the second strip.
        bytes.clear();
        assert!(encode_image(&[0; 48], 4, 4, 3, &opts, &mut bytes).is_err());
        assert!(bytes.is_empty());
        opts.near_changes[1].presets.as_mut().unwrap().0.max_value = 128;
        bytes.clear();
        encode_image(&[0; 48], 4, 4, 3, &opts, &mut bytes).unwrap();
        assert_eq!(decode_image(&bytes).unwrap().samples, [0; 48]);
    }
}

#[test]
fn marker_fill_preserves_restart_and_floating_parameters() {
    use jpegls::{NearChange, PresetParameters};
    for arithmetic in [false, true] {
        let mut opts = EncodeOptions::default();
        opts.arithmetic = arithmetic;
        opts.defer_height = true;
        opts.restart_interval_rows = 3;
        opts.near_changes.push(NearChange {
            row: 2,
            near: 0,
            near_run: 0,
            presets: Some((
                PresetParameters {
                    reset: 17,
                    ..Default::default()
                },
                if arithmetic { 7 } else { 0 },
            )),
        });
        let samples: Vec<_> = (0..70).map(|i| (i * 109) % 256).collect();
        let mut bytes = vec![];
        encode_image(&samples, 7, 10, 1, &opts, &mut bytes).unwrap();
        for marker in [
            &[255, 208][..],
            &[255, 248, 0, 9, 6],
            &[
                255,
                248,
                0,
                if arithmetic { 15 } else { 13 },
                if arithmetic { 12 } else { 1 },
            ],
            &[255, 220],
        ] {
            let pos = bytes
                .windows(marker.len())
                .position(|w| w == marker)
                .unwrap();
            let mut padded = bytes.clone();
            padded.splice(pos..pos, [255; 5]);
            let decoded = decode_image(&padded)
                .unwrap_or_else(|e| panic!("arithmetic={arithmetic}, marker={marker:?}: {e}"));
            assert_eq!(decoded.samples, samples);
            if marker == [255, 208] {
                padded[pos + 6] = 209;
                assert!(decode_image(&padded).is_err());
            }
        }
    }
}

#[test]
fn shrinking_maxval_after_a_high_flat_row() {
    use jpegls::{NearChange, PresetParameters};
    for (arithmetic, extended_golomb) in [(false, false), (false, true), (true, false)] {
        for max_value in [1, 7, 63] {
            let mut opts = EncodeOptions::default();
            opts.arithmetic = arithmetic;
            opts.extended_golomb = extended_golomb;
            opts.near_changes.push(NearChange {
                row: 2,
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
            let mut samples = vec![255; 16];
            samples.extend((0..16).map(|i| i % (max_value + 1)));
            let mut bytes = vec![];
            encode_image(&samples, 8, 4, 1, &opts, &mut bytes).unwrap();
            assert_eq!(
                decode_image(&bytes).unwrap().samples,
                samples,
                "{arithmetic} {extended_golomb} {max_value}"
            );
        }
    }
}

#[test]
fn maxval_transition_merges_with_fixed_rows_and_respects_restart() {
    use jpegls::{NearChange, PresetParameters};
    let mut opts = EncodeOptions::default();
    opts.near_changes.push(NearChange {
        row: 2,
        near: 0,
        near_run: 0,
        presets: Some((
            PresetParameters {
                max_value: 7,
                ..Default::default()
            },
            0,
        )),
    });
    let input = [255, 255, 255, 255, 7, 6, 5, 4, 3, 2];
    for (ranges, restart, expected) in [(vec![], 0, 1), (vec![0..2, 3..4], 0, 1), (vec![], 2, 0)] {
        opts.fixed_length_rows = ranges;
        opts.restart_interval_rows = restart;
        let mut bytes = vec![];
        encode_image(&input, 2, 5, 1, &opts, &mut bytes).unwrap();
        assert_eq!(decode_image(&bytes).unwrap().samples, input);
        for id in [9, 10] {
            assert_eq!(
                bytes
                    .windows(5)
                    .filter(|w| *w == [255, 248, 0, 7, id])
                    .count(),
                expected
            );
        }
    }
}

#[test]
fn floating_near_can_replace_coding_parameters() {
    use jpegls::{NearChange, PresetParameters};

    // The leading zero rows make the prediction line at the change equal
    // to the initial line of an independently encoded second strip.
    let mut samples = vec![0; 74];
    samples.extend((0..37 * 32u32).map(|i| ((i * 313 + i / 7) % 104) as u16));
    for (id, max) in [(1, 127), (12, 0)] {
        let mut opts = EncodeOptions::default();
        opts.precision = Some(8);
        opts.extended_prediction = true;
        opts.extended_golomb = true;
        opts.near_changes.push(NearChange {
            row: 2,
            near: 1,
            near_run: 1,
            presets: None,
        });
        opts.defer_height = true;
        opts.presets = Some(PresetParameters {
            max_value: 111,
            ..Default::default()
        });
        let mut head = Vec::new();
        encode_image(&samples, 37, 34, 1, &opts, &mut head).unwrap();
        let mut full = opts.clone();
        let mut tail = Vec::new();
        opts.near_changes.clear();
        opts.near = 1;
        opts.defer_height = false;
        opts.presets = Some(PresetParameters {
            max_value: max,
            thresholds: [5, 21, 41],
            reset: 11,
        });
        encode_image(&samples[74..], 37, 32, 1, &opts, &mut tail).unwrap();
        let expected = decode_image(&tail).unwrap();
        let pos = head
            .windows(5)
            .position(|w| w == [0xff, 0xf8, 0, 9, 6])
            .unwrap()
            + 11;
        let dnl = head.windows(2).position(|w| w == [0xff, 0xdc]).unwrap();
        let sos = tail.windows(2).position(|w| w == [0xff, 0xda]).unwrap();
        let lse = tail
            .windows(5)
            .position(|w| w == [0xff, 0xf8, 0, 13, 1])
            .unwrap();
        let mut preset = tail[lse..lse + 15].to_vec();
        if id == 12 {
            preset[3] = 15;
            preset[4] = 12;
            preset.splice(13..13, [0, 6]);
        }
        head.splice(
            pos..dnl,
            preset
                .into_iter()
                .chain(tail[sos + 10..tail.len() - 2].iter().copied()),
        );
        full.near_changes[0].presets = Some((opts.presets.unwrap(), if id == 12 { 6 } else { 0 }));
        let mut actual = Vec::new();
        encode_image(&samples, 37, 34, 1, &full, &mut actual).unwrap();
        assert!(head == actual, "preset {id}");
        let image = decode_image(&head).unwrap();
        assert_eq!(image.near, 1);
        assert_eq!(&image.samples[..74], &[0; 74]);
        assert_eq!(&image.samples[74..], expected.samples);
        for (offset, value) in [(3, 12), (5, 1), (8, 1), (10, 2)] {
            let mut bad = head.clone();
            bad[pos + offset] = value;
            assert!(decode_image(&bad).is_err(), "preset offset {offset}");
        }
        if id == 12 {
            head[pos + 14] = 1;
            assert!(decode_image(&head).is_err());
        }
    }
}

#[test]
fn maxval_applies_to_the_active_strip() {
    use jpegls::{NearChange, PresetParameters};
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.presets = Some(PresetParameters {
        max_value: 31,
        ..Default::default()
    });
    opts.near_changes.push(NearChange {
        row: 1,
        near: 0,
        near_run: 0,
        presets: Some((PresetParameters::default(), 0)),
    });
    for arithmetic in [false, true] {
        opts.arithmetic = arithmetic;
        let samples = [0, 31, 200, 255];
        let mut out = Vec::new();
        encode_image(&samples, 2, 2, 1, &opts, &mut out).unwrap();
        assert_eq!(decode_image(&out).unwrap().samples, samples);
        out.clear();
        assert!(encode_image(&[0, 32, 200, 255], 2, 2, 1, &opts, &mut out).is_err());
        assert!(out.is_empty());
    }
}

#[test]
#[ignore = "requires the ITU-T T.870 Annex I files"]
fn mixed_scan_annex_i_payloads() {
    use jpegls::{EntropyCoding::*, NearChange, ScanExtensions};
    let root = std::path::PathBuf::from(std::env::var_os("T870_FIXTURES").unwrap());
    let pgm = std::fs::read(root.join("TEST8G.PGM")).unwrap();
    let plane = pgm.strip_prefix(b"P5\n256 256\n255\n").unwrap();
    let samples: Vec<_> = plane.repeat(3).into_iter().map(u16::from).collect();
    let mut opts = EncodeOptions::default();
    opts.scan_coding = vec![Golomb, Arithmetic, Golomb];
    opts.scan_extensions = vec![ScanExtensions::default(); 3];
    opts.scan_extensions[0].fixed_length_rows.push(64..128);
    opts.scan_extensions[2].near_changes.push(NearChange {
        row: 128,
        near: 3,
        near_run: 2,
        presets: None,
    });
    let mut encoded = vec![];
    encode_image(&samples, 256, 256, 3, &opts, &mut encoded).unwrap();
    annex_i::check_incremental(&samples, &opts, &encoded);

    // Retain the reference entropy data including all floating markers.
    let mut expected = vec![
        0xff, 0xd8, 0xff, 0xf9, 0, 17, 8, 1, 0, 1, 0, 3, 1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0,
    ];
    let mut reconstructed = Vec::new();
    for (id, name) in [(1, "T8IFL.JLS"), (2, "T8A.JLS"), (3, "T8IRS.JLS")] {
        let data = std::fs::read(root.join(name)).unwrap();
        reconstructed.extend(decode_image(&data).unwrap().samples);
        let start = data.windows(2).position(|v| v == [0xff, 0xda]).unwrap();
        let mut scan = data[start..].strip_suffix(&[0xff, 0xd9]).unwrap().to_vec();
        scan[5] = id;
        if id != 1 {
            expected.extend([0xff, 0xf8, 0, 4, 5, if id == 2 { 2 } else { 0 }]);
        }
        expected.extend(scan);
    }
    expected.extend([0xff, 0xd9]);
    assert!(encoded == expected);
    let decoded = jpegls::decode_sampled_image(&expected).unwrap();
    assert_eq!(decoded.scan_extensions, opts.scan_extensions);
    assert_eq!(decoded.near, 3);
    assert!(decoded.samples == reconstructed);
}

#[test]
fn scan_specific_extensions() {
    use jpegls::{EntropyCoding::*, NearChange, ScanExtensions};
    let mut opts = EncodeOptions::default();
    opts.scan_coding = vec![Arithmetic, ExtendedGolomb, Arithmetic];
    opts.scan_extensions = vec![ScanExtensions::default(); 3];
    opts.scan_extensions[0].fourth_threshold = 42;
    opts.scan_extensions[0].near_changes.push(NearChange {
        row: 2,
        near: 0,
        near_run: 8,
        presets: None,
    });
    opts.scan_extensions[1].fixed_length_rows.push(0..2);
    assert!(opts.is_lossless());
    let samples: Vec<_> = (0..3 * 17 * 9).map(|i| (i * 31 % 256) as u16).collect();
    let mut bytes = vec![];
    encode_image(&samples, 17, 9, 3, &opts, &mut bytes).unwrap();
    let decoded = jpegls::decode_sampled_image(&bytes).unwrap();
    assert_eq!(decoded.scan_extensions, opts.scan_extensions);
    let mut recovered = EncodeOptions::default();
    recovered.scans = decoded.scans;
    recovered.scan_coding = decoded.scan_coding;
    recovered.scan_parameters = decoded.scan_parameters;
    recovered.scan_extensions = decoded.scan_extensions;
    let mut rebuilt = Vec::new();
    encode_image(&decoded.samples, 17, 9, 3, &recovered, &mut rebuilt).unwrap();
    assert_eq!(rebuilt, bytes);
    assert_eq!(decoded.samples, samples);
    assert_eq!(decoded.near, 0);
    assert!(bytes.windows(5).any(|s| s == [0xff, 0xf8, 0, 15, 12]));
    assert!(bytes.windows(5).any(|s| s == [0xff, 0xf8, 0, 13, 1]));
    bytes.clear();
    opts.scan_extensions[2].fixed_length_rows.push(0..1);
    assert!(encode_image(&samples, 17, 9, 3, &opts, &mut bytes).is_err());
    opts.scan_extensions[2].fixed_length_rows.clear();
    opts.scan_extensions[1].fourth_threshold = 42;
    assert!(encode_image(&samples, 17, 9, 3, &opts, &mut bytes).is_err());
    opts.scan_extensions[1].fourth_threshold = 0;
    opts.fourth_threshold = 5;
    assert!(encode_image(&samples, 17, 9, 3, &opts, &mut bytes).is_err());
    opts.fourth_threshold = 0;
    opts.scan_extensions.pop();
    assert!(encode_image(&samples, 17, 9, 3, &opts, &mut bytes).is_err());
    assert!(bytes.is_empty());
}

#[test]
fn scan_local_sample_ranges() {
    use jpegls::{NearChange, PresetParameters, ScanExtensions};
    let mut opts = EncodeOptions::default();
    opts.scan_extensions = vec![ScanExtensions::default(); 2];
    let mut samples = [255; 16];
    samples[4..8].fill(7);
    let change = |max_value| NearChange {
        row: 2,
        near: 0,
        near_run: 0,
        presets: Some((
            PresetParameters {
                max_value,
                ..Default::default()
            },
            0,
        )),
    };
    opts.scan_extensions[0].near_changes.push(change(7));
    opts.scan_extensions[1].near_changes.push(change(1023));
    let mut encoded = vec![];
    encode_image(&samples, 2, 4, 2, &opts, &mut encoded).unwrap();
    let image = jpegls::decode_sampled_image(&encoded).unwrap();
    // The writer used one fixed-length row to restart prediction at the lower MAXVAL.
    opts.scan_extensions[0].fixed_length_rows.push(2..3);
    assert_eq!(image.scan_extensions, opts.scan_extensions);
    assert_eq!(image.bits_per_sample, 10);
    assert_eq!(image.samples, samples);
    encoded.clear();
    samples[4] = 8;
    assert!(encode_image(&samples, 2, 4, 2, &opts, &mut encoded).is_err());
    assert!(encoded.is_empty());
}

#[test]
fn fixed_length_before_sos_ends_inside_scan() {
    let mut opts = EncodeOptions::default();
    opts.scan_extensions = vec![jpegls::ScanExtensions::default(); 2];
    opts.scan_extensions[0].fixed_length_rows.push(0..2);
    let samples: Vec<_> = (0..64).map(|i| i * 3).collect();
    let mut data = Vec::new();
    encode_image(&samples, 8, 4, 2, &opts, &mut data).unwrap();
    // T.870 G.1.2.5 allows the start marker before the scan header.
    let sos = data.windows(2).position(|s| s == [255, 218]).unwrap();
    assert_eq!(&data[sos + 10..sos + 15], &[255, 248, 0, 7, 9]);
    data[sos..sos + 19].rotate_right(9);
    let decoded = jpegls::decode_sampled_image(&data).unwrap();
    assert_eq!(decoded.scan_extensions, opts.scan_extensions);
    assert_eq!(decoded.samples, samples);
}

#[test]
fn fixed_length_through_scan_end() {
    let mut opts = EncodeOptions::default();
    opts.fixed_length_rows.push(1..4);
    let samples: Vec<_> = (0..32).map(|v| v * 5).collect();
    let mut data = vec![];
    encode_image(&samples, 8, 4, 1, &opts, &mut data).unwrap();
    let end = data.len() - 11;
    assert_eq!(&data[end..end + 5], &[255, 248, 0, 7, 10]);
    data.drain(end..end + 9);
    let decoded = jpegls::decode_sampled_image(&data).unwrap();
    assert_eq!(
        decoded.scan_extensions[0].fixed_length_rows,
        opts.fixed_length_rows
    );
    assert_eq!(decoded.samples, samples);
}

#[test]
fn initial_run_bounds_follow_scan_coding() {
    use jpegls::{decode_sampled_image, EntropyCoding::*, ScanExtensions};
    let samples: Vec<u16> = (0..32 * 8).map(|i| ((i / 7) * 13 % 256) as u16).collect();
    let mut opts = EncodeOptions::default();
    opts.scan_coding = vec![Arithmetic, Golomb, ExtendedGolomb];
    opts.scan_extensions = vec![ScanExtensions::default(); 3];
    opts.scan_extensions[0].initial_near_run = Some(255);
    opts.scan_extensions[0].fourth_threshold = 42;
    opts.scan_extensions[0].start_extended_prediction = true;
    assert!(opts.is_lossless());
    let mut data = vec![];
    encode_image(&samples.repeat(3), 32, 8, 3, &opts, &mut data).unwrap();
    let decoded = decode_sampled_image(&data).unwrap();
    assert_eq!(decoded.samples, samples.repeat(3));
    assert_eq!(decoded.scan_extensions, opts.scan_extensions);
    assert_eq!(decoded.near, 0);
    opts.scan_extensions[1].initial_near_run = Some(3);
    assert_eq!(opts.max_near(), 3);
    data.clear();
    encode_image(&samples.repeat(3), 32, 8, 3, &opts, &mut data).unwrap();
    let decoded = decode_sampled_image(&data).unwrap();
    assert_eq!(decoded.scan_extensions, opts.scan_extensions);
    assert_eq!(decoded.near, 3);
    assert_eq!(&decoded.samples[..256], samples);
    assert_eq!(&decoded.samples[512..], samples);
    assert!(samples
        .iter()
        .zip(&decoded.samples[256..512])
        .all(|(a, b)| a.abs_diff(*b) <= 3));
    opts.scan_extensions[1].initial_near_run = Some(128);
    data.clear();
    assert!(encode_image(&samples.repeat(3), 32, 8, 3, &opts, &mut data).is_err());
    assert!(data.is_empty());
}

#[test]
fn initial_run_marker_restores_custom_thresholds() {
    use jpegls::{decode_sampled_image, PresetParameters, ScanExtensions};
    let samples: Vec<u16> = (0..1024).map(|i| ((i / 5) * 91 % 256) as u16).collect();
    for (near, run) in [(0, 2), (3, 0), (1, 1)] {
        let mut opts = EncodeOptions::default();
        opts.near = near;
        opts.presets = Some(PresetParameters {
            thresholds: [7, 12, 33],
            ..Default::default()
        });
        opts.scan_extensions = vec![ScanExtensions {
            initial_near_run: Some(run),
            ..Default::default()
        }];
        opts.restart_interval_rows = 4;
        opts.scan_extensions[0].start_extended_prediction = true;
        let mut data = vec![];
        encode_image(&samples, 32, 32, 1, &opts, &mut data).unwrap();
        assert!(data
            .windows(16)
            .any(|s| s == [255, 248, 0, 9, 6, near, run, 0, 0, 0, 0, 255, 248, 0, 13, 1]));
        let image = decode_sampled_image(&data).unwrap();
        assert_eq!(image.scan_extensions, opts.scan_extensions);
        assert_eq!(image.scan_parameters[0].presets, opts.presets.unwrap());
        assert_eq!(image.near, opts.max_near());
        assert!(jpegls::decode_lossless(&data, 32, 32).is_err());
        assert!(samples
            .iter()
            .zip(&image.samples)
            .all(|(a, b)| a.abs_diff(*b) <= u16::from(image.near)));
    }
}

#[test]
fn prediction_starts_at_selected_scan() {
    use jpegls::{EntropyCoding::*, NearChange, ScanExtensions};
    let input: Vec<_> = (0..17 * 9 * 4)
        .map(|i| ((i * 3917 + i / 9) % 65536) as u16)
        .collect();
    for first in 0..4 {
        let mut opts = EncodeOptions::default();
        opts.scan_coding = vec![Golomb, Arithmetic, ExtendedGolomb, Arithmetic];
        opts.restart_interval_rows = 3;
        opts.scan_extensions = vec![ScanExtensions::default(); 4];
        opts.scan_extensions[first].start_extended_prediction = true;
        for ext in &mut opts.scan_extensions {
            ext.near_changes.push(NearChange {
                row: 4,
                near: 0,
                near_run: 0,
                presets: None,
            });
        }
        let mut bytes = Vec::new();
        encode_image(&input, 17, 9, 4, &opts, &mut bytes).unwrap();
        let markers: Vec<_> = bytes
            .windows(5)
            .enumerate()
            .filter_map(|(i, s)| (s == [255, 248, 0, 3, 8]).then_some(i))
            .collect();
        assert_eq!(markers.len(), 1);
        assert_eq!(
            bytes[..markers[0]]
                .windows(2)
                .filter(|s| *s == [255, 218])
                .count(),
            first
        );
        let decoded = jpegls::decode_sampled_image(&bytes).unwrap();
        assert_eq!(decoded.scan_extensions, opts.scan_extensions);
        assert_eq!(decoded.samples, input);
    }
}

#[test]
#[ignore = "requires ITU T.870 Annex I test images"]
fn prediction_transition_annex_i() {
    use jpegls::{EntropyCoding::*, ScanExtensions};
    let root = std::path::PathBuf::from(std::env::var_os("T870_FIXTURES").unwrap());
    let pgm = std::fs::read(root.join("TEST8G.PGM")).unwrap();
    let plane = pgm.strip_prefix(b"P5\n256 256\n255\n").unwrap();
    let samples: Vec<_> = plane.repeat(3).into_iter().map(u16::from).collect();
    let mut opts = EncodeOptions::default();
    opts.scan_coding = vec![Arithmetic, Golomb, Arithmetic];
    opts.scan_extensions = vec![ScanExtensions::default(); 3];
    opts.scan_extensions[1].start_extended_prediction = true;
    // Three independent reference scans with a single prediction marker
    // before the second scan. The third inherits it across a coder change.
    let mut expected = vec![
        255, 216, 255, 249, 0, 17, 8, 1, 0, 1, 0, 3, 1, 17, 0, 2, 17, 0, 3, 17, 0,
    ];
    for (id, name) in [(1, "T8A.JLS"), (2, "T8IEP.JLS"), (3, "T8AEP.JLS")] {
        let data = std::fs::read(root.join(name)).unwrap();
        let start = data.windows(2).position(|s| s == [255, 218]).unwrap();
        let mut scan = data[start..].strip_suffix(&[255, 217]).unwrap().to_vec();
        scan[5] = id;
        expected.extend([255, 248, 0, 4, 5, if id == 2 { 0 } else { 2 }]);
        if id == 2 {
            expected.extend([255, 248, 0, 3, 8]);
        }
        expected.extend(scan);
    }
    expected.extend([255, 217]);
    let decoded = jpegls::decode_sampled_image(&expected).unwrap();
    assert_eq!(decoded.scan_extensions, opts.scan_extensions);
    assert!(decoded.samples == samples);
    let mut encoded = vec![];
    encode_image(&samples, 256, 256, 3, &opts, &mut encoded).unwrap();
    annex_i::check_incremental(&samples, &opts, &encoded);
    assert!(encoded == expected);
}
