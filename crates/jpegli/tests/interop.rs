//! Interop tests against libjpeg-turbo (`cjpeg`/`djpeg`, ≥ 3.0 for lossless).
//!
//! Two directions:
//!
//! * **Decode** (`decode_cjpeg_fixtures`): always runs. Decodes the checked-in
//!   `tests/fixtures/interop/*.jpg` streams — produced by `cjpeg -lossless` —
//!   and asserts our output equals the source PGM samples (with the point
//!   transform applied for the `_pt1` fixture). See `fixtures/interop/README.md`
//!   for exact generation commands and tool versions.
//! * **Encode** (`encode_roundtrip_via_djpeg`): env + tool gated. Encodes with
//!   our codec, hands the stream to `djpeg`, and compares pixels. Skips with a
//!   note unless `DICOS_INTEROP` is set *and* `djpeg` is on `PATH`, so a plain
//!   `cargo test` passes everywhere while CI (which sets both) really runs it.

use std::path::{Path, PathBuf};
use std::process::Command;

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/interop")
}

/// Parse a binary PGM (P5), 8- or 16-bit (big-endian per the netpbm spec).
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
    i += 1; // single whitespace after maxval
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

/// Each fixture: stream file, its source PGM, and the point-transform shift.
struct Fixture {
    jpg: &'static str,
    src: &'static str,
    point_transform: u8,
}

fn fixtures() -> Vec<Fixture> {
    let g16 = |jpg| Fixture {
        jpg,
        src: "g16.pgm",
        point_transform: 0,
    };
    vec![
        g16("g16_psv1.jpg"),
        g16("g16_psv2.jpg"),
        g16("g16_psv3.jpg"),
        g16("g16_psv4.jpg"),
        g16("g16_psv5.jpg"),
        g16("g16_psv6.jpg"),
        g16("g16_psv7.jpg"),
        g16("g16_restart.jpg"),
        // Point transform Pt=1: cjpeg stores (sample >> 1) << 1.
        Fixture {
            jpg: "g16_psv1_pt1.jpg",
            src: "g16.pgm",
            point_transform: 1,
        },
        // Random 16-bit: statistically exercises large modular differences,
        // including the SSSS=16 (32768) case.
        Fixture {
            jpg: "r16_psv1.jpg",
            src: "r16.pgm",
            point_transform: 0,
        },
        // 8-bit precision.
        Fixture {
            jpg: "g8_psv1.jpg",
            src: "g8.pgm",
            point_transform: 0,
        },
    ]
}

/// Decode direction — always runs against checked-in fixtures.
#[test]
fn decode_cjpeg_fixtures() {
    let dir = fixture_dir();
    for f in fixtures() {
        let (w, h, mut expected) = read_pgm(&dir.join(f.src));
        if f.point_transform > 0 {
            let pt = f.point_transform;
            for s in &mut expected {
                *s = (*s >> pt) << pt;
            }
        }
        let bytes = std::fs::read(dir.join(f.jpg))
            .unwrap_or_else(|e| panic!("missing fixture {}: {e}", f.jpg));
        let (decoded, dw, dh) = jpegli::decode(&bytes, w, h)
            .unwrap_or_else(|e| panic!("{}: decode failed: {e}", f.jpg));
        assert_eq!((dw, dh), (w, h), "{}: dimensions", f.jpg);
        let sv1 = jpegli::decode_sv1(&bytes, w, h);
        if f.jpg.contains("_psv1") || f.jpg == "g16_restart.jpg" {
            assert_eq!(sv1.unwrap().0, expected, "{}: SV1 samples", f.jpg);
        } else {
            assert!(
                sv1.unwrap_err().to_string().contains("predictor 1"),
                "{}",
                f.jpg
            );
        }
        assert_eq!(
            decoded, expected,
            "{}: pixel mismatch vs cjpeg source",
            f.jpg
        );
    }
}

fn tool_on_path(tool: &str) -> bool {
    Command::new(tool)
        .arg("-version")
        .output()
        .map(|_| true)
        .unwrap_or(false)
}

