#![cfg(feature = "encode")]
use jpegls::{
    decode_image, decode_image_with_options, encode_image, CodecError, DecodeImageOptions,
    EncodeOptions,
};

fn rgb() -> (Vec<u8>, Vec<u16>) {
    let pixels: Vec<u16> = (0..48).map(|i| (i * 5) as u16).collect();
    let mut stream = Vec::new();
    encode_image(&pixels, 4, 4, 3, &EncodeOptions::default(), &mut stream).unwrap();
    (stream, pixels)
}

#[test]
fn standalone_grayscale_checks_layout_and_inferred_size_before_decoding() {
    let (rgb, _) = rgb();
    assert!(matches!(
        jpegls::decode_standalone(&rgb, 0, 0),
        Err(CodecError::Unsupported(_))
    ));
    let mut data = Vec::new();
    jpegls::encode(&[1], 1, 1, &mut data).unwrap();
    assert_eq!(
        jpegls::decode_standalone(&data, 0, 0).unwrap(),
        (vec![1], 1, 1)
    );
    // SOF55 height and width require more than the default 64 MiB.
    data[7..9].copy_from_slice(&4097u16.to_be_bytes());
    data[9..11].copy_from_slice(&8192u16.to_be_bytes());
    for (w, h) in [(0, 0), (8192, 0), (0, 4097)] {
        assert!(matches!(
            jpegls::decode_standalone(&data, w, h),
            Err(CodecError::InvalidData(message)) if message.contains("limit is 67108864")
        ));
    }
}

fn scans(stream: &[u8]) -> Vec<usize> {
    stream
        .windows(2)
        .enumerate()
        .filter_map(|(i, b)| (b == [0xff, 0xda]).then_some(i))
        .collect()
}

#[test]
fn rgb_selectors_are_distinct_and_unknown_or_duplicate_selectors_fail() {
    let (stream, pixels) = rgb();
    let sos = scans(&stream);
    assert_eq!(sos.len(), 3);
    for (i, &offset) in sos.iter().enumerate() {
        assert_eq!(stream[offset + 5], (i + 1) as u8);
    }
    assert_eq!(decode_image(&stream).unwrap().samples, pixels);
    for selector in [1, 99] {
        let mut bad = stream.clone();
        bad[sos[1] + 5] = selector;
        assert!(matches!(
            decode_image(&bad),
            Err(CodecError::InvalidData(_))
        ));
    }
}

#[test]
fn reordered_scans_are_returned_in_frame_component_order() {
    let (stream, pixels) = rgb();
    let sos = scans(&stream);
    let mut reordered = stream[..sos[0]].to_vec();
    reordered.extend_from_slice(&stream[sos[2]..stream.len() - 2]);
    reordered.extend_from_slice(&stream[sos[0]..sos[1]]);
    reordered.extend_from_slice(&stream[sos[1]..sos[2]]);
    reordered.extend_from_slice(&[0xff, 0xd9]);
    assert_eq!(decode_image(&reordered).unwrap().samples, pixels);
}

#[test]
fn component_ids_need_not_start_at_one_but_must_be_unique() {
    let (mut stream, pixels) = rgb();
    let sof = stream.windows(2).position(|b| b == [0xff, 0xf7]).unwrap();
    let sos = scans(&stream);
    for (i, id) in [7, 0, 42].into_iter().enumerate() {
        stream[sof + 10 + 3 * i] = id;
        stream[sos[i] + 5] = id;
    }
    assert_eq!(decode_image(&stream).unwrap().samples, pixels);
    stream[sof + 13] = 7;
    assert!(matches!(
        decode_image(&stream),
        Err(CodecError::InvalidData(_))
    ));
}

#[test]
fn output_budget_counts_every_component_and_accepts_exact_boundary() {
    let (stream, pixels) = rgb();
    for limit in [0, 32, 95] {
        let err = decode_image_with_options(
            &stream,
            &DecodeImageOptions {
                max_decoded_bytes: limit,
            },
        )
        .unwrap_err();
        assert!(matches!(err, CodecError::InvalidData(ref message) if message.contains("limit")));
    }
    assert_eq!(
        decode_image_with_options(
            &stream,
            &DecodeImageOptions {
                max_decoded_bytes: 96
            }
        )
        .unwrap()
        .samples,
        pixels
    );
}

