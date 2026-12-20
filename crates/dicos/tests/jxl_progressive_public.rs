#![cfg(feature = "jpeg-xl-reference-decode")]

use dicos::JpegXlProgressiveDecoder;
use std::{fs, path::PathBuf};

fn fixtures() -> PathBuf {
    PathBuf::from(std::env::var_os("PYDICOM_FIXTURES").unwrap()).join("jxl")
}

#[test]
#[ignore = "requires the libjxl progressive conformance image and reference pixels"]
fn progressive_conformance() {
    let data = fs::read(fixtures().join("progressive.jxl")).unwrap();
    let mut decoder = JpegXlProgressiveDecoder::new();
    let mut pos = 0;
    let mut preview = None;
    for fraction in [1, 2, 4, 6, 8] {
        let end = data.len() * fraction / 8;
        pos += decoder.feed(&data[pos..end]).unwrap();
        if end < data.len() {
            assert!(!decoder.frame_complete());
            assert!(decoder.finish().is_err());
            if decoder.flush().unwrap() {
                let image = decoder.image().unwrap();
                let samples: Vec<_> = image.data().iter().step_by(4093).copied().collect();
                assert!(samples.iter().flatten().all(|v| v.is_finite()));
                if preview.is_none() && samples.windows(2).any(|p| p[0] != p[1]) {
                    eprintln!("first partial rendering at {end} of {} bytes", data.len());
                    preview = Some(samples);
                }
            }
        }
    }
    decoder.finish().unwrap();
    let image = decoder.image().unwrap();
    assert_eq!((image.width(), image.height()), (4064, 2704));
    assert!(preview
        .expect("no progressive output")
        .iter()
        .zip(image.data().iter().step_by(4093))
        .any(|(a, b)| a != b));

    // The pinned libjxl NPY v1 reference contains one contiguous RGB frame.
    let bytes = fs::read(fixtures().join("progressive.npy")).unwrap();
    assert_eq!(&bytes[..8], b"\x93NUMPY\x01\0");
    let offset = 10 + usize::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    let header = std::str::from_utf8(&bytes[10..offset]).unwrap();
    assert!(
        header.contains("'<f4'")
            && header.contains("'fortran_order': False")
            && header.contains("(1, 2704, 4064, 3)")
    );
    let reference = &bytes[offset..];
    assert_eq!(reference.len(), image.data().len() * 12);
    let mut peak = 0f64;
    let mut sum = 0.;
    for (pixel, rgb) in image.data().iter().zip(reference.chunks_exact(12)) {
        assert_eq!(pixel[3], 1.);
        for (value, raw) in pixel[..3].iter().zip(rgb.chunks_exact(4)) {
            let delta = f64::from(value - f32::from_le_bytes(raw.try_into().unwrap()));
            peak = peak.max(delta.abs());
            sum += delta * delta;
        }
    }
    let rms = (sum / (image.data().len() * 3) as f64).sqrt();
    eprintln!("peak {peak}, RMS {rms}");
    assert!(rms <= 0.0001 && peak <= 0.02);
}

#[test]
#[ignore = "requires jxl-rs progressive AC, multiple LF and grayscale patch fixtures"]
fn incremental_matches_complete_images() {
    for (file, step) in [
        ("progressive_ac.jxl", 32768),
        ("multiple_lf_420.jxl", 43),
        ("grayscale_patches_modular.jxl", 4096),
    ] {
        let data = fs::read(fixtures().join(file)).unwrap();
        let mut decoder = JpegXlProgressiveDecoder::new();
        let mut pos = 0;
        let mut previews = 0;
        for end in (1..data.len()).step_by(step).chain([data.len()]) {
            pos += decoder.feed(&data[pos..end]).unwrap();
            if decoder.flush().unwrap() {
                previews += 1;
            }
        }
        decoder.finish().unwrap();
        if file == "progressive_ac.jxl" {
            assert!(previews > 1);
        }
        let expected = dicos::decode_jpeg_xl_rgba(&data, 0).unwrap();
        let actual = decoder.image().unwrap();
        assert_eq!(actual.width(), expected.width());
        assert_eq!(actual.height(), expected.height());
        assert!(
            actual
                .data()
                .as_flattened()
                .iter()
                .zip(expected.data().as_flattened())
                .all(|(a, b)| (a - b).abs() < 1e-5),
            "{file}"
        );
    }
}
