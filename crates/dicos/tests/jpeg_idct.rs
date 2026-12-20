#![cfg(feature = "jpeg-extended")]

use dicos::{
    jpeg_extended::{decode_native_planes_with_method, DctMethod, DctOptions},
    transfer::{
        JPEG_BASELINE, JPEG_EXTENDED, JPEG_FULL_PROGRESSION, JPEG_FULL_PROGRESSION_ARITHMETIC,
    },
    GrayImage,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn frame(bits: u8, uid: &str) -> Vec<u8> {
    let image = GrayImage::from_data(
        19,
        13,
        (0..247u32)
            .map(|i| ((i * 73 + (i % 19) * i * 31 + 27) % (1 << bits)) as u16)
            .collect(),
    )
    .unwrap();
    let mut options = DctOptions::new(bits, 89);
    options.restart_interval = 2;
    options.encode_gray(&image, uid).unwrap()
}

#[test]
fn native_methods_preserve_geometry_and_scan_limits() {
    for bits in [8, 12] {
        let bytes = frame(bits, JPEG_FULL_PROGRESSION);
        for method in [DctMethod::Integer, DctMethod::Fast, DctMethod::Float] {
            assert!(decode_native_planes_with_method(&bytes, method, 1).is_err());
            let planes = decode_native_planes_with_method(&bytes, method, 0).unwrap();
            assert_eq!(planes.len(), 1);
            let plane = &planes[0];
            assert_eq!((plane.width(), plane.height()), (19, 13));
            assert!(plane.data().iter().all(|&s| s < 1 << bits));
            assert!(plane.data().windows(2).any(|p| p[0] != p[1]));
        }
    }
}

#[test]
fn native_methods_match_djpeg() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    for bits in [8, 12] {
        for uid in [
            if bits == 8 {
                JPEG_BASELINE
            } else {
                JPEG_EXTENDED
            },
            JPEG_FULL_PROGRESSION_ARITHMETIC,
        ] {
            let bytes = frame(bits, uid);
            for (method, name, tolerance) in [
                (DctMethod::Integer, "int", 0),
                (DctMethod::Fast, "fast", 0),
                // Floating point operation order can change half-way rounding.
                (DctMethod::Float, "float", 1),
            ] {
                let planes = decode_native_planes_with_method(&bytes, method, 0).unwrap();
                let mut child = Command::new("djpeg")
                    // Use the scalar reference to avoid architecture-specific rounding.
                    .env("JSIMD_FORCENONE", "1")
                    .args(["-strict", "-dct", name, "-pnm"])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap();
                child.stdin.take().unwrap().write_all(&bytes).unwrap();
                let out = child.wait_with_output().unwrap();
                assert!(out.status.success(), "{name}, {bits} bits, {uid}");
                let header = format!("P5\n19 13\n{}\n", (1 << bits) - 1);
                let raw = out.stdout.strip_prefix(header.as_bytes()).unwrap();
                let stride = if bits == 8 { 1 } else { 2 };
                assert_eq!(raw.len(), 19 * 13 * stride);
                for (i, (pixel, &actual)) in
                    raw.chunks_exact(stride).zip(planes[0].data()).enumerate()
                {
                    let expected = if bits == 8 {
                        u16::from(pixel[0])
                    } else {
                        u16::from_be_bytes([pixel[0], pixel[1]])
                    };
                    assert!(
                        actual.abs_diff(expected) <= tolerance,
                        "{name}, {bits} bits, {uid}, pixel {i}: {actual} vs {expected}"
                    );
                }
            }
        }
    }
}
