#![cfg(feature = "encode")]
use jpegli::{decode_planes, decode_rgb, encode_planes, Component, EncodeOptions};

fn plane(id: u8, sampling: (u8, u8), len: usize) -> Component {
    Component {
        id,
        sampling,
        samples: (0..len)
            .map(|i| (i * 137 + id as usize * 29) as u16)
            .collect(),
    }
}

#[test]
fn odd_dimensions_predictors_and_restarts() {
    for (h, v) in [(2, 1), (2, 2), (1, 2), (4, 1), (1, 4), (4, 2)] {
        let stride = 13usize.div_ceil(h);
        let len = stride * 19usize.div_ceil(v);
        let planes = [
            plane(1, (h as u8, v as u8), 13 * 19),
            plane(2, (1, 1), len),
            plane(3, (1, 1), len),
        ];
        for separate in [false, true] {
            for predictor in 1..=7 {
                let mut opts = EncodeOptions::default();
                opts.predictor = predictor;
                opts.defer_height = predictor % 2 == 0;
                opts.separate_scans = separate;
                opts.restart_interval_rows = 1;
                opts.point_transform = predictor % 3;
                let mut data = Vec::new();
                encode_planes(&planes, 13, 19, &opts, &mut data).unwrap();
                let mut expected = planes.clone();
                for sample in expected.iter_mut().flat_map(|p| &mut p.samples) {
                    *sample = (*sample >> opts.point_transform) << opts.point_transform;
                }
                assert_eq!(decode_planes(&data, 13, 19).unwrap(), expected);
                let pixels = decode_rgb(&data, 13, 19).unwrap();
                for (i, px) in pixels.iter().enumerate() {
                    let j = (i / 13 / v) * stride + (i % 13 / h);
                    assert_eq!(
                        *px,
                        [
                            expected[0].samples[i],
                            expected[1].samples[j],
                            expected[2].samples[j]
                        ]
                    );
                }
                let intervals: Vec<_> = data
                    .windows(6)
                    .filter(|b| b[..4] == [255, 221, 0, 4])
                    .map(|b| u16::from_be_bytes([b[4], b[5]]))
                    .collect();
                let mut expected = vec![if separate { 13 } else { stride as u16 }];
                if separate && h != 1 {
                    expected.push(stride as u16);
                }
                assert_eq!(intervals, expected);
            }
        }
    }
}

#[test]
fn arbitrary_component_ids_and_fractional_sampling() {
    let planes = [
        plane(17, (3, 1), 35),
        plane(0, (2, 1), 25),
        plane(255, (1, 1), 15),
        plane(2, (1, 1), 15),
    ];
    let mut data = Vec::new();
    encode_planes(&planes, 7, 5, &Default::default(), &mut data).unwrap();
    assert_eq!(decode_planes(&data, 7, 5).unwrap(), planes);
    assert!(decode_rgb(&data, 7, 5).is_err());
    let many: Vec<_> = (0..=254).map(|id| plane(id, (4, 4), 1)).collect();
    let mut opts = EncodeOptions::default();
    data.clear();
    assert!(encode_planes(&many, 1, 1, &opts, &mut data).is_err());
    assert!(data.is_empty());
    opts.separate_scans = true;
    encode_planes(&many, 1, 1, &opts, &mut data).unwrap();
    assert_eq!(decode_planes(&data, 1, 1).unwrap(), many);
}

#[test]
fn malformed_sampling_and_lengths_are_rejected() {
    let mut planes = [
        plane(1, (2, 2), 25),
        plane(2, (1, 1), 9),
        plane(3, (1, 1), 9),
    ];
    let mut data = Vec::new();
    let mut opts = EncodeOptions::default();
    opts.restart_interval_rows = 1;
    encode_planes(&planes, 5, 5, &opts, &mut data).unwrap();
    let sof = data.windows(2).position(|w| w == [255, 195]).unwrap();
    for factor in [0x01, 0x20, 0x51, 0x44] {
        let mut bad = data.clone();
        bad[sof + 11] = factor;
        assert!(decode_planes(&bad, 5, 5).is_err());
    }
    let dri = data.windows(2).position(|w| w == [255, 221]).unwrap();
    data[dri + 5] = 5;
    assert!(decode_planes(&data, 5, 5).is_err());
    data.clear();
    planes[2].samples.pop();
    assert!(encode_planes(&planes, 5, 5, &opts, &mut data).is_err());
    planes[2] = planes[1].clone();
    assert!(encode_planes(&planes, 5, 5, &opts, &mut data).is_err());
    assert!(data.is_empty());
}