#[test]
fn tiny_stream_with_large_geometry_hits_budget_before_entropy_decode() {
    let (mut stream, _) = rgb();
    let sof = stream.windows(2).position(|b| b == [0xff, 0xf7]).unwrap();
    stream[sof + 5..sof + 7].copy_from_slice(&8192u16.to_be_bytes());
    stream[sof + 7..sof + 9].copy_from_slice(&8192u16.to_be_bytes());
    assert!(stream.len() < 512);
    assert!(
        matches!(decode_image(&stream), Err(CodecError::InvalidData(ref m)) if m.contains("limit"))
    );
}

#[test]
fn empty_component_list_fails_before_writing() {
    let mut output = Vec::new();
    assert!(matches!(
        encode_image(&[], 1, 1, 0, &EncodeOptions::default(), &mut output),
        Err(CodecError::InvalidParameter {
            name: "components",
            ..
        })
    ));
    assert!(output.is_empty());
}

#[test]
fn multi_component_scans_preserve_planes_and_boundaries() {
    use jpegls::InterleaveMode::*;
    for components in [2, 4, 5, 6, 9, 255u8] {
        let src: Vec<u16> = (0..usize::from(components) * 7 * 5)
            .map(|i| if i % 11 < 6 { 0 } else { (i * 2317) as u16 })
            .collect();
        for mode in [Planar, Line, Sample] {
            let mut opts = EncodeOptions::default();
            opts.interleave_mode = mode;
            opts.restart_interval_rows = 2;
            let mut data = Vec::new();
            encode_image(&src, 7, 5, components, &opts, &mut data).unwrap();
            let decoded = decode_image(&data).unwrap();
            assert_eq!(decoded.components, components);
            assert_eq!(decoded.interleave_mode, mode as u8);
            assert!(decoded.samples == src);
            assert!(jpegls::decode(&data, 7, 5).is_err());
            if components == 5 {
                let offsets = scans(&data);
                assert!(decode_image(&data[..offsets[1]]).is_err());
                data[offsets[1] + 5] = data[offsets[0] + 5];
                assert!(decode_image(&data).is_err());
            }
        }
    }
}

#[test]
fn malformed_sof_and_sos_lengths_fail_in_both_entry_points() {
    let mut stream = Vec::new();
    encode_image(&[0; 16], 4, 4, 1, &EncodeOptions::default(), &mut stream).unwrap();
    for marker in [0xf7, 0xda] {
        let offset = stream.windows(2).position(|b| b == [0xff, marker]).unwrap();
        let valid = stream[offset + 3];
        for length in [2, 5, valid - 1, valid + 1] {
            let mut bad = stream.clone();
            bad[offset + 3] = length;
            assert!(matches!(
                decode_image(&bad),
                Err(CodecError::InvalidData(_))
            ));
            assert!(matches!(
                jpegls::decode(&bad, 4, 4),
                Err(CodecError::InvalidData(_))
            ));
        }
    }
}

#[test]
fn interleaved_runs_and_interruptions() {
    use jpegls::InterleaveMode;
    for mode in [InterleaveMode::Line, InterleaveMode::Sample] {
        for precision in [8, 16] {
            let max = if precision == 8 { 255 } else { 65535 };
            let samples: Vec<u16> = (0..3 * 37 * 13)
                .map(|i| {
                    if i % 79 < 63 {
                        0
                    } else if i % 11 == 0 {
                        max
                    } else {
                        (i * 73) as u16 & max
                    }
                })
                .collect();
            for near in [0, 3] {
                let mut opts = EncodeOptions::default();
                opts.precision = Some(precision);
                opts.near = near;
                opts.interleave_mode = mode;
                let mut bytes = Vec::new();
                encode_image(&samples, 37, 13, 3, &opts, &mut bytes).unwrap();
                let img = decode_image(&bytes).unwrap();
                assert_eq!(img.interleave_mode, mode as u8);
                assert!(img
                    .samples
                    .iter()
                    .zip(&samples)
                    .all(|(a, b)| a.abs_diff(*b) <= u16::from(near)));
                assert!(decode_image(&bytes[..bytes.len() / 2]).is_err());
                let sos = scans(&bytes)[0];
                bytes[sos + 7] = bytes[sos + 5];
                assert!(decode_image(&bytes).is_err());
            }
        }
    }
}

#[test]
fn restart_index_is_checked_and_prediction_resets() {
    let samples: Vec<_> = (0..17 * 34).map(|v| v % 251).collect();
    let mut opts = EncodeOptions::default();
    opts.restart_interval_rows = 3;
    let mut bytes = Vec::new();
    jpegls::encode_with_options(&samples, 17, 34, &opts, &mut bytes).unwrap();
    assert_eq!(jpegls::decode(&bytes, 17, 34).unwrap().0, samples);
    let p = bytes.windows(2).position(|w| w == [0xff, 0xd0]).unwrap();
    bytes[p + 1] = 0xd1;
    assert!(decode_image(&bytes).is_err());
    assert!(jpegls::decode(&bytes, 17, 34).is_err());
}

