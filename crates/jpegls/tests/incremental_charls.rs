#![cfg(feature = "encode")]
//! Mixed interleaving in a single frame requires CharLS 3.
use jpegls::{EncodeOptions, InterleaveMode::*, PlanarEncoder, ScanSpec};
use std::{fs, path::PathBuf, process::Command};

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "requires CharLS 3 and a C++17 compiler"]
fn charls_decodes_mixed_strided_scans() {
    let temp =
        Temp(std::env::temp_dir().join(format!("dicos-charls-mixed-{}", std::process::id())));
    fs::create_dir(&temp.0).unwrap();
    let exe = temp.0.join("decode");
    assert!(Command::new("c++")
        .args([
            "-std=c++17",
            "-include",
            "charls/charls.hpp",
            "tests/charls_decode.cpp",
            "-lcharls",
            "-o"
        ])
        .arg(&exe)
        .status()
        .unwrap()
        .success());
    for (bits, bounds) in (2..=16).flat_map(|bits| {
        // Exercise the largest legal NEAR on both sides of the byte boundary.
        let max_near = (((1u32 << bits) - 1) / 2).min(255) as u8;
        [[0, 0, 0], [1, 0, 3.min(max_near)], [0, max_near, 1]].map(|bounds| (bits, bounds))
    }) {
        let mut options = EncodeOptions::default();
        options.precision = Some(bits);
        options.scans = [
            (vec![0, 1, 2], Line),
            (vec![3], Planar),
            (vec![4, 5, 6], Sample),
        ]
        .into_iter()
        .zip(bounds)
        .map(|((components, interleave_mode), near)| ScanSpec {
            components,
            interleave_mode,
            near,
            point_transform: 0,
        })
        .collect();
        let mut encoded = Vec::new();
        let mut writer = PlanarEncoder::new(13, 7, 7, &options, &mut encoded).unwrap();
        let mut original = vec![0; 91 * 7];
        for (scan, stride) in options.scans.iter().zip([45, 17, 42]) {
            let mut padded = vec![u16::MAX; stride * 6 + 13 * scan.components.len()];
            // CharLS returns each scan consecutively, with sample-interleaved
            // output even for scans coded with line interleaving.
            for y in 0..7 {
                for x in 0..13 {
                    for (k, &channel) in scan.components.iter().enumerate() {
                        let value =
                            (((13 * y + x) * 40503 + channel * 251) & ((1 << bits) - 1)) as u16;
                        padded[y * stride + x * scan.components.len() + k] = value;
                        original[channel * 91 + y * 13 + x] = value;
                    }
                }
            }
            if bits <= 8 {
                let bytes: Vec<_> = padded.into_iter().map(|v| v as u8).collect();
                writer.encode_scan_from_u8(&bytes, stride, Sample).unwrap();
            } else {
                writer.encode_scan_from(&padded, stride, Sample).unwrap();
            }
        }
        writer.finish().unwrap();
        let decoded = jpegls::decode_image(&encoded).unwrap();
        let mut expected = Vec::new();
        for scan in &options.scans {
            for pixel in 0..91 {
                for &channel in &scan.components {
                    let i = channel * 91 + pixel;
                    let value = decoded.samples[i];
                    assert!(value.abs_diff(original[i]) <= u16::from(scan.near));
                    if bits <= 8 {
                        expected.push(value as u8);
                    } else {
                        expected.extend(value.to_ne_bytes());
                    }
                }
            }
        }
        let mut packed = vec![0; expected.len()];
        let size = jpegls::DecodeImageOptions::default()
            .decode_scan_order_into(&encoded, &mut packed)
            .unwrap();
        assert_eq!(size, expected.len());
        assert_eq!(packed, expected);
        fs::write(temp.0.join("input.jls"), encoded).unwrap();
        let peer = Command::new(&exe)
            .current_dir(&temp.0)
            .args(["input.jls", "output.raw"])
            .output()
            .unwrap();
        assert!(
            peer.status.success(),
            "{}",
            String::from_utf8_lossy(&peer.stderr)
        );
        assert_eq!(
            fs::read(temp.0.join("output.raw")).unwrap(),
            expected,
            "{bits} bits, NEAR {bounds:?}"
        );
    }
}

#[test]
fn mixed_scan_destination_bounds() {
    let mut options = EncodeOptions::default();
    options.precision = Some(8);
    options.scans = [(vec![0, 1, 2], Line), (vec![3], Planar)]
        .into_iter()
        .map(|(components, interleave_mode)| ScanSpec {
            components,
            interleave_mode,
            near: 0,
            point_transform: 0,
        })
        .collect();
    let mut encoded = Vec::new();
    let mut writer = PlanarEncoder::new(2, 1, 4, &options, &mut encoded).unwrap();
    writer
        .encode_scan_from_u8(&[1, 2, 3, 4, 5, 6], 6, Sample)
        .unwrap();
    writer.encode_plane(&[7, 8]).unwrap();
    writer.finish().unwrap();

    let decoder = jpegls::DecodeImageOptions::default();
    let mut dest = [99; 9];
    assert!(decoder
        .decode_scan_order_into(&encoded, &mut dest[..7])
        .is_err());
    assert!(decoder
        .decode_scan_order_into(&encoded[..4], &mut dest)
        .is_err());
    assert_eq!(dest, [99; 9]);
    assert_eq!(
        decoder.decode_scan_order_into(&encoded, &mut dest).unwrap(),
        8
    );
    assert_eq!(dest, [1, 2, 3, 4, 5, 6, 7, 8, 99]);
}
