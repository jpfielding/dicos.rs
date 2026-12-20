#![cfg(feature = "encode")]
//! Sample widths that exceed the original u16 API.
use jpeg2k::{self as j2k, Jpeg2kOptions};
use std::process::Command;

#[test]
fn grayscale_precisions_signedness_and_boundaries() {
    for bits in 17..=32 {
        let mut opts = Jpeg2kOptions::default();
        opts.precision = bits;
        opts.image_origin = (3, 1);
        opts.tile_width = 17;
        opts.tile_height = 21;
        opts.num_decomp_levels = 3;
        opts.preview_layers = vec![16, 4];
        let max = u32::MAX >> (32 - bits);
        let half = 1 << (bits - 1);
        for signed in [false, true] {
            opts.signed = signed;
            let values: Vec<_> = (0..41 * 35u32)
                .map(|i| {
                    let v = match i % 7 {
                        0 => 0,
                        1 => max,
                        2 => half,
                        3 => half - 1,
                        _ => i.wrapping_mul(0xdeadbeef) & max,
                    };
                    if signed {
                        v.wrapping_sub(half)
                    } else {
                        v
                    }
                })
                .collect();
            let mut stream = Vec::new();
            j2k::encode_gray32(&values, 41, 35, &opts, &mut stream).unwrap();
            let (actual, w, h) = j2k::decode_gray32(&stream, 0, 0, Default::default()).unwrap();
            assert_eq!((w, h), (41, 35));
            assert!(values == actual, "{bits} signed {signed}");
            assert!(j2k::decode(&stream, 41, 35).is_err());
            assert!(j2k::decode_planar(&stream, Default::default()).is_err());
        }
    }
}

#[test]
fn wide_rgb_and_native_planes() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 32;
    opts.tile_width = 19;
    opts.tile_height = 23;
    let pixels: Vec<_> = (0..47 * 53u32)
        .map(|i| match i % 5 {
            0 => [0, u32::MAX, 0],
            1 => [u32::MAX, 0, u32::MAX],
            _ => [i.wrapping_mul(0x9e3779b9), u32::MAX - i, i << 20],
        })
        .collect();
    for mct in [false, true] {
        opts.multi_component_transform = mct;
        let mut stream = Vec::new();
        j2k::encode_rgb32(&pixels, 47, 53, &opts, &mut stream).unwrap();
        assert!(j2k::decode_rgb32(&stream, 47, 53, Default::default()).unwrap() == pixels);
        assert!(j2k::decode_rgb(&stream, 47, 53, Default::default()).is_err());
        let planes = j2k::decode_planar32(&stream, Default::default()).unwrap();
        let mut second = Vec::new();
        j2k::encode_planar32(&planes, &opts, &mut second).unwrap();
        assert!(stream == second);
    }
}

#[test]
fn precision_must_fit_input_words() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 24;
    let mut out = Vec::new();
    assert!(j2k::encode(&[0], 1, 1, &opts, &mut out).is_err());
    assert!(j2k::encode_gray32(&[1 << 24], 1, 1, &opts, &mut out).is_err());
    opts.signed = true;
    assert!(j2k::encode_gray32(&[1 << 23], 1, 1, &opts, &mut out).is_err());
    assert!(j2k::encode_gray32(&[(-8388609i32) as u32], 1, 1, &opts, &mut out).is_err());
    opts.precision = 33;
    assert!(j2k::encode_gray32(&[0], 1, 1, &opts, &mut out).is_err());
    assert!(out.is_empty());
}

