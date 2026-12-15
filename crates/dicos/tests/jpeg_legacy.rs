#![cfg(feature = "jpeg-extended")]

use dicos::{
    codec_registry::{codec_by_name, codec_for_transfer_syntax, decode_frame, sniff_codec},
    jpeg_extended::LosslessOptions,
    tag,
    transfer::*,
    Dataset, GrayImage, RgbImage,
};

const DCT: [(&str, &str); 5] = [
    (JPEG_EXTENDED_ARITHMETIC, "jpeg-extended-arithmetic"),
    (JPEG_SPECTRAL_SELECTION, "jpeg-spectral-selection"),
    (
        JPEG_SPECTRAL_SELECTION_ARITHMETIC,
        "jpeg-spectral-selection-arithmetic",
    ),
    (JPEG_FULL_PROGRESSION, "jpeg-full-progression"),
    (
        JPEG_FULL_PROGRESSION_ARITHMETIC,
        "jpeg-full-progression-arithmetic",
    ),
];

const HIERARCHICAL_DCT: [(&str, &str); 6] = [
    (JPEG_EXTENDED_HIERARCHICAL, "jpeg-extended-hierarchical"),
    (
        JPEG_EXTENDED_HIERARCHICAL_ARITHMETIC,
        "jpeg-extended-hierarchical-arithmetic",
    ),
    (
        JPEG_SPECTRAL_SELECTION_HIERARCHICAL,
        "jpeg-spectral-selection-hierarchical",
    ),
    (
        JPEG_SPECTRAL_SELECTION_HIERARCHICAL_ARITHMETIC,
        "jpeg-spectral-selection-hierarchical-arithmetic",
    ),
    (
        JPEG_FULL_PROGRESSION_HIERARCHICAL,
        "jpeg-full-progression-hierarchical",
    ),
    (
        JPEG_FULL_PROGRESSION_HIERARCHICAL_ARITHMETIC,
        "jpeg-full-progression-hierarchical-arithmetic",
    ),
];

fn fragmented(ds: &Dataset) -> Dataset {
    let mut bytes = Vec::new();
    dicos::write_fragmented(&mut bytes, ds, 14).unwrap();
    dicos::parse(bytes.as_slice()).unwrap()
}

#[test]
fn marker_fill_preserves_jpeg_process_and_pixels() {
    let uids = DCT
        .into_iter()
        .chain(HIERARCHICAL_DCT)
        .map(|(uid, _)| uid)
        .chain([
            JPEG_EXTENDED,
            JPEG_LOSSLESS_ARITHMETIC,
            JPEG_LOSSLESS_HIERARCHICAL,
            JPEG_LOSSLESS_HIERARCHICAL_ARITHMETIC,
            #[cfg(feature = "color-jpeg")]
            JPEG_BASELINE,
            #[cfg(feature = "jpegli")]
            JPEG_LOSSLESS,
            #[cfg(feature = "jpegls")]
            JPEG_LS_LOSSLESS,
        ]);
    for uid in uids {
        let codec = codec_for_transfer_syntax(uid).unwrap();
        let mut frame = Vec::new();
        codec
            .encode(&GrayImage::new(17, 9, 120), &mut frame)
            .unwrap();
        let original = decode_frame(&frame, 17, 9, uid).unwrap();
        let expected = sniff_codec(&frame).unwrap().transfer_syntax_uid();
        let eoi = frame.len() - 2;
        assert_eq!(&frame[eoi..], &[255, 217]);
        frame.splice(eoi..eoi, [255; 4]);
        frame.splice(..0, [255; 4]);
        assert_eq!(
            sniff_codec(&frame).map(|c| c.transfer_syntax_uid()),
            Some(expected),
            "{uid}"
        );
        assert_eq!(
            decode_frame(&frame, 17, 9, uid).unwrap_or_else(|e| panic!("{uid}: {e}")),
            original,
            "{uid}"
        );
        assert_eq!(
            dicos::codec_registry::decode_frame_sniffed(&frame, 17, 9).unwrap(),
            original,
            "{uid}"
        );
        let sniffed = sniff_codec(&frame).unwrap();
        for (w, h) in [(0, 0), (17, 0), (0, 9)] {
            let inferred = sniffed.decode(&frame, w, h).unwrap();
            assert_eq!((inferred.width(), inferred.height()), (17, 9));
            assert_eq!(inferred.data(), original, "{uid}");
            assert!(codec.decode(&frame, w, h).is_err(), "{uid}");
        }
        assert!(sniffed.decode(&frame, 18, 0).is_err());
        assert!(sniffed.decode(&frame, 0, 10).is_err());
        frame[0] = 0;
        assert!(sniff_codec(&frame).is_none());
    }
}

