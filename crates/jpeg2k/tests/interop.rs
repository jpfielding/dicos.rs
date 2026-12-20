#![cfg(feature = "encode")]
//! Interop tests against OpenJPEG (`opj_compress` / `opj_decompress`, 2.5.x).
//!
//! Two directions:
//!
//! * **Decode** (`decode_openjpeg_fixtures`): decodes the checked-in
//!   `tests/fixtures/interop/*.j2k` streams — produced by `opj_compress` in its
//!   default reversible (lossless 5/3) mode — and asserts our output equals the
//!   source PGM samples exactly.
//! * **Encode** (`encode_roundtrip_via_opj_decompress`): env + tool gated.
//!   Encodes with our codec, hands the stream to `opj_decompress`, and compares
//!   pixels.
//!
//! ## Both directions are OpenJPEG-conformant
//!
//! Two conformance defects were fixed to reach byte-level interop (both were
//! self-consistent — our own round-trip passed — so they hid behind matched
//! encoder/decoder deviations):
//!
//! * **MQ arithmetic coder** used the "software"/`C += A` interval split
//!   (MPS sub-interval at the base) instead of the normative T.800 Annex C /
//!   OpenJPEG split (`C += Qe`, LPS at the base). The two produce different,
//!   non-interoperable codewords; symptom was every coefficient decoding to 0
//!   (all samples ≈2^15). See `mq.rs`.
//! * **Forward 2-D 5/3 DWT** transformed rows before columns; OpenJPEG /
//!   T.800 transform columns before rows, and the floor-rounded lifting makes
//!   the order observable in the integer coefficients (off-by-one, mostly the
//!   leftmost coefficient column). See `dwt.rs`.
//!
//! See `fixtures/interop/README.md`.

use std::path::{Path, PathBuf};
use std::process::Command;

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/interop")
}

/// Parse a binary 16-bit PGM (P5, big-endian samples).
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
    assert!(
        mv > 255,
        "{}: expected 16-bit maxval, got {mv}",
        path.display()
    );
    let px = d[i..]
        .chunks(2)
        .map(|c| u16::from_be_bytes([c[0], c[1]]))
        .collect();
    (w, h, px)
}

/// (stream, source PGM) fixture pairs. `-cb32` shares the random source.
fn fixtures() -> &'static [(&'static str, &'static str)] {
    &[
        ("gradient-64x64.j2k", "gradient-64x64.pgm"),
        ("odd-61x47.j2k", "odd-61x47.pgm"),
        ("random-32x32.j2k", "random-32x32.pgm"),
        ("random-32x32-cb32.j2k", "random-32x32.pgm"),
    ]
}

/// Decode direction. Reads `opj_compress` streams and asserts exact pixels.
#[test]
fn decode_openjpeg_fixtures() {
    let dir = fixture_dir();
    for &(j2k, pgm) in fixtures() {
        let (w, h, expected) = read_pgm(&dir.join(pgm));
        let bytes =
            std::fs::read(dir.join(j2k)).unwrap_or_else(|e| panic!("missing fixture {j2k}: {e}"));
        let (decoded, dw, dh) =
            jpeg2k::decode(&bytes, w, h).unwrap_or_else(|e| panic!("{j2k}: decode failed: {e}"));
        assert_eq!((dw, dh), (w, h), "{j2k}: dimensions");
        assert_eq!(
            decoded, expected,
            "{j2k}: pixel mismatch vs OpenJPEG source"
        );
    }
}

fn tool_on_path(tool: &str) -> bool {
    Command::new(tool)
        .arg("-h")
        .output()
        .map(|_| true)
        .unwrap_or(false)
}

/// Encode direction. Gated on `DICOS_INTEROP` + `opj_decompress` so it skips
/// cleanly where the tool is absent.
#[test]
fn encode_roundtrip_via_opj_decompress() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        eprintln!("skipping: DICOS_INTEROP not set");
        return;
    }
    if !tool_on_path("opj_decompress") {
        eprintln!("skipping: opj_decompress not on PATH");
        return;
    }

    let dir = fixture_dir();
    let tmp = std::env::temp_dir();
    for &(_, pgm) in fixtures() {
        let (w, h, src) = read_pgm(&dir.join(pgm));
        let mut buf = Vec::new();
        jpeg2k::encode(&src, w, h, &jpeg2k::Jpeg2kOptions::default(), &mut buf)
            .unwrap_or_else(|e| panic!("{pgm}: encode failed: {e}"));

        let j2k = tmp.join(format!("dicos_jp2k_{pgm}.j2k"));
        let out = tmp.join(format!("dicos_jp2k_{pgm}.out.pgm"));
        std::fs::write(&j2k, &buf).unwrap();
        let status = Command::new("opj_decompress")
            .arg("-i")
            .arg(&j2k)
            .arg("-o")
            .arg(&out)
            .status()
            .expect("run opj_decompress");
        assert!(
            status.success(),
            "{pgm}: opj_decompress rejected our output"
        );

        let (dw, dh, decoded) = read_pgm(&out);
        assert_eq!((dw, dh), (w, h), "{pgm}: opj dimensions");
        assert_eq!(decoded, src, "{pgm}: opj pixel mismatch");
    }
}

/// PGX preserves signed samples and exposes the component sign in its header.
#[test]
fn signed_encode_via_opj_decompress() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let src = [i16::MIN, -1234, -1, 0, 1, 42, 1234, i16::MAX].repeat(512);
    let words: Vec<u16> = src.iter().map(|&v| v as u16).collect();
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.signed = true;
    let mut buf = Vec::new();
    jpeg2k::encode(&words, 64, 64, &opts, &mut buf).unwrap();

    let base = std::env::temp_dir().join(format!("dicos_signed_{}", std::process::id()));
    let input = base.with_extension("j2k");
    let output = base.with_file_name(format!("dicos_signed_{}_0.pgx", std::process::id()));
    std::fs::write(&input, buf).unwrap();
    let result = Command::new("opj_decompress")
        .arg("-i")
        .arg(&input)
        .arg("-o")
        .arg(base.with_extension("pgx"))
        .output()
        .expect("run opj_decompress");
    std::fs::remove_file(input).unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let pgx = std::fs::read(&output).unwrap();
    std::fs::remove_file(output).unwrap();
    let samples = pgx
        .strip_prefix(b"PG ML - 16 64 64\n")
        .expect("signed 16-bit PGX");
    let expected: Vec<u8> = src.iter().flat_map(|v| v.to_be_bytes()).collect();
    assert_eq!(samples, expected);
}

#[test]
fn rgb_encode_via_opj_decompress() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let base = std::env::temp_dir().join(format!("dicos_rgb_{}", std::process::id()));
    let input = base.with_extension("j2k");
    for (precision, mct) in [(8, false), (16, false), (8, true), (16, true)] {
        let mut opts = jpeg2k::Jpeg2kOptions::default();
        opts.precision = precision;
        opts.multi_component_transform = mct;
        if precision == 8 {
            opts.tile_width = 35;
            opts.tile_height = 33;
        }
        let scale = if precision == 8 { 1 } else { 257 };
        let pixels: Vec<_> = (0..64 * 64)
            .map(|i| [i % 256, (i / 64) * 4, 255 - i % 256].map(|v| v * scale))
            .collect();
        let mut encoded = Vec::new();
        jpeg2k::encode_rgb(&pixels, 64, 64, &opts, &mut encoded).unwrap();
        assert!(jpeg2k::decode(&encoded, 64, 64).is_err());
        std::fs::write(&input, encoded).unwrap();
        let result = Command::new("opj_decompress")
            .arg("-i")
            .arg(&input)
            .arg("-o")
            .arg(base.with_extension("pgx"))
            .output()
            .unwrap();
        std::fs::remove_file(&input).unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        for channel in 0..3 {
            let file =
                base.with_file_name(format!("dicos_rgb_{}_{channel}.pgx", std::process::id()));
            let output = std::fs::read(&file).unwrap();
            std::fs::remove_file(file).unwrap();
            let header = format!("PG ML + {precision} 64 64\n");
            let samples = output.strip_prefix(header.as_bytes()).unwrap();
            let expected: Vec<u8> = if precision == 8 {
                pixels.iter().map(|p| p[channel] as u8).collect()
            } else {
                pixels
                    .iter()
                    .flat_map(|p| p[channel].to_be_bytes())
                    .collect()
            };
            assert!(samples == expected, "{precision}-bit RGB channel {channel}");
        }
    }
}

