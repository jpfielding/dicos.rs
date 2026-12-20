#![cfg(feature = "jpeg-extended")]

use dicos::{
    jpeg_extended::{
        read_coefficients, CoefficientCoding::*, Color, ComponentHuffman, DctOptions,
        HuffmanDefinition,
    },
    jpeg_markers::{read_header, read_huffman_tables, visit_scans},
    transfer::{JPEG_BASELINE, JPEG_EXTENDED, JPEG_EXTENDED_ARITHMETIC},
    RgbImage,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn run(tool: &str, args: &[&str], input: &[u8]) -> Vec<u8> {
    let mut child = Command::new(tool)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    out.stdout
}

fn image(bits: u8) -> RgbImage {
    let mask = (1u16 << bits) - 1;
    RgbImage::from_data(
        37,
        25,
        (0..37 * 25u32)
            .map(|i| [83, 237, 719].map(|n| ((n * i + i * i) as u16) & mask))
            .collect(),
    )
    .unwrap()
}

#[test]
fn mixed_selectors_and_restarts() {
    let interop = std::env::var_os("DICOS_INTEROP").is_some();
    let tables = ComponentHuffman {
        selectors: vec![(3, 1), (0, 2), (3, 2)],
        ..Default::default()
    };
    for bits in [8, 12] {
        let rgb = image(bits);
        let mut options = DctOptions::new(bits, 89);
        let source = options
            .encode_rgb(&rgb, JPEG_EXTENDED, Color::Ycbcr420)
            .unwrap();
        let header = read_header(&source).unwrap();
        let planes = read_coefficients(&source).unwrap();
        let expected = interop.then(|| run("djpeg", &["-strict"], &source));
        options.huffman_tables = Some(tables.clone());
        options.restart_interval = 3;
        let pixels = options
            .encode_rgb(&rgb, JPEG_EXTENDED, Color::Ycbcr420)
            .unwrap();
        assert_eq!(read_header(&pixels).unwrap().marker, 0xc1);
        assert!(read_coefficients(&pixels).unwrap() == planes);
        for coding in [Sequential, Spectral, Progressive] {
            let bytes = coding
                .write_with_huffman_tables(&header, &planes, None, 3, &tables)
                .unwrap();
            if coding == Sequential {
                assert_eq!(read_header(&bytes).unwrap().marker, 0xc1);
            }
            let dht = read_huffman_tables(&bytes).unwrap();
            assert_eq!(dht.dc.map(|x| x.is_some()), [true, false, false, true]);
            assert_eq!(dht.ac.map(|x| x.is_some()), [false, true, true, false]);
            visit_scans(&bytes, |scan| {
                assert_eq!(scan.restart_interval, 3);
                for c in scan.components() {
                    let i = planes.iter().position(|p| p.id == c.id).unwrap();
                    let (dc, ac) = tables.selectors[i];
                    assert_eq!(
                        c.dc_table,
                        if scan.spectral_start == 0 && scan.approximation_high == 0 {
                            dc
                        } else {
                            0
                        }
                    );
                    assert_eq!(c.ac_table, if scan.spectral_end != 0 { ac } else { 0 });
                }
            })
            .unwrap();
            assert!(
                read_coefficients(&bytes).unwrap() == planes,
                "{bits} {coding:?}"
            );
            if let Some(reference) = &expected {
                assert!(
                    run("djpeg", &["-strict"], &bytes) == *reference,
                    "{bits} {coding:?}"
                );
            }
        }
    }
}

#[test]
fn reuse_cjpeg_tables() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let rgb = image(8);
    let mut ppm = b"P6\n37 25\n255\n".to_vec();
    ppm.extend(rgb.data().iter().flatten().map(|&v| v as u8));
    let source = run("cjpeg", &["-quality", "89"], &ppm);
    let parsed = read_huffman_tables(&source).unwrap();
    let tables = ComponentHuffman {
        selectors: vec![(0, 0), (1, 1), (1, 1)],
        optimize_per_scan: false,
        dc: parsed.dc.map(|slot| slot.map(HuffmanDefinition::from)),
        ac: parsed.ac.map(|slot| slot.map(HuffmanDefinition::from)),
    };
    let mut options = DctOptions::new(8, 89);
    let reference = options
        .encode_rgb(&rgb, JPEG_BASELINE, Color::Ycbcr420)
        .unwrap();
    options.huffman_tables = Some(tables);
    let bytes = options
        .encode_rgb(&rgb, JPEG_BASELINE, Color::Ycbcr420)
        .unwrap();
    assert_eq!(read_header(&bytes).unwrap().marker, 0xc0);
    assert_eq!(read_huffman_tables(&bytes).unwrap(), parsed);
    let progressive = options
        .encode_rgb(
            &rgb,
            dicos::transfer::JPEG_FULL_PROGRESSION,
            Color::Ycbcr420,
        )
        .unwrap();
    assert_eq!(read_huffman_tables(&progressive).unwrap(), parsed);
    assert!(run("djpeg", &["-strict"], &progressive) == run("djpeg", &["-strict"], &reference));
    assert!(run("djpeg", &["-strict"], &bytes) == run("djpeg", &["-strict"], &reference));
}