#[test]
fn registry_and_fragmented_dct() {
    for (uid, name) in DCT.into_iter().chain(HIERARCHICAL_DCT) {
        let codec = codec_by_name(name).unwrap();
        assert_eq!(codec.transfer_syntax_uid(), uid);
        assert_eq!(codec_for_transfer_syntax(uid).unwrap().name(), codec.name());
        let mut frame = Vec::new();
        codec
            .encode(&GrayImage::new(17, 9, 4000), &mut frame)
            .unwrap();
        assert_eq!(sniff_codec(&frame).unwrap().transfer_syntax_uid(), uid);
        assert!(codec
            .decode(&frame, 17, 9)
            .unwrap()
            .data()
            .iter()
            .all(|v| v.abs_diff(4000) <= 1));
        assert!(decode_frame(&frame, 17, 9, JPEG_EXTENDED).is_err());
        assert!(decode_frame(&frame, 9, 17, uid).is_err());
        for bits in [8, 12] {
            let max = (1 << bits) - 1;
            let mut ds = Dataset::new();
            let frames = [GrayImage::new(19, 13, 17), GrayImage::new(19, 13, max - 17)];
            ds.set_jpeg_dct_frames(&frames, bits, 90, uid).unwrap();
            assert_eq!(ds.get_string(tag::LOSSY_IMAGE_COMPRESSION), Some("01"));
            let parsed = fragmented(&ds);
            for (i, want) in frames.iter().enumerate() {
                let got = parsed.gray_frame(i).unwrap();
                assert!(
                    got.data()
                        .iter()
                        .zip(want.data())
                        .all(|(v, w)| v.abs_diff(*w) <= 1),
                    "{name} {bits}"
                );
            }
            let colors = [
                RgbImage::new(19, 13, [0, 50, max]),
                RgbImage::new(19, 13, [max, 0, 100]),
            ];
            ds.set_legacy_jpeg_rgb_frames(&colors, bits, 90, uid)
                .unwrap();
            let parsed = fragmented(&ds);
            for (i, want) in colors.iter().enumerate() {
                assert!(
                    parsed
                        .rgb_frame(i)
                        .unwrap()
                        .data()
                        .iter()
                        .flatten()
                        .zip(want.data().iter().flatten())
                        .all(|(v, w)| v.abs_diff(*w) <= 1),
                    "{name} {bits}"
                );
            }
        }
    }
}