#[test]
fn hp_transforms_preserve_full_range_rgb() {
    use jpegls::{ColorTransform, InterleaveMode};
    let samples: Vec<u16> = (0..(13 * 17 * 3))
        .map(|i| match i % 5 {
            0 => 0,
            1 => u16::MAX,
            _ => (i * 3917) as u16,
        })
        .collect();
    for transform in [
        ColorTransform::Hp1,
        ColorTransform::Hp2,
        ColorTransform::Hp3,
    ] {
        for mode in [InterleaveMode::Line, InterleaveMode::Sample] {
            let mut opts = EncodeOptions::default();
            opts.precision = Some(16);
            opts.color_transform = transform;
            opts.component_ids = b"RGB".to_vec();
            opts.interleave_mode = mode;
            opts.restart_interval_rows = 4;
            let mut bytes = Vec::new();
            encode_image(&samples, 13, 17, 3, &opts, &mut bytes).unwrap();
            assert_eq!(decode_image(&bytes).unwrap().samples, samples);
            let native = jpegls::decode_sampled_image(&bytes).unwrap();
            assert_eq!(native.component_ids, b"RGB");
            assert_eq!(native.color_transform, transform);
            assert_eq!(native.samples, samples);
            let pos = bytes.windows(4).position(|v| v == b"mrfx").unwrap();
            bytes[pos + 4] = 4;
            assert!(decode_image(&bytes).is_err());
            opts.near = 1;
            assert!(encode_image(&samples, 13, 17, 3, &opts, &mut Vec::new()).is_err());
        }
    }
}

#[test]
fn extended_dimensions_are_bounded_and_may_precede_sof() {
    let samples: Vec<_> = (0..65537u32).map(|i| (i % 251) as u16).collect();
    for (w, h) in [(65537, 1), (1, 65537)] {
        let mut stream = Vec::new();
        jpegls::encode(&samples, w, h, &mut stream).unwrap();
        let lse = stream.windows(2).position(|m| m == [255, 248]).unwrap();
        assert_eq!(&stream[lse + 2..lse + 6], &[0, 12, 4, 4]);
        let decoded = decode_image(&stream).unwrap();
        assert_eq!((decoded.width, decoded.height), (w, h));
        assert!(decoded.samples == samples);
        let mut shorter = stream.clone();
        let mut fields = vec![0, 10, 4, 3];
        fields.extend_from_slice(&h.to_be_bytes()[1..]);
        fields.extend_from_slice(&w.to_be_bytes()[1..]);
        shorter.splice(lse + 2..lse + 14, fields);
        assert!(jpegls::decode(&shorter, w, h).unwrap().0 == samples);
        let mut before = stream.clone();
        before[2..lse + 14].rotate_right(14);
        assert!(decode_image(&before).unwrap().samples == samples);
        for invalid in [0, 1, 2, 3, 5] {
            let mut bad = stream.clone();
            bad[lse + 5] = invalid;
            assert!(decode_image(&bad).is_err());
        }
        stream[lse + 10..lse + 14].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(decode_image(&stream).is_err());
    }
}

#[test]
fn extended_dimensions_cannot_redefine_the_frame() {
    let mut stream = Vec::new();
    jpegls::encode(&[0; 6], 3, 2, &mut stream).unwrap();
    let start = scans(&stream)[0];
    let marker = [0xff, 0xf8, 0, 8, 4, 2, 0, 2, 0, 3];
    stream.splice(start..start, marker);
    assert!(decode_image(&stream).is_err());
    stream[7..11].fill(0);
    assert_eq!(decode_image(&stream).unwrap().samples, [0; 6]);
    stream.splice(start..start, marker);
    assert!(decode_image(&stream).is_err());
}