#[test]
fn offset_grid_and_precinct_progressions() {
    use jpeg2k::{Jpeg2kOptions, ProgressionOrder::*};
    let pixels: Vec<_> = (0..121 * 103u32)
        .map(|i| [i as u8, (i / 121) as u8, (i * 71) as u8].map(u16::from))
        .collect();
    let external = std::env::var_os("DICOS_INTEROP").is_some();
    let base = std::env::temp_dir().join(format!("dicos_grid_{}", std::process::id()));
    let input = base.with_extension("ppm");
    let stream = base.with_extension("j2k");
    let output = base.with_extension("pnm");
    let data: Vec<u8> = pixels.iter().flatten().map(|&x| x as u8).collect();
    if external {
        let mut ppm = b"P6\n121 103\n255\n".to_vec();
        ppm.extend_from_slice(&data);
        std::fs::write(&input, ppm).unwrap();
    }
    for (progression, name) in [
        (Lrcp, "LRCP"),
        (Rlcp, "RLCP"),
        (Rpcl, "RPCL"),
        (Pcrl, "PCRL"),
        (Cprl, "CPRL"),
    ] {
        let mut opts = Jpeg2kOptions::default();
        opts.precision = 8;
        opts.image_origin = (29, 17);
        opts.tile_origin = (7, 6);
        opts.tile_width = 73;
        opts.tile_height = 67;
        opts.num_decomp_levels = 4;
        opts.precinct_exponents = vec![(2, 2), (3, 3), (4, 3), (5, 4), (5, 5)];
        opts.progression = progression;
        opts.sop = true;
        opts.eph = true;
        let mut bytes = Vec::new();
        jpeg2k::encode_rgb(&pixels, 121, 103, &opts, &mut bytes).unwrap();
        assert!(
            jpeg2k::decode_rgb(&bytes, 121, 103, Default::default()).unwrap() == pixels,
            "{name}"
        );
        let mut options = jpeg2k::DecodeOptions::default();
        for reduce in [5, 255] {
            options.reduce = reduce;
            assert!(jpeg2k::decode_planar(&bytes, options).is_err());
        }
        options.reduce = 2;
        let image = jpeg2k::decode_planar(&bytes, options).unwrap();
        assert_eq!((image.origin, image.width, image.height), ((8, 5), 30, 25));
        options.max_samples = Some(121 * 103 * 3 - 1);
        assert!(jpeg2k::decode_planar(&bytes, options).is_err());
        if !external {
            continue;
        }
        std::fs::write(&stream, &bytes).unwrap();
        let result = Command::new("opj_decompress")
            .args(["-r", "2", "-i"])
            .arg(&stream)
            .arg("-o")
            .arg(&output)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        let reduced: Vec<_> = (0..750)
            .flat_map(|i| image.components.iter().map(move |c| c.samples[i] as u8))
            .collect();
        assert!(
            std::fs::read(&output).unwrap().ends_with(&reduced),
            "{name} reduced"
        );
        std::fs::remove_file(&output).unwrap();
        let result = Command::new("opj_decompress")
            .arg("-i")
            .arg(&stream)
            .arg("-o")
            .arg(&output)
            .output()
            .unwrap();
        assert!(result.status.success(), "{name} {result:?}");
        assert!(
            std::fs::read(&output).unwrap().ends_with(&data),
            "{name} encode"
        );
        std::fs::remove_file(&output).unwrap();
        std::fs::remove_file(&stream).unwrap();
        let result = Command::new("opj_compress")
            .arg("-i")
            .arg(&input)
            .arg("-o")
            .arg(&stream)
            .args([
                "-t",
                "73,67",
                "-n",
                "5",
                "-d",
                "29,17",
                "-T",
                "7,6",
                "-c",
                "[32,32],[32,16],[16,8],[8,8],[4,4]",
                "-p",
                name,
                "-r",
                "20,5,1",
                "-SOP",
                "-EPH",
                "-PLT",
            ])
            .output()
            .unwrap();
        assert!(result.status.success(), "{name} {result:?}");
        let reference = std::fs::read(&stream).unwrap();
        std::fs::remove_file(&stream).unwrap();
        assert!(
            jpeg2k::decode_rgb(&reference, 121, 103, Default::default()).unwrap() == pixels,
            "{name} decode"
        );
    }
    if external {
        std::fs::remove_file(input).unwrap();
    }
}

#[test]
fn validate_reference_grid_and_packet_markers() {
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.num_decomp_levels = 2;
    let samples: Vec<u16> = (0..256).collect();
    let encode = |options: &jpeg2k::Jpeg2kOptions| {
        let mut buf = Vec::new();
        jpeg2k::encode(&samples, 16, 16, options, &mut buf).map(|_| buf)
    };
    for precincts in [vec![(3, 3); 2], vec![(16, 3); 3], vec![(3, 0); 3]] {
        opts.precinct_exponents = precincts;
        assert!(encode(&opts).is_err());
    }
    opts.precinct_exponents = vec![(2, 2); 3];
    opts.tile_origin = (1, 0);
    assert!(encode(&opts).is_err());
    opts.image_origin = (u32::MAX - 15, 5);
    opts.tile_origin = opts.image_origin;
    assert!(encode(&opts).is_err());
    opts.image_origin = (u32::MAX - 16, 5);
    opts.tile_origin = opts.image_origin;
    opts.sop = true;
    opts.eph = true;
    let bytes = encode(&opts).unwrap();
    assert_eq!(jpeg2k::decode(&bytes, 16, 16).unwrap().0, samples);
    for marker in [0x91, 0x92] {
        let mut bad = bytes.clone();
        let pos = bad.windows(2).position(|v| v == [0xff, marker]).unwrap();
        bad[pos + 1] = 0;
        assert!(jpeg2k::decode(&bad, 16, 16).is_err());
    }
}

#[test]
fn component_grids_in_all_progressions() {
    use jpeg2k::ProgressionOrder::*;
    let pixels: Vec<[u16; 3]> = (0..96 * 80)
        .map(|i| [i % 256, (i * 17 + 9) % 256, (i * 43 / 7) % 256].map(|v| v as u16))
        .collect();
    let raw: Vec<_> = pixels.iter().flatten().map(|&v| v as u8).collect();
    let base = std::env::temp_dir().join(format!("dicos_coc_{}", std::process::id()));
    for order in [Lrcp, Rlcp, Rpcl, Pcrl, Cprl] {
        let mut opts = jpeg2k::Jpeg2kOptions::default();
        opts.precision = 8;
        opts.num_decomp_levels = 3;
        opts.progression = order;
        opts.tile_width = 64;
        opts.tile_height = 48;
        opts.image_origin = (3, 7);
        opts.precinct_exponents = vec![(3, 3), (4, 4), (5, 5), (6, 6)];
        opts.component_coding[1] = Some(jpeg2k::ComponentCoding {
            num_decomp_levels: 1,
            cb_width_exp: 4,
            cb_height_exp: 3,
            precinct_exponents: vec![(3, 3), (4, 4)],
        });
        opts.component_coding[2] = Some(jpeg2k::ComponentCoding {
            num_decomp_levels: 4,
            cb_width_exp: 3,
            cb_height_exp: 4,
            precinct_exponents: vec![],
        });
        use jpeg2k::PacketHeaders::*;
        for placement in [Inline, Main, TilePart] {
            opts.packet_headers = placement;
            opts.eph = placement != Inline;
            opts.sop = placement != Inline;
            let mut stream = Vec::new();
            jpeg2k::encode_rgb(&pixels, 96, 80, &opts, &mut stream).unwrap();
            let decoded = jpeg2k::decode_rgb(&stream, 96, 80, Default::default()).unwrap();
            assert!(decoded == pixels, "{order:?} {placement:?}");
            if std::env::var_os("DICOS_INTEROP").is_some() {
                let input = base.with_extension("j2k");
                let output = base.with_extension("ppm");
                std::fs::write(&input, &stream).unwrap();
                let result = Command::new("opj_decompress")
                    .arg("-i")
                    .arg(&input)
                    .arg("-o")
                    .arg(&output)
                    .output()
                    .unwrap();
                assert!(
                    result.status.success(),
                    "{order:?} {placement:?} {result:?}"
                );
                assert!(
                    std::fs::read(&output).unwrap().ends_with(&raw),
                    "{order:?} {placement:?}"
                );
                std::fs::remove_file(input).unwrap();
                std::fs::remove_file(output).unwrap();
            }
        }
    }
}

// CPRL places all packets for one component together. Combine independent
// OpenJPEG codestreams without rewriting any packet headers or code-blocks.
#[test]
fn independent_openjpeg_components() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    fn marker(stream: &[u8], id: u8) -> usize {
        stream.windows(2).position(|w| w == [0xff, id]).unwrap()
    }
    fn fields(stream: &[u8], id: u8) -> &[u8] {
        let start = marker(stream, id) + 2;
        let len = u16::from_be_bytes([stream[start], stream[start + 1]]) as usize;
        &stream[start + 2..start + len]
    }
    fn component(header: &mut Vec<u8>, id: u8, c: u8, body: &[u8]) {
        header.extend([0xff, id]);
        header.extend((3 + body.len() as u16).to_be_bytes());
        header.push(c);
        header.extend(body);
    }
    let base = std::env::temp_dir().join(format!("dicos_qcc_{}", std::process::id()));
    let input = base.with_extension("pgm");
    let output = base.with_extension("j2k");
    let mut expected = vec![[0u16; 3]; 64 * 64];
    let mut main = Vec::new();
    let mut overrides = Vec::new();
    let mut packets = Vec::new();
    for (c, levels) in ["3", "5", "2"].into_iter().enumerate() {
        let mut source = b"P5\n64 64\n255\n".to_vec();
        source.extend((0..4096).map(|i| ((i * (17 + c) + i / 64 * 5) % 256) as u8));
        std::fs::write(&input, &source).unwrap();
        let mut command = Command::new("opj_compress");
        command
            .arg("-i")
            .arg(&input)
            .arg("-o")
            .arg(&output)
            .args(["-n", levels, "-p", "CPRL", "-r", "8,1"]);
        if c == 1 {
            command.arg("-I");
        }
        assert!(command.output().unwrap().status.success());
        let stream = std::fs::read(&output).unwrap();
        if c == 0 {
            main.extend(&stream[..marker(&stream, 0x90)]);
            // Replace the one-component SIZ with three identical descriptors.
            let siz = marker(&main, 0x51);
            main[siz + 2..siz + 4].copy_from_slice(&47u16.to_be_bytes());
            main[siz + 38..siz + 40].copy_from_slice(&3u16.to_be_bytes());
            main.splice(siz + 43..siz + 43, [7, 1, 1, 7, 1, 1]);
        } else {
            let cod = fields(&stream, 0x52);
            let mut style = vec![cod[0] & 1];
            style.extend(&cod[5..]);
            component(&mut overrides, 0x53, c as u8, &style);
            component(&mut overrides, 0x5d, c as u8, fields(&stream, 0x5c));
        }
        packets.extend(&stream[marker(&stream, 0x93) + 2..stream.len() - 2]);
        std::fs::remove_file(&input).unwrap();
        let result = Command::new("opj_decompress")
            .arg("-i")
            .arg(&output)
            .arg("-o")
            .arg(&input)
            .output()
            .unwrap();
        assert!(result.status.success());
        let raw = std::fs::read(&input).unwrap();
        for (pixel, &v) in expected.iter_mut().zip(&raw[raw.len() - 4096..]) {
            pixel[c] = u16::from(v);
        }
        std::fs::remove_file(&input).unwrap();
        std::fs::remove_file(&output).unwrap();
    }
    for tile_local in [false, true] {
        let mut stream = main.clone();
        if !tile_local {
            stream.extend(&overrides);
        }
        stream.extend([0xff, 0x90, 0, 10, 0, 0, 0, 0, 0, 0, 0, 1]);
        if tile_local {
            stream.extend(&overrides);
        }
        stream.extend([0xff, 0x93]);
        stream.extend(&packets);
        stream.extend([0xff, 0xd9]);
        let mut strict = jpeg2k::DecodeOptions::default();
        strict.require_reversible = true;
        assert!(matches!(
            jpeg2k::decode_rgb(&stream, 64, 64, strict),
            Err(jpeg2k::error::CodecError::Unsupported(_))
        ));
        let decoded = jpeg2k::decode_rgb(&stream, 64, 64, Default::default()).unwrap();
        for (actual, reference) in decoded.iter().zip(&expected) {
            assert_eq!(actual[0], reference[0]);
            assert!(actual[1].abs_diff(reference[1]) <= 1);
            assert_eq!(actual[2], reference[2]);
        }
    }
}

