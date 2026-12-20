#![cfg(feature = "jpeg-extended")]
use dicos::{
    img::Image,
    jpeg_extended::{Color, DctDecodeOptions, DctOptions},
    transfer::*,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn compare(bytes: &[u8], gray: bool, scale: u8, samples: &[u16]) {
    assert!(samples.iter().all(|&v| v <= 4095));
    assert!(samples.iter().any(|&v| v % 16 != 0));
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let mut child = Command::new("djpeg")
        .args([
            "-precision",
            "12",
            "-strict",
            "-scale",
            &format!("{scale}/8"),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let header = format!(
        "P{}\n{} {}\n4095\n",
        if gray { 5 } else { 6 },
        (19 * u16::from(scale)).div_ceil(8),
        (13 * u16::from(scale)).div_ceil(8)
    );
    let raw = out.stdout.strip_prefix(header.as_bytes()).unwrap();
    assert_eq!(raw.len(), 2 * samples.len());
    for (i, (&v, p)) in samples.iter().zip(raw.chunks_exact(2)).enumerate() {
        assert_eq!(
            v,
            u16::from_be_bytes([p[0], p[1]]),
            "sample {i}, gray={gray}"
        );
    }
}

#[test]
fn shadow_recovery() {
    let gray = Image::from_data(19, 13, (0..247).map(|i| i * 73 % 256).collect()).unwrap();
    let rgb = Image::from_data(
        19,
        13,
        (0..247u32)
            .map(|i| [19, 137, 381].map(|k| ((i * k) % 256) as u16))
            .collect(),
    )
    .unwrap();
    let decoder = DctDecodeOptions::default();
    for scale in [4, 8] {
        let decoder = DctDecodeOptions {
            scale_eighths: scale,
            ..decoder
        };
        for uid in [
            JPEG_BASELINE,
            JPEG_EXTENDED,
            JPEG_FULL_PROGRESSION,
            JPEG_EXTENDED_ARITHMETIC,
            JPEG_FULL_PROGRESSION_ARITHMETIC,
        ] {
            let mut opts = DctOptions::new(8, 89);
            opts.restart_interval = 2;
            let mono = opts.encode_gray(&gray, uid).unwrap();
            compare(
                &mono,
                true,
                scale,
                decoder.decode_gray12(&mono, 19, 13).unwrap().data(),
            );
            for color in [Color::Rgb, Color::Ycbcr420] {
                let bytes = opts.encode_rgb(&rgb, uid, color).unwrap();
                compare(
                    &bytes,
                    false,
                    scale,
                    decoder
                        .decode_rgb12(&bytes, 19, 13)
                        .unwrap()
                        .data()
                        .as_flattened(),
                );
            }
        }
    }
    let native = DctOptions::new(12, 90)
        .encode_gray(&gray, JPEG_EXTENDED)
        .unwrap();
    assert_eq!(
        decoder.decode_gray12(&native, 19, 13).unwrap(),
        decoder.decode_gray(&native, 19, 13).unwrap()
    );
}

#[test]
fn wide_quantizers_do_not_wrap() {
    let source = Image::new(8, 8, 128u16);
    let decoder = DctDecodeOptions::default();
    let mut opts = DctOptions::new(8, 90);
    opts.quant_tables = Some([[256; 64]; 2]);
    let mut bytes = opts.encode_gray(&source, JPEG_EXTENDED).unwrap();
    assert_eq!(
        decoder.decode_gray12(&bytes, 8, 8).unwrap().data(),
        [2048; 64]
    );
    let dqt = bytes.windows(2).position(|w| w == [255, 219]).unwrap();
    bytes[dqt + 5..dqt + 7].copy_from_slice(&4096u16.to_be_bytes());
    assert!(decoder.decode_gray12(&bytes, 8, 8).is_err());
    bytes[dqt + 5..dqt + 7].fill(0);
    assert!(decoder.decode_gray12(&bytes, 8, 8).is_err());
}
