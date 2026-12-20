#![cfg(feature = "htj2k")]
//! Lower-budget irreversible cases complementary to ht_budget_stats.
//! The insert has no lower-budget PGX files. Compare to the independent
//! class 1 planes using the triangle inequality for peak and RMS errors.
//! This is an interoperability bound, not a normative lower-budget limit.
use jpeg2k::{decode_planar, DecodeOptions};
use std::{env, fs, path::PathBuf};

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn lower_budget_irreversible_planes() {
    let root = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").unwrap());
    let mut opts = DecodeOptions::default();
    opts.high_throughput = true;
    // Per component: T.803 full-budget (peak, MSE) from profiles.rs,
    // then Kakadu's B=11 (peak, MSE) from the corresponding stats.txt.
    let check = |profile, id, limits: &[(u16, f64, u16, f64)]| {
        let name = format!("p{profile}_{id:02}");
        let path = root.join(format!(
            "htj2k_bsets_profile{profile}/{name}_bset/ds{profile}_ht_{id:02}_b11.j2k"
        ));
        let image = decode_planar(&fs::read(path).unwrap(), opts).unwrap();
        assert_eq!(image.components.len(), limits.len());
        for (i, (plane, &(peak, mse, loss, delta))) in
            image.components.iter().zip(limits).enumerate()
        {
            let data = fs::read(root.join(format!(
                "reference_class1_profile{profile}/c1{name}-{i}.pgx"
            )))
            .unwrap();
            let header = format!(
                "PG ML {} {} {}\n",
                plane.precision, plane.width, plane.height
            );
            let raw = data.strip_prefix(header.as_bytes()).unwrap();
            assert!(!plane.signed);
            let width = usize::from(plane.precision.div_ceil(8));
            assert_eq!(raw.len(), width * plane.samples.len());
            let mut max = 0;
            let mut sum = 0u64;
            for (&actual, bytes) in plane.samples.iter().zip(raw.chunks_exact(width)) {
                let expected = match bytes {
                    [x] => u16::from(*x),
                    [a, b] => u16::from_be_bytes([*a, *b]),
                    _ => unreachable!(),
                };
                let diff = actual.abs_diff(expected);
                max = max.max(diff);
                sum += u64::from(diff).pow(2);
            }
            let rms = (sum as f64 / plane.samples.len() as f64).sqrt();
            assert!(max.abs_diff(loss) <= peak, "{name} plane {i} peak {max}");
            // Match ht_budget_stats rounding for six decimals and float precision.
            let tolerance = 0.000_000_5 + 2. * f64::from(f32::EPSILON) * delta;
            assert!(
                rms <= mse.sqrt() + (delta + tolerance).sqrt()
                    && rms + mse.sqrt() >= (delta - tolerance).max(0.).sqrt(),
                "{name} plane {i} RMS {rms}"
            );
        }
    };
    check(
        0,
        4,
        &[
            (5, 0.776, 2, 0.059733),
            (4, 0.626, 2, 0.053141),
            (6, 1.070, 2, 0.054290),
        ],
    );
    check(
        0,
        5,
        &[
            (2, 0.319, 0, 0.),
            (2, 0.323, 1, 0.000081),
            (2, 0.317, 1, 0.000011),
            (0, 0., 2, 0.000111),
        ],
    );
    check(
        0,
        6,
        &[
            (635, 11287., 2198, 49765.935365),
            (403, 6124., 0, 0.),
            (378, 3968., 0, 0.),
            (0, 0., 191, 1677.825416),
        ],
    );
    check(
        1,
        2,
        &[
            (5, 0.765, 2, 0.062126),
            (4, 0.616, 2, 0.054938),
            (6, 1.051, 2, 0.056699),
        ],
    );
    check(
        1,
        3,
        &[
            (2, 0.311, 0, 0.),
            (2, 0.280, 1, 0.016738),
            (1, 0.267, 2, 0.025322),
            (0, 0., 2, 0.000111),
        ],
    );
}