#[test]
fn packed_headers_span_segments_without_splitting_packets() {
    use jpeg2k::PacketHeaders::*;
    // Empty packets with EPH occupy three bytes each. 21843 packets
    // plus Nppm exceed one segment by one byte. Leave room for a legal
    // continuation by moving a second complete packet into it.
    for (mode, marker, width, height) in [(Main, 0x60, 27, 809), (TilePart, 0x61, 128, 171)] {
        let samples = vec![32768; (width * height) as usize];
        let mut opts = jpeg2k::Jpeg2kOptions::default();
        opts.num_decomp_levels = 0;
        opts.precinct_exponents = vec![(0, 0)];
        opts.packet_headers = mode;
        opts.eph = true;
        let mut bytes = Vec::new();
        jpeg2k::encode(&samples, width, height, &opts, &mut bytes).unwrap();
        assert!(jpeg2k::decode(&bytes, width, height).unwrap().0 == samples);
        let offsets: Vec<_> = bytes
            .windows(2)
            .enumerate()
            .filter_map(|(i, w)| (w == [0xff, marker]).then_some(i))
            .collect();
        assert_eq!(offsets.len(), 2);
        let second = offsets[1];
        for index in [0, 2] {
            let mut bad = bytes.clone();
            bad[second + 4] = index;
            assert!(jpeg2k::decode(&bad, width, height).is_err());
        }
        // Keep all header bytes but move the segment boundary inside EPH.
        let first = offsets[0];
        let mut bad = bytes.clone();
        let first_len = u16::from_be_bytes([bad[first + 2], bad[first + 3]]);
        let second_len = u16::from_be_bytes([bad[second + 2], bad[second + 3]]);
        // Physical order differs from Zppm/Zppt order. All bodies are
        // empty, so sorting by body position must preserve the scan order.
        let mut reordered = bytes.clone();
        let end = second + usize::from(second_len) + 2;
        reordered[first..end].rotate_left(second - first);
        let packets = jpeg2k::packet_index(&reordered, Default::default()).unwrap();
        assert_eq!(packets.len(), samples.len());
        let first_header = first + 2 + usize::from(second_len) + if mode == Main { 9 } else { 5 };
        let first_count = (second - first - if mode == Main { 9 } else { 5 }) / 3;
        for (i, packet) in packets.iter().enumerate() {
            let start = if i < first_count {
                first_header + i * 3
            } else {
                first + 5 + (i - first_count) * 3
            };
            assert_eq!(packet.packed_header, Some(start..start + 3));
            assert_eq!(packet.precinct as usize, i);
            assert!(packet.range.is_empty());
        }
        bad[first + 2..first + 4].copy_from_slice(&(first_len - 1).to_be_bytes());
        bad[second + 2..second + 4].copy_from_slice(&(second_len + 1).to_be_bytes());
        bad[second - 1..second + 5].rotate_left(1);
        assert!(jpeg2k::packet_index(&bad, Default::default()).is_err());
        assert!(jpeg2k::decode(&bad, width, height).is_err());
        if mode == Main {
            let mut bad = bytes.clone();
            bad[first + 5..first + 9].copy_from_slice(&u32::MAX.to_be_bytes());
            assert!(jpeg2k::decode(&bad, width, height).is_err());
        }
    }
}

#[test]
fn packed_headers_follow_tile_part_order() {
    fn pos(bytes: &[u8], marker: u8) -> usize {
        bytes.windows(2).position(|w| w == [0xff, marker]).unwrap()
    }
    fn segment(out: &mut Vec<u8>, marker: u8, bytes: &[u8]) {
        out.extend([0xff, marker]);
        out.extend((3 + bytes.len() as u16).to_be_bytes());
        out.push(0);
        out.extend(bytes);
    }
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    opts.precinct_exponents = vec![(2, 2)];
    opts.sop = true;
    opts.eph = true;
    let samples: Vec<u16> = (0..32).map(|i| i * 1023).collect();
    let mut inline = Vec::new();
    jpeg2k::encode(&samples, 8, 4, &opts, &mut inline).unwrap();
    let payload = &inline[pos(&inline, 0x93) + 2..inline.len() - 2];
    let split = 6 + pos(&payload[6..], 0x91);
    let packets = [&payload[..split], &payload[split..]];
    let headers = packets.map(|p| &p[6..pos(p, 0x92) + 2]);
    let build = |main: bool, ppt: [&[u8]; 2]| {
        let mut stream = inline[..pos(&inline, 0x90)].to_vec();
        if main {
            let mut records = Vec::new();
            for header in headers {
                records.extend((header.len() as u32).to_be_bytes());
                records.extend(header);
            }
            segment(&mut stream, 0x60, &records);
        }
        for (i, p) in packets.iter().enumerate() {
            let start = stream.len();
            stream.extend([0xff, 0x90, 0, 10, 0, 0, 0, 0, 0, 0, i as u8, 2]);
            if !ppt[i].is_empty() {
                segment(&mut stream, 0x61, ppt[i]);
            }
            stream.extend([0xff, 0x93]);
            stream.extend(&p[..6]);
            stream.extend(&p[6 + headers[i].len()..]);
            let size = (stream.len() - start) as u32;
            stream[start + 6..start + 10].copy_from_slice(&size.to_be_bytes());
        }
        stream.extend([0xff, 0xd9]);
        stream
    };
    let both = headers.concat();
    for stream in [
        build(true, [&[], &[]]),
        build(false, headers),
        build(false, [&both, &[]]),
    ] {
        assert_eq!(jpeg2k::decode(&stream, 8, 4).unwrap().0, samples);
    }
    for bad in [
        build(true, headers),
        build(false, [&[], &both]),
        build(false, [headers[0], &[]]),
        build(false, [&both, headers[1]]),
    ] {
        assert!(jpeg2k::decode(&bad, 8, 4).is_err());
    }
}

#[test]
fn overlapping_progressions_and_signed_low_precision() {
    use jpeg2k::{ProgressionChange, ProgressionOrder::*};
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.precision = 4;
    opts.signed = true;
    opts.num_decomp_levels = 3;
    opts.precinct_exponents = vec![(2, 2), (3, 3), (4, 4), (5, 5)];
    opts.packet_headers = jpeg2k::PacketHeaders::Main;
    opts.progression_changes = vec![
        ProgressionChange {
            resolutions: 1..3,
            components: 0..1,
            layer_end: 1,
            order: Pcrl,
        },
        ProgressionChange {
            resolutions: 0..4,
            components: 0..1,
            layer_end: 1,
            order: Rlcp,
        },
    ];
    let samples: Vec<u16> = (0..80 * 64)
        .map(|i| ((i * 13 + i / 80) % 16 - 8) as u16)
        .collect();
    let mut stream = Vec::new();
    jpeg2k::encode(&samples, 80, 64, &opts, &mut stream).unwrap();
    assert!(jpeg2k::decode(&stream, 80, 64).unwrap().0 == samples);
    if std::env::var_os("DICOS_INTEROP").is_some() {
        let base = std::env::temp_dir().join(format!("dicos_poc_{}", std::process::id()));
        let input = base.with_extension("j2k");
        std::fs::write(&input, &stream).unwrap();
        let result = Command::new("opj_decompress")
            .arg("-i")
            .arg(&input)
            .arg("-o")
            .arg(base.with_extension("pgx"))
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        let output = base.with_file_name(format!("dicos_poc_{}_0.pgx", std::process::id()));
        let pgx = std::fs::read(&output).unwrap();
        assert!(pgx.ends_with(&samples.iter().map(|&s| s as u8).collect::<Vec<_>>()));
        std::fs::remove_file(input).unwrap();
        std::fs::remove_file(output).unwrap();
    }
    let poc = stream.windows(2).position(|w| w == [0xff, 0x5f]).unwrap();
    for (offset, byte) in [(3, 15), (7, 0), (8, 1), (10, 5), (15, 3)] {
        let mut invalid = stream.clone();
        invalid[poc + offset] = byte;
        assert!(jpeg2k::decode(&invalid, 80, 64).is_err(), "{offset}");
    }
    let mut out = Vec::new();
    opts.progression_changes.pop();
    assert!(jpeg2k::encode(&samples, 80, 64, &opts, &mut out).is_err());
    assert!(out.is_empty());
    opts.progression_changes[0].components = 1..1;
    assert!(opts.validate().is_err());
}