/// Encode direction — gated on `DICOS_INTEROP` + `djpeg` presence.
#[test]
fn encode_roundtrip_via_djpeg() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        eprintln!("skipping encode_roundtrip_via_djpeg: DICOS_INTEROP not set");
        return;
    }
    if !tool_on_path("djpeg") {
        eprintln!("skipping encode_roundtrip_via_djpeg: djpeg not on PATH");
        return;
    }

    let tmp = std::env::temp_dir();
    // A handful of predictors and a restart-bearing config, all 16-bit.
    let cases: &[(u8, u16)] = &[(1, 0), (4, 0), (7, 0), (1, 2)];
    let (w, h) = (32u32, 24u32);
    let src: Vec<u16> = (0..(w * h))
        .map(|i| ((i.wrapping_mul(2654435761) >> 8) & 0xffff) as u16)
        .collect();

    for &(predictor, restart_rows) in cases {
        let mut opts = jpegli::EncodeOptions::default();
        opts.predictor = predictor;
        opts.restart_interval_rows = restart_rows;
        let mut buf = Vec::new();
        jpegli::encode_with_options(&src, w, h, &opts, &mut buf)
            .unwrap_or_else(|e| panic!("encode psv{predictor}: {e}"));

        let jpg = tmp.join(format!("dicos_jpegli_p{predictor}_r{restart_rows}.jpg"));
        let out = tmp.join(format!("dicos_jpegli_p{predictor}_r{restart_rows}.pgm"));
        std::fs::write(&jpg, &buf).unwrap();
        let status = Command::new("djpeg")
            .args(["-pnm", "-outfile"])
            .arg(&out)
            .arg(&jpg)
            .status()
            .expect("run djpeg");
        assert!(status.success(), "djpeg rejected our psv{predictor} output");

        let (dw, dh, decoded) = read_pgm(&out);
        assert_eq!((dw, dh), (w, h), "psv{predictor}: djpeg dimensions");
        assert_eq!(decoded, src, "psv{predictor}: djpeg pixel mismatch");
    }
}

#[test]
fn interleaved_rgb_lossless() {
    let pixels: Vec<_> = (0..37 * 21u32)
        .map(|i| [i as u8, (i / 37) as u8, (i * 113) as u8].map(u16::from))
        .collect();
    let mut opts = jpegli::EncodeOptions::default();
    opts.precision = 8;
    opts.restart_interval_rows = 3;
    let mut stream = Vec::new();
    let external = std::env::var_os("DICOS_INTEROP").is_some()
        && tool_on_path("djpeg")
        && tool_on_path("cjpeg");
    let base = std::env::temp_dir().join(format!("dicos_sof3_{}", std::process::id()));
    let jpeg = base.with_extension("jpg");
    let ppm = base.with_extension("ppm");
    let mut src = b"P6\n37 21\n255\n".to_vec();
    src.extend(pixels.iter().flatten().map(|&x| x as u8));
    for predictor in 1..=7 {
        opts.predictor = predictor;
        stream.clear();
        jpegli::encode_rgb(&pixels, 37, 21, &opts, &mut stream).unwrap();
        assert!(jpegli::decode_rgb(&stream, 37, 21).unwrap() == pixels);
        assert!(jpegli::decode(&stream, 37, 21).is_err());
        if !external {
            continue;
        }
        std::fs::write(&jpeg, &stream).unwrap();
        let decoded = Command::new("djpeg").arg(&jpeg).output().unwrap();
        assert!(decoded.status.success(), "{:?}", decoded.stderr);
        assert!(decoded.stdout == src, "djpeg RGB mismatch");
        std::fs::write(&ppm, &src).unwrap();
        let encoded = Command::new("cjpeg")
            .args(["-rgb", "-lossless", &predictor.to_string(), "-restart", "3"])
            .arg(&ppm)
            .output()
            .unwrap();
        std::fs::remove_file(&jpeg).unwrap();
        std::fs::remove_file(&ppm).unwrap();
        assert!(
            encoded.status.success(),
            "{}",
            String::from_utf8_lossy(&encoded.stderr)
        );
        assert!(
            jpegli::decode_rgb(&encoded.stdout, 37, 21).unwrap() == pixels,
            "cjpeg RGB mismatch"
        );
    }
}

