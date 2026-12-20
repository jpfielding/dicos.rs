#![cfg(feature = "jpeg-extended")]

use dicos::{
    jpeg_extended::{
        read_coefficients, Color, DctCrop, DctOptions, DctTransform, DctTransformOptions,
    },
    jpeg_markers::{read_jfif_density, write_jfif_density, DensityUnit, JfifDensity},
    transfer::JPEG_EXTENDED,
    RgbImage,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn batch_matches_jpegtran_and_preserves_density() {
    let outputs = [
        DctTransformOptions {
            transform: DctTransform::Rotate90,
            ..Default::default()
        },
        DctTransformOptions {
            grayscale: true,
            ..Default::default()
        },
        DctTransformOptions {
            crop: Some(DctCrop {
                x: 16,
                y: 0,
                width: 19,
                height: 23,
            }),
            ..Default::default()
        },
        DctTransformOptions {
            transform: DctTransform::FlipHorizontal,
            ..Default::default()
        },
    ];
    let commands: [&[&str]; 4] = [
        &["-rotate", "90"],
        &["-grayscale"],
        &["-crop", "19x23+16+0"],
        &["-flip", "horizontal"],
    ];
    // jpegtran keeps the JFIF density fields in their original order even on rotation.
    let density = JfifDensity {
        x: 72,
        y: 144,
        unit: DensityUnit::DotsPerInch,
    };
    for bits in [8, 12] {
        let mask = (1u32 << bits) - 1;
        let pixels = (0..35 * 25)
            .map(|i| [13, 71, 43].map(|m| ((m * i + i * i + 7) & mask) as u16))
            .collect();
        let rgb = RgbImage::from_data(35, 25, pixels).unwrap();
        let jpeg = DctOptions::new(bits, 90)
            .encode_rgb(&rgb, JPEG_EXTENDED, Color::Ycbcr420)
            .unwrap();
        let input = write_jfif_density(&jpeg, density).unwrap();
        let batch = DctTransformOptions::apply_many(&input, &outputs).unwrap();
        assert_eq!(batch.len(), outputs.len());
        for ((bytes, options), args) in batch.iter().zip(outputs).zip(commands) {
            assert_eq!(read_jfif_density(bytes).unwrap(), Some(density));
            assert_eq!(
                read_coefficients(bytes).unwrap(),
                read_coefficients(&options.apply(&input).unwrap()).unwrap()
            );
            if std::env::var_os("DICOS_INTEROP").is_none() {
                continue;
            }
            let mut child = Command::new("jpegtran")
                .args(["-copy", "all"])
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(&input).unwrap();
            let reference = child.wait_with_output().unwrap();
            assert!(reference.status.success(), "{bits} bits {args:?}");
            assert_eq!(read_jfif_density(&reference.stdout).unwrap(), Some(density));
            assert_eq!(
                read_coefficients(bytes).unwrap(),
                read_coefficients(&reference.stdout).unwrap(),
                "{bits} bits {args:?}"
            );
        }
    }
}