#[test]
fn native_planes_preserve_geometry_and_signed_samples() {
    use jpeg2k::{ComponentPlane, PlanarImage, ProgressionOrder::*};
    let components = [
        (67, 49, 12, true, (1, 1)),
        (33, 24, 8, false, (2, 2)),
        (17, 49, 9, true, (4, 1)),
        (67, 12, 16, false, (1, 4)),
    ]
    .into_iter()
    .map(|(width, height, precision, signed, sampling)| {
        let range = 1i32 << precision;
        let samples = (0..width * height)
            .map(|i| {
                let sample = (i as i32 * 1789 + 37) % range;
                (sample - if signed { range / 2 } else { 0 }) as u16
            })
            .collect();
        ComponentPlane {
            width,
            height,
            precision,
            signed,
            sampling,
            samples,
        }
    })
    .collect();
    let image = PlanarImage {
        width: 67,
        height: 49,
        origin: (3, 5),
        components,
    };
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.num_decomp_levels = 2;
    opts.precinct_exponents = vec![(1, 1), (2, 2), (3, 3)];
    opts.tile_width = 35;
    opts.tile_height = 28;
    opts.tile_origin = (1, 3);
    let dir = std::env::temp_dir().join(format!("dicos_planes_{}", std::process::id()));
    let scalar = jpeg2k::Quantization::ScalarExpounded(vec![jpeg2k::QuantizationStep {
        exponent: 15,
        mantissa: 128,
    }]);
    for (progression, mode) in [Lrcp, Rlcp, Rpcl, Pcrl, Cprl]
        .into_iter()
        .map(|p| (p, jpeg2k::Quantization::Reversible))
        .chain([(Pcrl, scalar)])
    {
        opts.quantization = mode;
        opts.progression = progression;
        let mut stream = Vec::new();
        jpeg2k::encode_planar(&image, &opts, &mut stream).unwrap();
        let mut decode = jpeg2k::DecodeOptions::default();
        let count = image
            .components
            .iter()
            .map(|p| p.samples.len())
            .sum::<usize>();
        decode.max_samples = Some(count - 1);
        assert!(jpeg2k::decode_planar(&stream, decode).is_err());
        decode.max_samples = Some(count);
        let actual = jpeg2k::decode_planar(&stream, decode).unwrap();
        if opts.quantization.is_lossy() {
            assert_eq!(image.components.len(), actual.components.len());
            for (a, b) in image.components.iter().zip(&actual.components) {
                let value = |v: u16| {
                    if a.signed {
                        i32::from(v as i16)
                    } else {
                        i32::from(v)
                    }
                };
                assert_eq!(a.samples.len(), b.samples.len());
                assert!(a
                    .samples
                    .iter()
                    .zip(&b.samples)
                    .all(|(&x, &y)| value(x).abs_diff(value(y)) <= 16));
            }
        } else {
            assert!(image == actual, "{progression:?}");
        }
        if std::env::var_os("DICOS_INTEROP").is_some() {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("image.j2k"), stream).unwrap();
            let result = Command::new("opj_decompress")
                .current_dir(&dir)
                .args(["-i", "image.j2k", "-o", "image.pgx"])
                .output()
                .unwrap();
            assert!(result.status.success(), "{progression:?} {result:?}");
            for (i, plane) in actual.components.iter().enumerate() {
                let pgx = std::fs::read(dir.join(format!("image_{i}.pgx"))).unwrap();
                let body = pgx.splitn(2, |&b| b == b'\n').nth(1).unwrap();
                let expected: Vec<_> = if plane.precision > 8 {
                    plane.samples.iter().flat_map(|v| v.to_be_bytes()).collect()
                } else {
                    plane.samples.iter().map(|&v| v as u8).collect()
                };
                if opts.quantization.is_lossy() && plane.precision > 8 {
                    assert_eq!(body.len(), expected.len());
                    let value = |v: &[u8]| {
                        let word = u16::from_be_bytes([v[0], v[1]]);
                        if plane.signed {
                            i32::from(word as i16)
                        } else {
                            i32::from(word)
                        }
                    };
                    assert!(
                        body.chunks_exact(2)
                            .zip(expected.chunks_exact(2))
                            .all(|(x, y)| value(x).abs_diff(value(y)) <= 1),
                        "plane {i}"
                    );
                } else {
                    assert!(body == expected, "{progression:?} plane {i}");
                }
                std::fs::remove_file(dir.join(format!("image_{i}.pgx"))).unwrap();
            }
            std::fs::remove_file(dir.join("image.j2k")).unwrap();
            std::fs::remove_dir(&dir).unwrap();
        }
    }
}

#[test]
fn wide_component_indices_and_native_validation() {
    use jpeg2k::{ComponentPlane, PlanarImage, ProgressionChange, ProgressionOrder};
    let plane = ComponentPlane {
        width: 1,
        height: 1,
        precision: 8,
        signed: false,
        sampling: (1, 1),
        samples: vec![124],
    };
    let mut image = PlanarImage {
        width: 1,
        height: 1,
        origin: (0, 0),
        components: vec![plane; 257],
    };
    image.components[256].precision = 12;
    image.components[256].signed = true;
    image.components[256].samples[0] = (-1024i16) as u16;
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    opts.component_coding[1] = Some(opts.default_coding());
    opts.progression_changes = vec![
        ProgressionChange {
            resolutions: 0..1,
            components: 256..257,
            layer_end: 1,
            order: ProgressionOrder::Cprl,
        },
        ProgressionChange {
            resolutions: 0..1,
            components: 0..256,
            layer_end: 1,
            order: ProgressionOrder::Lrcp,
        },
    ];
    let mut bytes = Vec::new();
    jpeg2k::encode_planar(&image, &opts, &mut bytes).unwrap();
    assert!(jpeg2k::decode_planar(&bytes, Default::default()).unwrap() == image);
    let mut bad = bytes.clone();
    bad[43] = 0;
    assert!(jpeg2k::decode_planar(&bad, Default::default()).is_err());
    for marker in [0x53, 0x5d] {
        let mut bad = bytes.clone();
        let at = bad.windows(2).position(|v| v == [0xff, marker]).unwrap();
        bad[at + 4..at + 6].copy_from_slice(&257u16.to_be_bytes());
        assert!(jpeg2k::decode_planar(&bad, Default::default()).is_err());
    }
    for (step, width, v) in [((0, 1), 1, 5), ((1, 1), 2, 5), ((1, 1), 1, 256)] {
        let mut out = Vec::new();
        image.components[0].sampling = step;
        image.components[0].width = width;
        image.components[0].samples[0] = v;
        assert!(jpeg2k::encode_planar(&image, &opts, &mut out).is_err());
        assert!(out.is_empty());
    }
}

#[test]
fn signed_triplets_remain_signed_in_native_planes() {
    let components = (0..3)
        .map(|c| jpeg2k::ComponentPlane {
            width: 13,
            height: 7,
            precision: 12,
            signed: true,
            sampling: (1, 1),
            samples: (0..91)
                .map(|i| ((i * 73 + c * 257) % 4096 - 2048) as u16)
                .collect(),
        })
        .collect();
    let image = jpeg2k::PlanarImage {
        width: 13,
        height: 7,
        origin: (0, 0),
        components,
    };
    let mut bytes = Vec::new();
    jpeg2k::encode_planar(&image, &Default::default(), &mut bytes).unwrap();
    assert_eq!(
        jpeg2k::decode_planar(&bytes, Default::default()).unwrap(),
        image
    );
    assert!(jpeg2k::decode_rgb(&bytes, 13, 7, Default::default()).is_err());
}

#[test]
fn nonbinary_sampling_and_empty_edge_tiles() {
    use jpeg2k::{ComponentPlane, PlanarImage, ProgressionOrder::*};
    // x = 1..17 contains samples at 5, 10 and 15. The first and last
    // reference tiles contain no samples.
    let image = PlanarImage {
        width: 16,
        height: 4,
        origin: (1, 0),
        components: vec![ComponentPlane {
            width: 3,
            height: 4,
            precision: 8,
            signed: false,
            sampling: (5, 1),
            samples: (0..12).collect(),
        }],
    };
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.tile_width = 4;
    opts.num_decomp_levels = 1;
    for order in [Rpcl, Pcrl, Lrcp, Rlcp, Cprl] {
        opts.progression = order;
        let mut stream = Vec::new();
        let result = jpeg2k::encode_planar(&image, &opts, &mut stream);
        if matches!(order, Rpcl | Pcrl) {
            assert!(result.is_err());
            assert!(stream.is_empty());
        } else {
            result.unwrap();
            assert_eq!(
                jpeg2k::decode_planar(&stream, Default::default()).unwrap(),
                image
            );
            assert_eq!(
                jpeg2k::decode(&stream, 3, 4).unwrap().0,
                image.components[0].samples
            );
        }
    }
}

#[test]
fn part_one_code_block_styles() {
    let input = fixture_dir().join("random-32x32.pgm");
    let (w, h, pixels) = read_pgm(&input);
    let base = std::env::temp_dir().join(format!("dicos_styles_{}", std::process::id()));
    let stream = base.with_extension("j2k");
    let output = base.with_extension("pgm");
    for bits in 0..64 {
        let mut opts = jpeg2k::Jpeg2kOptions::default();
        opts.num_decomp_levels = 2;
        opts.code_block_style = jpeg2k::CodeBlockStyle {
            bypass: bits & 1 != 0,
            reset: bits & 2 != 0,
            terminate_each_pass: bits & 4 != 0,
            vertical_causal: bits & 8 != 0,
            predictable_termination: bits & 16 != 0,
            segmentation_symbols: bits & 32 != 0,
        };
        let mut bytes = Vec::new();
        jpeg2k::encode(&pixels, w, h, &opts, &mut bytes).unwrap();
        let cod = bytes.windows(2).position(|b| b == [0xff, 0x52]).unwrap();
        assert_eq!(bytes[cod + 12], bits);
        assert!(
            jpeg2k::decode(&bytes, w, h).unwrap().0 == pixels,
            "round trip {bits}"
        );
        if std::env::var_os("DICOS_INTEROP").is_none() {
            continue;
        }
        std::fs::write(&stream, &bytes).unwrap();
        let result = Command::new("opj_decompress")
            .arg("-i")
            .arg(&stream)
            .arg("-o")
            .arg(&output)
            .output()
            .unwrap();
        assert!(result.status.success(), "encode {bits} {result:?}");
        assert!(read_pgm(&output).2 == pixels, "encode {bits}");
        std::fs::remove_file(&output).unwrap();
        std::fs::remove_file(&stream).unwrap();
        let result = Command::new("opj_compress")
            .arg("-i")
            .arg(&input)
            .arg("-o")
            .arg(&stream)
            .args(["-n", "3", "-M", &bits.to_string(), "-r", "20,5,1"])
            .output()
            .unwrap();
        assert!(result.status.success(), "decode {bits} {result:?}");
        let reference = std::fs::read(&stream).unwrap();
        for layer in 1..=2 {
            let result = Command::new("opj_decompress")
                .arg("-i")
                .arg(&stream)
                .arg("-o")
                .arg(&output)
                .arg("-l")
                .arg(layer.to_string())
                .output()
                .unwrap();
            assert!(result.status.success(), "{bits} layer {layer} {result:?}");
            let expected = read_pgm(&output).2;
            std::fs::remove_file(&output).unwrap();
            let mut opts = jpeg2k::DecodeOptions::default();
            opts.max_layers = std::num::NonZeroU16::new(layer);
            let actual = jpeg2k::decode_with_options(&reference, w, h, opts)
                .unwrap()
                .0;
            assert!(actual == expected, "style {bits}, layer {layer}");
        }
        std::fs::remove_file(&stream).unwrap();
        assert!(
            jpeg2k::decode(&reference, w, h).unwrap().0 == pixels,
            "decode {bits}"
        );
    }
}