#[test]
fn separate_rgb_scans() {
    let pixels: Vec<_> = (0..17 * 19u16)
        .map(|i| [i, i.wrapping_mul(1237), !i])
        .collect();
    let mut opts = jpegli::EncodeOptions::default();
    opts.separate_scans = true;
    opts.restart_interval_rows = 2;
    opts.predictor = 6;
    let mut stream = Vec::new();
    jpegli::encode_rgb(&pixels, 17, 19, &opts, &mut stream).unwrap();
    assert_eq!(jpegli::decode_rgb(&stream, 17, 19).unwrap(), pixels);
    let starts: Vec<_> = stream
        .windows(2)
        .enumerate()
        .filter_map(|(i, m)| (m == [0xff, 0xda]).then_some(i))
        .collect();
    assert_eq!(starts.len(), 3);
    assert!(jpegli::decode_rgb(&stream[..starts[2]], 17, 19).is_err());
    let mut reordered = stream[..starts[0]].to_vec();
    reordered.extend_from_slice(&stream[starts[2]..stream.len() - 2]);
    reordered.extend_from_slice(&stream[starts[0]..starts[2]]);
    reordered.extend_from_slice(&[0xff, 0xd9]);
    assert_eq!(jpegli::decode_rgb(&reordered, 17, 19).unwrap(), pixels);
    stream[starts[2] + 5] = b'R';
    assert!(jpegli::decode_rgb(&stream, 17, 19).is_err());
}

#[test]
fn sampled_planes_via_djpeg() {
    use std::io::Write;
    use std::process::Stdio;
    if std::env::var_os("DICOS_INTEROP").is_none() || !tool_on_path("djpeg") {
        return;
    }
    let plane = |id, sampling, len| jpegli::Component {
        id,
        sampling,
        samples: (0..len)
            .map(|i| (i * 23 + id as usize) as u8 as u16)
            .collect(),
    };
    let mut opts = jpegli::EncodeOptions::default();
    opts.precision = 8;
    opts.restart_interval_rows = 2;
    for v in [1, 2] {
        let n = 7 * 9usize.div_ceil(v);
        let planes = [
            plane(b'R', (2, v as u8), 13 * 9),
            plane(b'G', (1, 1), n),
            plane(b'B', (1, 1), n),
        ];
        for predictor in 1..=7 {
            opts.predictor = predictor;
            let mut data = Vec::new();
            jpegli::encode_planes(&planes, 13, 9, &opts, &mut data).unwrap();
            let mut child = Command::new("djpeg")
                .arg("-nosmooth")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(&data).unwrap();
            let output = child.wait_with_output().unwrap();
            assert!(output.status.success());
            let mut expected = b"P6\n13 9\n255\n".to_vec();
            expected.extend(
                jpegli::decode_rgb(&data, 13, 9)
                    .unwrap()
                    .into_iter()
                    .flatten()
                    .map(|v| v as u8),
            );
            assert_eq!(output.stdout, expected, "v={v} predictor={predictor}");
        }
    }
}

