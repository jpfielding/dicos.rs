#![cfg(feature = "encode")]
//! Set DICOS_CHARLS_INTEROP=1 with a C++ compiler and libcharls-dev installed.
use std::{fs, path::PathBuf, process::Command};

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn charls_decodes_multicomponent_layouts() {
    if std::env::var_os("DICOS_CHARLS_INTEROP").is_none() {
        eprintln!("skipping CharLS encode interop: set DICOS_CHARLS_INTEROP=1");
        return;
    }
    let dir = TempDir(std::env::temp_dir().join(format!("dicos-charls-{}", std::process::id())));
    fs::create_dir(&dir.0).unwrap();
    let executable = dir.0.join("charls-decode");
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/charls_decode.cpp");
    assert!(Command::new("c++")
        .args(["-std=c++17", "-Wall", "-Wextra", "-Werror"])
        .arg(source)
        .arg("-lcharls")
        .arg("-o")
        .arg(&executable)
        .status()
        .unwrap()
        .success());
    // CharLS 2.4.5 reserves a fixed header allowance. Newer CharLS also
    // reserves 1/16 of the native payload, as does our encoder.
    for (width, height, bits, components) in [
        (1u32, 1u32, 2u8, 1u8),
        (17, 23, 8, 3),
        (31, 11, 9, 1),
        (17, 23, 12, 3),
        (1024, 512, 16, 4),
    ] {
        let peer = Command::new(&executable)
            .arg("--estimate")
            .arg(width.to_string())
            .arg(height.to_string())
            .arg(bits.to_string())
            .arg(components.to_string())
            .output()
            .unwrap();
        assert!(peer.status.success(), "{:?}", peer.stderr);
        let (major, reference) = std::str::from_utf8(&peer.stdout)
            .unwrap()
            .split_once(' ')
            .unwrap();
        let reference: usize = reference.parse().unwrap();
        let mut opts = jpegls::EncodeOptions::default();
        opts.precision = Some(bits);
        let estimate = opts
            .estimated_destination_size(width, height, components)
            .unwrap();
        let bytes =
            (width * height) as usize * usize::from(components) * usize::from(bits.div_ceil(8));
        assert!(
            estimate == reference + if major == "2" { bytes / 16 } else { 0 },
            "{width}x{height} {bits}-bit x{components}: Rust {estimate}, CharLS {reference}"
        );
    }
    padded_bytes(&dir.0, &executable);
    // Check the JAI cutoff and marker fill against independently encoded bytes.
    let mut saw_fill = false;
    for bits in 12..=16 {
        let peer = Command::new(&executable)
            .arg(bits.to_string())
            .output()
            .unwrap();
        assert!(
            peer.status.success(),
            "{}",
            String::from_utf8_lossy(&peer.stderr)
        );
        let mut opts = jpegls::EncodeOptions::default();
        opts.precision = Some(bits);
        opts.jai_presets = true;
        opts.even_destination_size = true;
        let mut frame = Vec::new();
        let samples = [0, 1, 55, 1023, ((1u32 << bits) - 1) as u16];
        jpegls::encode_image(&samples, 5, 1, 1, &opts, &mut frame).unwrap();
        assert_eq!(frame, peer.stdout, "{bits} bits");
        assert_eq!(jpegls::decode_image(&peer.stdout).unwrap().samples, samples);
        saw_fill |= frame.ends_with(&[0xff, 0xff, 0xd9]);

        let wrapped = Command::new(&executable)
            .args([bits.to_string().as_str(), "--spiff"])
            .output()
            .unwrap();
        assert!(wrapped.status.success(), "{:?}", wrapped.stderr);
        let header = jpegls::SpiffHeader::from_dimensions(5, 1, bits, 1, 8).unwrap();
        opts.set_spiff(
            header,
            &[jpegls::SpiffEntry {
                tag: 6,
                data: b"abc",
            }],
        )
        .unwrap();
        frame.clear();
        jpegls::encode_image(&samples, 5, 1, 1, &opts, &mut frame).unwrap();
        assert_eq!(frame, wrapped.stdout, "SPIFF at {bits} bits");
    }
    assert!(saw_fill, "fixtures must exercise padding before EOI");
    {
        use jpegls::MetadataSegment::{Application, Comment};
        let mut frame = Vec::new();
        let samples = [7, 42, 255, 6, 33, 0, 100, 111, 222];
        jpegls::encode_image(&samples, 3, 1, 3, &Default::default(), &mut frame).unwrap();
        let mut marked = Vec::new();
        let segments = [
            Application(15, &[0, 255, 217]),
            Comment(b"a\0b"),
            Application(3, b"x"),
        ];
        jpegls::write_with_metadata(&frame, &segments, &mut marked).unwrap();
        let mut opts = jpegls::EncodeOptions::default();
        for segment in segments {
            opts.add_metadata(segment).unwrap();
        }
        let mut direct = Vec::new();
        jpegls::encode_image(&samples, 3, 1, 3, &opts, &mut direct).unwrap();
        assert_eq!(direct, marked);
        // APP7 and COM immediately before the second planar scan.
        let second = marked
            .windows(2)
            .enumerate()
            .filter(|(_, bytes)| *bytes == [0xff, 0xda])
            .nth(1)
            .unwrap()
            .0;
        marked.splice(
            second..second,
            *b"\xff\xe7\0\x05a\0b\xff\xfe\0\x05\xff\xd9x",
        );
        let between = [Application(7, b"a\0b"), Comment(b"\xff\xd9x")];
        for segment in between {
            opts.add_scan_metadata(1, segment).unwrap();
        }
        direct.clear();
        jpegls::encode_image(&samples, 3, 1, 3, &opts, &mut direct).unwrap();
        assert_eq!(direct, marked);
        let input = dir.0.join("metadata.jls");
        let output = dir.0.join("metadata.raw");
        let metadata = dir.0.join("markers.bin");
        fs::write(&input, &direct).unwrap();
        assert!(Command::new(&executable)
            .arg(input)
            .arg(&output)
            .arg(&metadata)
            .status()
            .unwrap()
            .success());
        assert_eq!(fs::read(output).unwrap(), samples.map(|v| v as u8));
        let expected = [segments.as_slice(), between.as_slice()].concat();
        let mut callbacks = Vec::new();
        let mut seen = Vec::new();
        jpegls::visit_metadata(&marked, |preceding_scans, segment| {
            assert_eq!(preceding_scans, usize::from(seen.len() >= segments.len()));
            seen.push(segment);
            let (marker, bytes) = match segment {
                Application(id, payload) => (0xe0 + id, payload),
                Comment(payload) => (0xfe, payload),
            };
            callbacks.push(marker);
            callbacks.extend_from_slice(bytes);
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, expected);
        assert_eq!(callbacks, fs::read(metadata).unwrap());
        assert_eq!(
            jpegls::decode_image_with_metadata(&marked, &Default::default())
                .unwrap()
                .1,
            expected
        );
    }
    let wide: Vec<_> = (0..65537).map(|i| (i % 251) as u16).collect();
    let mut stream = Vec::new();
    jpegls::encode(&wide, 65537, 1, &mut stream).unwrap();
    let input = dir.0.join("wide.jls");
    let output = dir.0.join("wide.raw");
    fs::write(&input, &stream).unwrap();
    assert!(Command::new(&executable)
        .arg(input)
        .arg(&output)
        .status()
        .unwrap()
        .success());
    let actual = fs::read(output).unwrap();
    assert!(actual.iter().copied().map(u16::from).eq(wide));
    // Exercise changes in coding parameters and restart state between
    // planar scans. Include extended-width intervals on small frames too.
    for intervals in [[7, 2, 0], [65536, 0x1000000, u32::MAX]] {
        let mut opts = jpegls::EncodeOptions::default();
        opts.component_ids = vec![255, 0, 42];
        opts.scan_parameters = intervals
            .into_iter()
            .zip([31, 0, 64])
            .map(|(restart_interval_rows, reset)| jpegls::ScanParameters {
                presets: jpegls::PresetParameters {
                    reset,
                    ..Default::default()
                },
                restart_interval_rows,
            })
            .collect();
        let samples: Vec<u16> = (0..3 * 37 * 33)
            .map(|i| ((i * 37 + i / 113) % 256) as u16)
            .collect();
        let mut stream = Vec::new();
        jpegls::encode_image(&samples, 37, 33, 3, &opts, &mut stream).unwrap();
        opts.precision = Some(8);
        let mut incremental = Vec::new();
        let mut encoder = jpegls::PlanarEncoder::new(37, 33, 3, &opts, &mut incremental).unwrap();
        for plane in samples.chunks_exact(37 * 33) {
            encoder.encode_plane(plane).unwrap();
        }
        encoder.finish().unwrap();
        assert_eq!(stream, incremental);
        let input = dir.0.join("parameters.jls");
        let output = dir.0.join("parameters.raw");
        fs::write(&input, incremental).unwrap();
        assert!(
            Command::new(&executable)
                .arg(input)
                .arg(&output)
                .status()
                .unwrap()
                .success(),
            "{intervals:?}"
        );
        assert!(
            fs::read(output)
                .unwrap()
                .into_iter()
                .map(u16::from)
                .eq(samples),
            "{intervals:?}"
        );
    }
    use jpegls::{ColorTransform as Hp, InterleaveMode as Mode};
    for (mode, transform, restart) in [
        (Mode::Planar, Hp::None, 0),
        (Mode::Planar, Hp::None, 2),
        (Mode::Line, Hp::None, 2),
        (Mode::Sample, Hp::None, 2),
        (Mode::Line, Hp::Hp1, 2),
        (Mode::Sample, Hp::Hp2, 2),
        (Mode::Sample, Hp::Hp3, 2),
    ] {
        for components in [2usize, 3, 4] {
            // CharLS 2.x requires three or four channels for interleaved scans.
            if (components == 2 && mode != Mode::Planar)
                || (components != 3 && transform != Hp::None)
            {
                continue;
            }
            for precision in [8, 12, 16] {
                for near in [0u8, 3] {
                    if transform != Hp::None && (near != 0 || precision == 12) {
                        continue;
                    }
                    let max = (1u32 << precision) - 1;
                    let pixels: Vec<u16> = (0..(components as u32) * 35)
                        .map(|i| ((i * 619 + i / 35 * 71) & max) as u16)
                        .collect();
                    let mut opts = jpegls::EncodeOptions::default();
                    opts.precision = Some(precision);
                    if precision == 16 && near == 0 {
                        opts.include_version = true;
                        opts.even_destination_size = true;
                        opts.jai_presets = true;
                    }
                    opts.near = near;
                    opts.color_transform = transform;
                    opts.interleave_mode = mode;
                    opts.restart_interval_rows = restart;
                    let mut stream = Vec::new();
                    jpegls::encode_image(&pixels, 7, 5, components as u8, &opts, &mut stream)
                        .unwrap();
                    for padded in [false, true] {
                        let mut incremental = Vec::new();
                        let mut encoder = jpegls::PlanarEncoder::new(
                            7,
                            5,
                            components as u8,
                            &opts,
                            &mut incremental,
                        )
                        .unwrap();
                        if padded {
                            // Preserve the pitch between planes but omit final row padding.
                            let scan_len = if mode == Mode::Planar {
                                35
                            } else {
                                pixels.len()
                            };
                            for scan in pixels.chunks_exact(scan_len) {
                                let mut rows = vec![u16::MAX; scan.len() / 7 * 11 - 4];
                                for (dst, src) in rows.chunks_mut(11).zip(scan.chunks_exact(7)) {
                                    dst[..7].copy_from_slice(src);
                                }
                                encoder.encode_scan_strided(&rows, 11).unwrap();
                            }
                        } else if mode == Mode::Planar {
                            for plane in pixels.chunks_exact(35) {
                                encoder.encode_plane(plane).unwrap();
                            }
                        } else {
                            encoder.encode_scan(&pixels).unwrap();
                        }
                        encoder.finish().unwrap();
                        assert_eq!(incremental, stream);
                        stream = incremental;
                    }
                    if mode != Mode::Planar {
                        // Supply a packed interleaved scan in the opposite layout.
                        let layout = if mode == Mode::Line {
                            Mode::Sample
                        } else {
                            Mode::Line
                        };
                        let mut packed = vec![0; pixels.len()];
                        for (c, plane) in pixels.chunks_exact(35).enumerate() {
                            for (i, &sample) in plane.iter().enumerate() {
                                let offset = if layout == Mode::Sample {
                                    i * components + c
                                } else {
                                    (i / 7 * components + c) * 7 + i % 7
                                };
                                packed[offset] = sample;
                            }
                        }
                        let mut incremental = Vec::new();
                        let mut encoder = jpegls::PlanarEncoder::new(
                            7,
                            5,
                            components as u8,
                            &opts,
                            &mut incremental,
                        )
                        .unwrap();
                        encoder.encode_scan_from(&packed, 0, layout).unwrap();
                        encoder.finish().unwrap();
                        assert_eq!(incremental, stream);
                        stream = incremental;
                    }
                    let input = dir.0.join("input.jls");
                    let output = dir.0.join("output.raw");
                    fs::write(&input, &stream).unwrap();
                    assert!(
                    Command::new(&executable)
                        .arg(input)
                        .arg(&output)
                        .status()
                        .unwrap()
                        .success(),
                    "components {components}, mode {mode:?}, precision {precision}, near {near}"
                );
                    let bytes = fs::read(output).unwrap();
                    let decoded: Vec<u16> = if precision == 8 {
                        bytes.into_iter().map(u16::from).collect()
                    } else {
                        bytes
                            .chunks_exact(2)
                            .map(|b| u16::from_ne_bytes([b[0], b[1]]))
                            .collect()
                    };
                    assert_eq!(decoded.len(), pixels.len());
                    // CharLS returns pixel-interleaved samples for both interleaved modes.
                    let decoded = if mode == Mode::Planar {
                        decoded
                    } else {
                        (0..components)
                            .flat_map(|c| decoded.iter().skip(c).step_by(components).copied())
                            .collect()
                    };
                    for (&actual, &expected) in decoded.iter().zip(&pixels) {
                        assert!(actual.abs_diff(expected) <= u16::from(near));
                    }
                    assert_eq!(decoded, jpegls::decode_image(&stream).unwrap().samples);
                }
            }
        }
    }
}

fn padded_bytes(dir: &std::path::Path, executable: &std::path::Path) {
    use jpegls::InterleaveMode::{Line, Planar, Sample};
    let input = dir.join("pixels.bin");
    let output = dir.join("peer.bin");
    for (mode, ilv) in [(Planar, "0"), (Line, "1"), (Sample, "2")] {
        // CharLS uses RGB triplets in memory even for line-coded scans.
        let (row, rows) = if mode == Planar { (7, 15) } else { (21, 5) };
        let stride = row + 5;
        let mut rust = vec![0xab; stride * rows - 5];
        let mut peer = vec![0xcd; stride * rows];
        let mut planar = [0xef; 12 * 15 - 5];
        for c in 0..3 {
            for y in 0..5 {
                for x in 0..7 {
                    let value = (x * 43 + y * 61 + c * 83) as u8;
                    planar[(c * 5 + y) * 12 + x] = value;
                    let offset = if mode == Planar {
                        (c * 5 + y) * stride + x
                    } else {
                        y * stride + x * 3 + c
                    };
                    peer[offset] = value;
                    rust[if mode == Line {
                        y * stride + c * 7 + x
                    } else {
                        offset
                    }] = value;
                }
            }
        }
        fs::write(&input, &peer).unwrap();
        assert!(Command::new(executable)
            .arg(&input)
            .arg(&output)
            .arg(ilv)
            .arg(stride.to_string())
            .status()
            .unwrap()
            .success());
        let source = fs::read(&output).unwrap();
        let mut decoded = vec![0xab; rust.len()];
        jpegls::decode_into_u8(&source, &mut decoded, stride, mode).unwrap();
        assert_eq!(decoded, rust, "{mode:?}");

        let mut opts = jpegls::EncodeOptions::default();
        opts.precision = Some(8);
        opts.interleave_mode = mode;
        let mut bytes = Vec::new();
        jpegls::encode_from_u8(&rust, 7, 5, 3, stride, mode, &opts, &mut bytes).unwrap();
        let mut incremental = Vec::new();
        let mut encoder = jpegls::PlanarEncoder::new(7, 5, 3, &opts, &mut incremental).unwrap();
        let scan_span = if mode == Planar { 12 * 5 } else { 12 * 15 };
        for scan in planar.chunks(scan_span) {
            encoder.encode_scan_strided_u8(scan, 12).unwrap();
        }
        encoder.finish().unwrap();
        assert_eq!(bytes, incremental, "{mode:?}");
        incremental.clear();
        let mut encoder = jpegls::PlanarEncoder::new(7, 5, 3, &opts, &mut incremental).unwrap();
        for scan in rust.chunks(stride * 5) {
            encoder.encode_scan_from_u8(scan, stride, mode).unwrap();
        }
        encoder.finish().unwrap();
        assert_eq!(bytes, incremental, "{mode:?}");
        fs::write(&input, incremental).unwrap();
        assert!(Command::new(executable)
            .arg(&input)
            .arg(&output)
            .status()
            .unwrap()
            .success());
        let packed: Vec<_> = peer
            .chunks_exact(stride)
            .flat_map(|line| &line[..row])
            .copied()
            .collect();
        assert_eq!(fs::read(&output).unwrap(), packed, "{mode:?}");
    }
}
