#![cfg(feature = "jpeg-extended")]
use dicos::{
    jpeg_extended::{read_coefficients, Color, DctOptions},
    transfer::JPEG_EXTENDED,
    GrayImage, RgbImage,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn smoothing_matches_cjpeg() {
    for bits in [8, 12] {
        let max = (1u16 << bits) - 1;
        let pixels = (0..29 * 21u32).map(|i| [17, 71, 351].map(|n| ((i * i + i * n) as u16) & max));
        let mono = GrayImage::from_data(29, 21, pixels.clone().map(|p| p[1]).collect()).unwrap();
        let rgb = RgbImage::from_data(29, 21, pixels.collect()).unwrap();
        let mut opts = DctOptions::new(bits, 90);
        let original = opts.encode_gray(&mono, JPEG_EXTENDED).unwrap();
        opts.smoothing = 101;
        assert!(opts.encode_gray(&mono, JPEG_EXTENDED).is_err());
        for strength in [0, 1, 50, 100] {
            opts.smoothing = strength;
            let gray = opts.encode_gray(&mono, JPEG_EXTENDED).unwrap();
            assert_eq!(original == gray, strength == 0);
            #[cfg(feature = "color-jpeg")]
            if bits == 8 {
                let mut base = dicos::JpegBaselineOptions::new(90);
                base.smoothing = strength;
                let mut ds = dicos::Dataset::new();
                ds.set_jpeg_baseline_frames_with_options(std::slice::from_ref(&mono), &base)
                    .unwrap();
                let frame = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
                assert_eq!(
                    read_coefficients(frame).unwrap(),
                    read_coefficients(&gray).unwrap()
                );
                base.smoothing = 101;
                assert!(ds
                    .set_jpeg_baseline_frames_with_options(std::slice::from_ref(&mono), &base)
                    .is_err());
            }
            if std::env::var_os("DICOS_INTEROP").is_none() {
                continue;
            }
            for (format, samples, stream) in [
                ("P5", mono.data(), gray),
                (
                    "P6",
                    rgb.data().as_flattened(),
                    opts.encode_rgb(&rgb, JPEG_EXTENDED, Color::Ycbcr420)
                        .unwrap(),
                ),
            ] {
                let mut input = format!("{format}\n29 21\n{max}\n").into_bytes();
                for &v in samples {
                    input.extend(&v.to_be_bytes()[usize::from(bits == 8)..]);
                }
                let mut child = Command::new("cjpeg")
                    .args([
                        "-quality",
                        "90",
                        "-precision",
                        &bits.to_string(),
                        "-smooth",
                        &strength.to_string(),
                    ])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap();
                child.stdin.take().unwrap().write_all(&input).unwrap();
                let out = child.wait_with_output().unwrap();
                assert!(out.status.success());
                assert!(
                    read_coefficients(&stream).unwrap() == read_coefficients(&out.stdout).unwrap(),
                    "{bits} {format} {strength}"
                );
            }
        }
    }
}