#[test]
fn mixed_scans_with_independent_predictors_and_restarts() {
    use jpegli::{decode_image, encode_rgb, EncodeOptions, ScanSpec};
    use std::io::Write;
    use std::process::Stdio;
    let external = std::env::var_os("DICOS_INTEROP").is_some() && tool_on_path("djpeg");
    for precision in [8, 12, 16] {
        let max = u16::MAX >> (16 - precision);
        let pixels: Vec<_> = (0..17 * 13)
            .map(|i: u16| {
                [
                    i.wrapping_mul(1021) & max,
                    max - i,
                    i.wrapping_mul(73) & max,
                ]
            })
            .collect();
        let mut opts = EncodeOptions::default();
        opts.precision = precision;
        opts.scans = vec![
            ScanSpec {
                components: vec![0, 2],
                predictor: 6,
                point_transform: 1,
                restart_interval_rows: 3,
            },
            ScanSpec {
                components: vec![1],
                predictor: 2,
                point_transform: 0,
                restart_interval_rows: 0,
            },
        ];
        let expected: Vec<_> = pixels
            .iter()
            .map(|&[r, g, b]| [r & !1, g, b & !1])
            .collect();
        for optimize in [false, true] {
            opts.optimize_huffman = optimize;
            for reordered in [false, true] {
                if reordered {
                    opts.scans.reverse();
                }
                let mut stream = Vec::new();
                encode_rgb(&pixels, 17, 13, &opts, &mut stream).unwrap();
                let decoded = decode_image(&stream, 17, 13).unwrap();
                assert_eq!(decoded.precision, precision);
                assert_eq!(decoded.scans, opts.scans);
                assert_eq!(jpegli::decode_rgb(&stream, 17, 13).unwrap(), expected);
                if external {
                    let mut child = Command::new("djpeg")
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .spawn()
                        .unwrap();
                    child.stdin.take().unwrap().write_all(&stream).unwrap();
                    let out = child.wait_with_output().unwrap();
                    assert!(out.status.success());
                    let mut ppm = format!("P6\n17 13\n{max}\n").into_bytes();
                    for &v in expected.iter().flatten() {
                        if precision == 8 {
                            ppm.push(v as u8)
                        } else {
                            ppm.extend_from_slice(&v.to_be_bytes())
                        }
                    }
                    assert!(out.stdout == ppm, "djpeg disagrees for {:?}", opts.scans);
                }
            }
        }
    }
}

#[test]
fn filled_restart_markers_round_trip() {
    let mut opts = jpegli::EncodeOptions::default();
    opts.precision = 8;
    opts.restart_interval_rows = 1;
    opts.defer_height = true;
    let pixels = [128u16; 10];
    let mut stream = vec![];
    jpegli::encode_with_options(&pixels, 1, 10, &opts, &mut stream).unwrap();
    // A single short symbol per interval makes entropy read-ahead see each RST.
    for i in (0..stream.len() - 1).rev() {
        if stream[i] == 0xff && matches!(stream[i + 1], 0xd0..=0xd7 | 0xdc) {
            stream.splice(i..i, [0xff; 3]);
        }
    }
    assert_eq!(jpegli::decode_sv1(&stream, 1, 10).unwrap().0, pixels);
    let rst = stream.windows(2).position(|s| s == [0xff, 0xd0]).unwrap();
    stream[rst + 1] = 0xd1;
    assert!(jpegli::decode_sv1(&stream, 1, 10).is_err());
}

