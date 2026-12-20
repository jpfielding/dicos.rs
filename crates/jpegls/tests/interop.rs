#![cfg(feature = "encode")]
//! Interop tests against a third-party JPEG-LS codec (charls / pillow-jpls).
//!
//! There is no charls CLI in the maintainer's local environment, so this
//! harness is **fixture-driven and self-skipping**: it decodes every
//! `tests/fixtures/interop/*.jls` and compares against a same-stem `.pgm`
//! expectation. When the directory holds no `.jls` files (the checked-in
//! state), it skips with a note so a plain `cargo test` passes everywhere.
//!
//! CI uses a pinned CharLS checkout. Maintainers can add local pairs using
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
        check_pair(&jls, &pgm, near_bound(&stem));
    }
}

#[test]
#[ignore = "requires CHARLS_TEST_DATA from the pinned CharLS source"]
fn charls_reference_grayscale() {
    let root = PathBuf::from(std::env::var_os("CHARLS_TEST_DATA").unwrap());
    for (stream, source, near) in [
        (
            "tulips-gray-8bit-512-512-hp-encoder.jls",
            "tulips-gray-8bit-512-512.pgm",
            0,
        ),
        ("test16_rm_5.jls", "conformance/test16.pgm", 0),
        ("conformance/t16e3.jls", "conformance/test16.pgm", 3),
    ] {
        check_pair(&root.join(stream), &root.join(source), near);
    }
}

fn check_pair(jls: &Path, pgm: &Path, near: i32) {
    let stem = jls.display();
    let (w, h, expected) = read_pgm(pgm);
    let bytes = std::fs::read(jls).unwrap();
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
            let mut metadata = Vec::new();
            jpegls::visit_metadata(&reference, |count, segment| {
                assert_eq!(count, 0);
                metadata.push(segment);
                Ok(())
            })
            .unwrap();
            assert_eq!(metadata, jpegls::read_header(&reference).unwrap().metadata);
            let info = jpegls::read_stream_info(&reference).unwrap();
            assert_eq!(info.format, jpegls::StreamFormat::Interchange);
            assert_eq!(info.component_ids.len(), factors.len());
            assert!(info
                .scans
                .iter()
                .all(|s| s.spec.near == near && s.spec.interleave_mode == mode));
            let image = decode_sampled_image(&reference).unwrap();
            assert_eq!(image.near, near);
            // Check an odd-origin crop against the original Annex E planes.
            // T8SS stores green at quarter height and blue at half size.
            let region = jpegls::Region {
                x: 17,
                y: 31,
                width: 13,
                height: 9,
            };
            let mut crop = vec![0; 13 * 9 * factors.len()];
            jpegls::decode_region_into(&reference, region, &mut crop, 13 * factors.len(), Sample)
                .unwrap();
            let mut offset = 0;
            for c in 0..factors.len() {
                let (dx, dy) = match (stem, c) {
                    ("T8SS", 1) => (1, 4),
                    ("T8SS", 2) => (2, 2),
                    _ => (1, 1),
                };
                let width = side as usize / dx;
                for (i, pixel) in crop.chunks_exact(factors.len()).enumerate() {
                    let index = offset + (31 + i / 13) / dy * width + (17 + i % 13) / dx;
                    assert!(
                        pixel[c].abs_diff(source[index]) <= u16::from(near),
                        "{name} pixel {i} channel {c}"
                    );
                }
                offset += width * (side as usize / dy);
            }
            if stem != "T16" && stem != "T8SS" {
                let header = jpegls::read_header(&reference).unwrap();
                let mut bytes = vec![0; header.destination_len(Planar, None).unwrap()];
                jpegls::decode_into_u8(&reference, &mut bytes, side as usize, Planar).unwrap();
                assert!(bytes
                    .into_iter()
                    .map(u16::from)
                    .eq(image.samples.iter().copied()));
            }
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

            opts.precision = Some(image.bits_per_sample);
            let mut incremental = Vec::new();
            let mut writer =
                jpegls::PlanarEncoder::new_sampled(side, side, factors, &opts, &mut incremental)
                    .unwrap();
            if mode == Planar {
                for plane in source.chunks_exact(source.len() / factors.len()) {
                    writer.encode_plane(plane).unwrap();
                }
            } else {
                writer.encode_scan(source).unwrap();
            }
            writer.finish().unwrap();
            assert!(
                incremental == reference,
                "{name} incremental output differs"
            );
        }
    }
}