#[test]
fn mixed_scan_sizes_use_frame_sampling_maxima() {
    // The first scan only contains the two smaller planes. Its MCU grid
    // still depends on the larger component carried by the last scan.
    let planes = [
        plane(1, (1, 1), 6),
        plane(2, (1, 1), 6),
        plane(3, (2, 2), 15),
    ];
    let mut opts = EncodeOptions::default();
    opts.restart_interval_rows = 1;
    let mut pair = Vec::new();
    let mut last = Vec::new();
    encode_planes(&planes[..2], 3, 2, &opts, &mut pair).unwrap();
    encode_planes(&planes[2..], 5, 3, &opts, &mut last).unwrap();
    let mut frame = Vec::new();
    encode_planes(&planes, 5, 3, &opts, &mut frame).unwrap();
    let dri = |data: &[u8]| data.windows(2).position(|w| w == [255, 221]).unwrap();
    frame.truncate(dri(&frame));
    frame.extend_from_slice(&pair[dri(&pair)..pair.len() - 2]);
    frame.extend_from_slice(&last[dri(&last)..]);
    assert_eq!(decode_planes(&frame, 5, 3).unwrap(), planes);
    opts.scans = vec![scan(&[0, 1], 1, 0, 1), scan(&[2], 1, 0, 1)];
    let mut encoded = Vec::new();
    encode_planes(&planes, 5, 3, &opts, &mut encoded).unwrap();
    assert_eq!(encoded, frame);
}

fn scan(
    components: &[usize],
    predictor: u8,
    point_transform: u8,
    restart_interval_rows: u16,
) -> jpegli::ScanSpec {
    jpegli::ScanSpec {
        components: components.to_vec(),
        predictor,
        point_transform,
        restart_interval_rows,
    }
}

#[test]
fn explicit_scans_on_five_sampled_planes() {
    let mut opts = EncodeOptions::default();
    opts.defer_height = true;
    opts.predictor = 0;
    opts.point_transform = 16;
    opts.restart_interval_rows = u16::MAX;
    opts.scans = vec![
        scan(&[1, 4], 7, 0, 2),
        scan(&[0], 3, 1, 1),
        scan(&[2, 3], 1, 2, 0),
    ];
    let mut planes = [
        plane(17, (2, 2), 13 * 19),
        plane(99, (1, 1), 7 * 10),
        plane(0, (1, 2), 7 * 19),
        plane(38, (2, 1), 13 * 10),
        plane(255, (1, 1), 7 * 10),
    ];
    let mut data = Vec::new();
    encode_planes(&planes, 13, 19, &opts, &mut data).unwrap();
    let image = jpegli::decode_image(&data, 13, 19).unwrap();
    assert_eq!(image.scans, opts.scans);
    for (p, shift) in planes.iter_mut().zip([1, 0, 2, 2, 0]) {
        for sample in &mut p.samples {
            *sample = (*sample >> shift) << shift;
        }
    }
    assert_eq!(image.planes, planes);
    let intervals: Vec<_> = data
        .windows(6)
        .filter(|w| w[..4] == [0xff, 0xdd, 0, 4])
        .map(|w| u16::from_be_bytes([w[4], w[5]]))
        .collect();
    assert_eq!(intervals, [14, 13, 0]);
}

#[test]
fn malformed_later_scans_do_not_emit_partial_streams() {
    let mut opts = EncodeOptions::default();
    let planes = [
        plane(1, (1, 1), 4),
        plane(2, (1, 1), 4),
        plane(3, (1, 1), 4),
    ];
    for bad in [
        scan(&[], 1, 0, 0),
        scan(&[1], 1, 0, 0),
        scan(&[1, usize::MAX], 1, 0, 0),
        scan(&[2, 1], 1, 0, 0),
        scan(&[1, 1], 1, 0, 0),
        scan(&[0, 1, 2], 1, 0, 0),
        scan(&[1, 2], 8, 0, 0),
        scan(&[1, 2], 1, 16, 0),
        scan(&[1, 2], 1, 0, 32768),
    ] {
        opts.scans = vec![scan(&[0], 1, 0, 0), bad];
        let mut data = Vec::new();
        assert!(encode_planes(&planes, 2, 2, &opts, &mut data).is_err());
        assert!(data.is_empty());
    }
}