#[test]
fn decode_abbreviated_cjpeg_fixtures() {
    for fixture in fixtures() {
        let mut stream = std::fs::read(fixture_dir().join(fixture.jpg)).unwrap();
        let (width, height, mut pixels) = read_pgm(&fixture_dir().join(fixture.src));
        let start = stream.windows(2).position(|s| s == [0xff, 0xc4]).unwrap();
        let len = u16::from_be_bytes([stream[start + 2], stream[start + 3]]) as usize;
        let mut learned = jpegli::HuffmanTables::default();
        let standalone = jpegli::decode_image_sv1(&stream, width, height);
        let native = jpegli::decode_planes_sv1(&stream, width, height);
        learned.decode_image(&stream, width, height).unwrap();
        let mut snapshot = vec![];
        learned.write_tables(&mut snapshot).unwrap();
        let mut tables = vec![0xff, 0xd8];
        tables.extend(stream.drain(start..start + 2 + len));
        tables.extend([0xff, 0xd9]);
        let mut decoder = jpegli::HuffmanTables::default();
        assert_eq!(snapshot, tables);
        decoder.install(&snapshot).unwrap();
        let image = decoder.decode_image(&stream, width, height).unwrap();
        let strict = decoder.decode_image_sv1(&stream, width, height);
        if fixture.jpg.contains("_psv1") || fixture.jpg == "g16_restart.jpg" {
            assert_eq!(strict.unwrap(), image);
            assert_eq!(standalone.unwrap(), image);
            assert_eq!(native.unwrap(), image.planes);
        } else {
            assert!(strict.unwrap_err().to_string().contains("predictor 1"));
            assert!(standalone.unwrap_err().to_string().contains("predictor 1"));
            assert!(native.unwrap_err().to_string().contains("predictor 1"));
        }
        for p in &mut pixels {
            *p = (*p >> fixture.point_transform) << fixture.point_transform;
        }
        assert!(image.planes[0].samples == pixels, "{}", fixture.jpg);
        let mut opts = jpegli::EncodeOptions::default();
        opts.precision = image.precision;
        opts.scans = image.scans;
        let mut rebuilt = Vec::new();
        decoder
            .encode_image(&image.planes, width, height, &opts, &mut rebuilt)
            .unwrap();
        assert!(!rebuilt.windows(2).any(|s| s == [255, 196]));
        // Header metadata may vary. Compare all entropy bytes, including
        // stuffing, restart markers, and padding, with libjpeg-turbo.
        let entropy = |data: &[u8]| data.windows(2).position(|s| s == [255, 218]).unwrap() + 10;
        assert!(
            rebuilt[entropy(&rebuilt)..] == stream[entropy(&stream)..],
            "{}",
            fixture.jpg
        );
    }
}

#[test]
fn nonadjacent_channels_share_a_table() {
    use std::io::Write;
    use std::process::Stdio;
    let mut opts = jpegli::EncodeOptions::default();
    opts.precision = 8;
    opts.optimize_huffman = true;
    opts.restart_interval_rows = 8;
    let pixels: Vec<_> = (0..4096)
        .map(|i| [128, ((i * 97) % 256) as u16, 128])
        .collect();
    let mut stream = Vec::new();
    jpegli::encode_rgb(&pixels, 64, 64, &opts, &mut stream).unwrap();
    let sos = stream.windows(2).position(|s| s == [255, 218]).unwrap();
    assert_eq!(&stream[sos + 5..sos + 11], &[b'R', 0, b'G', 16, b'B', 0]);
    assert!(jpegli::decode_rgb(&stream, 64, 64).unwrap() == pixels);
    // Move the same definitions to sparse slots and reuse them for an
    // abbreviated frame. Restore the DHT for the standalone djpeg CLI.
    let start = stream.windows(2).position(|s| s == [255, 196]).unwrap();
    let len = usize::from(u16::from_be_bytes([stream[start + 2], stream[start + 3]]));
    let mut definitions = stream[start..start + 2 + len].to_vec();
    let second = 4
        + 17
        + definitions[5..21]
            .iter()
            .map(|&n| usize::from(n))
            .sum::<usize>();
    definitions[4] = 3;
    definitions[second] = 1;
    let mut tables = jpegli::HuffmanTables::default();
    tables
        .install(&[&[255, 216][..], &definitions, &[255, 217]].concat())
        .unwrap();
    let planes = jpegli::decode_planes(&stream, 64, 64).unwrap();
    let mut reused = Vec::new();
    tables
        .encode_image(&planes, 64, 64, &opts, &mut reused)
        .unwrap();
    let scan = reused.windows(2).position(|s| s == [255, 218]).unwrap();
    assert_eq!(
        &reused[scan + 5..scan + 11],
        &[b'R', 48, b'G', 16, b'B', 48]
    );
    reused.splice(scan..scan, definitions);
    if std::env::var_os("DICOS_INTEROP").is_some() && tool_on_path("djpeg") {
        for frame in [&stream, &reused] {
            let mut child = Command::new("djpeg")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(frame).unwrap();
            let output = child.wait_with_output().unwrap();
            assert!(output.status.success());
            let mut expected = b"P6\n64 64\n255\n".to_vec();
            expected.extend(pixels.iter().flatten().map(|&v| v as u8));
            assert!(output.stdout == expected);
        }
    }
}
