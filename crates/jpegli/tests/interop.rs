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
#[cfg(feature = "encode")]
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

#[cfg(feature = "encode")]
fn tool_on_path(tool: &str) -> bool {
    Command::new(tool)
        .arg("-version")
        .output()
        .map(|_| true)
        .unwrap_or(false)
}

/// Encode direction — gated on `DICOS_INTEROP` + `djpeg` presence.
#[test]
#[cfg(feature = "encode")]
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
#[cfg(feature = "encode")]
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
    let header_len = src.len();
    src.extend(pixels.iter().flatten().map(|&x| x as u8));
    let rgb = &src[header_len..];
    let layout = jpegli::PackedRgb {
        format: jpegli::RgbFormat::Bgra,
        stride: 151,
        bottom_up: true,
    };
    let mut packed = vec![42; layout.required_samples(37, 21).unwrap()];
    for (row, source) in packed.chunks_mut(layout.stride).zip(rgb.rchunks_exact(111)) {
        for (dst, pixel) in row.chunks_exact_mut(4).zip(source.chunks_exact(3)) {
            dst.copy_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
        }
    }
    for predictor in 1..=7 {
        opts.predictor = predictor;
        stream.clear();
        jpegli::encode_rgb(&pixels, 37, 21, &opts, &mut stream).unwrap();
        let mut byte_stream = Vec::new();
        jpegli::encode_strided_u8(rgb, 37, 21, b"RGB", 111, &opts, &mut byte_stream).unwrap();
        assert_eq!(byte_stream, stream);
        assert!(jpegli::decode_rgb(&stream, 37, 21).unwrap() == pixels);
        assert!(jpegli::decode(&stream, 37, 21).is_err());
        if !external {
            continue;
        }
        let mut packed_stream = Vec::new();
        layout
            .encode_u8(&packed, (37, 21), &opts, &mut packed_stream)
            .unwrap();
        assert_eq!(packed_stream, byte_stream);
        std::fs::write(&jpeg, &packed_stream).unwrap();
        let decoded = Command::new("djpeg").arg(&jpeg).output().unwrap();
        assert!(decoded.status.success(), "{:?}", decoded.stderr);
        assert!(decoded.stdout == src, "djpeg RGB mismatch");
        let header = jpegli::AdobeHeader::default();
        let mut adobe = opts.clone();
        adobe.color_marker = jpegli::ColorMarker::Adobe(header);
        let mut direct = Vec::new();
        jpegli::encode_rgb(&pixels, 37, 21, &adobe, &mut direct).unwrap();
        assert_eq!(jpegli::read_adobe_header(&direct).unwrap(), Some(header));
        std::fs::write(&jpeg, &direct).unwrap();
        let decoded = Command::new("djpeg").arg(&jpeg).output().unwrap();
        assert!(decoded.status.success(), "{:?}", decoded.stderr);
        assert!(decoded.stdout == src, "djpeg Adobe RGB mismatch");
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
        assert_eq!(
            jpegli::read_adobe_header(&encoded.stdout).unwrap(),
            Some(header)
        );
        // Compare the full APP14 segment, including version and flags.
        assert_eq!(direct[2..18], encoded.stdout[2..18]);
        assert!(
            jpegli::decode_rgb(&encoded.stdout, 37, 21).unwrap() == pixels,
            "cjpeg RGB mismatch"
        );
        let mut bgra = vec![42; packed.len()];
        layout
            .decode_into_u8(&encoded.stdout, (37, 21), None, &mut bgra)
            .unwrap();
        assert_eq!(bgra, packed);
        let mut output = vec![0; rgb.len()];
        jpegli::decode_into_u8(&encoded.stdout, 37, 21, 3, &mut output, 111).unwrap();
        assert_eq!(output, rgb);
        output.fill(0);
        let strict = jpegli::decode_sv1_into_u8(&encoded.stdout, 37, 21, 3, &mut output, 111);
        if predictor == 1 {
            strict.unwrap();
            assert_eq!(output, rgb);
        } else {
            assert!(strict.is_err());
            assert!(output.iter().all(|&value| value == 0));
        }
    }
}

