//! Interop tests against a third-party JPEG-LS codec (charls / pillow-jpls).
//!
//! There is no charls CLI in the maintainer's local environment, so this
//! harness is **fixture-driven and self-skipping**: it decodes every
//! `tests/fixtures/interop/*.jls` and compares against a same-stem `.pgm`
//! expectation. When the directory holds no `.jls` files (the checked-in
//! state), it skips with a note so a plain `cargo test` passes everywhere.
//!
//! CI, or a maintainer with charls/pillow-jpls, populates the directory using
//! the recipes in `fixtures/interop/README.md`; the test then really runs.
//!
//! ## Fixture pairing
//!
//! For a stream `foo.jls`, the expectation is `foo.pgm` (binary P5, 8- or
//! 16-bit big-endian). A stream may declare a near-lossless bound in its file
//! name as `...-nearN.jls`; the comparison then allows `|decoded - expected| ≤
//! N` per sample instead of exact equality.

use std::path::{Path, PathBuf};

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/interop")
}

fn read_pgm(path: &Path) -> (u32, u32, Vec<u16>) {
    let d = std::fs::read(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    assert_eq!(&d[..2], b"P5", "{}: not a P5 PGM", path.display());
    let mut i = 2usize;
    let mut toks = Vec::new();
    while toks.len() < 3 {
        while d[i].is_ascii_whitespace() {
            i += 1;
        }
        if d[i] == b'#' {
            while d[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        let s = i;
        while !d[i].is_ascii_whitespace() {
            i += 1;
        }
        toks.push(
            std::str::from_utf8(&d[s..i])
                .unwrap()
                .parse::<u32>()
                .unwrap(),
        );
    }
    i += 1;
    let (w, h, mv) = (toks[0], toks[1], toks[2]);
    let px: Vec<u16> = if mv > 255 {
        d[i..]
            .chunks(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect()
    } else {
        d[i..].iter().map(|&b| b as u16).collect()
    };
    (w, h, px)
}

/// Parse an optional `-nearN` suffix from a stream stem.
fn near_bound(stem: &str) -> i32 {
    stem.rsplit_once("-near")
        .and_then(|(_, n)| n.parse::<i32>().ok())
        .unwrap_or(0)
}

#[test]
fn decode_charls_fixtures() {
    let dir = fixture_dir();
    let mut streams: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().map(|x| x == "jls").unwrap_or(false))
                .collect()
        })
        .unwrap_or_default();
    streams.sort();

    if streams.is_empty() {
        eprintln!(
            "skipping decode_charls_fixtures: no *.jls in {} \
             (populate via fixtures/interop/README.md)",
            dir.display()
        );
        return;
    }

    for jls in streams {
        let stem = jls.file_stem().unwrap().to_str().unwrap().to_string();
        let pgm = dir.join(format!("{stem}.pgm"));
        let (w, h, expected) = read_pgm(&pgm);
        let near = near_bound(&stem);
        let bytes = std::fs::read(&jls).unwrap();
        let (decoded, dw, dh) =
            jpegls::decode(&bytes, w, h).unwrap_or_else(|e| panic!("{stem}: decode failed: {e}"));
        assert_eq!((dw, dh), (w, h), "{stem}: dimensions");
        assert_eq!(decoded.len(), expected.len(), "{stem}: sample count");
        for (idx, (a, b)) in decoded.iter().zip(&expected).enumerate() {
            let diff = (*a as i32 - *b as i32).abs();
            assert!(
                diff <= near,
                "{stem}: sample {idx} diff {diff} exceeds near bound {near} \
                 (decoded {a}, expected {b})"
            );
        }
    }
}

/// ITU-T T.87 Table E.2. Use the original source samples for the encoder
/// comparison, including the six near-lossless streams.
#[test]
#[ignore = "requires the T.87 Annex E jlsimgV100.zip files"]
fn annex_e() {
    use jpegls::{
        decode_sampled_image, encode_sampled_image, EncodeOptions, InterleaveMode, PresetParameters,
    };
    let dir = PathBuf::from(std::env::var_os("T87_FIXTURES").expect("see README"));
    let pgm = |name: &str| read_pgm(&dir.join(format!("TEST{name}.PGM"))).2;
    let rgb = [pgm("8R"), pgm("8G"), pgm("8B")].concat();
    let sampled = [pgm("8R"), pgm("8GR4"), pgm("8BS2")].concat();
    let blue = pgm("8BS2");
    let wide = pgm("16");
    use InterleaveMode::{Line, Planar, Sample};
    for (stem, mode, source) in [
        ("T8C0", Planar, &rgb),
        ("T8C1", Line, &rgb),
        ("T8C2", Sample, &rgb),
        ("T8SS", Line, &sampled),
        ("T8ND", Planar, &blue),
        ("T16", Planar, &wide),
    ] {
        let factors: &[(u8, u8)] = match stem {
            "T8SS" => &[(2, 4), (2, 1), (1, 2)],
            "T8ND" | "T16" => &[(1, 1)],
            _ => &[(1, 1); 3],
        };
        let side = if stem == "T8ND" { 128 } else { 256 };
        for near in [0, 3] {
            let name = format!("{stem}E{near}.JLS");
            let reference = std::fs::read(dir.join(&name)).unwrap();
            let image = decode_sampled_image(&reference).unwrap();
            assert_eq!(image.near, near);
            assert_eq!(image.samples.len(), source.len());
            assert!(
                image
                    .samples
                    .iter()
                    .zip(source)
                    .all(|(x, y)| x.abs_diff(*y) <= u16::from(near)),
                "{name}"
            );
            let mut opts = EncodeOptions::default();
            opts.near = near;
            opts.interleave_mode = mode;
            if stem == "T8ND" {
                opts.presets = Some(PresetParameters {
                    max_value: 255,
                    thresholds: [9; 3],
                    reset: 31,
                });
            }
            let mut encoded = Vec::new();
            encode_sampled_image(source, side, side, factors, &opts, &mut encoded).unwrap();
            let diff = encoded.iter().zip(&reference).position(|(a, b)| a != b);
            assert!(
                encoded == reference,
                "{name} first mismatch {diff:?}, lengths {} vs {}",
                encoded.len(),
                reference.len()
            );
        }
    }
}
