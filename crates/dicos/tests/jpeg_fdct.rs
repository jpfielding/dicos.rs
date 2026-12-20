#![cfg(feature = "jpeg-extended")]

use dicos::{
    jpeg_extended::{read_coefficients, Color, DctMethod, DctOptions},
    transfer::{
        JPEG_BASELINE, JPEG_EXTENDED, JPEG_EXTENDED_ARITHMETIC, JPEG_FULL_PROGRESSION,
        JPEG_FULL_PROGRESSION_ARITHMETIC,
    },
    GrayImage, RgbImage,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn images(bits: u8) -> (GrayImage<u16>, RgbImage) {
    let max = (1u16 << bits) - 1;
    let pixels = (0..29 * 21u32).map(|i| {
        let x = i % 29;
        let y = i / 29;
        [17, 71, 351].map(|k| ((x * y * 31 + i * k + x * x * 7 + 83) as u16) & max)
    });
    (
        GrayImage::from_data(29, 21, pixels.clone().map(|p| p[1]).collect()).unwrap(),
        RgbImage::from_data(29, 21, pixels.collect()).unwrap(),
    )
}

#[test]
fn entropy_and_scan_schedule_preserve_forward_transform() {
    for bits in [8, 12] {
        let (_, rgb) = images(bits);
        let mut opts = DctOptions::new(bits, 90);
        opts.restart_interval = 2;
        let encode = |opts: &DctOptions, uid: &str| {
            read_coefficients(&opts.encode_rgb(&rgb, uid, Color::Ycbcr420).unwrap()).unwrap()
        };
        assert_eq!(opts.method, DctMethod::Integer);
        let integer = encode(&opts, JPEG_EXTENDED);
        for method in [DctMethod::Integer, DctMethod::Fast, DctMethod::Float] {
            opts.method = method;
            let expected = encode(&opts, JPEG_EXTENDED);
            if method == DctMethod::Fast {
                assert!(integer != expected, "ignored fast transform at {bits} bits");
            }
            if bits == 8 {
                assert!(encode(&opts, JPEG_BASELINE) == expected);
            }
            for uid in [
                JPEG_EXTENDED_ARITHMETIC,
                JPEG_FULL_PROGRESSION,
                JPEG_FULL_PROGRESSION_ARITHMETIC,
            ] {
                assert!(encode(&opts, uid) == expected, "{method:?} {bits} {uid}");
            }
        }
    }
}

#[test]
fn forward_transforms_match_scalar_cjpeg() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    for bits in [8, 12] {
        let (mono, rgb) = images(bits);
        for (method, name) in [
            (DctMethod::Integer, "int"),
            (DctMethod::Fast, "fast"),
            (DctMethod::Float, "float"),
        ] {
            let mut opts = DctOptions::new(bits, 90);
            opts.method = method;
            for (sampling, color, smoothing) in [
                ("1x1", Color::Ycbcr444, 0),
                ("2x1", Color::Ycbcr422, 0),
                ("1x2", Color::Ycbcr440, 0),
                ("4x1", Color::Ycbcr411, 0),
                ("1x4", Color::Ycbcr441, 0),
                ("4x2", Color::Ycbcr410, 0),
                ("2x4", Color::Ycbcr24, 0),
                ("2x2", Color::Ycbcr420, 0),
                ("2x2", Color::Ycbcr420, 50),
                ("1x1", Color::Ycbcr444, 100),
            ] {
                opts.smoothing = smoothing;
                for (format, samples, bytes) in [
                    (
                        "P5",
                        mono.data(),
                        opts.encode_gray(&mono, JPEG_EXTENDED).unwrap(),
                    ),
                    (
                        "P6",
                        rgb.data().as_flattened(),
                        opts.encode_rgb(&rgb, JPEG_EXTENDED, color).unwrap(),
                    ),
                ] {
                    if format == "P5" && color != Color::Ycbcr420 {
                        continue;
                    }
                    let mut input = format!("{format}\n29 21\n{}\n", (1 << bits) - 1).into_bytes();
                    for sample in samples {
                        input.extend_from_slice(&sample.to_be_bytes()[usize::from(bits == 8)..]);
                    }
                    let mut child = Command::new("cjpeg")
                        .env("JSIMD_FORCENONE", "1")
                        .args([
                            "-quality",
                            "90",
                            "-precision",
                            &bits.to_string(),
                            "-smooth",
                            &smoothing.to_string(),
                            "-sample",
                            if format == "P5" { "1x1" } else { sampling },
                            "-dct",
                            name,
                        ])
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .spawn()
                        .unwrap();
                    child.stdin.take().unwrap().write_all(&input).unwrap();
                    let output = child.wait_with_output().unwrap();
                    assert!(output.status.success());
                    let actual = read_coefficients(&bytes).unwrap();
                    let expected = read_coefficients(&output.stdout).unwrap();
                    assert_eq!(actual.len(), expected.len());
                    for (a, e) in actual.iter().zip(expected) {
                        assert_eq!((a.id, a.width, a.height), (e.id, e.width, e.height));
                        assert_eq!(a.quantization, e.quantization);
                        assert_eq!(a.blocks.len(), e.blocks.len());
                        // The floating-point evaluation order can change half-way rounding.
                        let tolerance = u32::from(method == DctMethod::Float);
                        for (i, (&v, &reference)) in a
                            .blocks
                            .as_flattened()
                            .iter()
                            .zip(e.blocks.as_flattened())
                            .enumerate()
                        {
                            assert!(v.abs_diff(reference)<=tolerance,
                            "{bits} {format} {name} {sampling} smooth={smoothing} component {} block {} coefficient {}: {v} vs {reference}",a.id,i/64,i%64);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn partial_spectral_encoding_keeps_dc_and_drops_ac() {
    use dicos::jpeg_extended::ScanSpec;
    use dicos::transfer::{JPEG_SPECTRAL_SELECTION, JPEG_SPECTRAL_SELECTION_ARITHMETIC};
    let (gray, _) = images(12);
    for method in [DctMethod::Fast, DctMethod::Float] {
        let mut opts = DctOptions::new(12, 90);
        opts.method = method;
        let full = read_coefficients(&opts.encode_gray(&gray, JPEG_EXTENDED).unwrap()).unwrap();
        opts.scans = Some(vec![ScanSpec::dc(vec![0], 0, 0)]);
        for uid in [JPEG_SPECTRAL_SELECTION, JPEG_SPECTRAL_SELECTION_ARITHMETIC] {
            let data = opts.encode_gray(&gray, uid).unwrap();
            let reduced = read_coefficients(&data).unwrap();
            assert_eq!(full[0].blocks.len(), reduced[0].blocks.len());
            for (before, after) in full[0].blocks.iter().zip(&reduced[0].blocks) {
                assert_eq!(before[0], after[0]);
                assert_eq!(after[1..], [0; 63]);
            }
        }
    }
}

#[test]
fn component_slots_and_adobe_color_transforms() {
    use dicos::{
        img::Image,
        jpeg_extended::{CmykColor, ComponentQuantization, DctDecodeOptions},
        jpeg_markers::read_header,
    };
    for method in [DctMethod::Fast, DctMethod::Float] {
        let mut opts = DctOptions::new(12, 93);
        opts.method = method;
        let ink = [1000, 1900, 2800, 3100];
        let input = Image::new(19, 13, ink);
        let tables = vec![[1; 64], [2; 64], [3; 64], [4; 64]];
        let slots = vec![3, 1, 2, 0];
        opts.component_quantization = Some(ComponentQuantization {
            tables: tables.clone(),
            slots: slots.clone(),
        });
        for color in [CmykColor::Cmyk, CmykColor::Ycck420, CmykColor::Ycck441] {
            let bytes = opts.encode_cmyk(&input, JPEG_EXTENDED, color).unwrap();
            let header = read_header(&bytes).unwrap();
            let planes = read_coefficients(&bytes).unwrap();
            for (i, &slot) in slots.iter().enumerate() {
                assert_eq!(header.components[i].quantization_table, slot);
                assert_eq!(planes[i].quantization, tables[usize::from(slot)]);
            }
            let decoded = DctDecodeOptions::default()
                .decode_cmyk(&bytes, 19, 13)
                .unwrap();
            for pixel in decoded.data() {
                for (&v, expected) in pixel.iter().zip(ink) {
                    assert!(v.abs_diff(expected) <= 2, "{method:?} {color:?} {pixel:?}");
                }
            }
        }
        opts.component_quantization.as_mut().unwrap().slots[0] = 4;
        assert!(opts
            .encode_cmyk(&input, JPEG_EXTENDED, CmykColor::Cmyk)
            .is_err());
    }
}

#[test]
fn custom_component_sampling() {
    for bits in [8, 12] {
        let (_, rgb) = images(bits);
        let mut opts = DctOptions::new(bits, 90);
        for (layout, factors) in [
            ("3x2,1x1,1x2", [(3, 2), (1, 1), (1, 2)]),
            ("2x2,2x1,1x2", [(2, 2), (2, 1), (1, 2)]),
            ("1x1,2x1,1x1", [(1, 1), (2, 1), (1, 1)]),
        ] {
            opts.sampling_factors = Some(factors.to_vec());
            let encoded = opts
                .encode_rgb(&rgb, JPEG_EXTENDED, Color::Ycbcr444)
                .unwrap();
            let planes = read_coefficients(&encoded).unwrap();
            let progressive = opts
                .encode_rgb(&rgb, JPEG_FULL_PROGRESSION, Color::Ycbcr444)
                .unwrap();
            assert!(planes == read_coefficients(&progressive).unwrap());
            if std::env::var_os("DICOS_INTEROP").is_none() {
                continue;
            }
            let mut input = format!("P6\n29 21\n{}\n", (1 << bits) - 1).into_bytes();
            for sample in rgb.data().as_flattened() {
                input.extend_from_slice(&sample.to_be_bytes()[usize::from(bits == 8)..]);
            }
            let mut child = Command::new("cjpeg")
                .env("JSIMD_FORCENONE", "1")
                .args([
                    "-quality",
                    "90",
                    "-precision",
                    &bits.to_string(),
                    "-sample",
                    layout,
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(&input).unwrap();
            let output = child.wait_with_output().unwrap();
            assert!(output.status.success());
            assert!(
                planes == read_coefficients(&output.stdout).unwrap(),
                "{bits} {layout}"
            );
        }
    }
}

#[test]
fn fractional_sampling_requires_native_planes() {
    let (y, rgb) = images(8);
    let mut opts = DctOptions::new(8, 90);
    for factors in [
        vec![],
        vec![(0, 1); 3],
        vec![(5, 1); 3],
        vec![(3, 1), (2, 1), (1, 1)],
    ] {
        opts.sampling_factors = Some(factors);
        assert!(opts
            .encode_rgb(&rgb, JPEG_BASELINE, Color::Ycbcr444)
            .is_err());
        assert!(opts
            .encode_ycbcr_planes([&y, &y, &y], JPEG_BASELINE, Color::Ycbcr444)
            .is_err());
    }
    let cb = GrayImage::from_data(20, 21, vec![120; 420]).unwrap();
    let cr = GrayImage::from_data(10, 21, vec![160; 210]).unwrap();
    let jpeg = opts
        .encode_ycbcr_planes([&y, &cb, &cr], JPEG_BASELINE, Color::Ycbcr444)
        .unwrap();
    let planes = read_coefficients(&jpeg).unwrap();
    assert_eq!(
        planes.iter().map(|p| p.width).collect::<Vec<_>>(),
        [29, 20, 10]
    );
}