#[test]
fn openjpeg_wide_pgx() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("dicos_wide_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for bits in [17, 20, 24] {
        let mut opts = Jpeg2kOptions::default();
        opts.precision = bits;
        opts.num_decomp_levels = 2;
        let mask = u32::MAX >> (32 - bits);
        for signed in [false, true] {
            opts.signed = signed;
            let words: Vec<_> = (0..4096u32)
                .map(|i| {
                    let sample = i.wrapping_mul(42571231) & mask;
                    if signed {
                        sample.wrapping_sub(1 << (bits - 1))
                    } else {
                        sample
                    }
                })
                .collect();
            let sign = if signed { '-' } else { '+' };
            let mut pgx = format!("PG ML {sign} {bits} 64 64\n").into_bytes();
            pgx.extend(words.iter().flat_map(|v| v.to_be_bytes()));
            let run = |tool: &str, args: &[&str]| {
                let result = Command::new(tool)
                    .current_dir(&dir)
                    .args(args)
                    .output()
                    .unwrap();
                assert!(result.status.success(), "{result:?}");
            };
            if !signed {
                std::fs::write(dir.join("input.pgx"), &pgx).unwrap();
                run(
                    "opj_compress",
                    &["-i", "input.pgx", "-o", "from_opj.j2k", "-n", "3"],
                );
            }
            // OpenJPEG infers precision from the largest positive PGX value,
            // dropping a sign bit. The unsigned stream already has identical
            // centered coefficients. Only change the SIZ level-shift flag.
            let mut reference = std::fs::read(dir.join("from_opj.j2k")).unwrap();
            assert_eq!(reference[42], bits - 1);
            if signed {
                reference[42] |= 0x80;
            }
            let (decoded, _, _) =
                j2k::decode_gray32(&reference, 64, 64, Default::default()).unwrap();
            assert!(decoded == words, "OpenJPEG encode {bits} {sign}");
            // SIZ controls unsigned level shifting after inverse DWT. Keep
            // OpenJPEG's packets and QCD intact to check the 32-bit midpoint
            // independently of the Rust encoder.
            reference[42] = 31 | if signed { 0x80 } else { 0 };
            let (wide, _, _) = j2k::decode_gray32(&reference, 64, 64, Default::default()).unwrap();
            let bias = if signed {
                0
            } else {
                (1u32 << 31) - (1u32 << (bits - 1))
            };
            assert!(wide
                .iter()
                .zip(&words)
                .all(|(&v, &original)| v == original + bias));
            let mut encoded = Vec::new();
            j2k::encode_gray32(&words, 64, 64, &opts, &mut encoded).unwrap();
            std::fs::write(dir.join("from_rust.j2k"), encoded).unwrap();
            run(
                "opj_decompress",
                &["-i", "from_rust.j2k", "-o", "output.pgx"],
            );
            assert!(
                std::fs::read(dir.join("output_0.pgx")).unwrap() == pgx,
                "OpenJPEG decode {bits} {sign}"
            );
        }
    }
    // OpenJPEG's encoder loses low bits on some wide inputs. Its decoder
    // can still verify our full-range output below its 31-plane cutoff.
    for levels in [0, 2] {
        let mut opts = Jpeg2kOptions::default();
        opts.num_decomp_levels = levels;
        for bits in 25..=if levels == 0 { 30 } else { 29 } {
            opts.precision = bits;
            let mask = (1u32 << bits) - 1;
            for signed in [false, true] {
                opts.signed = signed;
                let pixels: Vec<_> = (0..4096u32)
                    .map(|i| {
                        let x = match i {
                            0 => 0,
                            1 => mask,
                            _ => i.wrapping_mul(42571231) & mask,
                        };
                        if signed {
                            x.wrapping_sub(1 << (bits - 1))
                        } else {
                            x
                        }
                    })
                    .collect();
                let mut encoded = Vec::new();
                j2k::encode_gray32(&pixels, 64, 64, &opts, &mut encoded).unwrap();
                std::fs::write(dir.join("wide.j2k"), encoded).unwrap();
                let result = Command::new("opj_decompress")
                    .current_dir(&dir)
                    .args(["-i", "wide.j2k", "-o", "wide.pgx"])
                    .output()
                    .unwrap();
                assert!(result.status.success(), "{result:?}");
                let sign = if signed { '-' } else { '+' };
                let mut expected = format!("PG ML {sign} {bits} 64 64\n").into_bytes();
                expected.extend(pixels.iter().flat_map(|v| v.to_be_bytes()));
                assert!(
                    std::fs::read(dir.join("wide_0.pgx")).unwrap() == expected,
                    "OpenJPEG decode {bits} {sign}, {levels} levels"
                );
            }
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn wide_scalar_coding_rejects_lossless_only_and_keeps_sign() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 32;
    opts.signed = true;
    opts.num_decomp_levels = 2;
    opts.quantization = j2k::Quantization::ScalarExpounded(vec![j2k::QuantizationStep {
        exponent: 24,
        mantissa: 0,
    }]);
    let samples: Vec<_> = (0..32 * 31u32)
        .map(|i| i.wrapping_mul(0x9e3779b9))
        .collect();
    let mut stream = Vec::new();
    j2k::encode_gray32(&samples, 32, 31, &opts, &mut stream).unwrap();
    let mut strict = j2k::DecodeOptions::default();
    strict.require_reversible = true;
    assert!(j2k::decode_gray32(&stream, 32, 31, strict).is_err());
    let (actual, _, _) = j2k::decode_gray32(&stream, 32, 31, Default::default()).unwrap();
    assert!(actual
        .iter()
        .zip(&samples)
        .all(|(&a, &b)| (a as i32).abs_diff(b as i32) < 8192));
}

#[test]
fn maxshift_full_range_requires_packet_split() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 32;
    opts.num_decomp_levels = 0;
    opts.regions_of_interest.push(j2k::RegionOfInterest {
        x: 0..1,
        y: 0..1,
        component: None,
    });
    let values = [0, u32::MAX, 1, 1 << 31];
    let mut output = Vec::new();
    let error = j2k::encode_gray32(&values, 2, 2, &opts, &mut output).unwrap_err();
    assert!(error.to_string().contains("164 passes"));
    assert!(output.is_empty());
    opts.preview_layers = vec![33];
    j2k::encode_gray32(&values, 2, 2, &opts, &mut output).unwrap();
    let mut preview = j2k::DecodeOptions::default();
    preview.max_layers = std::num::NonZeroU16::new(1);
    assert_eq!(
        j2k::decode_gray32(&output, 2, 2, preview).unwrap().0,
        [0, 1 << 31, 1 << 31, 1 << 31]
    );
    assert_eq!(
        j2k::decode_gray32(&output, 2, 2, Default::default())
            .unwrap()
            .0,
        values
    );
}