#[test]
fn sampled_planes_round_up_and_discard_final_mcu_padding() {
    use jpegls::{decode_sampled_image_with_options, encode_sampled_image, InterleaveMode};
    // Reference frame 13x11. The smallest plane comes first to exercise
    // in-place expansion when subsequent planes move to higher offsets.
    let factors = [(1, 1), (3, 4), (2, 3)];
    let geometry = [(5, 3), (13, 11), (9, 9)];
    let count = 5 * 3 + 13 * 11 + 9 * 9;
    let samples: Vec<u16> = (0..count)
        .map(|i| {
            if i % 15 < 8 {
                0
            } else {
                (i * 1291 % 4096) as u16
            }
        })
        .collect();
    for mode in [InterleaveMode::Planar, InterleaveMode::Line] {
        for near in [0, 3] {
            let mut opts = EncodeOptions::default();
            opts.near = near;
            opts.precision = Some(12);
            opts.interleave_mode = mode;
            opts.restart_interval_rows = 2;
            opts.defer_height = near != 0;
            let mut bytes = vec![];
            encode_sampled_image(&samples, 13, 11, &factors, &opts, &mut bytes).unwrap();
            let mut limit = DecodeImageOptions {
                max_decoded_bytes: 2 * count,
            };
            let native = decode_sampled_image_with_options(&bytes, &limit).unwrap();
            assert_eq!(native.samples.len(), count);
            assert!(native
                .samples
                .iter()
                .zip(&samples)
                .all(|(a, b)| a.abs_diff(*b) <= u16::from(near)));
            assert!(decode_image_with_options(&bytes, &limit).is_err());
            limit.max_decoded_bytes -= 1;
            assert!(decode_sampled_image_with_options(&bytes, &limit).is_err());
            let full = decode_image(&bytes).unwrap();
            assert_eq!(full.samples.len(), 13 * 11 * 3);
            for (i, p) in native.planes.iter().enumerate() {
                assert_eq!((p.width, p.height), geometry[i]);
                for y in 0..11 {
                    for x in 0..13 {
                        let src = p.offset
                            + (y * usize::from(factors[i].1) / 4) * p.width
                            + x * usize::from(factors[i].0) / 3;
                        assert_eq!(full.samples[i * 13 * 11 + y * 13 + x], native.samples[src]);
                    }
                }
            }
        }
    }
}

#[test]
fn invalid_sampling_fails_before_writing() {
    use jpegls::{encode_sampled_image, ColorTransform, InterleaveMode};
    let mut opts = EncodeOptions::default();
    let mut bytes = Vec::new();
    for bad in [(0, 1), (5, 1), (2, 0), (2, 5)] {
        assert!(encode_sampled_image(&[0; 4], 2, 2, &[bad], &opts, &mut bytes).is_err());
    }
    let sampling = [(2, 2), (1, 1), (1, 1)];
    opts.interleave_mode = InterleaveMode::Sample;
    assert!(encode_sampled_image(&[0; 6], 2, 2, &sampling, &opts, &mut bytes).is_err());
    opts.interleave_mode = InterleaveMode::Line;
    opts.color_transform = ColorTransform::Hp1;
    assert!(encode_sampled_image(&[0; 6], 2, 2, &sampling, &opts, &mut bytes).is_err());
    assert!(bytes.is_empty());
    opts.color_transform = ColorTransform::None;
    encode_sampled_image(&[0; 6], 2, 2, &sampling, &opts, &mut bytes).unwrap();
    let sos = scans(&bytes)[0];
    bytes[sos + 12] = 2;
    assert!(decode_image(&bytes).is_err());
}

#[test]
fn custom_presets_survive_restarts() {
    let mut opts = EncodeOptions::default();
    opts.presets = Some(jpegls::PresetParameters {
        max_value: 3000,
        thresholds: [12, 25, 120],
        reset: 31,
    });
    opts.restart_interval_rows = 3;
    let source: Vec<u16> = (0..2048).map(|i| ((i * 127) % 3001) as u16).collect();
    for near in [0, 2] {
        opts.near = near;
        let mut encoded = Vec::new();
        encode_image(&source, 64, 32, 1, &opts, &mut encoded).unwrap();
        let image = decode_image(&encoded).unwrap();
        assert_eq!(image.bits_per_sample, 12);
        assert_eq!(image.samples.len(), source.len());
        assert!(image
            .samples
            .iter()
            .zip(&source)
            .all(|(&a, &b)| a <= 3000 && a.abs_diff(b) <= u16::from(near)));
    }
}

#[test]
fn invalid_presets_fail_before_output() {
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.near = 1;
    for (max_value, thresholds, reset) in [
        (256, [0; 3], 64),
        (199, [0; 3], 64),
        (255, [1, 3, 4], 64),
        (255, [10, 9, 12], 64),
        (255, [0; 3], 2),
        (255, [0; 3], 256),
    ] {
        opts.presets = Some(jpegls::PresetParameters {
            max_value,
            thresholds,
            reset,
        });
        let mut encoded = Vec::new();
        assert!(encode_image(&[200], 1, 1, 1, &opts, &mut encoded).is_err());
        assert!(encoded.is_empty());
    }
    opts.near = 0;
    opts.profile = jpegls::Profile::LegacyGo;
    opts.presets = Some(jpegls::PresetParameters::default());
    let mut encoded = Vec::new();
    assert!(jpegls::encode_with_options(&[200], 1, 1, &opts, &mut encoded).is_err());
    assert!(encoded.is_empty());
}

