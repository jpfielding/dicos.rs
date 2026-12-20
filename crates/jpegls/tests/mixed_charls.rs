#![cfg(feature = "encode")]
//! Reverse of incremental_charls. Decode a seven-component CharLS 3 frame.
use std::{fs, path::PathBuf, process::Command};

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "requires CharLS 3 and a C++17 compiler"]
fn decode_charls_mixed_scans() {
    let temp =
        Temp(std::env::temp_dir().join(format!("dicos-charls-producer-{}", std::process::id())));
    fs::create_dir(&temp.0).unwrap();
    let exe = temp.0.join("encode");
    assert!(Command::new("c++")
        .args(["-std=c++17", "tests/mixed_charls.cpp", "-lcharls", "-o"])
        .arg(&exe)
        .status()
        .unwrap()
        .success());
    for bits in [8, 12, 16] {
        for near in [0u8, 1] {
            let peer = Command::new(&exe)
                .arg(bits.to_string())
                .arg(near.to_string())
                .output()
                .unwrap();
            assert!(
                peer.status.success(),
                "{}",
                String::from_utf8_lossy(&peer.stderr)
            );
            let image = jpegls::decode_image(&peer.stdout).unwrap();
            assert_eq!(
                (
                    image.width,
                    image.height,
                    image.components,
                    image.bits_per_sample
                ),
                (13, 7, 7, bits)
            );
            let expected: Vec<_> = (0..7)
                .flat_map(|c| {
                    (0..13 * 7)
                        .map(move |pixel| ((pixel * 40503 + c * 251) & ((1 << bits) - 1)) as u16)
                })
                .collect();
            let info = jpegls::read_stream_info(&peer.stdout).unwrap();
            for (channel, bound) in [0, 0, 0, near, 2 * near, 2 * near, 2 * near]
                .into_iter()
                .enumerate()
            {
                let (scan, mapping) = info.component_scan(channel).unwrap();
                assert_eq!((scan.spec.near, mapping), (bound, 0));
                let range = channel * 91..(channel + 1) * 91;
                for i in range {
                    assert!(
                        image.samples[i].abs_diff(expected[i]) <= u16::from(bound),
                        "{bits} bits, sample {i}, NEAR {bound}"
                    );
                }
            }
        }
    }
}