#[test]
fn sample_depths_through_38_bits() {
    for bits in 33..=38 {
        let mut opts = Jpeg2kOptions::default();
        opts.precision = bits;
        opts.num_decomp_levels = 0;
        let half = 1_u64 << (bits - 1);
        // -2^37 needs 38 magnitude planes and cannot fit the 37-plane QCD limit.
        let minimum = u64::from(bits == 38);
        for signed in [false, true] {
            opts.signed = signed;
            let pixels = [minimum, half - 1, half, half + 1, 2 * half - 1].map(|v| {
                if signed {
                    v.wrapping_sub(half)
                } else {
                    v
                }
            });
            let mut bytes = Vec::new();
            j2k::encode_gray64(&pixels, 5, 1, &opts, &mut bytes).unwrap();
            assert_eq!(
                j2k::decode_gray64(&bytes, 5, 1, Default::default())
                    .unwrap()
                    .0,
                pixels
            );
            assert!(j2k::decode_gray32(&bytes, 5, 1, Default::default()).is_err());
            let image = j2k::decode_planar64(&bytes, Default::default()).unwrap();
            let plane = &image.components[0];
            assert_eq!((plane.precision, plane.signed), (bits, signed));
            assert_eq!(plane.samples, pixels);
            let mut recoded = Vec::new();
            j2k::encode_planar64(&image, &opts, &mut recoded).unwrap();
            assert_eq!(bytes, recoded);
        }
    }
}

#[test]
fn transformed_38_bit_color_and_maxshift() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 38;
    opts.num_decomp_levels = 3;
    opts.multi_component_transform = true;
    opts.image_origin = (1, 3);
    opts.tile_width = 13;
    opts.tile_height = 11;
    opts.preview_layers = vec![37, 15];
    opts.regions_of_interest.push(j2k::RegionOfInterest {
        x: 4..14,
        y: 1..6,
        component: None,
    });
    let half = 1_u64 << 37;
    let pixels: Vec<_> = (0..31 * 25u64)
        .map(|i| [half + (i << 23), half - (i << 22), half + (i << 21)])
        .collect();
    let mut stream = Vec::new();
    j2k::encode_rgb64(&pixels, 31, 25, &opts, &mut stream).unwrap();
    assert_eq!(
        j2k::decode_rgb64(&stream, 31, 25, Default::default()).unwrap(),
        pixels
    );
    assert!(j2k::decode_rgb32(&stream, 31, 25, Default::default()).is_err());
}

#[test]
fn reject_unrepresentable_coefficients_and_sample_widths() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 38;
    opts.num_decomp_levels = 0;
    let mut bytes = Vec::new();
    for word in [0, 1 << 38, 1 << 63, u64::MAX] {
        assert!(j2k::encode_gray64(&[word], 1, 1, &opts, &mut bytes).is_err());
    }
    opts.signed = true;
    for word in [1 << 37, (-(1i64 << 37)) as u64, i64::MIN as u64] {
        assert!(j2k::encode_gray64(&[word], 1, 1, &opts, &mut bytes).is_err());
    }
    opts.precision = 39;
    assert!(j2k::encode_gray64(&[0], 1, 1, &opts, &mut bytes).is_err());
    assert!(bytes.is_empty());
}

#[test]
fn lossy_38_bit_reconstruction_exceeds_i32() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 38;
    opts.num_decomp_levels = 0;
    opts.quantization = j2k::Quantization::ScalarDerived(j2k::QuantizationStep {
        exponent: 24,
        mantissa: 0,
    });
    let pixels = [0, 1 << 34, 1 << 37, (1 << 38) - 1];
    let mut bytes = Vec::new();
    j2k::encode_gray64(&pixels, 4, 1, &opts, &mut bytes).unwrap();
    let decoded = j2k::decode_gray64(&bytes, 4, 1, Default::default())
        .unwrap()
        .0;
    assert!(decoded
        .iter()
        .zip(pixels)
        .all(|(&v, p)| v.abs_diff(p) <= (1 << 14)));
}

