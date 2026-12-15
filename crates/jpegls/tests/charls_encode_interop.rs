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
        .args(["-std=c++14", "-Wall", "-Wextra", "-Werror"])
        .arg(source)
        .arg("-lcharls")
        .arg("-o")
        .arg(&executable)
        .status()
        .unwrap()
        .success());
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
        let input = dir.0.join("parameters.jls");
        let output = dir.0.join("parameters.raw");
        fs::write(&input, stream).unwrap();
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
                    opts.near = near;
                    opts.color_transform = transform;
                    opts.interleave_mode = mode;
                    opts.restart_interval_rows = restart;
                    let mut stream = Vec::new();
                    jpegls::encode_image(&pixels, 7, 5, components as u8, &opts, &mut stream)
                        .unwrap();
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