#[test]
fn irreversible_scalar_steps_interoperate() {
    use jpeg2k::{Quantization::*, QuantizationStep};
    let pixels: Vec<u16> = (0..71 * 65u32).map(|i| (i * 3211 + i * i) as u16).collect();
    let step = QuantizationStep {
        exponent: 16,
        mantissa: 715,
    };
    let table = (0..10)
        .map(|i| QuantizationStep {
            exponent: 15 + (i % 3) as u8,
            mantissa: i * 129,
        })
        .collect();
    let base = std::env::temp_dir().join(format!("dicos_scalar_{}", std::process::id()));
    for quantization in [
        ScalarDerived(step),
        ScalarExpounded(vec![step]),
        ScalarExpounded(table),
    ] {
        let mut opts = jpeg2k::Jpeg2kOptions::default();
        opts.quantization = quantization;
        opts.preview_layers = vec![8, 4];
        opts.num_decomp_levels = 3;
        opts.image_origin = (3, 5);
        opts.tile_origin = (1, 3);
        opts.tile_width = 39;
        opts.tile_height = 36;
        opts.code_block_style.bypass = true;
        opts.code_block_style.segmentation_symbols = true;
        let mut data = Vec::new();
        jpeg2k::encode(&pixels, 71, 65, &opts, &mut data).unwrap();
        let mut strict = jpeg2k::DecodeOptions::default();
        strict.require_reversible = true;
        assert!(jpeg2k::decode_with_options(&data, 71, 65, strict).is_err());
        let ours = jpeg2k::decode(&data, 71, 65).unwrap().0;
        opts.preview_layers.clear();
        let mut single = Vec::new();
        jpeg2k::encode(&pixels, 71, 65, &opts, &mut single).unwrap();
        assert!(jpeg2k::decode(&single, 71, 65).unwrap().0 == ours);
        let peak = ours
            .iter()
            .zip(&pixels)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!((1..=48).contains(&peak), "source error {peak}");
        if std::env::var_os("DICOS_INTEROP").is_none() {
            continue;
        }
        let input = base.with_extension("j2k");
        let output = base.with_extension("pgm");
        std::fs::write(&input, data).unwrap();
        let result = Command::new("opj_decompress")
            .arg("-i")
            .arg(&input)
            .arg("-o")
            .arg(&output)
            .output()
            .unwrap();
        std::fs::remove_file(input).unwrap();
        assert!(result.status.success(), "{result:?}");
        let (w, h, reference) = read_pgm(&output);
        std::fs::remove_file(output).unwrap();
        assert_eq!((w, h), (71, 65));
        assert_eq!(reference.len(), ours.len());
        let peak = ours
            .iter()
            .zip(reference)
            .map(|(a, b)| a.abs_diff(b))
            .max()
            .unwrap();
        assert!(peak <= 1, "OpenJPEG reconstruction differs by {peak}");
    }
}

#[test]
fn invalid_scalar_steps_leave_output_untouched() {
    use jpeg2k::{Quantization::*, QuantizationStep};
    let step = QuantizationStep {
        exponent: 8,
        mantissa: 0,
    };
    for quantization in [
        ScalarDerived(QuantizationStep {
            exponent: 32,
            ..step
        }),
        ScalarExpounded(vec![]),
        ScalarExpounded(vec![step; 3]),
        ScalarExpounded(vec![QuantizationStep {
            mantissa: 2048,
            ..step
        }]),
    ] {
        let mut opts = jpeg2k::Jpeg2kOptions::default();
        opts.quantization = quantization;
        let mut bytes = Vec::new();
        assert!(jpeg2k::encode(&[1; 64], 8, 8, &opts, &mut bytes).is_err());
        assert!(bytes.is_empty());
    }
}

#[test]
fn progressive_layers_match_independent_decoder() {
    use jpeg2k::{PacketHeaders::*, ProgressionOrder::*};
    let (w, h) = (97, 75);
    let pixels: Vec<u16> = (0..w * h)
        .map(|i| match i % w {
            0..=15 => 32768,
            16..=47 => 32768 + (i % 31) as u16,
            _ => (i * 1789 + i * i) as u16,
        })
        .collect();
    let base = std::env::temp_dir().join(format!("dicos_layers_{}", std::process::id()));
    let stream = base.with_extension("j2k");
    let output = base.with_extension("pgm");
    let external = std::env::var_os("DICOS_INTEROP").is_some();
    for (order, headers, bypass, term) in [
        (Lrcp, Inline, false, false),
        (Rlcp, Main, true, false),
        (Rpcl, TilePart, false, true),
        (Pcrl, Inline, true, true),
        (Cprl, Main, false, false),
    ] {
        let mut opts = jpeg2k::Jpeg2kOptions::default();
        opts.preview_layers = vec![20, 12, 7, 3];
        opts.progression = order;
        opts.packet_headers = headers;
        opts.sop = true;
        opts.eph = true;
        opts.num_decomp_levels = 3;
        opts.cb_width_exp = 3;
        opts.cb_height_exp = 3;
        opts.tile_width = 67;
        opts.tile_height = 55;
        opts.precinct_exponents = vec![(3, 3), (4, 4), (5, 5), (6, 6)];
        opts.code_block_style.bypass = bypass;
        opts.code_block_style.terminate_each_pass = term;
        opts.code_block_style.segmentation_symbols = true;
        opts.code_block_style.predictable_termination = true;
        let mut bytes = Vec::new();
        jpeg2k::encode(&pixels, w, h, &opts, &mut bytes).unwrap();
        if external {
            std::fs::write(&stream, &bytes).unwrap();
        }
        let mut previous = u64::MAX;
        for count in 1..=5 {
            let mut decode = jpeg2k::DecodeOptions::default();
            decode.max_layers = std::num::NonZeroU16::new(count);
            let ours = jpeg2k::decode_with_options(&bytes, w, h, decode).unwrap().0;
            let error: u64 = pixels
                .iter()
                .zip(&ours)
                .map(|(x, y)| u64::from(x.abs_diff(*y)).pow(2))
                .sum();
            assert!(
                error < previous,
                "{order:?} layer {count}: {error} >= {previous}"
            );
            previous = error;
            if count == 1 {
                assert!(ours.iter().all(|&v| v == 32768));
            }
            if count == 5 {
                assert!(ours == pixels);
            }
            decode.reduce = 2;
            let (reduced, rw, rh) = jpeg2k::decode_with_options(&bytes, w, h, decode).unwrap();
            assert_eq!((rw, rh), (25, 19));
            if external {
                let result = Command::new("opj_decompress")
                    .args(["-r", "2", "-l", &count.to_string(), "-i"])
                    .arg(&stream)
                    .arg("-o")
                    .arg(&output)
                    .output()
                    .unwrap();
                assert!(result.status.success(), "{result:?}");
                assert!(
                    reduced == read_pgm(&output).2,
                    "{order:?} layer {count} reduced"
                );
                std::fs::remove_file(&output).unwrap();
            }
            if external {
                let result = Command::new("opj_decompress")
                    .arg("-i")
                    .arg(&stream)
                    .arg("-o")
                    .arg(&output)
                    .arg("-l")
                    .arg(count.to_string())
                    .output()
                    .unwrap();
                assert!(
                    result.status.success(),
                    "{order:?} layer {count} {result:?}"
                );
                let reference = read_pgm(&output).2;
                std::fs::remove_file(&output).unwrap();
                assert!(ours == reference, "{order:?} layer {count}");
            }
        }
        if external {
            std::fs::remove_file(&stream).unwrap();
        }
    }
}

#[test]
fn preview_layer_validation() {
    for skips in [vec![0], vec![31], vec![3, 4], vec![3, 3], vec![4, 0]] {
        let mut opts = jpeg2k::Jpeg2kOptions::default();
        opts.preview_layers = skips;
        let mut out = Vec::new();
        assert!(jpeg2k::encode(&[0; 64], 8, 8, &opts, &mut out).is_err());
        assert!(out.is_empty());
    }
}

