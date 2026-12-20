//! ISO/IEC 15444-4 reference component comparisons.
use jpeg2k::{decode_planar, DecodeOptions};
use std::{env, fs, path::PathBuf};

// ITU-T T.803 (02/2024), Tables C.6–C.8. Unlisted planes require exact samples.
fn limits(name: &str, c: usize) -> (u16, f64) {
    match name {
        "p0_04" => [(5, 0.776), (4, 0.626), (6, 1.070)][c],
        "p0_05" => [(2, 0.319), (2, 0.323), (2, 0.317), (0, 0.)][c],
        "p0_06" => [(635, 11287.), (403, 6124.), (378, 3968.), (0, 0.)][c],
        "p1_02" => [(5, 0.765), (4, 0.616), (6, 1.051)][c],
        "p1_03" => [(2, 0.311), (2, 0.280), (1, 0.267), (0, 0.)][c],
        "p1_04" => (624, 3080.),
        "p1_05" => (40, [8.458, 9.716, 10.154][c]),
        "p1_06" => (2, 0.600),
        "hifi_p1_02" => [(43, 80.), (33, 62.), (38, 72.)][c],
        "hifi_ht1_02" => [(47, 82.), (36, 65.), (42, 86.)][c],
        _ => (0, 0.),
    }
}

fn compare(path: &str, stream: &str, reference: &str, ht: bool) {
    let root = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").expect("ISO files directory"));
    let bytes = fs::read(root.join(path)).unwrap();
    let mut opts = DecodeOptions::default();
    opts.high_throughput = ht;
    opts.reduce = u8::from(stream == "p0_08");
    let image = decode_planar(&bytes, opts).unwrap_or_else(|e| panic!("{stream}: {e}"));
    let header = jpeg2k::read_header(&bytes).unwrap();
    if header.tiles_x > 1 || header.tiles_y > 1 {
        opts.threads = std::num::NonZeroUsize::new(3);
        let threaded = decode_planar(&bytes, opts).unwrap();
        assert!(
            threaded == image,
            "{stream}: threaded reconstruction differs"
        );
    }
    // Only the first four planes of this 257-component ramp have PGX files.
    let references = if stream == "p0_13" {
        assert_eq!(image.components.len(), 257);
        for (i, plane) in image.components.iter().enumerate() {
            assert_eq!(plane.samples, [i as u16 % 256]);
        }
        &image.components[..4]
    } else {
        &image.components[..]
    };
    for (c, plane) in references.iter().enumerate() {
        let pgx = root.join(format!("{reference}-{c}.pgx"));
        let data = fs::read(&pgx).unwrap_or_else(|e| panic!("{} {e}", pgx.display()));
        let mut lines = data.splitn(2, |&b| b == b'\n');
        let header = std::str::from_utf8(lines.next().unwrap()).unwrap();
        let fields: Vec<_> = header.split_whitespace().collect();
        let bits = fields[2].parse::<i8>().unwrap();
        assert_eq!(
            (plane.precision, plane.signed),
            (bits.unsigned_abs(), bits < 0),
            "{stream} {header}"
        );
        assert_eq!(
            (plane.width, plane.height),
            (fields[3].parse().unwrap(), fields[4].parse().unwrap())
        );
        let samples = lines.next().unwrap();
        let width = usize::from(plane.precision.div_ceil(8));
        assert_eq!(samples.len(), plane.samples.len() * width);
        let mut peak = 0;
        let mut total = 0u64;
        for (&v, raw) in plane.samples.iter().zip(samples.chunks_exact(width)) {
            let value = match raw {
                [a] => u16::from(*a),
                [a, b] if fields[1] == "LM" => u16::from_le_bytes([*a, *b]),
                [a, b] => u16::from_be_bytes([*a, *b]),
                _ => unreachable!(),
            };
            let shift = 16 - plane.precision;
            let expected = if plane.signed {
                ((value << shift) as i16 >> shift) as u16
            } else {
                value
            };
            let diff = if plane.signed {
                (v as i16).abs_diff(expected as i16)
            } else {
                v.abs_diff(expected)
            };
            peak = peak.max(diff);
            total += u64::from(diff).pow(2);
        }
        let mse = total as f64 / plane.samples.len() as f64;
        let (max_peak, max_mse) = limits(stream, c);
        assert!(
            peak <= max_peak && mse <= max_mse,
            "{path} plane {c}: peak {peak}, MSE {mse}"
        );
    }
    assert!(!root
        .join(format!("{reference}-{}.pgx", references.len()))
        .exists());
}