#[test]
fn dnl_after_first_scan_preserves_all_entropy_bytes() {
    use jpegls::InterleaveMode::*;
    for (channels, mode) in [
        (1, Planar),
        (3, Planar),
        (3, Line),
        (3, Sample),
        (5, Line),
        (5, Sample),
    ] {
        let pixels: Vec<_> = (0..13 * 17 * u32::from(channels))
            .map(|i| (i * 2129) as u16)
            .collect();
        let mut opts = EncodeOptions::default();
        opts.interleave_mode = mode;
        opts.restart_interval_rows = 2;
        opts.near = 3;
        let mut plain = Vec::new();
        encode_image(&pixels, 13, 17, channels, &opts, &mut plain).unwrap();
        let expected = decode_image(&plain).unwrap();
        let end = scans(&plain).get(1).copied().unwrap_or(plain.len() - 2);
        plain[7..9].fill(0);
        plain.splice(end..end, [0xff, 0xdc, 0, 4, 0, 17]);
        opts.defer_height = true;
        let mut stream = Vec::new();
        encode_image(&pixels, 13, 17, channels, &opts, &mut stream).unwrap();
        assert_eq!(stream, plain);
        assert_eq!(decode_image(&stream).unwrap(), expected);
        stream.insert(end, 0xff);
        assert_eq!(decode_image(&stream).unwrap(), expected);
        if channels == 1 {
            assert_eq!(jpegls::decode(&stream, 13, 17).unwrap().0, expected.samples);
            assert!(jpegls::decode(&stream, 13, 16).is_err());
        }
    }
}

#[test]
fn dnl_extended_lengths_and_limits() {
    let mut opts = EncodeOptions::default();
    opts.defer_height = true;
    for (w, h) in [(1, 65537), (65537, 1)] {
        let mut stream = Vec::new();
        let samples = vec![43; 65537];
        jpegls::encode_with_options(&samples, w, h, &opts, &mut stream).unwrap();
        let dnl = stream.windows(2).position(|p| p == [0xff, 0xdc]).unwrap();
        assert_eq!(stream[dnl + 3], if h > 65535 { 5 } else { 4 });
        assert!(jpegls::decode(&stream, w, h).unwrap().0 == samples);
        let mut fields = vec![0, 6];
        fields.extend_from_slice(&h.to_be_bytes());
        stream.splice(dnl + 2..stream.len() - 2, fields);
        assert!(decode_image(&stream).unwrap().samples == samples);
        assert!(decode_image_with_options(
            &stream,
            &DecodeImageOptions {
                max_decoded_bytes: 131073
            }
        )
        .is_err());
        stream[dnl + 4..dnl + 8].fill(255);
        assert!(decode_image(&stream).is_err());
    }
}

#[test]
fn misplaced_or_inconsistent_dnl_is_rejected() {
    let (stream, _) = rgb();
    let sos = scans(&stream);
    let dnl = [255, 220, 0, 4, 0, 4];
    for pos in [sos[0], sos[1], sos[2], stream.len() - 2] {
        let mut bad = stream.clone();
        bad.splice(pos..pos, dnl);
        assert!(decode_image(&bad).is_err());
        bad[7..9].fill(0);
        if pos == sos[1] {
            assert!(decode_image(&bad).is_ok());
            bad.splice(pos..pos, dnl);
        }
        assert!(decode_image(&bad).is_err());
    }
    let mut missing = stream;
    missing[7..9].fill(0);
    assert!(decode_image(&missing).is_err());
    for marker in [
        &[255, 220, 0, 4, 0, 0][..],
        &[255, 220, 0, 4, 0, 3],
        &[255, 220, 0, 4, 0, 5],
        &[255, 220, 0, 3, 4],
        &[255, 220, 0, 7, 0, 0, 0, 0, 4],
        &[7, 255, 220, 0, 4, 0, 4],
    ] {
        let mut bad = missing.clone();
        bad.splice(sos[1]..sos[1], marker.iter().copied());
        assert!(decode_image(&bad).is_err(), "{marker:?}");
    }
    let mut opts = EncodeOptions::default();
    opts.defer_height = true;
    opts.profile = jpegls::Profile::LegacyGo;
    let mut out = Vec::new();
    assert!(jpegls::encode_with_options(&[3], 1, 1, &opts, &mut out).is_err());
    assert!(out.is_empty());
}

