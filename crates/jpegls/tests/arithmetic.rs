#![cfg(feature = "encode")]
#![cfg(feature = "part2")]
mod annex_i;
use jpegls::{decode_image, encode_image, EncodeOptions};

#[test]
#[ignore = "requires ITU T.870 Annex I test images"]
fn itu_arithmetic() {
    let path = std::path::PathBuf::from(std::env::var_os("T870_FIXTURES").unwrap());
    let pgm = std::fs::read(path.join("TEST8G.PGM")).unwrap();
    let samples: Vec<_> = pgm
        .strip_prefix(b"P5\n256 256\n255\n")
        .unwrap()
        .iter()
        .copied()
        .map(u16::from)
        .collect();
    for name in ["T8A", "T8AEP", "T8AVQ"] {
        let data = std::fs::read(path.join(format!("{name}.JLS"))).unwrap();
        let mut opts = EncodeOptions::default();
        opts.arithmetic = true;
        opts.extended_prediction = name == "T8AEP";
        if name == "T8AVQ" {
            opts.near = 3;
            opts.visual_threshold = Some(7);
        }
        let mut out = vec![];
        encode_image(&samples, 256, 256, 1, &opts, &mut out).unwrap();
        annex_i::check_incremental(&samples, &opts, &out);
        assert!(out == data);
        let decoded = decode_image(&data).unwrap();
        assert_eq!(decoded.samples.len(), samples.len());
        assert!(samples
            .iter()
            .zip(&decoded.samples)
            .all(|(a, b)| a.abs_diff(*b) <= if opts.near == 0 { 0 } else { 4 }));
    }
}

#[test]
fn arithmetic_planes() {
    use jpegls::InterleaveMode::*;
    for bits in [2, 5, 8, 9, 10, 12, 16] {
        let max = u16::MAX >> (16 - bits);
        let samples: Vec<_> = (0..53 * 19 * 3)
            .map(|i| ((i * 73931 + i / 7) as u16) & max)
            .collect();
        for mode in [Planar, Line, Sample] {
            let mut opts = EncodeOptions::default();
            opts.arithmetic = true;
            opts.precision = Some(bits);
            opts.interleave_mode = mode;
            for ep in [false, true] {
                opts.extended_prediction = ep;
                opts.fourth_threshold = if ep { max.min(7) } else { 0 };
                opts.restart_interval_rows = if ep { 2 } else { 0 };
                let mut out = vec![];
                encode_image(&samples, 53, 19, 3, &opts, &mut out).unwrap();
                let decoded = decode_image(&out).unwrap();
                assert!(decoded.samples == samples, "{mode:?} {bits} {ep}");
                assert!(decode_image(&out[..out.len() / 2]).is_err());
            }
        }
    }
}

#[test]
fn arithmetic_changes() {
    use jpegls::NearChange;
    let mut opts = EncodeOptions::default();
    opts.arithmetic = true;
    opts.precision = Some(8);
    opts.defer_height = true;
    opts.restart_interval_rows = 5;
    opts.near_changes = vec![
        NearChange {
            row: 3,
            near: 3,
            near_run: 17,
            presets: Some((
                jpegls::PresetParameters {
                    reset: 17,
                    ..Default::default()
                },
                7,
            )),
        },
        NearChange {
            row: 5,
            near: 0,
            near_run: 17,
            presets: Some((
                jpegls::PresetParameters {
                    reset: 17,
                    ..Default::default()
                },
                7,
            )),
        },
    ];
    assert_eq!(opts.max_near(), 3);
    for w in [1, 51] {
        let samples: Vec<_> = (0..w * 20).map(|i| ((i * 109) % 256) as u16).collect();
        let mut out = Vec::new();
        encode_image(&samples, w, 20, 1, &opts, &mut out).unwrap();
        let decoded = decode_image(&out).unwrap();
        assert_eq!(decoded.near, 3);
        for (i, (a, b)) in samples.iter().zip(decoded.samples).enumerate() {
            assert!(
                a.abs_diff(b)
                    <= if (3..5).contains(&(i / w as usize)) {
                        3
                    } else {
                        0
                    }
            );
        }
    }
}

