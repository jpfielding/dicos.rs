#![cfg(feature = "encode")]
//! Enable DICOS_INTEROP=1 with TurboJPEG 3 headers and library available.
use jpegli::{encode_rgb, DecodeOptions, EncodeOptions};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn source_pixel_limit_matches_turbojpeg() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let exe = std::env::temp_dir().join(format!("jpegli-limits-{}", std::process::id()));
    assert!(Command::new("c++")
        .args([
            "-std=c++17",
            "tests/limits_interop.cpp",
            "-lturbojpeg",
            "-o"
        ])
        .arg(&exe)
        .status()
        .unwrap()
        .success());
    let pixels: Vec<_> = (0..221u16).map(|i| [i, 255 - i, i ^ 37]).collect();
    let mut jpeg = Vec::new();
    let mut encode = EncodeOptions::default();
    encode.precision = 8;
    encode_rgb(&pixels, 17, 13, &encode, &mut jpeg).unwrap();
    for limit in [0, 220, 221, 222] {
        let mut child = Command::new(&exe)
            .arg(limit.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(&jpeg).unwrap();
        let peer = child.wait_with_output().unwrap();
        let mut opts = DecodeOptions::default();
        opts.max_pixels = limit;
        let decoded = opts.decode_image(&jpeg, 17, 13);
        assert_eq!(
            peer.status.code(),
            Some(i32::from(limit == 220)),
            "{peer:?}"
        );
        assert_eq!(decoded.is_ok(), peer.status.success(), "limit {limit}");
        let layout = jpegli::PackedRgb {
            format: jpegli::RgbFormat::Rgb,
            stride: 0,
            bottom_up: false,
        };
        let mut packed = [99; 17 * 13 * 3];
        let result = opts.decode_packed_into_u8(layout, &jpeg, (17, 13), None, &mut packed);
        assert_eq!(result.is_ok(), peer.status.success(), "limit {limit}");
        if !peer.status.success() {
            assert_eq!(packed, [99; 17 * 13 * 3]);
        } else {
            assert_eq!(packed.as_slice(), peer.stdout);
            let image = decoded.unwrap();
            assert_eq!(image.planes.len(), 3);
            for (c, plane) in image.planes.iter().enumerate() {
                assert!(plane
                    .samples
                    .iter()
                    .copied()
                    .eq(pixels.iter().map(|p| p[c])));
            }
            assert!(peer
                .stdout
                .into_iter()
                .map(u16::from)
                .eq(pixels.iter().flatten().copied()));
        }
    }
    fs::remove_file(exe).unwrap();
}
