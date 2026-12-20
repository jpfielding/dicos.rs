#![cfg(feature = "jpeg-extended")]

use dicos::{
    img::Image,
    jpeg_extended::{Color, DctDecodeOptions, DctOptions, DctRegion},
    jpeg_markers::{read_header, visit_scans},
    transfer::{
        JPEG_EXTENDED_ARITHMETIC, JPEG_FULL_PROGRESSION, JPEG_FULL_PROGRESSION_ARITHMETIC,
        JPEG_SPECTRAL_SELECTION, JPEG_SPECTRAL_SELECTION_ARITHMETIC,
    },
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn restarted_scans_match_full_reconstruction() {
    for bits in [8, 12] {
        let max = (1u16 << bits) - 1;
        let samples = (0..97 * 83u32)
            .map(|i| [137, 337, 953].map(|factor| ((i * factor + i * i) as u16) & max))
            .collect();
        let image = Image::from_data(97, 83, samples).unwrap();
        let mut encoder = DctOptions::new(bits, 91);
        encoder.restart_interval = 5;
        for (uid, marker) in [
            (JPEG_EXTENDED_ARITHMETIC, 0xc9),
            (JPEG_SPECTRAL_SELECTION, 0xc2),
            (JPEG_SPECTRAL_SELECTION_ARITHMETIC, 0xca),
            (JPEG_FULL_PROGRESSION, 0xc2),
            (JPEG_FULL_PROGRESSION_ARITHMETIC, 0xca),
        ] {
            let data = encoder.encode_rgb(&image, uid, Color::Ycbcr420).unwrap();
            assert_eq!(read_header(&data).unwrap().marker, marker);
            let mut scans = 0;
            visit_scans(&data, |scan| {
                scans += 1;
                assert_eq!(scan.restart_interval, 5);
                assert!(scan.entropy.windows(2).any(|w| w == [255, 208]));
            })
            .unwrap();
            assert_eq!(scans == 1, marker == 0xc9);
            for scale_eighths in [4, 8] {
                let decoder = DctDecodeOptions {
                    scale_eighths,
                    ..Default::default()
                };
                let full = decoder.decode_rgb(&data, 97, 83).unwrap();
                let (w, h) = (full.width(), full.height());
                for (x, y) in [(w / 2 - 4, h / 2 - 3), (w - 9, h - 7)] {
                    let region = DctRegion {
                        x,
                        y,
                        width: 9,
                        height: 7,
                    };
                    let crop = decoder.decode_rgb_region(&data, 97, 83, region).unwrap();
                    for row in 0..7 {
                        let start = ((y + row) * w + x) as usize;
                        assert_eq!(
                            &crop.data()[row as usize * 9..][..9],
                            &full.data()[start..][..9],
                            "{uid} {bits} {scale_eighths} {region:?}"
                        );
                    }
                }
                if std::env::var_os("DICOS_INTEROP").is_some() {
                    let mut child = Command::new("djpeg")
                        .args([
                            "-strict",
                            "-dct",
                            "int",
                            "-scale",
                            &format!("{scale_eighths}/8"),
                        ])
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .spawn()
                        .unwrap();
                    child.stdin.take().unwrap().write_all(&data).unwrap();
                    let reference = child.wait_with_output().unwrap();
                    assert!(reference.status.success());
                    let mut ppm = format!("P6\n{w} {h}\n{max}\n").into_bytes();
                    for sample in full.data().as_flattened() {
                        ppm.extend_from_slice(&sample.to_be_bytes()[usize::from(bits == 8)..]);
                    }
                    assert!(reference.stdout == ppm, "{uid} {bits} {scale_eighths}");
                }
            }
        }
    }
}