#[test]
fn mixed_scans_preserve_component_order_and_individual_bounds() {
    use jpegls::{decode_sampled_image, InterleaveMode::*, ScanSpec};
    let mut opts = EncodeOptions::default();
    opts.precision = Some(12);
    opts.near = 99;
    opts.restart_interval_rows = 2;
    opts.defer_height = true;
    opts.scans = vec![
        ScanSpec {
            point_transform: 0,
            components: vec![4],
            interleave_mode: Planar,
            near: 0,
        },
        ScanSpec {
            point_transform: 0,
            components: vec![2, 0, 3],
            interleave_mode: Sample,
            near: 5,
        },
        ScanSpec {
            point_transform: 0,
            components: vec![5, 1],
            interleave_mode: Line,
            near: 1,
        },
    ];
    let source: Vec<_> = (0..6 * 17 * 13)
        .map(|i| ((i * 1117 + i / 13) % 4096) as u16)
        .collect();
    for _ in 0..3 {
        let mut data = Vec::new();
        encode_image(&source, 17, 13, 6, &opts, &mut data).unwrap();
        let img = decode_sampled_image(&data).unwrap();
        assert_eq!(img.scans, opts.scans);
        assert_eq!(img.near, 5);
        assert_eq!(img.interleave_mode, opts.scans[0].interleave_mode as u8);
        for scan in &img.scans {
            for &index in &scan.components {
                let start = index * 17 * 13;
                for i in start..start + 17 * 13 {
                    assert!(img.samples[i].abs_diff(source[i]) <= u16::from(scan.near));
                }
            }
        }
        let expanded = decode_image(&data).unwrap();
        assert_eq!(expanded.near, 5);
        assert_eq!(expanded.samples, img.samples);
        opts.scans.rotate_left(1);
    }
}

#[test]
fn sample_interleave_checks_dimensions_within_each_scan() {
    use jpegls::{decode_sampled_image, encode_sampled_image, InterleaveMode::*, ScanSpec};
    let mut opts = EncodeOptions::default();
    opts.scans = vec![
        ScanSpec {
            point_transform: 0,
            components: vec![1, 2],
            interleave_mode: Sample,
            near: 0,
        },
        ScanSpec {
            point_transform: 0,
            components: vec![0],
            interleave_mode: Planar,
            near: 0,
        },
    ];
    let samples: Vec<_> = (0..(5 * 3 + 2 * 3 * 2)).collect();
    let factors = [(2, 2), (1, 1), (1, 1)];
    let mut data = Vec::new();
    encode_sampled_image(&samples, 5, 3, &factors, &opts, &mut data).unwrap();
    let image = decode_sampled_image(&data).unwrap();
    assert_eq!(image.samples, samples);
    assert_eq!(image.scans, opts.scans);
    assert_eq!(decode_image(&data).unwrap().samples.len(), 45);
    let sof = data.windows(2).position(|m| m == [255, 247]).unwrap();
    data[sof + 17] = 0x21;
    assert!(decode_image(&data).is_err());
}

#[test]
fn explicit_scans_fail_before_output_when_invalid() {
    use jpegls::{InterleaveMode::*, ScanSpec};
    let scan = |ids: &[usize], interleave_mode, near| ScanSpec {
        point_transform: 0,
        components: ids.to_vec(),
        interleave_mode,
        near,
    };
    for specs in [
        vec![scan(&[], Planar, 0)],
        vec![scan(&[0, 1], Sample, 0)],
        vec![scan(&[0, 1, 2], Planar, 0)],
        vec![scan(&[0], Line, 0), scan(&[1, 2], Sample, 0)],
        vec![scan(&[0], Planar, 0), scan(&[1, 0], Line, 0)],
        vec![scan(&[0, 1, 3], Sample, 0)],
        vec![scan(&[0], Planar, 0), scan(&[1, 2], Line, 128)],
    ] {
        let mut opts = EncodeOptions::default();
        opts.scans = specs;
        let mut out = Vec::new();
        assert!(encode_image(&[1, 2, 3], 1, 1, 3, &opts, &mut out).is_err());
        assert!(out.is_empty());
    }
}