#[test]
#[cfg(feature = "encode")]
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
#[cfg(feature = "encode")]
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
#[cfg(feature = "encode")]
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
#[cfg(feature = "encode")]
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
#[cfg(feature = "encode")]
fn decode_abbreviated_cjpeg_fixtures() {
    for fixture in fixtures() {
        let stream = std::fs::read(fixture_dir().join(fixture.jpg)).unwrap();
        let (width, height, mut pixels) = read_pgm(&fixture_dir().join(fixture.src));
        let mut learned = jpegli::HuffmanTables::default();
        let standalone = jpegli::decode_image_sv1(&stream, width, height);
        let native = jpegli::decode_planes_sv1(&stream, width, height);
        learned.decode_image(&stream, width, height).unwrap();
        let mut snapshot = vec![];
        learned.write_tables(&mut snapshot).unwrap();
        let (tables, stream) = jpegli::split_jpeg_tables(&stream).unwrap();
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
#[cfg(feature = "encode")]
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

#[test]
#[cfg(feature = "encode")]
fn joined_abbreviated_image_via_djpeg() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    use std::io::Write;
    use std::process::Stdio;

    let plane = jpegli::Component {
        id: 1,
        sampling: (1, 1),
        samples: (0..768u16).map(|i| i.wrapping_mul(7919)).collect(),
    };
    let mut opts = jpegli::EncodeOptions::default();
    opts.optimize_huffman = true;
    opts.restart_interval_rows = 3;
    opts.predictor = 7;
    let (mut tables, mut image) = (vec![], vec![]);
    jpegli::encode_abbreviated(
        std::slice::from_ref(&plane),
        32,
        24,
        &opts,
        &mut tables,
        &mut image,
    )
    .unwrap();
    let mut decoder = jpegli::HuffmanTables::default();
    decoder.install(&tables).unwrap();
    let joined = decoder.join_image(&image, 32, 24).unwrap();
    let mut child = Command::new("djpeg")
        .arg("-pnm")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&joined).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    let mut expected = b"P5\n32 24\n65535\n".to_vec();
    expected.extend(plane.samples.into_iter().flat_map(u16::to_be_bytes));
    assert_eq!(result.stdout, expected);
}

