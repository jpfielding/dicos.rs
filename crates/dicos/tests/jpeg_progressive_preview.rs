#![cfg(feature = "jpeg-extended")]

use dicos::{
    img::Image,
    jpeg_extended::{progressive_preview, read_coefficients, Color, DctOptions, ScanSpec},
    jpeg_markers::visit_scans,
    transfer::{
        JPEG_EXTENDED, JPEG_FULL_PROGRESSION, JPEG_FULL_PROGRESSION_ARITHMETIC,
        JPEG_SPECTRAL_SELECTION,
    },
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn peer(tool: &str, args: &[&str], data: &[u8]) -> Vec<u8> {
    let mut child = Command::new(tool)
        .arg("-strict")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(data).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{tool} failed");
    output.stdout
}

#[test]
fn each_preview_has_the_transmitted_coefficient_bits() {
    for bits in [8, 12] {
        let samples = (0..19 * 13u32)
            .map(|i| ((i * 137 + i * i * 5) as u16) & ((1 << bits) - 1))
            .collect();
        let image = Image::from_data(19, 13, samples).unwrap();
        let mut opts = DctOptions::new(bits, 89);
        opts.restart_interval = 2;
        let sequential = opts.encode_gray(&image, JPEG_EXTENDED).unwrap();
        assert!(progressive_preview(&sequential, 1).is_err());
        opts.scans = Some(vec![
            ScanSpec::dc(vec![0], 0, 1),
            ScanSpec::ac(0, 1, 63, 0, 1),
            ScanSpec::dc(vec![0], 1, 0),
            ScanSpec::ac(0, 1, 63, 1, 0),
        ]);
        for uid in [JPEG_FULL_PROGRESSION, JPEG_FULL_PROGRESSION_ARITHMETIC] {
            let frame = opts.encode_gray(&image, uid).unwrap();
            for n in [0, 5, usize::MAX] {
                assert!(progressive_preview(&frame, n).is_err());
            }
            for n in 1..=4 {
                let preview = progressive_preview(&frame, n).unwrap();
                assert!(preview.ends_with(&[0xff, 0xd9]));
                assert!(frame.starts_with(&preview[..preview.len() - 2]));
                let mut count = 0;
                visit_scans(&preview, |_| count += 1).unwrap();
                assert_eq!(count, n);
                let mut expected = read_coefficients(&sequential).unwrap();
                for block in &mut expected[0].blocks {
                    // DC uses arithmetic shifts. AC truncates magnitude toward zero.
                    if n < 3 {
                        block[0] &= !1;
                    }
                    for ac in &mut block[1..] {
                        *ac = match n {
                            1 => 0,
                            2 | 3 => *ac / 2 * 2,
                            _ => *ac,
                        };
                    }
                }
                assert_eq!(read_coefficients(&preview).unwrap(), expected);
                if std::env::var_os("DICOS_INTEROP").is_some() {
                    let decoded = peer("djpeg", &[], &preview);
                    let header = format!("P5\n19 13\n{}\n", (1u16 << bits) - 1);
                    assert!(decoded.starts_with(header.as_bytes()));
                    assert_eq!(
                        decoded.len(),
                        header.len() + 19 * 13 * if bits == 8 { 1 } else { 2 }
                    );
                    // libjpeg-turbo can smooth incomplete scans during IDCT.
                    // Compare the actual coefficients before smoothing instead.
                    let rewritten = peer("jpegtran", &["-optimize"], &preview);
                    assert_eq!(read_coefficients(&rewritten).unwrap(), expected);
                }
            }
        }
    }
}

#[test]
fn preview_requires_dc_for_each_component_in_any_order() {
    let mut opts = DctOptions::new(8, 90);
    opts.scans = Some(vec![
        ScanSpec::dc(vec![2], 0, 0),
        ScanSpec::dc(vec![0], 0, 0),
        ScanSpec::dc(vec![1], 0, 0),
        ScanSpec::ac(0, 1, 63, 0, 0),
        ScanSpec::ac(1, 1, 63, 0, 0),
        ScanSpec::ac(2, 1, 63, 0, 0),
    ]);
    let image = Image::new(19, 13, [11, 112, 211]);
    let frame = opts
        .encode_rgb(&image, JPEG_SPECTRAL_SELECTION, Color::Ycbcr420)
        .unwrap();
    assert!(progressive_preview(&frame, 1).is_err());
    assert!(progressive_preview(&frame, 2).is_err());
    let preview = progressive_preview(&frame, 3).unwrap();
    let planes = read_coefficients(&preview).unwrap();
    assert_eq!(planes.len(), 3);
    assert!(planes
        .iter()
        .all(|p| p.blocks.iter().all(|b| b[1..] == [0; 63])));
}