#[test]
fn deferred_lse_height_can_complete_an_earlier_width() {
    let (mut stream, pixels) = rgb();
    let sos = scans(&stream);
    let initial = [0xff, 0xf8, 0, 8, 4, 2, 0, 0, 0, 4];
    let complete = [0xff, 0xf8, 0, 10, 4, 3, 0, 0, 4, 0, 0, 4];
    stream[7..11].fill(0);
    for pos in [sos[0], sos[1]] {
        let mut valid = stream.clone();
        valid.splice(pos..pos, complete);
        valid.splice(sos[0]..sos[0], initial);
        assert_eq!(decode_image(&valid).unwrap().samples, pixels);
        for (field, value) in [(8, 0), (8, 5), (11, 0), (11, 5)] {
            let mut bad = valid.clone();
            bad[pos + initial.len() + field] = value;
            assert!(decode_image(&bad).is_err());
        }
    }
    for pos in [sos[2], stream.len() - 2] {
        let mut late = stream.clone();
        late.splice(pos..pos, complete);
        late.splice(sos[0]..sos[0], initial);
        assert!(decode_image(&late).is_err());
    }
    // Width must already be known when the first scan begins.
    stream.splice(sos[1]..sos[1], complete);
    assert!(decode_image(&stream).is_err());
    stream[10] = 4;
    assert_eq!(decode_image(&stream).unwrap().samples, pixels);
}

#[test]
fn encode_deferred_lse_height() {
    let mut opts = EncodeOptions::default();
    opts.defer_height_lse = true;
    opts.restart_interval_rows = 3;
    for (w, h, n) in [(1, 65537, 1), (65537, 1, 1), (11, 17, 3)] {
        let samples: Vec<_> = (0..w * h * u32::from(n))
            .map(|i| (i % 251) as u16)
            .collect();
        let mut data = Vec::new();
        encode_image(&samples, w, h, n, &opts, &mut data).unwrap();
        let sos = scans(&data);
        let marker = [0xff, 0xf8, 0, 12, 4, 4];
        let end = sos.get(1).copied().unwrap_or(data.len() - 2);
        assert_eq!(&data[end - 14..end - 8], &marker);
        assert_eq!(&data[end - 8..end - 4], &h.to_be_bytes());
        assert_eq!(&data[end - 4..end], &w.to_be_bytes());
        assert_eq!(&data[7..11], &[0; 4]);
        let initial = data.windows(6).position(|m| m == marker).unwrap();
        assert!(initial < sos[0]);
        assert_eq!(&data[initial + 6..initial + 10], &[0; 4]);
        assert!(decode_image(&data).unwrap().samples == samples);
        if n == 1 {
            assert!(jpegls::decode(&data, w, h).unwrap().0 == samples);
        }
        let limited = DecodeImageOptions {
            max_decoded_bytes: samples.len() * 2 - 1,
        };
        assert!(decode_image_with_options(&data, &limited).is_err());
    }
    let mut data = Vec::new();
    opts.defer_height = true;
    assert!(jpegls::encode_with_options(&[1], 1, 1, &opts, &mut data).is_err());
    opts.defer_height = false;
    opts.profile = jpegls::Profile::LegacyGo;
    assert!(jpegls::encode_with_options(&[1], 1, 1, &opts, &mut data).is_err());
    assert!(data.is_empty());
}

#[test]
fn four_component_high_precision_interruption_vectors() {
    // T.87 A.7.2 and sample interleave: a zero-length run, then four
    // RItype=0 interruptions with errors -1, 1, 2, 3. Mapped errors are
    // 1, 2, 4, 6. Starting A=2^(P-6), N=1 gives k=P-6 twice, then P-7
    // twice. Each quotient is zero. Pad the last byte with zeroes.
    for (precision, entropy) in [
        (12, &[0x41, 0x85, 0x24, 0xc0][..]),
        (16, &[0x40, 0x18, 0x05, 0x02, 0x40, 0xc0][..]),
    ] {
        let mut stream = vec![
            0xff, 0xd8, 0xff, 0xf7, 0, 20, precision, 0, 1, 0, 1, 4, 1, 0x11, 0, 2, 0x11, 0, 3,
            0x11, 0, 4, 0x11, 0, 0xff, 0xda, 0, 14, 4, 1, 0, 2, 0, 3, 0, 4, 0, 0, 2, 0,
        ];
        stream.extend_from_slice(entropy);
        stream.extend_from_slice(&[0xff, 0xd9]);
        let samples = [u16::MAX >> (16 - precision), 1, 2, 3];
        assert_eq!(decode_image(&stream).unwrap().samples, samples);
        let mut opts = EncodeOptions::default();
        opts.precision = Some(precision);
        opts.interleave_mode = jpegls::InterleaveMode::Sample;
        let mut actual = Vec::new();
        encode_image(&samples, 1, 1, 4, &opts, &mut actual).unwrap();
        assert_eq!(actual, stream);
    }
}