#[test]
fn scan_coding_transitions() {
    use jpegls::{decode_sampled_image, EntropyCoding::*};
    let methods = [Golomb, ExtendedGolomb, Arithmetic];
    let samples: Vec<_> = (0..17 * 9 * 2)
        .map(|i| ((i * 127 + i / 3) % 256) as u16)
        .collect();
    for first in methods {
        for second in methods {
            let mut opts = EncodeOptions::default();
            opts.scan_coding = vec![first, second];
            opts.restart_interval_rows = 3;
            let mut bytes = Vec::new();
            encode_image(&samples, 17, 9, 2, &opts, &mut bytes).unwrap();
            let mut expected = vec![];
            if first != Golomb {
                expected.push(first as u8);
            }
            if first != second {
                expected.push(second as u8);
            }
            let markers: Vec<_> = bytes
                .windows(6)
                .filter(|s| s[..5] == [0xff, 0xf8, 0, 4, 5])
                .map(|s| s[5])
                .collect();
            assert_eq!(markers, expected);
            assert_eq!(bytes[3], if expected.is_empty() { 0xf7 } else { 0xf9 });
            let decoded = decode_sampled_image(&bytes).unwrap();
            assert_eq!(decoded.scan_coding, opts.scan_coding);
            assert_eq!(decoded.samples, samples);
        }
    }
}

#[test]
fn scan_coding_bounds_and_conflicts() {
    use jpegls::{EntropyCoding::*, NearChange};
    let mut opts = EncodeOptions::default();
    opts.near_changes = vec![NearChange {
        row: 1,
        near: 0,
        near_run: 4,
        presets: None,
    }];
    opts.scan_coding = vec![Arithmetic, Arithmetic];
    assert!(opts.is_lossless());
    opts.scan_coding[1] = Golomb;
    assert_eq!(opts.max_near(), 4);
    let mut bytes = Vec::new();
    encode_image(&[10; 32], 4, 4, 2, &opts, &mut bytes).unwrap();
    assert_eq!(decode_image(&bytes).unwrap().near, 4);
    bytes.clear();
    opts.extended_golomb = true;
    assert!(encode_image(&[10; 32], 4, 4, 2, &opts, &mut bytes).is_err());
    opts.extended_golomb = false;
    opts.fixed_length_rows.push(0..1);
    assert!(encode_image(&[10; 32], 4, 4, 2, &opts, &mut bytes).is_err());
    opts.fixed_length_rows.clear();
    opts.scan_coding.pop();
    assert!(encode_image(&[10; 32], 4, 4, 2, &opts, &mut bytes).is_err());
    assert!(bytes.is_empty());
}

#[test]
#[ignore = "requires ITU T.870 Annex I test images"]
fn scan_coding_annex_i_payloads() {
    use jpegls::EntropyCoding::{Arithmetic, ExtendedGolomb};
    let root = std::path::PathBuf::from(std::env::var_os("T870_FIXTURES").unwrap());
    let pgm = std::fs::read(root.join("TEST8G.PGM")).unwrap();
    let plane = pgm.strip_prefix(b"P5\n256 256\n255\n").unwrap();
    let samples: Vec<_> = plane.repeat(2).into_iter().map(u16::from).collect();
    // Combine the two independent Annex I streams, changing only the
    // frame header and second component ID. Keep both entropy payloads.
    let mut expected = vec![
        0xff, 0xd8, 0xff, 0xf9, 0, 14, 8, 1, 0, 1, 0, 2, 1, 0x11, 0, 2, 0x11, 0,
    ];
    for (id, name) in [(1, "T8A.JLS"), (2, "T8IEG.JLS")] {
        let data = std::fs::read(root.join(name)).unwrap();
        let mut scan = data[15..].strip_suffix(&[0xff, 0xd9]).unwrap().to_vec();
        assert_eq!(&scan[6..12], &[0xff, 0xda, 0, 8, 1, 1]);
        scan[11] = id;
        expected.extend(scan);
    }
    expected.extend([0xff, 0xd9]);
    assert_eq!(decode_image(&expected).unwrap().samples, samples);
    let mut opts = EncodeOptions::default();
    opts.scan_coding = vec![Arithmetic, ExtendedGolomb];
    let mut encoded = vec![];
    encode_image(&samples, 256, 256, 2, &opts, &mut encoded).unwrap();
    annex_i::check_incremental(&samples, &opts, &encoded);
    assert!(encoded == expected);
}

#[test]
fn arithmetic_rejects_fixed_length_start_before_sos() {
    // T.870 E.1 explicitly excludes fixed-length arithmetic coding.
    let mut opts = EncodeOptions::default();
    opts.arithmetic = true;
    let mut bytes = Vec::new();
    encode_image(&[0; 4], 2, 2, 1, &opts, &mut bytes).unwrap();
    let sos = bytes.windows(2).position(|w| w == [0xff, 0xda]).unwrap();
    bytes.splice(sos..sos, [0xff, 0xf8, 0, 7, 9, 0, 0, 0, 0]);
    assert!(decode_image(&bytes).is_err());
}
