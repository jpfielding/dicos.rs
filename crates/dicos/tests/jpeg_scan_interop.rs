#![cfg(feature = "jpeg-extended")]

use dicos::{
    codec_registry::decode_frame,
    jpeg_extended::{DctOptions, ScanSpec},
    jpeg_markers::visit_scans,
    transfer::{JPEG_FULL_PROGRESSION, JPEG_FULL_PROGRESSION_ARITHMETIC},
    GrayImage,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn custom_progressive_scans_match_libjpeg_turbo() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let script = vec![
        ScanSpec::dc(vec![0], 0, 1),
        ScanSpec::ac(0, 1, 9, 0, 2),
        ScanSpec::ac(0, 10, 63, 0, 1),
        ScanSpec::dc(vec![0], 1, 0),
        ScanSpec::ac(0, 1, 9, 2, 1),
        ScanSpec::ac(0, 1, 63, 1, 0),
    ];
    for bits in [8, 12] {
        let max = (1u16 << bits) - 1;
        let samples = (0..39 * 27u32)
            .map(|i| ((i * 137 + i * i * 5) as u16) & max)
            .collect();
        let image = GrayImage::from_data(39, 27, samples).unwrap();
        let mut opts = DctOptions::new(bits, 89);
        opts.restart_interval = 3;
        opts.scans = Some(script.clone());
        for uid in [JPEG_FULL_PROGRESSION, JPEG_FULL_PROGRESSION_ARITHMETIC] {
            let bytes = opts.encode_gray(&image, uid).unwrap();
            let mut expected = script.iter();
            visit_scans(&bytes, |scan| {
                let spec = expected.next().unwrap();
                assert_eq!(scan.spectral_start, spec.spectral_start);
                assert_eq!(scan.spectral_end, spec.spectral_end);
                assert_eq!(scan.approximation_high, spec.approx_high);
                assert_eq!(scan.approximation_low, spec.approx_low);
                assert_eq!(scan.restart_interval, 3);
                assert!(scan.entropy.windows(2).any(|w| w == [255, 208]));
            })
            .unwrap();
            assert!(expected.next().is_none());
            let mut child = Command::new("djpeg")
                .args(["-strict", "-dct", "int"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(&bytes).unwrap();
            let reference = child.wait_with_output().unwrap();
            assert!(
                reference.status.success(),
                "{uid} {bits}: {}",
                String::from_utf8_lossy(&reference.stderr)
            );
            let pixels = decode_frame(&bytes, 39, 27, uid).unwrap();
            let mut pgm = format!("P5\n39 27\n{max}\n").into_bytes();
            for value in pixels {
                if bits == 8 {
                    pgm.push(u8::try_from(value).unwrap());
                } else {
                    pgm.extend(value.to_be_bytes());
                }
            }
            assert!(
                pgm == reference.stdout,
                "{uid} {bits}-bit progressive samples differ"
            );
        }
    }
}

#[test]
fn inspect_cjpeg_progressive_huffman_tables() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    use dicos::jpeg_markers::{read_huffman_tables, visit_huffman_tables};
    let mut child = Command::new("cjpeg")
        .args(["-progressive", "-optimize"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(b"P5\n32 32\n255\n").unwrap();
    let pixels: Vec<_> = (0..1024).map(|i| (i * 97 + i * i) as u8).collect();
    input.write_all(&pixels).unwrap();
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let first = read_huffman_tables(&output.stdout).unwrap();
    assert!(first.dc[0].is_some() && first.ac[0].is_none());
    let mut ac_scans = Vec::new();
    visit_huffman_tables(&output.stdout, |scan, table| {
        assert_eq!(table.slot, 0);
        if table.ac {
            ac_scans.push(scan);
        } else {
            assert_eq!(scan, 0);
            assert_eq!(Some(table), first.dc[0]);
        }
    })
    .unwrap();
    // libjpeg's grayscale script has six scans. The DC refinement at
    // index four sends raw bits and therefore needs no new table.
    assert_eq!(ac_scans, [1, 2, 3, 5]);
}
