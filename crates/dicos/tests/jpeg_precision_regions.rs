#![cfg(feature = "jpeg-extended")]
use dicos::{
    img::Image,
    jpeg_extended::{Color, DctDecodeOptions, DctOptions, DctRegion},
    transfer::*,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn compare(data: &[u8], gray: bool, scale: u8, region: DctRegion, samples: &[u16]) {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let mut cmd = Command::new("djpeg");
    if gray {
        cmd.arg("-grayscale");
    }
    let mut child = cmd
        .args([
            "-strict",
            "-precision",
            "12",
            "-scale",
            &format!("{scale}/8"),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(data).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let width = (51 * u32::from(scale)).div_ceil(8);
    let height = (33 * u32::from(scale)).div_ceil(8);
    let header = format!("P{}\n{width} {height}\n4095\n", if gray { 5 } else { 6 });
    let raw = out.stdout.strip_prefix(header.as_bytes()).unwrap();
    let channels = if gray { 1 } else { 3 };
    let mut expected = Vec::new();
    for y in region.y..region.y + region.height {
        let start = ((y * width + region.x) * channels * 2) as usize;
        expected.extend(
            raw[start..start + (region.width * channels * 2) as usize]
                .chunks_exact(2)
                .map(|p| u16::from_be_bytes([p[0], p[1]])),
        );
    }
    assert_eq!(samples, expected);
}

#[test]
fn promoted_scaled_regions() {
    let region = DctRegion {
        x: 9,
        y: 5,
        width: 13,
        height: 9,
    };
    for (precision, syntax) in [
        (8, JPEG_BASELINE),
        (8, JPEG_FULL_PROGRESSION_ARITHMETIC),
        (12, JPEG_EXTENDED),
    ] {
        let encoder = DctOptions::new(precision, 87);
        let value = |i: u32| (i % (1 << precision)) as u16;
        let gray = Image::from_data(51, 33, (0..51 * 33).map(|i| value(i * 73)).collect()).unwrap();
        let rgb = Image::from_data(
            51,
            33,
            (0..51 * 33)
                .map(|i| [13, 53, 137].map(|k| value(i * k)))
                .collect(),
        )
        .unwrap();
        let mono = encoder.encode_gray(&gray, syntax).unwrap();
        for bytes in [
            mono,
            encoder.encode_rgb(&rgb, syntax, Color::Rgb).unwrap(),
            encoder.encode_rgb(&rgb, syntax, Color::Ycbcr420).unwrap(),
        ] {
            let is_gray = dicos::jpeg_markers::read_header(&bytes)
                .unwrap()
                .components
                .len()
                == 1;
            for scale in [4, 8] {
                let opts = DctDecodeOptions {
                    scale_eighths: scale,
                    ..Default::default()
                };
                let full = opts.decode_luma12(&bytes, 51, 33).unwrap();
                let luma = opts.decode_luma12_region(&bytes, 51, 33, region).unwrap();
                for row in 0..region.height {
                    assert_eq!(luma.row(row), &full.row(region.y + row)[9..22]);
                }
                compare(&bytes, true, scale, region, luma.data());
                if is_gray {
                    assert_eq!(
                        opts.decode_gray12_region(&bytes, 51, 33, region).unwrap(),
                        luma
                    );
                } else {
                    let crop = opts.decode_rgb12_region(&bytes, 51, 33, region).unwrap();
                    let full = opts.decode_rgb12(&bytes, 51, 33).unwrap();
                    for row in 0..region.height {
                        assert_eq!(crop.row(row), &full.row(region.y + row)[9..22]);
                    }
                    compare(&bytes, false, scale, region, crop.data().as_flattened());
                }
            }
        }
    }
}
