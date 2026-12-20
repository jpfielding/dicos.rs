#![cfg(feature = "jpeg-extended")]

use dicos::{
    jpeg_extended::{Color, DctDecodeOptions, DctOptions, ScanSpec},
    jpeg_markers::visit_scans,
    transfer::{
        JPEG_BASELINE, JPEG_EXTENDED, JPEG_EXTENDED_ARITHMETIC, JPEG_FULL_PROGRESSION,
        JPEG_FULL_PROGRESSION_ARITHMETIC,
    },
    RgbImage,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn compare(jpeg: &[u8], bits: u8, scale: u8, image: &RgbImage) {
    let mut child = Command::new("djpeg")
        .env("JSIMD_FORCENONE", "1")
        .args(["-strict", "-dct", "int", "-scale", &format!("{scale}/8")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(jpeg).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let header = format!(
        "P6\n{} {}\n{}\n",
        image.width(),
        image.height(),
        (1 << bits) - 1
    );
    let raw = output.stdout.strip_prefix(header.as_bytes()).unwrap();
    let step = if bits == 8 { 1 } else { 2 };
    assert_eq!(raw.len(), image.data().len() * 3 * step);
    for (i, (sample, bytes)) in image
        .data()
        .as_flattened()
        .iter()
        .zip(raw.chunks_exact(step))
        .enumerate()
    {
        let expected = if bits == 8 {
            u16::from(bytes[0])
        } else {
            u16::from_be_bytes([bytes[0], bytes[1]])
        };
        assert_eq!(
            *sample, expected,
            "{bits} bits, scale {scale}/8, sample {i}"
        );
    }
}

#[test]
fn scaled_scans_with_restarts() {
    let interop = std::env::var_os("DICOS_INTEROP").is_some();
    let (w, h) = (41, 33);
    for bits in [8, 12] {
        let pixels = (0..w * h)
            .map(|i| [11, 53, 101].map(|k| ((i * k + i * i / 19) as u16) & ((1 << bits) - 1)));
        let image = RgbImage::from_data(w, h, pixels.collect()).unwrap();
        for color in [Color::Ycbcr420, Color::Ycbcr422] {
            let mut encoder = DctOptions::new(bits, 90);
            encoder.restart_interval = 3;
            let baseline = encoder.encode_rgb(&image, JPEG_EXTENDED, color).unwrap();
            for (uid, sequential) in [
                (JPEG_BASELINE, true),
                (JPEG_EXTENDED, true),
                (JPEG_EXTENDED_ARITHMETIC, true),
                (JPEG_FULL_PROGRESSION, false),
                (JPEG_FULL_PROGRESSION_ARITHMETIC, false),
            ] {
                if bits == 12 && uid == JPEG_BASELINE {
                    continue;
                }
                encoder.scans = sequential.then(|| {
                    [vec![2], vec![0, 1]]
                        .into_iter()
                        .map(|ids| ScanSpec {
                            spectral_end: 63,
                            ..ScanSpec::dc(ids, 0, 0)
                        })
                        .collect()
                });
                let jpeg = encoder.encode_rgb(&image, uid, color).unwrap();
                let mut scans = 0;
                visit_scans(&jpeg, |scan| {
                    assert_eq!(scan.restart_interval, 3);
                    scans += 1;
                })
                .unwrap();
                assert!(scans >= 2);
                for scale_eighths in [3, 5, 6, 7, 9, 10, 11, 12, 13, 14, 15, 16] {
                    let decoder = DctDecodeOptions {
                        scale_eighths,
                        ..Default::default()
                    };
                    let actual = decoder.decode_rgb(&jpeg, w, h).unwrap();
                    let expected = decoder.decode_rgb(&baseline, w, h).unwrap();
                    assert!(
                        actual.data() == expected.data(),
                        "{bits} {uid} {color:?} {scale_eighths}"
                    );
                    if interop {
                        compare(&jpeg, bits, scale_eighths, &actual);
                    }
                }
            }
        }
    }
}