// The largest supplied magnitude budget for each HT or mixed set
// uses the same reference planes as the original Part 1 codestream.
fn profiles(mut check: impl FnMut(usize, &str, &str, bool)) {
    for (profile, budgets) in [
        (
            0,
            &[
                11, 12, 14, 12, 12, 18, 16, 16, 11, 11, 10, 11, 11, 11, 14, 11,
            ][..],
        ),
        (1, &[12, 12, 12, 9, 11, 11, 11][..]),
    ] {
        for (i, budget) in budgets.iter().enumerate() {
            let id = i + 1;
            let name = format!("p{profile}_{id:02}");
            check(
                profile,
                &name,
                &format!("codestreams_profile{profile}/{name}.j2k"),
                false,
            );
            if cfg!(feature = "htj2k") {
                let dir = format!("htj2k_bsets_profile{profile}/{name}_bset");
                check(
                    profile,
                    &name,
                    &format!("{dir}/ds{profile}_ht_{id:02}_b{budget}.j2k"),
                    true,
                );
                if profile == 0 && matches!(id, 6 | 15) {
                    let bits = if id == 6 { 18 } else { 8 };
                    check(
                        profile,
                        &name,
                        &format!("{dir}/ds0_hm_{id:02}_b{bits}.j2k"),
                        true,
                    );
                }
            }
        }
    }
}

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn iso_profiles() {
    profiles(|profile, name, path, ht| {
        compare(
            path,
            name,
            &format!("reference_class1_profile{profile}/c1{name}"),
            ht,
        );
    });
}

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn iso_high_fidelity() {
    let reference = "reference_class1HF_profile1/hifi_02";
    compare(
        "codestreams_hifi/hifi_p1_02.j2k",
        "hifi_p1_02",
        reference,
        false,
    );
    #[cfg(feature = "htj2k")]
    compare(
        "codestreams_hifi/hifi_ht1_02.j2k",
        "hifi_ht1_02",
        reference,
        true,
    );
}

// T.803 B.2.3.1 and Tables C.1, C.4. Compare the upper-left 128 x 128
// samples of component zero after resolution and bit-depth reduction.
#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn iso_class_zero() {
    let root = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").expect("ISO files directory"));
    profiles(|profile, name, path, ht| {
        let bytes = fs::read(root.join(path)).unwrap();
        let cases: &[(u8, u16, f64)] = match name {
            "p0_03" | "p0_15" => &[(0, 0, 0.), (1, 0, 0.)],
            "p0_04" => &[(3, 33, 55.8)],
            "p0_05" => &[(3, 54, 68.)],
            "p0_06" => &[(3, 109, 743.)],
            "p0_07" => &[(0, 10, 0.34)],
            "p0_08" => &[(5, 7, 6.72)],
            "p0_09" => &[(2, 4, 1.47)],
            "p0_10" => &[(0, 10, 2.84)],
            "p0_14" => &[(2, 0, 0.)],
            "p1_02" => &[(3, 35, 74.)],
            "p1_03" => &[(3, 28, 18.8)],
            "p1_04" => &[(0, 2, 0.550), (3, 128, 2042.)],
            "p1_05" => &[(4, 128, 16384.)],
            "p1_06" => &[(1, 128, 16384.)],
            _ => &[(0, 0, 0.)],
        };
        for &(reduce, max_peak, max_mse) in cases {
            let suffix = if cases.len() == 1 {
                String::new()
            } else {
                format!("r{reduce}")
            };
            let file = format!("reference_class0_profile{profile}/c0{name}{suffix}.pgx");
            let data = fs::read(root.join(&file)).unwrap();
            let mut opts = DecodeOptions::default();
            opts.reduce = reduce;
            opts.high_throughput = ht;
            let image = decode_planar(&bytes, opts).unwrap_or_else(|e| panic!("{file}: {e}"));
            let planes = &image.components;
            let first = &planes[0];
            let w = first.width.min(128) as usize;
            let h = first.height.min(128) as usize;
            let samples = data.splitn(2, |&b| b == b'\n').nth(1).unwrap();
            assert_eq!(samples.len(), w * h, "{file}");
            let mut peak = 0;
            let mut sum = 0u64;
            for (i, &byte) in samples.iter().enumerate() {
                let j = i / w * first.width as usize + i % w;
                let value = match name {
                    "p0_04" | "p1_02" | "p1_05" | "p1_06" => {
                        let [r, g, b] = [0, 1, 2].map(|c| f64::from(planes[c].samples[j]));
                        (0.299 * r + 0.587 * g + 0.114 * b).round() as i16
                    }
                    "p0_10" | "p0_13" | "p0_14" => {
                        let [r, g, b] = [0, 1, 2].map(|c| planes[c].samples[j] as i16);
                        (r + 2 * g + b) >> 2
                    }
                    _ => first.samples[j] as i16,
                } >> first.precision.saturating_sub(8);
                let expected = if first.signed {
                    let shift = 8 - first.precision.min(8);
                    i16::from((byte << shift) as i8 >> shift)
                } else {
                    i16::from(byte)
                };
                let diff = value.abs_diff(expected);
                peak = peak.max(diff);
                sum += u64::from(diff).pow(2);
            }
            let mse = sum as f64 / samples.len() as f64;
            assert!(
                peak <= max_peak && mse <= max_mse,
                "{path} {file}: peak {peak}, MSE {mse}"
            );
        }
    });
}
