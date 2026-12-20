#![cfg(feature = "jpeg-extended")]

use dicos::{
    jpeg_extended::{
        read_coefficients, read_coefficients_with_scan_limit, CoefficientCoding, DctDecodeOptions,
        DctOptions, DctRegion, DctTransformOptions, ScanSpec,
    },
    jpeg_markers::visit_scans,
    transfer::{JPEG_EXTENDED, JPEG_FULL_PROGRESSION, JPEG_FULL_PROGRESSION_ARITHMETIC},
    GrayImage,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn check_djpeg(data: &[u8], expected: &GrayImage<u16>, bits: u8) {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let mut child = Command::new("djpeg")
        .args(["-strict", "-dct", "int", "-maxscans", "128"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(data).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let mut pgm = format!("P5\n19 13\n{}\n", (1u16 << bits) - 1).into_bytes();
    for sample in expected.data() {
        if bits == 8 {
            pgm.push(u8::try_from(*sample).unwrap());
        } else {
            pgm.extend(sample.to_be_bytes());
        }
    }
    assert_eq!(output.stdout, pgm);
}

#[test]
fn one_scan_per_coefficient_and_refinement() {
    let mut scans = Vec::new();
    for (high, low) in [(0, 1), (1, 0)] {
        scans.push(ScanSpec::dc(vec![0], high, low));
        scans.extend((1..=63).map(|k| ScanSpec::ac(0, k, k, high, low)));
    }
    let crop = DctRegion {
        x: 7,
        y: 6,
        width: 9,
        height: 5,
    };
    assert_eq!(DctDecodeOptions::default().max_scans, 64);
    for bits in [8, 12] {
        let samples = (0..19 * 13u32)
            .map(|i| ((i * 137 + i * i * 5) as u16) & ((1u16 << bits) - 1))
            .collect();
        let image = GrayImage::from_data(19, 13, samples).unwrap();
        let mut encoder = DctOptions::new(bits, 89);
        let sequential = encoder.encode_gray(&image, JPEG_EXTENDED).unwrap();
        let expected = DctDecodeOptions::default()
            .decode_gray(&sequential, 19, 13)
            .unwrap();
        let planes = read_coefficients(&sequential).unwrap();
        encoder.scans = Some(scans.clone());
        for (uid, coding) in [
            (JPEG_FULL_PROGRESSION, CoefficientCoding::Progressive),
            (
                JPEG_FULL_PROGRESSION_ARITHMETIC,
                CoefficientCoding::ProgressiveArithmetic,
            ),
        ] {
            let rewrite = DctTransformOptions {
                coding,
                scans: Some(&scans),
                ..Default::default()
            };
            for data in [
                encoder.encode_gray(&image, uid).unwrap(),
                rewrite.apply(&sequential).unwrap(),
            ] {
                let mut count = 0;
                visit_scans(&data, |_| count += 1).unwrap();
                assert_eq!(count, 128);
                assert!(read_coefficients(&data).unwrap() == planes);
                for max_scans in [64, 127] {
                    assert!(read_coefficients_with_scan_limit(&data, max_scans).is_err());
                    let options = DctDecodeOptions {
                        max_scans,
                        ..Default::default()
                    };
                    assert!(options.decode_gray(&data, 19, 13).is_err());
                    assert!(options.decode_gray_region(&data, 19, 13, crop).is_err());
                }
                for max_scans in [128, 0] {
                    assert!(read_coefficients_with_scan_limit(&data, max_scans).unwrap() == planes);
                    let options = DctDecodeOptions {
                        max_scans,
                        ..Default::default()
                    };
                    assert_eq!(options.decode_gray(&data, 19, 13).unwrap(), expected);
                    let region = options.decode_gray_region(&data, 19, 13, crop).unwrap();
                    for row in 0..5 {
                        let start = (6 + row) * 19 + 7;
                        assert_eq!(
                            &region.data()[row * 9..][..9],
                            &expected.data()[start..][..9]
                        );
                    }
                }
                check_djpeg(&data, &expected, bits);
            }
        }
    }
}

#[test]
fn long_rgb_script_with_custom_quantization_and_interior_crop() {
    use dicos::jpeg_extended::{
        decode_native_planes, decode_native_planes_with_scan_limit, Color, ComponentQuantization,
    };
    let image = dicos::RgbImage::from_data(
        64,
        48,
        (0..64 * 48u32)
            .map(|i| [23, 57, 113].map(|f| (i * f % 256) as u16))
            .collect(),
    )
    .unwrap();
    let mut encoder = DctOptions::new(8, 85);
    encoder.component_quantization = Some(ComponentQuantization {
        tables: vec![[7; 64], [11; 64]],
        slots: vec![0, 1, 1],
    });
    let source = encoder
        .encode_rgb(&image, JPEG_EXTENDED, Color::Rgb)
        .unwrap();
    let mut scans = Vec::new();
    for component in 0..3 {
        for low in (0..6).rev() {
            let high = if low == 5 { 0 } else { low + 1 };
            scans.push(ScanSpec::dc(vec![component], high, low));
            scans.extend((1..64).map(|k| ScanSpec::ac(component, k, k, high, low)));
        }
    }
    encoder.scans = Some(scans);
    let data = encoder
        .encode_rgb(&image, JPEG_FULL_PROGRESSION, Color::Rgb)
        .unwrap();
    let mut count = 0;
    visit_scans(&data, |_| count += 1).unwrap();
    assert_eq!(count, 1152);
    assert!(read_coefficients(&data).is_err());
    assert_eq!(
        read_coefficients_with_scan_limit(&data, count).unwrap(),
        read_coefficients(&source).unwrap()
    );
    let region = DctRegion {
        x: 17,
        y: 17,
        width: 8,
        height: 8,
    };
    let expected = DctDecodeOptions::default()
        .decode_rgb_region(&source, 64, 48, region)
        .unwrap();
    let mut options = DctDecodeOptions {
        max_scans: count - 1,
        ..Default::default()
    };
    assert!(options.decode_rgb_region(&data, 64, 48, region).is_err());
    assert!(decode_native_planes_with_scan_limit(&data, count - 1).is_err());
    assert_eq!(
        decode_native_planes_with_scan_limit(&data, count).unwrap(),
        decode_native_planes(&source).unwrap()
    );
    options.max_scans = count;
    assert_eq!(
        options.decode_rgb(&data, 64, 48).unwrap(),
        options.decode_rgb(&source, 64, 48).unwrap()
    );
    assert_eq!(
        options.decode_rgb_region(&data, 64, 48, region).unwrap(),
        expected
    );
    let rewrite = DctTransformOptions::default();
    assert!(rewrite.apply_with_scan_limit(&data, count - 1).is_err());
    let output = rewrite.apply_with_scan_limit(&data, count).unwrap();
    assert_eq!(
        read_coefficients(&output).unwrap(),
        read_coefficients(&source).unwrap()
    );
}