#[test]
fn process_15_round_trips_sample_patterns() {
    let uid = JPEG_LOSSLESS_ARITHMETIC;
    let codec = codec_by_name("jpeg-lossless-arithmetic").unwrap();
    let mut ds = Dataset::new();
    for bits in 2..=16 {
        let max = u16::MAX >> (16 - bits);
        let words: Vec<_> = (0..19u16 * 13).map(|i| i.wrapping_mul(317) & max).collect();
        let img = GrayImage::from_data(19, 13, words.clone()).unwrap();
        ds.set_gray_frames(std::slice::from_ref(&img), bits, uid)
            .unwrap();
        let frame = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
        assert_eq!(sniff_codec(frame).unwrap().transfer_syntax_uid(), uid);
        assert_eq!(codec.decode(frame, 19, 13).unwrap(), img, "{bits}");
        assert_eq!(fragmented(&ds).gray_frame(0).unwrap(), img);
        let signed = GrayImage::from_data(
            19,
            13,
            words
                .iter()
                .map(|v| ((*v << (16 - bits)) as i16) >> (16 - bits))
                .collect(),
        )
        .unwrap();
        ds.set_signed_gray_frames(std::slice::from_ref(&signed), bits, uid)
            .unwrap();
        assert!(fragmented(&ds)
            .gray_frame(0)
            .unwrap()
            .data()
            .iter()
            .zip(signed.data())
            .all(|(a, b)| *a as i16 == *b));
        let rgb = RgbImage::from_data(19, 13, words.iter().map(|&v| [v, max - v, v / 2]).collect())
            .unwrap();
        ds.set_rgb_frames(std::slice::from_ref(&rgb), bits, uid)
            .unwrap();
        assert!(fragmented(&ds).rgb_frame(0).unwrap() == rgb, "{bits}");
        assert!(!ds.contains(tag::LOSSY_IMAGE_COMPRESSION));
    }
}

#[test]
fn spectral_selection_rejects_refinement() {
    for (full, spectral) in [
        (JPEG_FULL_PROGRESSION, JPEG_SPECTRAL_SELECTION),
        (
            JPEG_FULL_PROGRESSION_ARITHMETIC,
            JPEG_SPECTRAL_SELECTION_ARITHMETIC,
        ),
    ] {
        let mut ds = Dataset::new();
        ds.set_jpeg_dct_frames(&[GrayImage::new(8, 8, 17)], 8, 90, full)
            .unwrap();
        let bytes = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
        assert!(decode_frame(bytes, 8, 8, spectral).is_err());
        let original = ds.clone();
        assert!(ds
            .set_jpeg_dct_frames(&[GrayImage::new(8, 8, 10)], 10, 90, spectral)
            .is_err());
        assert_eq!(ds, original);
    }
}

#[test]
fn lossless_registry_preserves_every_word() {
    let input = GrayImage::from_data(256, 256, (0..=u16::MAX).collect()).unwrap();
    for uid in [
        JPEG_LOSSLESS_ARITHMETIC,
        JPEG_LOSSLESS_HIERARCHICAL,
        JPEG_LOSSLESS_HIERARCHICAL_ARITHMETIC,
    ] {
        let codec = codec_for_transfer_syntax(uid).unwrap();
        let mut bytes = Vec::new();
        codec.encode(&input, &mut bytes).unwrap();
        assert_eq!(sniff_codec(&bytes).unwrap().transfer_syntax_uid(), uid);
        assert!(codec.decode(&bytes, 256, 256).unwrap() == input);
        assert!(decode_frame(&bytes, 256, 256, JPEG_EXTENDED_ARITHMETIC).is_err());
    }
}

#[test]
fn spectral_sniff_skips_metadata_and_truncated_segments() {
    for uid in [JPEG_SPECTRAL_SELECTION, JPEG_SPECTRAL_SELECTION_ARITHMETIC] {
        let mut bytes = Vec::new();
        let codec = codec_for_transfer_syntax(uid).unwrap();
        let input = GrayImage::new(9, 11, 1033);
        codec.encode(&input, &mut bytes).unwrap();
        // Fake a refining scan, DHP and an end marker inside APP2.
        bytes.splice(
            2..2,
            [
                0xff, 0xe2, 0, 16, 0xff, 0xda, 0, 8, 1, 1, 0, 0, 0, 1, 0xff, 0xde, 0xff, 0xd9,
            ],
        );
        assert_eq!(sniff_codec(&bytes).unwrap().transfer_syntax_uid(), uid);
        assert_eq!(codec.decode(&bytes, 9, 11).unwrap().data(), [1033; 99]);
        for end in 0..bytes.len() {
            assert!(sniff_codec(&bytes[..end]).is_none(), "prefix {end}");
        }
        bytes.splice(2..2, [0xff, 0xde, 0, 11, 12, 0, 11, 0, 9, 1, 1, 0x11, 0]);
        let hierarchical = sniff_codec(&bytes).unwrap();
        assert_eq!(
            hierarchical.transfer_syntax_uid(),
            if uid == JPEG_SPECTRAL_SELECTION {
                JPEG_SPECTRAL_SELECTION_HIERARCHICAL
            } else {
                JPEG_SPECTRAL_SELECTION_HIERARCHICAL_ARITHMETIC
            }
        );
        assert_eq!(
            hierarchical.decode(&bytes, 9, 11).unwrap().data(),
            [1033; 99]
        );
        assert!(codec.decode(&bytes, 9, 11).is_err());
    }
}