#[test]
fn hp_precision_is_independent_of_preset_maximum() {
    use jpegls::{ColorTransform, InterleaveMode, PresetParameters};
    let mut opts = EncodeOptions::default();
    opts.interleave_mode = InterleaveMode::Sample;
    opts.color_transform = ColorTransform::Hp1;
    opts.presets = Some(PresetParameters {
        max_value: 255,
        ..Default::default()
    });
    // 16-bit HP1 maps these samples to (1, 2, 3).
    let rgb = [32771, 2, 32773];
    let mut bytes = Vec::new();
    encode_image(&rgb, 1, 1, 3, &opts, &mut bytes).unwrap();
    assert_eq!(decode_image(&bytes).unwrap().samples, rgb);
    let pos = bytes.windows(4).position(|v| v == b"mrfx").unwrap();
    bytes[pos + 4] = 0;
    assert_eq!(decode_image(&bytes).unwrap().samples, [1, 2, 3]);

    bytes[pos + 4] = 2;
    assert_eq!(decode_image(&bytes).unwrap().samples, [32771, 2, 49157]);
    bytes[pos + 4] = 3;
    assert_eq!(decode_image(&bytes).unwrap().samples, [49155, 16384, 49154]);

    opts.precision = Some(12);
    assert!(encode_image(&[0; 3], 1, 1, 3, &opts, &mut Vec::new()).is_err());
    bytes[pos + 4] = 1;
    bytes[6] = 12;
    assert!(decode_image(&bytes).is_err());
}

#[test]
fn scan_order_preserves_unequal_line_groups_without_padding() {
    use jpegls::{encode_sampled_image, InterleaveMode::*, ScanSpec};
    let mut opts = EncodeOptions::default();
    opts.scans = vec![
        ScanSpec {
            components: vec![1, 0],
            interleave_mode: Line,
            near: 0,
            point_transform: 0,
        },
        ScanSpec {
            components: vec![2],
            interleave_mode: Planar,
            near: 0,
            point_transform: 0,
        },
    ];
    for precision in [8, 12] {
        opts.precision = Some(precision);
        let samples: Vec<u16> = (0..27).map(|i| i << (precision - 8)).collect();
        let mut data = vec![];
        encode_sampled_image(&samples, 5, 3, &[(2, 2), (1, 1), (1, 1)], &opts, &mut data).unwrap();
        let mut expected = vec![];
        for i in (15..18)
            .chain(0..10)
            .chain(18..21)
            .chain(10..15)
            .chain(21..27)
        {
            if precision == 8 {
                expected.push(samples[i] as u8);
            } else {
                expected.extend(samples[i].to_ne_bytes());
            }
        }
        let mut dest = vec![255; expected.len() + 1];
        let decoder = DecodeImageOptions::default();
        assert!(decoder
            .decode_scan_order_into(&data, &mut dest[..expected.len() - 1])
            .is_err());
        assert!(dest.iter().all(|&v| v == 255));
        assert_eq!(
            decoder.decode_scan_order_into(&data, &mut dest).unwrap(),
            expected.len()
        );
        expected.push(255);
        assert_eq!(dest, expected);
    }
}

#[test]
fn packed_sample_scan_follows_partial_line_group() {
    use jpegls::{encode_sampled_image, InterleaveMode::*, ScanSpec};
    let mut opts = EncodeOptions::default();
    opts.precision = Some(8);
    opts.scans = vec![
        ScanSpec {
            components: vec![0, 2],
            interleave_mode: Line,
            near: 0,
            point_transform: 0,
        },
        ScanSpec {
            components: vec![3, 1],
            interleave_mode: Sample,
            near: 0,
            point_transform: 0,
        },
    ];
    // A 5x3 plane and three 3x2 planes. The last line group has one full
    // resolution row, then the next scan switches to pixel interleaving.
    let mut data = vec![];
    encode_sampled_image(
        &(0..33).collect::<Vec<_>>(),
        5,
        3,
        &[(2, 2), (1, 1), (1, 1), (1, 1)],
        &opts,
        &mut data,
    )
    .unwrap();
    let mut dest = [255; 33];
    let written = DecodeImageOptions::default()
        .decode_scan_order_into(&data, &mut dest)
        .unwrap();
    assert_eq!(written, dest.len());
    assert_eq!(&dest[..13], &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 21, 22, 23]);
    assert_eq!(&dest[13..21], &[10, 11, 12, 13, 14, 24, 25, 26]);
    assert_eq!(
        &dest[21..],
        &[27, 15, 28, 16, 29, 17, 30, 18, 31, 19, 32, 20]
    );
}
