#![cfg(feature = "color-jpeg")]

use dicos::{jpeg_markers, Dataset, GrayImage, JpegBaselineOptions};
use std::{fs, process::Command};

#[test]
fn djpeg_reads_quantizers_comment_and_chunked_icc() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let table = std::array::from_fn(|i| i as u8 + 1);
    let mut opts = JpegBaselineOptions::new(50);
    opts.quant_tables = Some([table, [1; 64]]);
    let mut ds = Dataset::new();
    ds.set_jpeg_baseline_frames_with_options(&[GrayImage::new(9, 7, 42)], &opts)
        .unwrap();
    let frame = ds.pixel_data().unwrap().encapsulated_frame(0).unwrap();
    let marked = jpeg_markers::write_marker(frame, 0xfe, b"interop-comment").unwrap();
    let profile: Vec<_> = (0..131_040).map(|i| (i % 251) as u8).collect();
    let old = jpeg_markers::write_icc_profile(&marked, b"old profile").unwrap();
    let updated = jpeg_markers::replace_icc_profile(&old, Some(&profile)).unwrap();
    assert_eq!(
        jpeg_markers::replace_icc_profile(&updated, None).unwrap(),
        marked
    );
    let dir = std::env::temp_dir().join(format!("dicos-djpeg-markers-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let input = dir.join("frame.jpg");
    let icc = dir.join("profile.icc");
    fs::write(&input, old).unwrap();
    fs::write(&icc, &profile).unwrap();
    let peer = Command::new("jpegtran")
        .args(["-copy", "all", "-icc"])
        .arg(&icc)
        .arg(&input)
        .output()
        .unwrap();
    assert!(peer.status.success(), "{:?}", peer.stderr);
    assert_eq!(
        jpeg_markers::read_icc_profile(&peer.stdout)
            .unwrap()
            .unwrap()
            .as_ref(),
        profile
    );
    fs::remove_file(&icc).unwrap();
    fs::write(&input, updated).unwrap();
    let result = Command::new("djpeg")
        .args(["-verbose", "-verbose", "-icc"])
        .arg(&icc)
        .arg(input)
        .output()
        .unwrap();
    let extracted = fs::read(icc);
    fs::remove_dir_all(dir).unwrap();
    let trace = String::from_utf8_lossy(&result.stderr);
    assert!(result.status.success(), "{trace}");
    assert_eq!(extracted.unwrap(), profile);
    assert!(trace.contains("interop-comment"), "{trace}");
    let values: Vec<_> = trace
        .lines()
        .skip_while(|line| !line.contains("Define Quantization Table 0"))
        .skip(1)
        .take(8)
        .flat_map(str::split_whitespace)
        .map(|s| s.parse::<u8>().unwrap())
        .collect();
    assert_eq!(values, (1..=64).collect::<Vec<_>>());
    assert_eq!(
        result.stdout,
        [b"P5\n9 7\n255\n".as_slice(), &[42; 63]].concat()
    );
}
