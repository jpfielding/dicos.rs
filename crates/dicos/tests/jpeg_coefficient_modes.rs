#![cfg(feature = "jpeg-extended")]
use dicos::{
    img::Image,
    jpeg_extended::{
        read_coefficients, CmykColor, CoefficientCoding::*, Color, DctOptions, DctTransformOptions,
    },
    jpeg_markers::{read_header, visit_scans},
    transfer::JPEG_EXTENDED,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn djpeg(bytes: &[u8]) -> Vec<u8> {
    let mut child = Command::new("djpeg")
        .args(["-strict", "-dct", "int"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[test]
fn recode_without_requantizing_or_changing_pixels() {
    let interop = std::env::var_os("DICOS_INTEROP").is_some();
    for bits in [8, 12] {
        let max = (1u16 << bits) - 1;
        let samples = (0..35 * 21u32).map(|i| {
            [
                (i * 199) as u16 & max,
                (i * 137) as u16 & max,
                (i * i * 7) as u16 & max,
                (i * 29) as u16 & max,
            ]
        });
        let gray = Image::from_data(35, 21, samples.clone().map(|p| p[0]).collect()).unwrap();
        let pair =
            Image::from_data(35, 21, samples.clone().map(|[a, b, _, _]| [a, b]).collect()).unwrap();
        let rgb = Image::from_data(
            35,
            21,
            samples.clone().map(|[a, b, c, _]| [a, b, c]).collect(),
        )
        .unwrap();
        let inks = Image::from_data(35, 21, samples.collect()).unwrap();
        let mut encoder = DctOptions::new(bits, 88);
        encoder.restart_interval = 2;
        for (layout, source) in [
            ("gray", encoder.encode_gray(&gray, JPEG_EXTENDED).unwrap()),
            ("pair", encoder.encode_pair(&pair, JPEG_EXTENDED).unwrap()),
            (
                "RGB",
                encoder.encode_rgb(&rgb, JPEG_EXTENDED, Color::Rgb).unwrap(),
            ),
            (
                "420",
                encoder
                    .encode_rgb(&rgb, JPEG_EXTENDED, Color::Ycbcr420)
                    .unwrap(),
            ),
            (
                "CMYK",
                encoder
                    .encode_cmyk(&inks, JPEG_EXTENDED, CmykColor::Cmyk)
                    .unwrap(),
            ),
            (
                "YCCK",
                encoder
                    .encode_cmyk(&inks, JPEG_EXTENDED, CmykColor::Ycck422)
                    .unwrap(),
            ),
        ] {
            let header = read_header(&source).unwrap();
            let planes = read_coefficients(&source).unwrap();
            // djpeg cannot write two-channel PNM. The metadata-preserving
            // path carries Adobe transforms for RGB and YCCK conversion.
            let expected = (interop && layout != "pair").then(|| djpeg(&source));
            for (coding, marker, refines) in [
                (Sequential, if bits == 8 { 0xc0 } else { 0xc1 }, false),
                (Progressive, 0xc2, true),
                (Spectral, 0xc2, false),
                (Arithmetic, 0xc9, false),
                (ProgressiveArithmetic, 0xca, true),
                (SpectralArithmetic, 0xca, false),
            ] {
                let case = format!("{bits} {layout} {coding:?}");
                let bare = coding
                    .write(&header, &planes)
                    .unwrap_or_else(|e| panic!("{case}: {e}"));
                let transformed = DctTransformOptions {
                    coding,
                    ..Default::default()
                }
                .apply(&source)
                .unwrap_or_else(|e| panic!("{case}: {e}"));
                for stream in [&bare, &transformed] {
                    assert_eq!(read_header(stream).unwrap().marker, marker, "{case}");
                    let mut refinement = false;
                    visit_scans(stream, |scan| refinement |= scan.approximation_high != 0).unwrap();
                    assert_eq!(refinement, refines, "{case}");
                    let actual =
                        read_coefficients(stream).unwrap_or_else(|e| panic!("{case}: {e}"));
                    assert!(actual == planes, "{case} coefficients changed");
                }
                if let Some(reference) = &expected {
                    assert!(&djpeg(&transformed) == reference, "{case} pixels changed");
                }
            }
        }
    }
}

#[test]
fn sparse_refinements_and_long_zero_runs_survive_transcoding() {
    for bits in [8, 12] {
        let encoder = DctOptions::new(bits, 100);
        let source = encoder
            .encode_pair(&Image::new(129, 33, [0, 0]), JPEG_EXTENDED)
            .unwrap();
        let header = read_header(&source).unwrap();
        let mut planes = read_coefficients(&source).unwrap();
        for (c, plane) in planes.iter_mut().enumerate() {
            for (i, block) in plane.blocks.iter_mut().enumerate() {
                *block = [0; 64];
                if i < 64 {
                    let sign = if (i + c) % 2 == 0 { 1 } else { -1 };
                    block[0] = sign * (i as i32 * 3 + 1);
                    block[1] = -sign * 3;
                    block[8] = sign * 2;
                    block[63] = -sign;
                    block[i] = sign;
                }
            }
        }
        for coding in [
            Progressive,
            ProgressiveArithmetic,
            Spectral,
            SpectralArithmetic,
            Arithmetic,
            Sequential,
        ] {
            let encoded = coding.write(&header, &planes).unwrap();
            assert!(
                read_coefficients(&encoded).unwrap() == planes,
                "{bits} {coding:?}"
            );
            if std::env::var_os("DICOS_INTEROP").is_some() {
                let mut child = Command::new("jpegtran")
                    .args(["-strict", "-optimize"])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap();
                child.stdin.take().unwrap().write_all(&encoded).unwrap();
                let output = child.wait_with_output().unwrap();
                assert!(output.status.success(), "{bits} {coding:?}");
                assert!(
                    read_coefficients(&output.stdout).unwrap() == planes,
                    "jpegtran {bits} {coding:?}"
                );
            }
        }
    }
}

#[test]
fn custom_scan_and_restart_schedules_preserve_coefficients() {
    use dicos::jpeg_extended::ScanSpec;
    let sequential: Vec<_> = (0..3)
        .map(|c| ScanSpec {
            spectral_start: 0,
            spectral_end: 63,
            ..ScanSpec::dc(vec![c], 0, 0)
        })
        .collect();
    let mut spectral = vec![ScanSpec::dc(vec![0, 1, 2], 0, 0)];
    let mut progressive = vec![ScanSpec::dc(vec![0, 1, 2], 0, 1)];
    for c in 0..3 {
        spectral.extend([ScanSpec::ac(c, 1, 9, 0, 0), ScanSpec::ac(c, 10, 63, 0, 0)]);
        progressive.extend([ScanSpec::ac(c, 1, 9, 0, 2), ScanSpec::ac(c, 10, 63, 0, 1)]);
    }
    progressive.push(ScanSpec::dc(vec![0, 1, 2], 1, 0));
    for c in 0..3 {
        progressive.extend([ScanSpec::ac(c, 1, 9, 2, 1), ScanSpec::ac(c, 1, 63, 1, 0)]);
    }
    for bits in [8, 12] {
        let max = (1u16 << bits) - 1;
        let image = Image::from_data(
            51,
            35,
            (0..51 * 35u32)
                .map(|i| {
                    [
                        (i * 137) as u16 & max,
                        (i * i * 5) as u16 & max,
                        (i * 337) as u16 & max,
                    ]
                })
                .collect(),
        )
        .unwrap();
        let data = DctOptions::new(bits, 91)
            .encode_rgb(&image, JPEG_EXTENDED, Color::Ycbcr420)
            .unwrap();
        let expected = std::env::var_os("DICOS_INTEROP").map(|_| djpeg(&data));
        let header = read_header(&data).unwrap();
        let planes = read_coefficients(&data).unwrap();
        for (coding, scans) in [
            (Sequential, &sequential),
            (Arithmetic, &sequential),
            (Spectral, &spectral),
            (SpectralArithmetic, &spectral),
            (Progressive, &progressive),
            (ProgressiveArithmetic, &progressive),
        ] {
            let case = format!("{bits} bits {coding:?}");
            let bare = coding
                .write_with_options(&header, &planes, Some(scans), 3)
                .unwrap_or_else(|e| panic!("{case}: {e}"));
            let frame = DctTransformOptions {
                coding,
                scans: Some(scans),
                restart_interval: 3,
                ..Default::default()
            }
            .apply(&data)
            .unwrap_or_else(|e| panic!("{case}: {e}"));
            for stream in [&bare, &frame] {
                let mut script = scans.iter();
                visit_scans(stream, |scan| {
                    let spec = script.next().unwrap();
                    assert_eq!(scan.restart_interval, 3);
                    // 51×35 at 4:2:0 has 4×3 interleaved MCUs.
                    // Noninterleaved luma has 7×5, chroma 4×3. Do not
                    // emit a restart after the last MCU of a scan.
                    let mcus = if spec.components == [0] { 35 } else { 12 };
                    let markers: Vec<_> = scan
                        .entropy
                        .windows(2)
                        .filter(|w| w[0] == 255 && (0xd0..=0xd7).contains(&w[1]))
                        .map(|w| w[1])
                        .collect();
                    let expected: Vec<_> = (0..(mcus - 1) / 3).map(|i| 0xd0 + i % 8).collect();
                    assert_eq!(markers, expected, "{case}");
                    assert_eq!(scan.spectral_start, spec.spectral_start);
                    assert_eq!(scan.spectral_end, spec.spectral_end);
                    assert_eq!(scan.approximation_high, spec.approx_high);
                    assert_eq!(scan.approximation_low, spec.approx_low);
                    assert!(scan
                        .components()
                        .map(|c| c.id)
                        .eq(spec.components.iter().map(|&i| header.components[i].id)));
                })
                .unwrap();
                assert!(script.next().is_none(), "{case}");
                assert!(
                    read_coefficients(stream).unwrap_or_else(|e| panic!("{case}: {e}")) == planes,
                    "{case} coefficients changed"
                );
            }
            if let Some(pixels) = &expected {
                assert!(&djpeg(&frame) == pixels, "{case} pixels changed");
            }
            // The coefficient writer must not silently discard a component,
            // spectral band or least significant approximation bit.
            for incomplete in [&scans[..0], &scans[..scans.len() - 1]] {
                assert!(
                    coding
                        .write_with_options(&header, &planes, Some(incomplete), 3)
                        .is_err(),
                    "{case} accepted incomplete scan script"
                );
            }
            let mut out_of_range = scans[1].clone();
            out_of_range.components = vec![3];
            for replacement in [scans[0].clone(), out_of_range] {
                let mut invalid = scans.clone();
                invalid[1] = replacement;
                assert!(
                    coding
                        .write_with_options(&header, &planes, Some(&invalid), 3)
                        .is_err(),
                    "{case} accepted invalid component schedule"
                );
            }
        }
    }
}

#[test]
fn custom_arithmetic_conditioning() {
    use dicos::jpeg_extended::ArithmeticConditioning;
    let interop = std::env::var_os("DICOS_INTEROP").is_some();
    for bits in [8, 12] {
        let pixels = (0..48 * 32u32)
            .map(|i| ((i * i + 7 * i) % (1 << bits)) as u16)
            .collect();
        let gray = Image::from_data(48, 32, pixels).unwrap();
        let source = DctOptions::new(bits, 89)
            .encode_gray(&gray, JPEG_EXTENDED)
            .unwrap();
        let header = read_header(&source).unwrap();
        let planes = read_coefficients(&source).unwrap();
        let expected = interop.then(|| djpeg(&source));
        let params = |dc_lower, dc_upper, ac_k| ArithmeticConditioning {
            dc_lower,
            dc_upper,
            ac_k,
        };
        for coding in [Arithmetic, SpectralArithmetic, ProgressiveArithmetic] {
            for dac in [params(0, 0, 0), params(2, 5, 17), params(15, 15, 63)] {
                let bytes = coding
                    .write_with_conditioning(&header, &planes, None, 7, dac)
                    .unwrap();
                assert!(bytes.windows(8).any(|b| b
                    == [
                        255,
                        204,
                        0,
                        6,
                        0,
                        dac.dc_upper << 4 | dac.dc_lower,
                        16,
                        dac.ac_k
                    ]));
                assert!(read_coefficients(&bytes).unwrap() == planes);
                if let Some(reference) = &expected {
                    assert!(djpeg(&bytes) == *reference, "{bits} {coding:?} {dac:?}");
                }
            }
        }
        for dac in [params(2, 1, 5), params(0, 16, 5), params(0, 1, 64)] {
            assert!(Arithmetic
                .write_with_conditioning(&header, &planes, None, 0, dac)
                .is_err());
        }
        assert!(Sequential
            .write_with_conditioning(&header, &planes, None, 0, params(1, 2, 3))
            .is_err());
    }
}

#[test]
fn independent_arithmetic_selectors() {
    use dicos::jpeg_extended::{ArithmeticConditioning, ComponentConditioning};
    let interop = std::env::var_os("DICOS_INTEROP").is_some();
    // Y shares DC statistics with Cr. Cb shares AC statistics with Cr.
    let tables = ComponentConditioning {
        slots: [(0, 0, 4), (1, 3, 1), (0, 2, 23), (3, 7, 6)].map(|(dc_lower, dc_upper, ac_k)| {
            ArithmeticConditioning {
                dc_lower,
                dc_upper,
                ac_k,
            }
        }),
        selectors: vec![(3, 1), (0, 2), (3, 2)],
    };
    for bits in [8, 12] {
        let max = (1u16 << bits) - 1;
        let pixels = (0..53 * 39u32)
            .map(|i| [i * 199, i * 137, i * i * 7].map(|x| x as u16 & max))
            .collect();
        let rgb = Image::from_data(53, 39, pixels).unwrap();
        let source = DctOptions::new(bits, 89)
            .encode_rgb(&rgb, JPEG_EXTENDED, Color::Ycbcr420)
            .unwrap();
        let header = read_header(&source).unwrap();
        let planes = read_coefficients(&source).unwrap();
        let expected = interop.then(|| djpeg(&source));
        for selectors in [
            vec![(0, 0); 2],
            vec![(0, 0); 4],
            vec![(4, 0); 3],
            vec![(0, 4); 3],
        ] {
            let invalid = ComponentConditioning {
                slots: tables.slots,
                selectors,
            };
            assert!(Arithmetic
                .write_with_tables(&header, &planes, None, 3, &invalid)
                .is_err());
        }
        for coding in [Arithmetic, SpectralArithmetic, ProgressiveArithmetic] {
            let bytes = coding
                .write_with_tables(&header, &planes, None, 3, &tables)
                .unwrap();
            let dac = dicos::jpeg_markers::read_arithmetic_tables(&bytes).unwrap();
            assert_eq!(dac.dc, [Some((0, 0)), None, None, Some((3, 7))]);
            assert_eq!(dac.ac, [None, Some(1), Some(23), None]);
            visit_scans(&bytes, |scan| {
                assert_eq!(scan.restart_interval, 3);
                for c in scan.components() {
                    let i = planes.iter().position(|p| p.id == c.id).unwrap();
                    let (dc, ac) = tables.selectors[i];
                    if scan.spectral_start == 0 && scan.approximation_high == 0 {
                        assert_eq!(c.dc_table, dc);
                    } else {
                        assert_eq!(c.dc_table, 0);
                    }
                    if scan.spectral_end != 0 {
                        assert_eq!(c.ac_table, ac);
                    } else {
                        assert_eq!(c.ac_table, 0);
                    }
                }
            })
            .unwrap();
            assert!(
                read_coefficients(&bytes).unwrap() == planes,
                "{bits} {coding:?} coefficients"
            );
            if let Some(reference) = &expected {
                assert!(djpeg(&bytes) == *reference, "{bits} {coding:?} pixels");
            }
        }
    }
}
