//! Independent exact-sample comparisons for the ISO HT streams supported
//! by jpeg2000-decoder 0.3.2. The full corpus runs in the main crate.
use jpeg2000_decoder::{decode_codestream, decode_jph, TypedSamples};
use jpeg2k::{decode_planar64, DecodeOptions};
use std::{env, fs, path::PathBuf};

#[test]
#[ignore = "requires ISO/IEC 15444-4 electronic insert"]
fn ht_reference_samples() {
    let root = PathBuf::from(env::var_os("JPEG2000_CONFORMANCE").unwrap());
    let mut opts = DecodeOptions::default();
    opts.high_throughput = true;
    let raw = [
        (0, 1, 11),
        (0, 11, 10),
        (0, 12, 11),
        (0, 14, 11),
        (1, 7, 11),
    ]
    .map(|(p, i, b)| format!("htj2k_bsets_profile{p}/p{p}_{i:02}_bset/ds{p}_ht_{i:02}_b{b}.j2k"));
    // 0.3.2 rejects all ten lower budgets and both remaining full
    // budgets (files 6 and 7) with InvalidCodeBlock, even on raw jp2c.
    // Enable the full matrix to check a replacement decoder.
    let all = env::var_os("DICOS_JPH_ALL_BUDGETS").is_some();
    let boxed = (1..=10).flat_map(move |i| {
        let budgets: &[u8] = match i {
            6 | 7 if !all => &[],
            6 => &[11, 15],
            7 => &[11, 15, 19],
            8 => &[11],
            _ if all => &[11, 12],
            _ => &[12],
        };
        budgets
            .iter()
            .map(move |b| format!("testfiles_jph/file{i}_b{b}.jph"))
    });
    for path in raw.into_iter().chain(boxed) {
        let data = fs::read(root.join(&path)).unwrap();
        // File 9 is indexed. decode_jph expands its palette while
        // decode_planar64 exposes indices. Compare the native plane.
        // File 10 has a five-channel header rejected by the peer.
        let peer = if path.contains("/file9_") || path.contains("/file10_") {
            let start = data.windows(4).position(|w| w == b"jp2c").unwrap();
            let len = u32::from_be_bytes(data[start - 4..start].try_into().unwrap()) as usize;
            let end = if len == 0 {
                data.len()
            } else {
                start - 4 + len
            };
            decode_codestream(&data[start + 4..end], &Default::default())
        } else if path.ends_with(".jph") {
            decode_jph(&data, &Default::default())
        } else {
            decode_codestream(&data, &Default::default())
        }
        .unwrap_or_else(|e| panic!("{path}: {e}"));
        let ours = decode_planar64(&data, opts).unwrap();
        assert_eq!(ours.components.len(), peer.components().len(), "{path}");
        for (a, b) in ours.components.iter().zip(peer.components()) {
            assert_eq!((a.width, a.height), (b.width(), b.height()));
            assert_eq!(
                (a.precision, a.signed),
                (b.info().precision, b.info().signed)
            );
            let equal = match b.samples() {
                TypedSamples::Unsigned(v) => a.samples == *v,
                TypedSamples::Signed(v) => {
                    a.samples.iter().map(|&s| s as i64).eq(v.iter().copied())
                }
            };
            assert!(equal, "{path}");
        }
    }
}
