#![cfg(feature = "htj2k")]

use jpeg2k::{decode_planar64, DecodeOptions};
use std::{env, fs, path::PathBuf};

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn low_budget_irreversible_statistics() {
    let root = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").unwrap());
    let mut opts = DecodeOptions::default();
    opts.high_throughput = true;
    // Each tuple records Kakadu's peak and MSE from the insert's stats.txt
    // followed by an empirical bound on the absolute MSE difference.
    // The irreversible 9/7 planes differ between implementations. These
    // regression limits are not ISO acceptance thresholds.
    for (profile, id, references) in [
        (
            0,
            4,
            &[
                (2, 0.059733, 0.0027),
                (2, 0.053141, 0.0054),
                (2, 0.054290, 0.0025),
            ][..],
        ),
        (
            0,
            5,
            &[
                (0, 0., 0.),
                (1, 0.000081, 0.000007),
                (1, 0.000011, 0.000005),
                (2, 0.000111, 0.0000005),
            ][..],
        ),
        // Component 0 uses Maxshift and an irreversible transform.
        // The mixed stream retains it intact at the same budget.
        (
            0,
            6,
            &[
                (2198, 49765.935365, 1970.17),
                (0, 0., 0.),
                (0, 0., 0.),
                (191, 1677.825416, 0.0004),
            ][..],
        ),
        (
            1,
            2,
            &[
                (2, 0.062126, 0.0031),
                (2, 0.054938, 0.0057),
                (2, 0.056699, 0.0027),
            ][..],
        ),
        (
            1,
            3,
            &[
                (0, 0., 0.),
                (1, 0.016738, 0.0009),
                (2, 0.025322, 0.0014),
                (2, 0.000111, 0.0000005),
            ][..],
        ),
    ] {
        let name = format!("p{profile}_{id:02}");
        let read = |mode: &str, budget| {
            let path = root.join(format!(
                "htj2k_bsets_profile{profile}/{name}_bset/ds{profile}_{mode}_{id:02}_b{budget}.j2k"
            ));
            decode_planar64(&fs::read(path).unwrap(), opts).unwrap()
        };
        let full = read("ht", if id == 6 { 18 } else { 12 });
        let low = read("ht", 11);
        let original = decode_planar64(
            &fs::read(root.join(format!("codestreams_profile{profile}/{name}.j2k"))).unwrap(),
            Default::default(),
        )
        .unwrap();
        if id == 6 {
            let mixed = read("hm", 11);
            assert!(read("hm", 18) == original, "full mixed differs from Part 1");
            assert!(mixed.components[0] == original.components[0]);
            assert!(mixed.components[1..] == low.components[1..]);
        }
        assert!(full == original, "{name}: full HT differs from Part 1");
        assert_eq!(full.components.len(), references.len());
        assert_eq!(low.components.len(), references.len());
        for (c, &(peak, mse, tolerance)) in references.iter().enumerate() {
            let a = &low.components[c].samples;
            let b = &full.components[c].samples;
            assert_eq!(a.len(), b.len());
            let mut max = 0;
            let mut sum = 0;
            for (&i, &j) in a.iter().zip(b) {
                let d = i.abs_diff(j);
                max = max.max(d);
                sum += d * d;
            }
            let actual = sum as f64 / a.len() as f64;
            let extra = match (profile, id, c) {
                (0, 6, 0) => 30,
                (1, 3, 1) => 1,
                _ => 0,
            };
            assert!(
                max <= peak + extra,
                "{name} component {c}: peak {max} vs {peak}"
            );
            assert!(
                (actual - mse).abs() <= tolerance,
                "{name} component {c}: MSE {actual} vs {mse}"
            );
        }
    }
}