#[test]
fn invalid_assignments() {
    let rgb = image(8);
    let mut options = DctOptions::new(8, 89);
    for selectors in [
        vec![(0, 0); 2],
        vec![(0, 0); 4],
        vec![(4, 0); 3],
        vec![(0, 4); 3],
    ] {
        options.huffman_tables = Some(ComponentHuffman {
            selectors,
            ..Default::default()
        });
        assert!(options.encode_rgb(&rgb, JPEG_EXTENDED, Color::Rgb).is_err());
    }
    options.huffman_tables = Some(ComponentHuffman {
        selectors: vec![(2, 0); 3],
        ..Default::default()
    });
    for uid in [JPEG_BASELINE, JPEG_EXTENDED_ARITHMETIC] {
        assert!(options.encode_rgb(&rgb, uid, Color::Rgb).is_err());
    }
    let mut tables = ComponentHuffman::default();
    let mut counts = [0; 16];
    counts[0] = 1;
    tables.dc[0] = Some(HuffmanDefinition {
        counts,
        symbols: vec![0],
    });
    options.huffman_tables = Some(tables);
    assert!(options.encode_rgb(&rgb, JPEG_BASELINE, Color::Rgb).is_err());
}

#[test]
fn optimized_tables_and_entropy_match_cjpeg() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    for bits in [8, 12] {
        let mut pgm = format!("P5\n64 40\n{}\n", (1 << bits) - 1).into_bytes();
        for i in 0..64 * 40u32 {
            let value = ((i * i + 113 * i) % (1 << bits)) as u16;
            if bits == 8 {
                pgm.push(value as u8);
            } else {
                pgm.extend(value.to_be_bytes());
            }
        }
        let reference = run(
            "cjpeg",
            &[
                "-precision",
                &bits.to_string(),
                "-optimize",
                "-restart",
                "5B",
            ],
            &pgm,
        );
        let bytes = Sequential
            .write_with_options(
                &read_header(&reference).unwrap(),
                &read_coefficients(&reference).unwrap(),
                None,
                5,
            )
            .unwrap();
        assert_eq!(
            read_huffman_tables(&bytes).unwrap(),
            read_huffman_tables(&reference).unwrap()
        );
        let entropy = |frame: &[u8]| {
            let mut data = Vec::new();
            visit_scans(frame, |scan| data.extend_from_slice(scan.entropy)).unwrap();
            data
        };
        assert_eq!(entropy(&bytes), entropy(&reference));
    }
}

#[test]
fn progressive_per_scan_tables() {
    use dicos::jpeg_markers::visit_huffman_tables;
    let tables = ComponentHuffman {
        selectors: vec![(3, 1), (0, 2), (3, 2)],
        optimize_per_scan: true,
        ..Default::default()
    };
    for bits in [8, 12] {
        let source = DctOptions::new(bits, 89)
            .encode_rgb(&image(bits), JPEG_EXTENDED, Color::Ycbcr420)
            .unwrap();
        let header = read_header(&source).unwrap();
        let planes = read_coefficients(&source).unwrap();
        let bytes = Progressive
            .write_with_huffman_tables(&header, &planes, None, 3, &tables)
            .unwrap();
        let mut definitions = Vec::new();
        visit_huffman_tables(&bytes, |scan, table| {
            definitions.push((scan, table.ac, table.slot));
        })
        .unwrap();
        // Each component's third scan refines DC using raw bits.
        let mut expected = Vec::new();
        for (i, &(dc, ac)) in tables.selectors.iter().enumerate() {
            expected.extend([
                (4 * i, false, dc),
                (4 * i + 1, true, ac),
                (4 * i + 3, true, ac),
            ]);
        }
        assert_eq!(definitions, expected);
        assert!(read_coefficients(&bytes).unwrap() == planes);
        if std::env::var_os("DICOS_INTEROP").is_some() {
            assert!(run("djpeg", &["-strict"], &bytes) == run("djpeg", &["-strict"], &source));
        }
    }
}
