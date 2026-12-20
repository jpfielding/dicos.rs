#![cfg(feature = "jpeg-extended")]

use dicos::{
    jpeg_extended::{read_coefficients, CoefficientCoding, ComponentHuffman, ScanSpec},
    jpeg_markers::{read_header, visit_huffman_tables, visit_scans, HuffmanTable, Scan},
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
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{tool}");
    output.stdout
}

fn scans(frame: &[u8]) -> Vec<Scan<'_>> {
    let mut result = vec![];
    visit_scans(frame, |scan| result.push(scan)).unwrap();
    result
}
fn tables(frame: &[u8]) -> Vec<(usize, HuffmanTable<'_>)> {
    let mut result = vec![];
    visit_huffman_tables(frame, |index, table| result.push((index, table))).unwrap();
    result
}

#[test]
fn progressive_runs_match_cjpeg() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    for bits in [8, 12] {
        let max = (1u16 << bits) - 1;
        let mut pgm = format!("P5\n128 48\n{max}\n").into_bytes();
        // Alternate flat stretches with textured blocks and repeated edges
        // whose correction bits can be buffered across multiple blocks.
        for i in 0..128 * 48u32 {
            let x = i % 128;
            let sample = match x / 8 {
                1 | 10 => (i * i + 113 * i) as u16 & max,
                4..=8 if x % 8 < 4 => max,
                _ => max / 3,
            };
            if bits == 8 {
                pgm.push(sample as u8);
            } else {
                pgm.extend(sample.to_be_bytes());
            }
        }
        for restart in [0, 7] {
            let reference = run(
                "cjpeg",
                &[
                    "-progressive",
                    "-precision",
                    &bits.to_string(),
                    "-restart",
                    &format!("{restart}B"),
                ],
                &pgm,
            );
            let expected = scans(&reference);
            let script: Vec<_> = expected
                .iter()
                .map(|s| {
                    if s.spectral_start == 0 {
                        ScanSpec::dc(vec![0], s.approximation_high, s.approximation_low)
                    } else {
                        ScanSpec::ac(
                            0,
                            s.spectral_start,
                            s.spectral_end,
                            s.approximation_high,
                            s.approximation_low,
                        )
                    }
                })
                .collect();
            let planes = read_coefficients(&reference).unwrap();
            let bytes = CoefficientCoding::Progressive
                .write_with_huffman_tables(
                    &read_header(&reference).unwrap(),
                    &planes,
                    Some(&script),
                    restart,
                    &ComponentHuffman {
                        optimize_per_scan: true,
                        ..Default::default()
                    },
                )
                .unwrap();
            assert!(run("djpeg", &["-strict"], &bytes) == run("djpeg", &["-strict"], &reference));
            assert!(read_coefficients(&bytes).unwrap() == planes);
            let encoded_tables = tables(&bytes);
            let reference_tables = tables(&reference);
            assert_eq!(encoded_tables.len(), reference_tables.len());
            for (a, b) in encoded_tables.iter().zip(&reference_tables) {
                assert_eq!(a, b, "{bits} bits, restart {restart}");
            }
            let actual = scans(&bytes);
            assert_eq!(actual.len(), expected.len());
            for (i, (a, b)) in actual.iter().zip(expected).enumerate() {
                assert!(
                    a.entropy == b.entropy,
                    "{bits} bits, restart {restart}, scan {i}, encoded {} vs cjpeg {} bytes",
                    a.entropy.len(),
                    b.entropy.len()
                );
            }
        }
    }
}
