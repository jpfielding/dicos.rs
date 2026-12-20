#![cfg(feature = "htj2k")]

use jpeg2k::{decode_planar64, DecodeOptions};
use std::{env, fs, path::PathBuf};

// ISO/IEC 15444-4 electronic insert, htj2k_bsets_profileP/pP_NN_bset/stats.txt.
// Kakadu's reported errors are measured
// on 8-bit PGM for signed 4-bit inputs and at native precision for 8- and 12-bit planes.
// The signed-to-unsigned bias cancels when subtracting samples.
#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn reference_budget_errors() {
    let root = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").unwrap());
    let mut opts = DecodeOptions::default();
    opts.high_throughput = true;
    let check = |profile, mode: &str, id, budget, full, expected: &[(u64, f64)]| {
        let read = |b| {
            let path = root.join(format!("htj2k_bsets_profile{profile}/p{profile}_{id:02}_bset/ds{profile}_{mode}_{id:02}_b{b}.j2k"));
            decode_planar64(&fs::read(path).unwrap(), opts).unwrap()
        };
        let low = read(budget);
        let high = read(full);
        assert_eq!(low.components.len(), expected.len());
        assert_eq!(high.components.len(), expected.len());
        for (c, &(peak, mse)) in expected.iter().enumerate() {
            let a = &low.components[c];
            let b = &high.components[c];
            assert_eq!(a.signed, matches!(id, 3 | 7 | 8 | 15));
            assert_eq!(a.signed, b.signed);
            assert_eq!(a.precision, b.precision);
            assert_eq!(a.samples.len(), b.samples.len());
            let shift = match a.precision {
                4 => 4,
                8 | 12 => 0,
                _ => panic!("unexpected sample depth"),
            };
            let mut max = 0;
            let mut sum = 0;
            for (&x, &y) in a.samples.iter().zip(&b.samples) {
                let diff = (x as i64).abs_diff(y as i64) << shift;
                max = max.max(diff);
                sum += diff * diff;
            }
            let actual = sum as f64 / a.samples.len() as f64;
            assert_eq!(max, peak, "p{profile} {mode} {id} b{budget} plane {c}");
            // The insert reports six decimal places. Allow single-precision
            // rounding differences even for exactly representable means.
            let tolerance = 0.000_000_5 + 2. * f64::from(f32::EPSILON) * mse;
            assert!(
                (actual - mse).abs() <= tolerance,
                "p{profile} {mode} {id} b{budget} plane {c}: {actual} vs {mse}"
            );
        }
    };
    // Only include additional streams where every plane agrees with
    // the published statistics. Irreversible transforms can differ across
    // decoders, so this is an interoperability check, not a normative limit.
    check(0, "ht", 2, 11, 12, &[(1, 0.000992)]);
    check(1, "ht", 1, 11, 12, &[(1, 0.000331)]);
    check(
        0,
        "ht",
        6,
        15,
        18,
        &[(0, 0.), (0, 0.), (0, 0.), (11, 6.659204)],
    );
    check(
        0,
        "hm",
        6,
        11,
        18,
        &[(0, 0.), (0, 0.), (0, 0.), (191, 1677.825416)],
    );
    let check =
        |id, budget, full, expected: &[(u64, f64)]| check(0, "ht", id, budget, full, expected);
    for id in [3, 15] {
        check(id, 11, 14, &[(64, 27.726566)]);
    }
    check(
        7,
        11,
        16,
        &[(39, 18.864944), (35, 17.385110), (47, 18.595790)],
    );
    check(7, 15, 16, &[(2, 0.047184), (2, 0.020661), (2, 0.045872)]);
    check(
        8,
        11,
        16,
        &[(38, 35.281310), (34, 20.025873), (38, 33.243848)],
    );
    check(8, 15, 16, &[(0, 0.), (1, 0.000466), (0, 0.)]);
}