#[test]
#[cfg(feature = "encode")]
fn icc_profiles_across_lossless_scans() {
    use jpegli::{read_icc_profile, replace_icc_profile, write_icc_profile, write_marker};
    let frame = write_marker(
        include_bytes!("fixtures/interop/g8_psv1.jpg"),
        0xe2,
        b"MPF\0data",
    )
    .unwrap();
    let profile: Vec<u8> = (0..131_040).map(|i| (i % 251) as u8).collect();
    let marked = write_icc_profile(&frame, &profile).unwrap();
    assert_eq!(
        read_icc_profile(&marked).unwrap().unwrap().as_ref(),
        profile
    );
    assert!(write_icc_profile(&marked, b"duplicate").is_err());
    assert!(write_icc_profile(&frame, b"").is_err());
    let single = replace_icc_profile(&marked, Some(b"test")).unwrap();
    assert!(matches!(
        read_icc_profile(&single).unwrap(),
        Some(std::borrow::Cow::Borrowed(b"test"))
    ));
    assert_eq!(replace_icc_profile(&marked, None).unwrap(), frame);
    let late = |chunk: &[u8]| {
        let mut bytes = frame.clone();
        let at = bytes.len() - 2;
        let mut app = vec![255, 226, 0, (14 + chunk.len()) as u8];
        app.extend(b"ICC_PROFILE\0");
        app.extend(chunk);
        bytes.splice(at..at, app);
        bytes
    };
    let reordered = write_marker(&late(&[1, 2, 7]), 0xe2, b"ICC_PROFILE\0\x02\x02\x08").unwrap();
    assert_eq!(
        read_icc_profile(&reordered).unwrap().unwrap().as_ref(),
        [7, 8]
    );
    assert_eq!(replace_icc_profile(&reordered, None).unwrap(), frame);
    for chunk in [&[0, 1, 7][..], &[1, 1], &[1, 2, 7], &[2, 1, 7], &[]] {
        assert!(read_icc_profile(&late(chunk)).is_err());
    }
    for count in [1, 2] {
        let bad = write_marker(
            &late(&[1, 2, 7]),
            0xe2,
            &[b"ICC_PROFILE\0".as_slice(), &[1, count, 8]].concat(),
        )
        .unwrap();
        assert!(read_icc_profile(&bad).is_err());
    }
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("jpegli-icc-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let input = dir.join("marked.jpg");
    let output = dir.join("out.icc");
    std::fs::write(&input, marked).unwrap();
    let result = Command::new("djpeg")
        .args(["-strict", "-icc"])
        .arg(&output)
        .arg(&input)
        .output()
        .unwrap();
    let actual = std::fs::read(output);
    std::fs::remove_dir_all(dir).unwrap();
    assert!(result.status.success(), "{:?}", result.stderr);
    assert_eq!(actual.unwrap(), profile);
}

#[test]
fn preview_resumes_after_corrupt_cjpeg_interval() {
    let dir = fixture_dir();
    let (width, height, expected) = read_pgm(&dir.join("g16.pgm"));
    let mut jpeg = std::fs::read(dir.join("g16_restart.jpg")).unwrap();
    let marker = |code| jpeg.windows(2).position(|b| b == [0xff, code]).unwrap();
    let dri = marker(0xdd);
    let interval = usize::from(u16::from_be_bytes([jpeg[dri + 4], jpeg[dri + 5]]));
    let start = marker(0xd0) + 2;
    let end = marker(0xd1);
    // Stuffed FF bytes cannot form a legal all-ones Huffman code. Make
    // the damage longer than the bit reader's lookahead, then add marker fill.
    jpeg.splice(start..end, [0xff, 0].repeat(10).into_iter().chain([0xff]));
    let options = jpegli::DecodeOptions::default();
    assert!(options.decode_image(&jpeg, width, height).is_err());
    let preview = options.decode_preview(&jpeg, width, height).unwrap();
    assert!(preview.incomplete);
    for (i, pixel) in expected.into_iter().enumerate() {
        let valid = !(interval..2 * interval).contains(&i);
        assert_eq!(preview.valid[0][i], valid);
        assert_eq!(
            preview.image.planes[0].samples[i],
            if valid { pixel } else { 0 }
        );
    }
    // Never search through a scan boundary to find a later restart.
    for code in [0xda, 0xd9, 0xd2] {
        jpeg[start + 11] = code;
        assert!(options.decode_preview(&jpeg, width, height).is_err());
    }
}

#[test]
#[cfg(feature = "encode")]
fn encoder_icc_chunks_match_cjpeg() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    fn chunks(frame: &[u8]) -> Vec<&[u8]> {
        let mut chunks = Vec::new();
        jpegli::visit_markers(frame, |code, payload| {
            if code == 0xe2 {
                chunks.push(payload);
            }
        })
        .unwrap();
        chunks
    }

    let source = fixture_dir().join("g8.pgm");
    let (width, height, pixels) = read_pgm(&source);
    // Two full ICC chunks and a two-byte tail.
    let profile: Vec<_> = (0..131_040).map(|i| (i % 251) as u8).collect();
    let mut opts = jpegli::EncodeOptions::default();
    opts.precision = 8;
    opts.add_icc_profile(&profile).unwrap();
    let mut encoded = Vec::new();
    jpegli::encode_with_options(&pixels, width, height, &opts, &mut encoded).unwrap();

    let dir = std::env::temp_dir().join(format!("jpegli-encode-icc-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let icc = dir.join("profile.icc");
    let jpeg = dir.join("rust.jpg");
    let pgm = dir.join("decoded.pgm");
    std::fs::write(&icc, profile).unwrap();
    std::fs::write(&jpeg, &encoded).unwrap();
    let reference = Command::new("cjpeg")
        .args(["-lossless", "1", "-icc"])
        .arg(&icc)
        .arg(&source)
        .output()
        .unwrap();
    let decoded = Command::new("djpeg")
        .args(["-strict", "-outfile"])
        .arg(&pgm)
        .arg(&jpeg)
        .output()
        .unwrap();
    let actual = decoded.status.success().then(|| read_pgm(&pgm));
    std::fs::remove_dir_all(dir).unwrap();
    assert!(reference.status.success(), "{:?}", reference.stderr);
    assert!(decoded.status.success(), "{:?}", decoded.stderr);
    assert_eq!(actual.unwrap(), (width, height, pixels));
    let expected = chunks(&reference.stdout);
    assert_eq!(expected.len(), 3);
    assert!(
        chunks(&encoded) == expected,
        "APP2 segments differ from cjpeg"
    );
}

/// Exercise each SOF3 precision, including a single remaining predictor bit.
#[test]
#[cfg(feature = "encode")]
fn point_transforms_at_every_precision() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let base = std::env::temp_dir().join(format!("jpegli_pt_{}", std::process::id()));
    let pgm = base.with_extension("pgm");
    let jpg = base.with_extension("jpg");
    for precision in 2u8..=16 {
        let max = u16::MAX >> (16 - precision);
        let samples: Vec<_> = (0..17 * 9u16)
            .map(|i| match i % 5 {
                0 => 0,
                1 => max,
                _ => i.wrapping_mul(40503) & max,
            })
            .collect();
        let mut input = format!("P5\n17 9\n{max}\n").into_bytes();
        for &v in &samples {
            if precision <= 8 {
                input.push(v as u8);
            } else {
                input.extend(v.to_be_bytes());
            }
        }
        for pt in 0..precision {
            let predictor = 1 + precision % 7;
            let expected: Vec<_> = samples.iter().map(|v| (v >> pt) << pt).collect();
            std::fs::write(&pgm, &input).unwrap();
            let output = Command::new("cjpeg")
                .args([
                    "-precision",
                    &precision.to_string(),
                    "-lossless",
                    &format!("{predictor},{pt}"),
                    "-restart",
                    "2",
                ])
                .arg(&pgm)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let decoded = jpegli::decode(&output.stdout, 17, 9).unwrap();
            assert_eq!(decoded.0, expected, "cjpeg precision {precision}, Pt {pt}");

            let mut opts = jpegli::EncodeOptions::default();
            opts.precision = precision;
            opts.predictor = predictor;
            opts.point_transform = pt;
            opts.restart_interval_rows = 2;
            let mut stream = Vec::new();
            jpegli::encode_with_options(&samples, 17, 9, &opts, &mut stream).unwrap();
            std::fs::write(&jpg, stream).unwrap();
            let status = Command::new("djpeg")
                .args(["-pnm", "-outfile"])
                .arg(&pgm)
                .arg(&jpg)
                .status()
                .unwrap();
            assert!(status.success());
            assert_eq!(
                read_pgm(&pgm).2,
                expected,
                "djpeg precision {precision}, Pt {pt}"
            );
        }
    }
    std::fs::remove_file(pgm).unwrap();
    std::fs::remove_file(jpg).unwrap();
}