#[test]
fn strided_output_preserves_padding_and_checks_all_scans() {
    use jpegli::{decode_into, decode_sv1_into};
    for count in [1, 3, 5] {
        let mut planes = vec![plane(1, (2, 2), 15)];
        planes.extend((2..=count).map(|id| plane(id, (1, 1), 6)));
        let mut opts = EncodeOptions::default();
        opts.separate_scans = true;
        opts.defer_height = true;
        opts.predictor = 2;
        let mut data = vec![];
        encode_planes(&planes, 5, 3, &opts, &mut data).unwrap();
        let n = count as usize;
        let stride = 5 * n + 2;
        let len = 3 * stride - 2;
        let mut output = vec![u16::MAX; len + 4];
        assert!(decode_sv1_into(&data, 5, 3, n, &mut output, stride).is_err());
        assert!(decode_into(&data, 5, 3, n, &mut output[..len - 1], stride).is_err());
        assert!(decode_into(&data, 5, 3, n, &mut output, 5 * n - 1).is_err());
        assert!(decode_into(&data, 5, 3, n, &mut output, usize::MAX).is_err());
        assert!(decode_into(&data, 5, 3, n - 1, &mut output, stride).is_err());
        assert!(decode_into(&data[..data.len() / 2], 5, 3, n, &mut output, stride).is_err());
        assert!(output.iter().all(|&v| v == u16::MAX));
        decode_into(&data, 5, 3, n, &mut output[..len], stride).unwrap();
        let mut expected = vec![u16::MAX; len + 4];
        for y in 0..3 {
            for x in 0..5 {
                for (c, p) in planes.iter().enumerate() {
                    let i = if c == 0 { y * 5 + x } else { y / 2 * 3 + x / 2 };
                    expected[y * stride + x * n + c] = p.samples[i];
                }
            }
        }
        assert_eq!(output, expected);
        opts.predictor = 1;
        data.clear();
        encode_planes(&planes, 5, 3, &opts, &mut data).unwrap();
        output.fill(u16::MAX);
        decode_sv1_into(&data, 5, 3, n, &mut output, stride).unwrap();
        assert_eq!(output, expected);
    }
}

#[test]
fn strided_encoding_is_byte_exact_and_ignores_padding() {
    use jpegli::{encode_rgb, encode_strided, encode_with_options};
    let mut opts = EncodeOptions::default();
    opts.precision = 8;
    opts.restart_interval_rows = 1;
    for ids in [&[1][..], b"RGB", b"ABCDE"] {
        opts.separate_scans = ids.len() > 4;
        let mut packed = Vec::new();
        let mut padded = Vec::new();
        for i in 0..15 {
            if i > 0 && i % 5 == 0 {
                padded.extend([65535; 3]);
            }
            for &id in ids {
                padded.push(id as u16 + i);
            }
        }
        match ids.len() {
            1 => encode_with_options(&(1..=15).collect::<Vec<_>>(), 5, 3, &opts, &mut packed)
                .unwrap(),
            3 => encode_rgb(
                &(0..15)
                    .map(|i| (*b"RGB").map(|id| id as u16 + i))
                    .collect::<Vec<_>>(),
                5,
                3,
                &opts,
                &mut packed,
            )
            .unwrap(),
            _ => {
                let planes = ids
                    .iter()
                    .map(|&id| Component {
                        id,
                        sampling: (1, 1),
                        samples: (0..15).map(|i| id as u16 + i).collect(),
                    })
                    .collect::<Vec<_>>();
                encode_planes(&planes, 5, 3, &opts, &mut packed).unwrap();
            }
        }
        let mut bytes = Vec::new();
        let stride = 5 * ids.len() + 3;
        for bad in [0, stride - 4, usize::MAX] {
            assert!(encode_strided(&padded, 5, 3, ids, bad, &opts, &mut bytes).is_err());
        }
        assert!(encode_strided(
            &padded[..padded.len() - 1],
            5,
            3,
            ids,
            stride,
            &opts,
            &mut bytes
        )
        .is_err());
        assert!(bytes.is_empty());
        encode_strided(&padded, 5, 3, ids, stride, &opts, &mut bytes).unwrap();
        assert_eq!(bytes, packed);
        let mut output = vec![u16::MAX; padded.len()];
        jpegli::decode_into(&bytes, 5, 3, ids.len(), &mut output, stride).unwrap();
        assert_eq!(output, padded);
    }
}
