#![cfg(feature = "jpeg-extended")]

use dicos::{
    img::Image,
    jpeg_extended::{Color, DctDecodeOptions, DctMethod, DctOptions},
    transfer::JPEG_EXTENDED,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

const W: u32 = 29;
const H: u32 = 21;

fn reference(input: &[u8], bits: u8, scale: u8, mono: bool) -> Vec<u16> {
    let mut cmd = Command::new("djpeg");
    cmd.env("JSIMD_FORCENONE", "1").args([
        "-strict",
        "-dct",
        "int",
        "-scale",
        &format!("{scale}/8"),
    ]);
    if mono {
        cmd.arg("-grayscale");
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let scaled = |n: u32| (n * u32::from(scale)).div_ceil(8);
    let magic = if mono { "P5" } else { "P6" };
    let header = format!(
        "{magic}\n{} {}\n{}\n",
        scaled(W),
        scaled(H),
        (1 << bits) - 1
    );
    let raw = output.stdout.strip_prefix(header.as_bytes()).unwrap();
    if bits == 8 {
        raw.iter().copied().map(u16::from).collect()
    } else {
        assert_eq!(raw.len() % 2, 0);
        raw.chunks_exact(2)
            .map(|v| u16::from_be_bytes([v[0], v[1]]))
            .collect()
    }
}

#[test]
fn integer_scaled_samples_match_djpeg() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let mut errors = Vec::new();
    for bits in [8, 12] {
        let mask = (1u16 << bits) - 1;
        let pixels =
            (0..W * H).map(|i| [37u32, 137, 811].map(|k| ((i * k + i * i / 19) as u16) & mask));
        let gray = Image::from_data(W, H, pixels.clone().map(|p| p[0]).collect()).unwrap();
        let rgb = Image::from_data(W, H, pixels.collect()).unwrap();
        let enc = DctOptions::new(bits, 93);
        for color in [
            None,
            Some(Color::Ycbcr444),
            Some(Color::Ycbcr420),
            Some(Color::Ycbcr422),
            Some(Color::Ycbcr440),
            Some(Color::Ycbcr411),
            Some(Color::Ycbcr441),
        ] {
            let jpeg = match color {
                None => enc.encode_gray(&gray, JPEG_EXTENDED),
                Some(c) => enc.encode_rgb(&rgb, JPEG_EXTENDED, c),
            }
            .unwrap();
            for scale_eighths in 1..=16 {
                let opts = DctDecodeOptions {
                    method: DctMethod::Integer,
                    scale_eighths,
                    ..Default::default()
                };
                let actual = if color.is_none() {
                    opts.decode_gray(&jpeg, W, H).unwrap().into_data()
                } else {
                    opts.decode_rgb(&jpeg, W, H)
                        .unwrap()
                        .into_data()
                        .into_flattened()
                };
                let expected = reference(&jpeg, bits, scale_eighths, color.is_none());
                assert_eq!(actual.len(), expected.len());
                let diff = actual
                    .iter()
                    .zip(&expected)
                    .map(|(&a, &b)| a.abs_diff(b))
                    .filter(|&d| d != 0);
                if let Some(peak) = diff.clone().max() {
                    errors.push(format!(
                        "{bits}b {color:?} {scale_eighths}/8: {} samples, peak {peak}",
                        diff.count()
                    ));
                }
            }
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}
