#![cfg(feature = "jpeg-extended")]
use dicos::{
    img::Image,
    jpeg_extended::{read_coefficients, Color, DctOptions, ScanSpec},
    jpeg_markers::{read_header, visit_markers, visit_scans},
    transfer::{JPEG_BASELINE, JPEG_EXTENDED, JPEG_EXTENDED_ARITHMETIC},
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn scan(ids: &[usize]) -> ScanSpec {
    ScanSpec {
        spectral_end: 63,
        ..ScanSpec::dc(ids.to_vec(), 0, 0)
    }
}
fn metadata(data: &[u8]) -> Vec<(u8, Vec<u8>)> {
    let mut markers = vec![];
    visit_markers(data, |code, b| markers.push((code, b.to_vec()))).unwrap();
    markers
}
fn djpeg(data: &[u8]) -> Vec<u8> {
    let mut child = Command::new("djpeg")
        .arg("-strict")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(data).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    out.stdout
}
#[test]
fn sequential_schedules_keep_coefficients_and_metadata() {
    for (uid, marker, bits) in [
        (JPEG_BASELINE, 0xc0, 8),
        (JPEG_EXTENDED, 0xc1, 8),
        (JPEG_EXTENDED, 0xc1, 12),
        (JPEG_EXTENDED_ARITHMETIC, 0xc9, 8),
        (JPEG_EXTENDED_ARITHMETIC, 0xc9, 12),
    ] {
        let image = Image::from_data(
            41,
            33,
            (0..41 * 33u32)
                .map(|i| [11, 53, 101].map(|k| (i * k) as u16 & ((1 << bits) - 1)))
                .collect(),
        )
        .unwrap();
        for color in [Color::Rgb, Color::Ycbcr420] {
            let mut opts = DctOptions::new(bits, 90);
            opts.restart_interval = 3;
            let original = opts.encode_rgb(&image, uid, color).unwrap();
            for scans in [
                vec![scan(&[2]), scan(&[0, 1])],
                vec![scan(&[0]), scan(&[1]), scan(&[2])],
            ] {
                opts.scans = Some(scans.clone());
                let bytes = opts.encode_rgb(&image, uid, color).unwrap();
                let header = read_header(&bytes).unwrap();
                assert_eq!(header.marker, marker);
                let mut actual = vec![];
                visit_scans(&bytes, |s| {
                    assert_eq!(s.restart_interval, 3);
                    actual.push(
                        s.components()
                            .map(|sel| {
                                header
                                    .components
                                    .iter()
                                    .position(|c| c.id == sel.id)
                                    .unwrap()
                            })
                            .collect::<Vec<_>>(),
                    );
                })
                .unwrap();
                assert_eq!(
                    actual,
                    scans.into_iter().map(|s| s.components).collect::<Vec<_>>()
                );
                assert_eq!(metadata(&bytes), metadata(&original));
                assert_eq!(
                    read_coefficients(&bytes).unwrap(),
                    read_coefficients(&original).unwrap()
                );
                if std::env::var_os("DICOS_INTEROP").is_some() {
                    assert!(djpeg(&bytes) == djpeg(&original), "{uid} {bits}");
                }
            }
        }
    }
}

#[test]
fn sequential_rejects_bad_schedules() {
    let mut opts = DctOptions::new(8, 80);
    let pair = Image::new(8, 8, [0, 1]);
    for scans in [
        vec![],
        vec![scan(&[0])],
        vec![scan(&[0, 1]), scan(&[1])],
        vec![scan(&[0, 2])],
        vec![ScanSpec::dc(vec![0, 1], 0, 0)],
    ] {
        opts.scans = Some(scans);
        assert!(opts.encode_pair(&pair, JPEG_EXTENDED).is_err());
    }
}

#[test]
fn restart_rows_follow_each_scans_sampling() {
    use dicos::{
        jpeg_extended::{CoefficientCoding, DctTransformOptions},
        transfer::{JPEG_FULL_PROGRESSION, JPEG_FULL_PROGRESSION_ARITHMETIC},
    };
    let image = Image::from_data(
        41,
        49,
        (0..41 * 49u32)
            .map(|i| [11, 53, 101].map(|k| (i * k) as u16 & 255))
            .collect(),
    )
    .unwrap();
    let mut opts = DctOptions::new(8, 90);
    let original = opts
        .encode_rgb(&image, JPEG_BASELINE, Color::Ycbcr420)
        .unwrap();
    let expected = read_coefficients(&original).unwrap();
    let verify = |data: &[u8]| {
        let mut intervals = vec![];
        visit_scans(data, |s| {
            let ids = s.components().map(|c| c.id).collect::<Vec<_>>();
            assert_eq!(s.restart_interval, if ids == [1] { 12 } else { 6 });
            intervals.push(s.restart_interval);
        })
        .unwrap();
        assert!(intervals.contains(&12) && intervals.contains(&6));
        assert_eq!(read_coefficients(data).unwrap(), expected);
        if std::env::var_os("DICOS_INTEROP").is_some() {
            assert_eq!(djpeg(data), djpeg(&original));
        }
    };
    opts.restart_rows = 2;
    for uid in [JPEG_FULL_PROGRESSION, JPEG_FULL_PROGRESSION_ARITHMETIC] {
        verify(&opts.encode_rgb(&image, uid, Color::Ycbcr420).unwrap());
    }
    opts.scans = Some(vec![scan(&[0]), scan(&[1]), scan(&[2])]);
    for uid in [JPEG_BASELINE, JPEG_EXTENDED_ARITHMETIC] {
        verify(&opts.encode_rgb(&image, uid, Color::Ycbcr420).unwrap());
    }
    let mut transform = DctTransformOptions {
        coding: CoefficientCoding::Progressive,
        restart_rows: 2,
        ..Default::default()
    };
    verify(&transform.apply(&original).unwrap());
    transform.restart_interval = 1;
    assert!(transform.apply(&original).is_err());
    opts.restart_interval = 1;
    assert!(opts
        .encode_rgb(&image, JPEG_BASELINE, Color::Ycbcr420)
        .is_err());
    if std::env::var_os("DICOS_INTEROP").is_some() {
        let mut child = Command::new("jpegtran")
            .args(["-restart", "2", "-progressive"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(&original).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        verify(&output.stdout);
    }
}