#[test]
fn layered_rgb_progression_changes_and_native_planes() {
    use jpeg2k::{ProgressionChange, ProgressionOrder::*};
    let pixels: Vec<[u16; 3]> = (0..47 * 37u32)
        .map(|i| [i * 13, i * 197, i * i].map(|v| v as u16))
        .collect();
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.num_decomp_levels = 2;
    opts.preview_layers = vec![7, 3];
    opts.packet_headers = jpeg2k::PacketHeaders::TilePart;
    opts.progression_changes = vec![
        ProgressionChange {
            components: 0..2,
            resolutions: 0..3,
            layer_end: 1,
            order: Rpcl,
        },
        ProgressionChange {
            components: 0..3,
            resolutions: 0..2,
            layer_end: 2,
            order: Rlcp,
        },
        ProgressionChange {
            components: 0..3,
            resolutions: 0..3,
            layer_end: 3,
            order: Cprl,
        },
    ];
    let mut bytes = Vec::new();
    jpeg2k::encode_rgb(&pixels, 47, 37, &opts, &mut bytes).unwrap();
    for count in 1..=4 {
        let mut decode = jpeg2k::DecodeOptions::default();
        decode.max_layers = std::num::NonZeroU16::new(count);
        let actual = jpeg2k::decode_rgb(&bytes, 47, 37, decode).unwrap();
        assert_eq!(actual == pixels, count >= 3);
        let planes = jpeg2k::decode_planar(&bytes, decode).unwrap();
        for (c, component) in planes.components.iter().enumerate() {
            assert!(component
                .samples
                .iter()
                .copied()
                .eq(actual.iter().map(|p| p[c])));
        }
    }
    opts.progression_changes.pop();
    let mut out = Vec::new();
    assert!(jpeg2k::encode_rgb(&pixels, 47, 37, &opts, &mut out).is_err());
    assert!(out.is_empty());
}

#[test]
fn maxshift_regions_cross_tiles_and_wavelet_boundaries() {
    use jpeg2k::RegionOfInterest;
    let (w, h) = (121, 85);
    let regions = vec![
        RegionOfInterest {
            x: 0..3,
            y: 0..5,
            component: None,
        },
        RegionOfInterest {
            x: 55..71,
            y: 36..54,
            component: Some(0),
        },
        RegionOfInterest {
            x: 118..121,
            y: 79..85,
            component: None,
        },
    ];
    let base = std::env::temp_dir().join(format!("dicos_maxshift_{}", std::process::id()));
    let input = base.with_extension("j2k");
    let output = base.with_extension("pgm");
    // OpenJPEG 2.5.4 t1.c:2026 includes roishift in bpno_plus_one, but
    // :2103 omits it from the lazy-mode threshold. This selects MQ for
    // raw passes. Set DICOS_MAXSHIFT_BYPASS_DECODER to an opj_decompress
    // executable with that threshold corrected to test all three layers.
    let bypass_decoder = std::env::var_os("DICOS_MAXSHIFT_BYPASS_DECODER");
    let mut mq_layers = Vec::new();
    for (precision, bypass) in [(12, false), (12, true), (16, true)] {
        let pixels: Vec<u16> = (0..w * h)
            .map(|i: u32| (i * 3571 + i * i) as u16 >> (16 - precision))
            .collect();
        let mut opts = jpeg2k::Jpeg2kOptions::default();
        opts.precision = precision;
        opts.signed = precision == 16;
        opts.regions_of_interest = regions.clone();
        opts.code_block_style.bypass = bypass;
        opts.preview_layers = vec![precision + 3, 4];
        opts.num_decomp_levels = 3;
        opts.image_origin = (5, 3);
        opts.tile_origin = (2, 1);
        opts.tile_width = 67;
        opts.tile_height = 46;
        opts.cb_width_exp = 4;
        opts.cb_height_exp = 4;
        opts.code_block_style.segmentation_symbols = true;
        let mut bytes = Vec::new();
        jpeg2k::encode(&pixels, w, h, &opts, &mut bytes).unwrap();
        assert!(bytes
            .windows(7)
            .any(|v| v == [0xff, 0x5e, 0, 5, 0, 0, precision + 3]));
        for count in 1..=3 {
            let mut decode = jpeg2k::DecodeOptions::default();
            decode.max_layers = std::num::NonZeroU16::new(count);
            let actual = jpeg2k::decode_with_options(&bytes, w, h, decode).unwrap().0;
            for (i, (&x, &y)) in pixels.iter().zip(&actual).enumerate() {
                let i = i as u32;
                if count == 3
                    || regions
                        .iter()
                        .any(|r| r.x.contains(&(i % w)) && r.y.contains(&(i / w)))
                {
                    assert_eq!(x, y, "precision {precision} layer {count} sample {i}");
                }
            }
            if count == 1 {
                assert_ne!(actual[30], pixels[30]);
            }
            if precision == 16 {
                continue;
            }
            let decoder = if bypass {
                assert_eq!(actual, mq_layers[usize::from(count - 1)], "layer {count}");
                bypass_decoder.clone()
            } else {
                mq_layers.push(actual.clone());
                std::env::var_os("DICOS_INTEROP").map(|_| "opj_decompress".into())
            };
            if let Some(decoder) = decoder {
                std::fs::write(&input, &bytes).unwrap();
                let result = Command::new(decoder)
                    .arg("-i")
                    .arg(&input)
                    .arg("-o")
                    .arg(&output)
                    .arg("-l")
                    .arg(count.to_string())
                    .output()
                    .unwrap();
                assert!(result.status.success(), "layer {count} {result:?}");
                let reference = read_pgm(&output).2;
                std::fs::remove_file(&input).unwrap();
                std::fs::remove_file(&output).unwrap();
                assert!(
                    actual == reference,
                    "layer {count} first difference {:?}",
                    actual.iter().zip(&reference).position(|(x, y)| x != y)
                );
            }
        }
    }
}

#[test]
fn maxshift_selects_only_requested_sampled_component() {
    use jpeg2k::{ComponentPlane, PlanarImage, RegionOfInterest};
    let image = PlanarImage {
        width: 17,
        height: 13,
        origin: (3, 5),
        components: vec![
            ComponentPlane {
                width: 17,
                height: 13,
                precision: 8,
                signed: false,
                sampling: (1, 1),
                samples: vec![203; 17 * 13],
            },
            ComponentPlane {
                width: 8,
                height: 6,
                precision: 8,
                signed: false,
                sampling: (2, 2),
                samples: vec![64; 48],
            },
        ],
    };
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    opts.tile_width = 9;
    opts.tile_height = 8;
    opts.regions_of_interest = vec![RegionOfInterest {
        x: 2..10,
        y: 1..8,
        component: Some(1),
    }];
    opts.preview_layers = vec![9];
    let mut bytes = Vec::new();
    jpeg2k::encode_planar(&image, &opts, &mut bytes).unwrap();
    let mut decode = jpeg2k::DecodeOptions::default();
    decode.max_layers = std::num::NonZeroU16::new(1);
    let preview = jpeg2k::decode_planar(&bytes, decode).unwrap();
    assert!(preview.components[0].samples.iter().all(|&v| v == 128));
    for (i, &v) in preview.components[1].samples.iter().enumerate() {
        let (x, y) = (1 + 2 * (i % 8), 1 + 2 * (i / 8));
        let selected = (2..10).contains(&x) && (1..8).contains(&y);
        assert_eq!(v, if selected { 64 } else { 128 });
    }
    assert_eq!(
        jpeg2k::decode_planar(&bytes, Default::default()).unwrap(),
        image
    );
}

#[test]
fn maxshift_irreversible_preview_and_full_image() {
    use jpeg2k::{Quantization, QuantizationStep, RegionOfInterest};
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.num_decomp_levels = 2;
    opts.precision = 12;
    opts.image_origin = (3, 1);
    opts.quantization = Quantization::ScalarExpounded(vec![QuantizationStep {
        exponent: 13,
        mantissa: 0,
    }]);
    opts.preview_layers = vec![14];
    let pixels: Vec<u16> = (0..97 * 85u32)
        .map(|i| ((i * 1777 + i * i) % 4096) as u16)
        .collect();
    let mut plain = Vec::new();
    jpeg2k::encode(&pixels, 97, 85, &opts, &mut plain).unwrap();
    let baseline = jpeg2k::decode(&plain, 97, 85).unwrap().0;
    opts.regions_of_interest = vec![RegionOfInterest {
        x: 38..61,
        y: 20..43,
        component: None,
    }];
    let mut stream = Vec::new();
    jpeg2k::encode(&pixels, 97, 85, &opts, &mut stream).unwrap();
    let base = std::env::temp_dir().join(format!("dicos_irr_roi_{}", std::process::id()));
    for count in 1..=2 {
        let mut decode = jpeg2k::DecodeOptions::default();
        decode.max_layers = std::num::NonZeroU16::new(count);
        let actual = jpeg2k::decode_with_options(&stream, 97, 85, decode)
            .unwrap()
            .0;
        for (i, (&x, &y)) in baseline.iter().zip(&actual).enumerate() {
            if count == 1 {
                if (38..61).contains(&(i % 97)) && (20..43).contains(&(i / 97)) {
                    assert_eq!(x, y, "pixel {i}");
                }
            } else {
                assert!(x.abs_diff(y) <= 6);
            }
        }
        if std::env::var_os("DICOS_INTEROP").is_some() {
            let input = base.with_extension("j2k");
            let output = base.with_extension("pgm");
            std::fs::write(&input, &stream).unwrap();
            let result = Command::new("opj_decompress")
                .arg("-i")
                .arg(&input)
                .arg("-o")
                .arg(&output)
                .arg("-l")
                .arg(count.to_string())
                .output()
                .unwrap();
            assert!(result.status.success(), "layer {count} {result:?}");
            let reference = read_pgm(&output).2;
            std::fs::remove_file(&input).unwrap();
            std::fs::remove_file(&output).unwrap();
            let peak = actual
                .iter()
                .zip(&reference)
                .map(|(x, y)| x.abs_diff(*y))
                .max()
                .unwrap();
            assert!(peak <= 1, "layer {count}, peak {peak}");
        }
    }
}

#[test]
fn maxshift_rejects_invalid_regions_before_writing() {
    for (x, y, component) in [
        (0..0, 0..1, None),
        (0..8, 0..9, None),
        (0..9, 0..1, None),
        (1..2, 1..2, Some(1)),
    ] {
        let mut opts = jpeg2k::Jpeg2kOptions::default();
        opts.regions_of_interest
            .push(jpeg2k::RegionOfInterest { x, y, component });
        let mut out = Vec::new();
        assert!(jpeg2k::encode(&[1; 64], 8, 8, &opts, &mut out).is_err());
        assert!(out.is_empty());
    }
}