#[test]
fn openjpeg_single_pass_at_bit_36() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("dicos_single_pass_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (value, sign) in [(127, -1_i64), (129, 1)] {
        let mut pgm = b"P5\n1 1\n255\n".to_vec();
        pgm.push(value);
        std::fs::write(dir.join("one.pgm"), pgm).unwrap();
        let result = Command::new("opj_compress")
            .current_dir(&dir)
            .args(["-i", "one.pgm", "-o", "one.j2k", "-n", "1"])
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        let mut stream = std::fs::read(dir.join("one.j2k")).unwrap();
        let marker = |id| stream.windows(2).position(|s| s == [0xff, id]).unwrap();
        let (siz, qcd, sot, sod) = (marker(0x51), marker(0x5c), marker(0x90), marker(0x93));
        // OpenJPEG supplies one cleanup pass for a unit magnitude. Preserve
        // its MQ payload. Signal a signed 38-bit component and Mb = 7+31-1.
        stream[siz + 40] = 0x80 | 37;
        stream[qcd + 4] = 7 << 5;
        stream[qcd + 5] = 31 << 3;
        assert_eq!(&stream[sod + 2..sod + 4], &[0xc0, 0x21]);
        // Nonempty, included, no zero planes, one pass, Lblock=3, length=1.
        stream.splice(sod + 2..sod + 4, [0xe1]);
        let length = (stream.len() - sot - 2) as u32;
        stream[sot + 6..sot + 10].copy_from_slice(&length.to_be_bytes());
        let (decoded, _, _) = j2k::decode_gray64(&stream, 1, 1, Default::default()).unwrap();
        // The 36 omitted planes reconstruct at the midpoint.
        assert_eq!(decoded[0] as i64, sign * ((1 << 36) + (1 << 35)));
        stream[siz + 40] = 38;
        assert!(j2k::decode_gray64(&stream, 1, 1, Default::default()).is_err());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn wide_preview_and_scalar_limits() {
    let mut opts = Jpeg2kOptions::default();
    opts.precision = 38;
    opts.num_decomp_levels = 0;
    opts.preview_layers = vec![36, 30];
    let samples = [1, (1 << 38) - 1];
    let mut stream = Vec::new();
    j2k::encode_gray64(&samples, 2, 1, &opts, &mut stream).unwrap();
    let mut preview = j2k::DecodeOptions::default();
    preview.max_layers = std::num::NonZeroU16::new(1);
    assert_eq!(
        j2k::decode_gray64(&stream, 2, 1, preview).unwrap().0,
        [1 << 35, 7 << 35]
    );
    assert_eq!(
        j2k::decode_gray64(&stream, 2, 1, Default::default())
            .unwrap()
            .0,
        samples
    );
    opts.preview_layers = vec![37];
    assert!(opts.validate().is_err());
    opts.preview_layers.clear();
    opts.quantization = j2k::Quantization::ScalarDerived(j2k::QuantizationStep {
        exponent: 31,
        mantissa: 0,
    });
    stream.clear();
    j2k::encode_gray64(&samples, 2, 1, &opts, &mut stream).unwrap();
    assert_eq!(
        j2k::decode_gray64(&stream, 2, 1, Default::default())
            .unwrap()
            .0,
        [0, (1 << 38) - 1]
    );
    opts.quantization = j2k::Quantization::ScalarDerived(j2k::QuantizationStep {
        exponent: 32,
        mantissa: 0,
    });
    assert!(opts.validate().is_err());
}

#[test]
fn maxshift_adapts_to_first_and_later_packet_limits() {
    let mut o = j2k::Jpeg2kOptions::default();
    o.precision = 38;
    o.signed = true;
    o.num_decomp_levels = 0;
    o.tile_width = 1;
    o.regions_of_interest.push(j2k::RegionOfInterest {
        x: 0..1,
        y: 0..1,
        component: None,
    });
    for (layers, expected_shift) in [
        (vec![], 18),
        (vec![1], 19),
        (vec![55], 18),
        (vec![56], 18),
        (vec![60, 5], 23),
        (vec![60, 6], 37),
        (vec![19], 37),
    ] {
        o.preview_layers = layers;
        let samples = [1 << 36, (1 << expected_shift) - 1];
        let mut data = Vec::new();
        j2k::encode_gray64(&samples, 2, 1, &o, &mut data).unwrap();
        let rgn = data.windows(2).position(|v| v == [255, 94]).unwrap();
        assert_eq!(data[rgn + 6], expected_shift, "{:?}", o.preview_layers);
        assert_eq!(
            j2k::decode_planar64(&data, Default::default())
                .unwrap()
                .components[0]
                .samples,
            samples
        );
        if expected_shift < 37 {
            data.clear();
            assert!(
                j2k::encode_gray64(&[samples[0], samples[1] + 1], 2, 1, &o, &mut data).is_err()
            );
            assert!(data.is_empty());
        }
    }
}