#[test]
fn jpeg_xt_interop() {
    use dicos::{Element, PixelData, Value, Vr};
    use std::{fs, process::Command};

    let Some(jpeg) = std::env::var_os("DICOS_JPEG_XT") else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("dicos-sof11-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let run = |args: &[&str], output: &str| {
        let result = Command::new(&jpeg)
            .current_dir(&dir)
            .args(args)
            .arg(output)
            .output()
            .unwrap();
        let bytes = fs::read(dir.join(output)).unwrap_or_default();
        assert!(
            result.status.success() && !bytes.is_empty(),
            "{args:?} {result:?}"
        );
        fs::remove_file(dir.join(output)).unwrap();
        bytes
    };
    fn decode_reference(ds: &mut Dataset, encoded: Vec<u8>, channels: u32) -> Vec<u16> {
        assert_eq!(
            sniff_codec(&encoded).unwrap().transfer_syntax_uid(),
            ds.transfer_syntax().uid()
        );
        ds.insert(Element::new(
            tag::PIXEL_DATA,
            Vr::OB,
            Value::PixelData(PixelData::encapsulated(vec![encoded], vec![])),
        ));
        if channels == 1 {
            ds.gray_frame(0).unwrap().data().to_vec()
        } else {
            ds.rgb_frame(0)
                .unwrap()
                .data()
                .iter()
                .flatten()
                .copied()
                .collect()
        }
    }
    fn pnm(bits: u16, channels: u32, w: u32, h: u32, samples: &[u16]) -> Vec<u8> {
        let max = u16::MAX >> (16 - bits);
        let mut data =
            format!("P{}\n{w} {h}\n{max}\n", if channels == 1 { 5 } else { 6 }).into_bytes();
        if bits <= 8 {
            data.extend(samples.iter().map(|&v| v as u8));
        } else {
            data.extend(samples.iter().flat_map(|v| v.to_be_bytes()));
        }
        data
    }
    for (w, h, quality, depth, restart) in [(19, 13, 95, "0", "0"), (65, 37, 82, "3", "3")] {
        let q = quality.to_string();
        for bits in [8, 12] {
            let max = u16::MAX >> (16 - bits);
            for channels in [1, 3] {
                let samples: Vec<_> = (0..w * h * channels)
                    .map(|i| (i as u16).wrapping_mul(33917).rotate_left(i % 16) & max)
                    .collect();
                fs::write(dir.join("src.pnm"), pnm(bits, channels, w, h, &samples)).unwrap();

                for (i, (syntax, name)) in HIERARCHICAL_DCT.into_iter().enumerate() {
                    let mut dct = Dataset::new();
                    if channels == 1 {
                        dct.set_jpeg_dct_frames(
                            &[GrayImage::from_data(w, h, samples.clone()).unwrap()],
                            bits as u8,
                            quality,
                            syntax,
                        )
                        .unwrap();
                    } else {
                        let rgb = samples
                            .chunks_exact(3)
                            .map(|v| [v[0], v[1], v[2]])
                            .collect();
                        dct.set_legacy_jpeg_rgb_frames(
                            &[RgbImage::from_data(w, h, rgb).unwrap()],
                            bits as u8,
                            quality,
                            syntax,
                        )
                        .unwrap();
                    }
                    let mut args = vec![
                        "-c",
                        "-y",
                        "2",
                        "-q",
                        &q,
                        if i % 2 == 0 { "-h" } else { "-a" },
                    ];
                    if i >= 2 {
                        args.push("-v");
                    }
                    if matches!(i, 2 | 3) {
                        args.push("-qv");
                    }
                    args.extend(["-z", restart, "src.pnm"]);
                    let rust = dct
                        .pixel_data()
                        .unwrap()
                        .encapsulated_frame(0)
                        .unwrap()
                        .to_vec();
                    let reference = run(&args, "ref.jpg");
                    args[2] = depth;
                    for (who, encoded) in [
                        ("rust", rust),
                        ("reference", reference),
                        (
                            if depth == "0" {
                                "correction"
                            } else {
                                "third level"
                            },
                            run(&args, "ref.jpg"),
                        ),
                    ] {
                        fs::write(dir.join("dct.jpg"), &encoded).unwrap();
                        let decoded = run(&["-c", "dct.jpg"], "dct.pnm");
                        let header = pnm(bits, channels, w, h, &[]);
                        let data = decoded.strip_prefix(header.as_slice()).unwrap();
                        let expected: Vec<_> = if bits == 8 {
                            data.iter().map(|&v| u16::from(v)).collect()
                        } else {
                            data.chunks_exact(2)
                                .map(|v| u16::from_be_bytes([v[0], v[1]]))
                                .collect()
                        };
                        let rgb = if channels == 3 {
                            Some(dicos::jpeg_extended::decode_rgb(&encoded, w, h).unwrap())
                        } else {
                            None
                        };
                        let actual = decode_reference(&mut dct, encoded, channels);
                        if let Some(rgb) = rgb {
                            assert!(rgb
                                .data()
                                .iter()
                                .flatten()
                                .copied()
                                .eq(actual.iter().copied()));
                        }
                        assert_eq!(actual.len(), expected.len());
                        let delta = actual
                            .iter()
                            .zip(&expected)
                            .map(|(a, b)| a.abs_diff(*b))
                            .max()
                            .unwrap();
                        // JPEG XT retains fractional precision between levels.
                        // Bound the observed IDCT and interpolation differences.
                        assert!(
                            delta <= if bits == 8 { 2 } else { 3 },
                            "{bits} {channels} {name} {who} delta {delta}"
                        );
                    }
                }
            }
        }
    }
    for bits in 2..=16 {
        let max = u16::MAX >> (16 - bits);
        for channels in [1, 3] {
            let samples: Vec<_> = (0..19 * 13 * channels)
                .map(|i| (i as u16).wrapping_mul(33917).rotate_left(i % 16) & max)
                .collect();
            let source = pnm(bits, channels, 19, 13, &samples);
            let mut ds = Dataset::new();
            for predictor in 1..=7 {
                let opts = LosslessOptions {
                    predictor,
                    restart_rows: u16::from(predictor) % 3,
                    ..LosslessOptions::new(bits)
                };
                if channels == 1 {
                    ds.set_arithmetic_jpeg_gray_frames(
                        &[GrayImage::from_data(19, 13, samples.clone()).unwrap()],
                        opts,
                    )
                    .unwrap();
                } else {
                    let pixels = samples
                        .chunks_exact(3)
                        .map(|v| [v[0], v[1], v[2]])
                        .collect();
                    ds.set_arithmetic_jpeg_rgb_frames(
                        &[RgbImage::from_data(19, 13, pixels).unwrap()],
                        opts,
                    )
                    .unwrap();
                }
                fs::write(
                    dir.join("rust.jpg"),
                    ds.pixel_data().unwrap().encapsulated_frame(0).unwrap(),
                )
                .unwrap();
                let decoded = run(&["-c", "rust.jpg"], "out.pnm");
                assert!(
                    decoded == source,
                    "Rust to reference {bits}/{channels} predictor {predictor} first mismatch {:?}",
                    decoded.iter().zip(&source).position(|(a, b)| a != b)
                );
            }
            fs::write(dir.join("src.pnm"), &source).unwrap();
            // Use stripes whose filtered samples remain integral in JPEG XT.
            let stripes: Vec<_> = (0..19 * 13 * channels)
                .map(|i| {
                    let x = i / channels % 19;
                    if bits <= 4 {
                        ((x % 2) as u16) * 2
                    } else {
                        ((i % (19 * channels)) as u16).wrapping_mul(1776) & max
                    }
                })
                .collect();
            fs::write(dir.join("hier.pnm"), pnm(bits, channels, 19, 13, &stripes)).unwrap();
            for (syntax, entropy) in [
                (JPEG_LOSSLESS_HIERARCHICAL, "-h"),
                (JPEG_LOSSLESS_HIERARCHICAL_ARITHMETIC, "-a"),
            ] {
                let mut hierarchical = Dataset::new();
                if channels == 1 {
                    hierarchical
                        .set_gray_frames(
                            &[GrayImage::from_data(19, 13, samples.clone()).unwrap()],
                            bits,
                            syntax,
                        )
                        .unwrap();
                } else {
                    let rgb = samples
                        .chunks_exact(3)
                        .map(|v| [v[0], v[1], v[2]])
                        .collect();
                    hierarchical
                        .set_rgb_frames(&[RgbImage::from_data(19, 13, rgb).unwrap()], bits, syntax)
                        .unwrap();
                }
                // JPEG XT 1.70 applies the lossy 8/12-bit restriction to DHP
                // even when decoding its own predictive hierarchies.
                if matches!(bits, 8 | 12) {
                    fs::write(
                        dir.join("rust.jpg"),
                        hierarchical
                            .pixel_data()
                            .unwrap()
                            .encapsulated_frame(0)
                            .unwrap(),
                    )
                    .unwrap();
                    let decoded = run(&["-c", "rust.jpg"], "out.pnm");
                    assert_eq!(
                        decoded, source,
                        "hierarchy Rust to reference {bits}/{channels} {entropy}"
                    );
                }
                // The reference optimizer cannot always generate Huffman
                // tables for three levels.
                let depths: &[&str] = if entropy == "-h" { &["2"] } else { &["2", "3"] };
                for &levels in depths {
                    let encoded = run(&["-p", "-c", entropy, "-y", levels, "hier.pnm"], "ref.jpg");
                    let actual = decode_reference(&mut hierarchical, encoded, channels);
                    assert_eq!(
                        actual, stripes,
                        "hierarchy reference to Rust {bits}/{channels} {entropy} {levels}"
                    );
                }
            }
            let deferred = run(&["-p", "-a", "-c", "-n", "src.pnm"], "ref.jpg");
            assert!(deferred.windows(6).any(|s| s == [255, 220, 0, 4, 0, 13]));
            assert_eq!(decode_reference(&mut ds, deferred, channels), samples);
            for restart in ["0", "19"] {
                let encoded = run(&["-p", "-a", "-c", "-z", restart, "src.pnm"], "ref.jpg");
                let actual = decode_reference(&mut ds, encoded, channels);
                assert!(
                    actual == samples,
                    "reference to Rust {bits}/{channels} restart {restart} first mismatch {:?}",
                    actual.iter().zip(&samples).position(|(a, b)| a != b)
                );
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn arithmetic_predictors_preserve_signed_samples() {
    let mut ds = Dataset::new();
    let pixels: Vec<i16> = (0..19 * 13)
        .map(|i| (i as i16).wrapping_mul(1188))
        .collect();
    let frames = [GrayImage::from_data(19, 13, pixels.clone()).unwrap()];
    for predictor in 1..=7 {
        let opts = LosslessOptions {
            predictor,
            point_transform: 2,
            restart_rows: 1,
            precision: 16,
        };
        ds.set_signed_arithmetic_jpeg_gray_frames(&frames, opts)
            .unwrap();
        let data = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
        assert!(data.windows(6).any(|v| v == [255, 221, 0, 4, 0, 19]));
        assert!(data.windows(2).any(|v| v == [255, 208]));
        let sos = data.windows(2).position(|v| v == [255, 218]).unwrap();
        assert_eq!(&data[sos + 7..sos + 10], &[predictor, 0, 2]);
        // T.81 H.1.2.1 uses the reduced precision for the initial prediction.
        // Entropy data must match an explicit 14-bit stream, including resets.
        let reduced =
            GrayImage::from_data(19, 13, pixels.iter().map(|&v| (v as u16) >> 2).collect())
                .unwrap();
        let mut reference = Dataset::new();
        reference
            .set_arithmetic_jpeg_gray_frames(
                &[reduced],
                LosslessOptions {
                    precision: 14,
                    point_transform: 0,
                    ..opts
                },
            )
            .unwrap();
        let original = reference
            .pixel_data()
            .unwrap()
            .encapsulated_frame(0)
            .unwrap();
        assert_eq!(&data[sos + 10..], &original[sos + 10..]);

        assert!(fragmented(&ds)
            .gray_frame(0)
            .unwrap()
            .data()
            .iter()
            .zip(&pixels)
            .all(|(&v, &p)| v as i16 == p));
    }
    for (predictor, point_transform, restart_rows) in
        [(0, 0, 0), (8, 0, 0), (1, 3, 0), (1, 16, 0), (1, 0, 3450)]
    {
        let opts = LosslessOptions {
            predictor,
            point_transform,
            restart_rows,
            precision: 16,
        };
        assert!(ds
            .set_signed_arithmetic_jpeg_gray_frames(&frames, opts)
            .is_err());
    }
    assert_eq!(ds.gray_frame(0).unwrap().data()[1], 1188);
}

#[test]
fn dnl_replaces_nonzero_height_after_first_scan() {
    let image = GrayImage::from_data(9, 7, (0..63).map(|i| i * 3).collect()).unwrap();
    for uid in DCT.iter().map(|p| p.0).chain([
        JPEG_EXTENDED,
        JPEG_LOSSLESS_ARITHMETIC,
        JPEG_LOSSLESS_HIERARCHICAL,
        #[cfg(feature = "color-jpeg")]
        JPEG_BASELINE,
    ]) {
        let codec = codec_for_transfer_syntax(uid).unwrap();
        let mut data = Vec::new();
        codec.encode(&image, &mut data).unwrap();
        let expected = codec.decode(&data, 9, 7).unwrap();
        let sof = data
            .windows(2)
            .position(|v| matches!(v, [255, 0xc0..=0xc3 | 0xc9..=0xcb]))
            .unwrap();
        let sos = data.windows(2).position(|v| v == [255, 218]).unwrap();
        let start = sos + 2 + usize::from(u16::from_be_bytes([data[sos + 2], data[sos + 3]]));
        let end = start
            + data[start..]
                .windows(2)
                .position(|v| v[0] == 255 && v[1] != 0)
                .unwrap();
        let height = data[sof + 6];
        data[sof + 6] = 99;
        if uid == JPEG_LOSSLESS_HIERARCHICAL {
            let dhp = data.windows(2).position(|v| v == [255, 222]).unwrap();
            data[dhp + 6] = 0;
        }
        data.splice(end..end, [255, 220, 0, 6, 0, height, 255, 217]);
        assert_eq!(codec.decode(&data, 9, 7).unwrap(), expected, "{uid}");
        assert_eq!(
            sniff_codec(&data).unwrap().decode(&data, 0, 0).unwrap(),
            expected,
            "{uid}"
        );
        data.splice(end..end, [255, 254, 0, 2]);
        assert!(codec.decode(&data, 9, 7).is_err(), "{uid}");
    }
}

#[test]
fn lossless_hierarchy() {
    for (uid, key) in [
        (JPEG_LOSSLESS_HIERARCHICAL, "jpeg-lossless-hierarchical"),
        (
            JPEG_LOSSLESS_HIERARCHICAL_ARITHMETIC,
            "jpeg-lossless-hierarchical-arithmetic",
        ),
    ] {
        let codec = codec_by_name(key).unwrap();
        assert_eq!(codec.transfer_syntax_uid(), uid);
        let mut ds = Dataset::new();
        for (w, h) in [(1, 1), (1, 8), (9, 1), (19, 13), (20, 14)] {
            for bits in [2, 8, 12, 16] {
                let max = u16::MAX >> (16 - bits);
                let words: Vec<_> = (0..w * h)
                    .map(|i| (i as u16).wrapping_mul(33917).rotate_left(i % 16) & max)
                    .collect();
                let gray = GrayImage::from_data(w, h, words.clone()).unwrap();
                ds.set_gray_frames(std::slice::from_ref(&gray), bits, uid)
                    .unwrap();
                let frame = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
                assert_eq!(sniff_codec(frame).unwrap().transfer_syntax_uid(), uid);
                assert_eq!(
                    fragmented(&ds).gray_frame(0).unwrap(),
                    gray,
                    "{key} {bits} {w}x{h}"
                );
                let rgb =
                    RgbImage::from_data(w, h, words.iter().map(|&v| [v, max - v, v / 2]).collect())
                        .unwrap();
                ds.set_rgb_frames(std::slice::from_ref(&rgb), bits, uid)
                    .unwrap();
                assert!(
                    fragmented(&ds).rgb_frame(0).unwrap() == rgb,
                    "{key} {bits} {w}x{h}"
                );
            }
        }
    }
}

#[test]
fn hierarchy_rejects_inconsistent_frames() {
    let codec = codec_for_transfer_syntax(JPEG_LOSSLESS_HIERARCHICAL).unwrap();
    let mut data = Vec::new();
    codec.encode(&GrayImage::new(9, 7, 73), &mut data).unwrap();
    for end in 0..data.len() {
        assert!(codec.decode(&data[..end], 9, 7).is_err(), "prefix {end}");
    }
    assert!(codec.decode(&data, 7, 9).is_err());
    assert!(decode_frame(&data, 9, 7, JPEG_LOSSLESS_HIERARCHICAL_ARITHMETIC).is_err());
    let marker = |code| data.windows(2).rposition(|v| v == [255, code]).unwrap();
    let exp = marker(0xdf);
    let sof = marker(0xc7);
    let scan = marker(0xda);
    for (offset, value) in [
        (exp + 4, 0x22),
        (exp + 4, 0),
        (sof + 1, 0xc3),
        (sof + 4, 8),
        (sof + 8, 8),
        (sof + 10, 2),
        (scan + 7, 1),
        (scan + 9, 16),
    ] {
        let mut bad = data.clone();
        bad[offset] = value;
        assert!(codec.decode(&bad, 9, 7).is_err(), "offset {offset}");
    }
    data.splice(exp..exp, [255, 223, 0, 3, 17]);
    assert!(codec.decode(&data, 9, 7).is_err());
}

#[test]
fn hierarchical_dct_rejects_inconsistent_headers_and_scans() {
    for (uid, _) in HIERARCHICAL_DCT {
        let c = codec_for_transfer_syntax(uid).unwrap();
        let mut data = Vec::new();
        c.encode(&GrayImage::new(17, 9, 750), &mut data).unwrap();
        let marker = |code| data.windows(2).position(|v| v == [255, code]).unwrap();
        let exp = marker(0xdf);
        let sos = marker(0xda);
        let rst = marker(0xd0);
        for (i, v) in [
            (exp + 4, 0x02),
            (exp + 4, 0),
            (sos + 5, 0xff),
            (sos + 6, 0x44),
            (sos + 7, 64),
            (sos + 9, 15),
            (rst + 1, 0xd4),
        ] {
            let mut bad = data.clone();
            bad[i] = v;
            assert!(c.decode(&bad, 17, 9).is_err(), "{uid} offset {i}");
        }
        for end in [2, exp, exp + 1, sos + 2, rst, data.len() - 1] {
            assert!(c.decode(&data[..end], 17, 9).is_err());
        }
        for (wrong, _) in HIERARCHICAL_DCT {
            if uid != wrong {
                assert!(decode_frame(&data, 17, 9, wrong).is_err());
            }
        }
    }
}