#[test]
fn maxshift_wide_coefficients_require_enough_layers_for_pass_counts() {
    use jpeg2k::{Quantization, QuantizationStep, RegionOfInterest};
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    opts.quantization = Quantization::ScalarDerived(QuantizationStep {
        exponent: 30,
        mantissa: 0,
    });
    opts.regions_of_interest.push(RegionOfInterest {
        x: 0..1,
        y: 0..1,
        component: None,
    });
    let pixels = [0, 65535, 1000, 32768];
    let mut stream = Vec::new();
    let err = jpeg2k::encode(&pixels, 2, 2, &opts, &mut stream).unwrap_err();
    assert!(err.to_string().contains("164 passes"));
    assert!(stream.is_empty());
    opts.preview_layers = vec![31];
    jpeg2k::encode(&pixels, 2, 2, &opts, &mut stream).unwrap();
    assert_eq!(jpeg2k::decode(&stream, 2, 2).unwrap().0, pixels);
}

#[test]
fn transformed_color_edges_and_invalid_grids() {
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.multi_component_transform = true;
    opts.image_origin = (3, 1);
    opts.tile_width = 23;
    opts.tile_height = 17;
    opts.num_decomp_levels = 3;
    for precision in [1, 8, 12, 16] {
        opts.precision = precision;
        let max = u16::MAX >> (16 - precision);
        let pixels: Vec<_> = (0..41 * 33)
            .map(|i| {
                if i % 2 == 0 {
                    [max, 0, max]
                } else {
                    [0, max, 0]
                }
            })
            .collect();
        let mut bytes = Vec::new();
        jpeg2k::encode_rgb(&pixels, 41, 33, &opts, &mut bytes).unwrap();
        assert!(jpeg2k::decode_rgb(&bytes, 41, 33, Default::default()).unwrap() == pixels);
    }
    let mut bytes = Vec::new();
    assert!(jpeg2k::encode(&[0], 1, 1, &opts, &mut bytes).is_err());
    let plane = jpeg2k::ComponentPlane {
        width: 1,
        height: 1,
        precision: 8,
        signed: false,
        sampling: (1, 1),
        samples: vec![0],
    };
    let mut image = jpeg2k::PlanarImage {
        width: 1,
        height: 1,
        origin: (0, 0),
        components: vec![plane; 3],
    };
    image.components[1].sampling = (2, 1);
    assert!(jpeg2k::encode_planar(&image, &opts, &mut bytes).is_err());
    assert!(bytes.is_empty());

    image.components[1].sampling = (1, 1);
    image.components[1].precision = 16;
    image.components[1].samples[0] = u16::MAX;
    image.components.push(image.components[0].clone());
    jpeg2k::encode_planar(&image, &opts, &mut bytes).unwrap();
    assert!(jpeg2k::decode_planar(&bytes, Default::default()).unwrap() == image);
}

#[test]
fn ict_interoperability() {
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.multi_component_transform = true;
    opts.precision = 8;
    opts.num_decomp_levels = 3;
    opts.tile_width = 35;
    opts.tile_height = 33;
    opts.quantization = jpeg2k::Quantization::ScalarDerived(jpeg2k::QuantizationStep {
        exponent: 10,
        mantissa: 512,
    });
    let pixels: Vec<_> = (0..64 * 64u16)
        .map(|i| [i % 256, (i * 13) % 256, i / 16])
        .collect();
    let mut stream = Vec::new();
    jpeg2k::encode_rgb(&pixels, 64, 64, &opts, &mut stream).unwrap();
    let actual = jpeg2k::decode_rgb(&stream, 64, 64, Default::default()).unwrap();
    assert!(actual
        .iter()
        .flatten()
        .zip(pixels.iter().flatten())
        .all(|(a, b)| a.abs_diff(*b) <= 6));
    if std::env::var_os("DICOS_INTEROP").is_some() {
        let base = std::env::temp_dir().join(format!("dicos_ict_{}", std::process::id()));
        let input = base.with_extension("j2k");
        let output = base.with_extension("ppm");
        std::fs::write(&input, &stream).unwrap();
        let result = Command::new("opj_decompress")
            .arg("-i")
            .arg(&input)
            .arg("-o")
            .arg(&output)
            .output()
            .unwrap();
        std::fs::remove_file(input).unwrap();
        assert!(result.status.success(), "{result:?}");
        let ppm = std::fs::read(&output).unwrap();
        std::fs::remove_file(output).unwrap();
        let reference = &ppm[ppm.len() - 3 * pixels.len()..];
        assert!(actual
            .iter()
            .flatten()
            .zip(reference)
            .all(|(a, b)| a.abs_diff(u16::from(*b)) <= 1));
    }
}

#[test]
fn rgba_jp2_roundtrip_via_openjpeg() {
    check_rgba_file(false);
}

#[cfg(feature = "htj2k")]
#[test]
fn rgba_jph_roundtrip_via_openjpeg() {
    check_rgba_file(true);
}

fn check_rgba_file(ht: bool) {
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.high_throughput = ht;
    let mut decode = jpeg2k::DecodeOptions::default();
    decode.high_throughput = ht;
    opts.precision = 8;
    opts.multi_component_transform = true;
    opts.num_decomp_levels = 3;
    let pixels: Vec<[u16; 4]> = (0..1024u16)
        .map(|i| [i % 256, (i * 7) % 256, (i * 31) % 256, 255 - i % 256])
        .collect();
    let mut bytes = Vec::new();
    opts.component_registration = vec![(0, 0), (32768, 0), (0, 32768), (65535, 1)];
    jpeg2k::encode_jp2_rgba(&pixels, 32, 32, &opts, &mut bytes).unwrap();
    assert_eq!(
        jpeg2k::component_registration(&bytes).unwrap(),
        opts.component_registration
    );
    assert_eq!(jpeg2k::decode_rgba(&bytes, 32, 32, decode).unwrap(), pixels);
    check_jp2_planes(
        if ht { "rgba-jph" } else { "rgba" },
        &bytes,
        |c, header, samples| {
            assert_eq!(header, b"PG ML + 8 32 32");
            assert!(
                samples
                    .iter()
                    .copied()
                    .eq(pixels.iter().map(|p| p[c] as u8)),
                "channel {c}"
            );
        },
    );
}

fn check_jp2_planes(name: &str, bytes: &[u8], check: impl Fn(usize, &[u8], &[u8])) {
    if std::env::var_os("DICOS_INTEROP").is_none() || !tool_on_path("opj_decompress") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("dicos-{name}-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let input = dir.join("image.jp2");
    std::fs::write(&input, bytes).unwrap();
    let status = Command::new("opj_decompress")
        .current_dir(&dir)
        .args(["-i", "image.jp2", "-o", "plane.pgx"])
        .status()
        .unwrap();
    assert!(status.success());
    for c in 0..4 {
        let path = dir.join(format!("plane_{c}.pgx"));
        let pgx = std::fs::read(&path).unwrap();
        let mut fields = pgx.splitn(2, |&b| b == b'\n');
        check(c, fields.next().unwrap(), fields.next().unwrap());
        std::fs::remove_file(path).unwrap();
    }
    std::fs::remove_file(input).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn component_registration_requires_one_offset_pair_per_component_in_main_header() {
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.num_decomp_levels = 0;
    let mut stream = Vec::new();
    jpeg2k::encode(&[123], 1, 1, &opts, &mut stream).unwrap();
    let sot = stream.windows(2).position(|v| v == [255, 144]).unwrap();
    let crg = [255, 99, 0, 6, 0, 1, 255, 255];
    assert!(jpeg2k::component_registration(&stream).unwrap().is_empty());
    let mut registered = stream.clone();
    registered.splice(sot..sot, crg);
    assert_eq!(
        jpeg2k::component_registration(&registered).unwrap(),
        [(1, 65535)]
    );
    assert_eq!(jpeg2k::decode(&registered, 1, 1).unwrap().0, [123]);
    opts.component_registration = vec![(0, 0); 2];
    let mut output = Vec::new();
    assert!(jpeg2k::encode(&[123], 1, 1, &opts, &mut output).is_err());
    assert!(output.is_empty());
    let mut short = stream.clone();
    short.splice(sot..sot, [255, 99, 0, 4, 0, 1]);
    assert!(jpeg2k::decode_planar(&short, Default::default()).is_err());
    let mut duplicate = stream.clone();
    duplicate.splice(sot..sot, crg.repeat(2));
    assert!(jpeg2k::decode_planar(&duplicate, Default::default()).is_err());
    let mut tile = stream.clone();
    tile.splice(sot + 12..sot + 12, crg);
    let length = (tile.len() - sot - 2) as u32;
    tile[sot + 6..sot + 10].copy_from_slice(&length.to_be_bytes());
    assert!(jpeg2k::decode_planar(&tile, Default::default()).is_err());
}

#[test]
fn component_registration_retains_subsampled_grid() {
    let image = jpeg2k::PlanarImage {
        width: 9,
        height: 7,
        origin: (3, 5),
        components: [(1, 1), (2, 1), (2, 2)]
            .into_iter()
            .map(|(dx, dy)| {
                let width = 9 / u32::from(dx);
                let height = 7 / u32::from(dy);
                jpeg2k::ComponentPlane {
                    width,
                    height,
                    precision: 8,
                    signed: false,
                    sampling: (dx, dy),
                    samples: (0..width * height).map(|i| (i * 17 % 256) as u16).collect(),
                }
            })
            .collect(),
    };
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.num_decomp_levels = 1;
    opts.tile_width = 7;
    opts.tile_height = 6;
    opts.component_registration = vec![(0, 0), (16384, 0), (16384, 32768)];
    let mut stream = Vec::new();
    jpeg2k::encode_planar(&image, &opts, &mut stream).unwrap();
    let crg = [255, 99, 0, 14, 0, 0, 0, 0, 64, 0, 0, 0, 64, 0, 128, 0];
    assert!(stream.windows(crg.len()).any(|w| w == crg));
    assert_eq!(
        jpeg2k::component_registration(&stream).unwrap(),
        opts.component_registration
    );
    assert_eq!(
        jpeg2k::decode_planar(&stream, Default::default()).unwrap(),
        image
    );
}

#[test]
fn mixed_depth_jp2_via_openjpeg() {
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.tile_width = 17;
    opts.tile_height = 13;
    opts.num_decomp_levels = 2;
    let image = jpeg2k::PlanarImage {
        width: 32,
        height: 24,
        origin: (3, 2),
        components: [5, 8, 12, 7]
            .into_iter()
            .map(|precision| jpeg2k::ComponentPlane {
                width: 32,
                height: 24,
                precision,
                signed: false,
                sampling: (1, 1),
                samples: (0..32 * 24)
                    .map(|i| (i * 23 + 7) % (1u16 << precision))
                    .collect(),
            })
            .collect(),
    };
    let mut bytes = Vec::new();
    jpeg2k::encode_jp2_planar(&image, jpeg2k::Jp2ColorSpace::Srgb, &opts, &mut bytes).unwrap();
    assert_eq!(
        jpeg2k::decode_planar(&bytes, Default::default()).unwrap(),
        image
    );
    check_jp2_planes("depth", &bytes, |c, header, data| {
        let plane = &image.components[c];
        assert_eq!(
            header,
            format!("PG ML + {} 32 24", plane.precision).as_bytes()
        );
        if plane.precision <= 8 {
            assert!(data
                .iter()
                .copied()
                .map(u16::from)
                .eq(plane.samples.iter().copied()));
        } else {
            assert!(data
                .iter()
                .copied()
                .eq(plane.samples.iter().flat_map(|s| s.to_be_bytes())));
        }
    });
}

#[test]
fn part_two_irreversible_coefficients_via_openjpeg() {
    if std::env::var_os("DICOS_INTEROP").is_none() || !tool_on_path("opj_decompress") {
        return;
    }
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.precision = 8;
    opts.signed = true;
    opts.num_decomp_levels = 2;
    opts.quantization = jpeg2k::Quantization::ScalarDerived(jpeg2k::QuantizationStep {
        exponent: 12,
        mantissa: 0,
    });
    let planes = vec![vec![13; 256], vec![95; 256]];
    let mut bytes = Vec::new();
    jpeg2k::encode_component_wavelet(planes, 16, 16, 1, &opts, &mut bytes).unwrap();
    // Two samples with symmetric extension give their mean and difference.
    check_component_planes(bytes, 4, &[54, 82], 1);
}

#[test]
fn part_two_prediction_coefficients_via_openjpeg() {
    if std::env::var_os("DICOS_INTEROP").is_none() || !tool_on_path("opj_decompress") {
        return;
    }
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 2;
    opts.part2_transform = jpeg2k::ComponentTransform::PreviousFrame;
    for lossy in [false, true] {
        if lossy {
            opts.quantization = jpeg2k::Quantization::ScalarDerived(jpeg2k::QuantizationStep {
                exponent: 12,
                mantissa: 0,
            });
        }
        let planes = [10, 245, 20].map(|v| vec![v; 256]).into();
        let mut bytes = Vec::new();
        jpeg2k::encode_component_planes(planes, 16, 16, 1, &opts, &mut bytes).unwrap();
        // Center only the first frame. Subsequent planes are signed differences.
        check_component_planes(bytes, 2, &[-118, 235, -225], u16::from(lossy));
    }
}

#[test]
fn reversible_arrays_via_openjpeg() {
    use jpeg2k::ComponentTransform::{ReversibleDependency, ReversibleMatrix};
    if std::env::var_os("DICOS_INTEROP").is_none() || !tool_on_path("opj_decompress") {
        return;
    }
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.precision = 8;
    opts.signed = true;
    opts.num_decomp_levels = 2;
    for (transform, samples, expected) in [
        (
            ReversibleMatrix(vec![1, 0, 2, 0, 2, 1, 2, 1, 0, 1, 1, -2]),
            [-3, -3, -12],
            [-4, 2, 7],
        ),
        (
            ReversibleDependency(vec![1, 2, 2, -1, 4]),
            [-3, -1, 9],
            [-3, 0, 10],
        ),
    ] {
        opts.part2_transform = transform;
        let planes = samples.map(|v| vec![v; 256]).into();
        let mut bytes = Vec::new();
        jpeg2k::encode_component_planes(planes, 16, 16, 1, &opts, &mut bytes).unwrap();
        check_component_planes(bytes, 2, &expected, 0);
    }
}

fn check_component_planes(mut bytes: Vec<u8>, transform: u8, expected: &[i16], tolerance: u16) {
    // OpenJPEG only needs the spatial coding here. Remove the Annex J
    // transform declarations to inspect the signed planes before synthesis.
    let marker = |m| bytes.windows(2).position(|w| w == [255, m]).unwrap();
    let (cod, mco, sot) = (marker(0x52), marker(0x77), marker(0x90));
    assert_eq!(bytes[cod + 8], transform);
    if transform == 4 {
        assert_eq!(&bytes[sot - 7..sot], &[1, 0, 0, 0, 0, 0, 0]);
    }
    bytes.drain(mco..sot);
    bytes[6..8].fill(0);
    bytes[cod + 8] = 0;
    let dir = std::env::temp_dir().join(format!(
        "dicos-mc-{transform}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("image.j2k"), bytes).unwrap();
    let result = Command::new("opj_decompress")
        .current_dir(&dir)
        .args(["-i", "image.j2k", "-o", "plane.pgx"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    for (i, &expected) in expected.iter().enumerate() {
        let data = std::fs::read(dir.join(format!("plane_{i}.pgx"))).unwrap();
        let words = data.strip_prefix(b"PG ML - 9 16 16\n").unwrap();
        assert_eq!(words.len(), 512);
        assert!(words
            .chunks_exact(2)
            .all(|w| i16::from_be_bytes([w[0], w[1]]).abs_diff(expected) <= tolerance));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn fractional_arrays_via_openjpeg() {
    use jpeg2k::ComponentTransform::{IrreversibleDependency, IrreversibleMatrix};
    if std::env::var_os("DICOS_INTEROP").is_none() || !tool_on_path("opj_decompress") {
        return;
    }
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 2;
    opts.quantization = jpeg2k::Quantization::ScalarDerived(jpeg2k::QuantizationStep {
        exponent: 12,
        mantissa: 0,
    });
    for (transform, samples, expected) in [
        (
            IrreversibleMatrix {
                frames: 2,
                analysis: vec![0.5, 0.5, 0.5, -0.5, 1., 0.],
                synthesis: vec![0., 0., 1., 1., -1., 0.],
            },
            vec![141, 222],
            [54, -41, 13],
        ),
        (
            IrreversibleDependency(vec![0.5, 0.5, -0.5]),
            vec![10, 245, 20],
            [-118, 112, 10],
        ),
    ] {
        opts.part2_transform = transform;
        let planes = samples.iter().map(|&v| vec![v; 256]).collect();
        let mut bytes = Vec::new();
        jpeg2k::encode_component_planes(planes, 16, 16, 1, &opts, &mut bytes).unwrap();
        let image = jpeg2k::decode_planar(&bytes, Default::default()).unwrap();
        assert_eq!(image.components.len(), samples.len());
        for (plane, &value) in image.components.iter().zip(&samples) {
            assert!(plane.samples.iter().all(|v| v.abs_diff(value as u16) <= 1));
        }
        check_component_planes(bytes, 2, &expected, 1);
    }
}

#[test]
fn nonlinear_analysis_before_prediction_via_openjpeg() {
    use jpeg2k::{ComponentTransform, PointTransform};
    if std::env::var_os("DICOS_INTEROP").is_none() || !tool_on_path("opj_decompress") {
        return;
    }
    let mut opts = jpeg2k::Jpeg2kOptions::default();
    opts.precision = 8;
    opts.num_decomp_levels = 2;
    opts.part2_transform = ComponentTransform::PreviousFrame;
    opts.point_transforms.insert(
        0,
        PointTransform::Gamma {
            exponent: 2.,
            slope: 1.,
            threshold: 0.,
            scale: 1.,
            offset: 0.,
        },
    );
    opts.point_transforms.insert(
        1,
        PointTransform::Lookup {
            min: 0.,
            max: 1.,
            precision: 8,
            values: vec![255, 0],
        },
    );
    let mut bytes = Vec::new();
    jpeg2k::encode_component_planes(
        vec![vec![128; 256], vec![20; 256]],
        16,
        16,
        1,
        &opts,
        &mut bytes,
    )
    .unwrap();
    assert_eq!(&bytes[6..8], &[0x83, 0]);
    let image = jpeg2k::decode_planar(&bytes, Default::default()).unwrap();
    assert!(image.components[0]
        .samples
        .iter()
        .all(|v| v.abs_diff(128) <= 1));
    assert_eq!(image.components[1].samples, [20; 256]);
    // Gamma gives round(128²/255) = 64, the descending curve gives 235.
    // The first frame is centered, the second predicted from 64.
    check_component_planes(bytes, 2, &[-64, 171], 0);
}

#[test]
fn exact_index_grid_uses_original_openjpeg_samples() {
    let dir = fixture_dir();
    for &(j2k, pgm) in fixtures() {
        let (w, h, source) = read_pgm(&dir.join(pgm));
        let bytes = std::fs::read(dir.join(j2k)).unwrap();
        let mut opts = jpeg2k::DecodeOptions::default();
        for shift in 0..=2 {
            opts.reduce = shift;
            let image = jpeg2k::decode_indices(&bytes, opts).unwrap();
            let step = 1u32 << shift;
            assert_eq!(
                (image.width, image.height),
                (w.div_ceil(step), h.div_ceil(step))
            );
            let expected = source
                .chunks_exact(w as usize)
                .step_by(step as usize)
                .flat_map(|row| row.iter().step_by(step as usize));
            assert!(
                image.components[0].samples.iter().eq(expected),
                "{j2k} at {shift}"
            );
        }
        opts.max_samples = Some(source.len() - 1);
        assert!(jpeg2k::decode_indices(&bytes, opts).is_err());
    }
}
