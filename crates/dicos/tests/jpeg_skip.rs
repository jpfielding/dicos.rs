#![cfg(feature = "jpeg-extended")]
use dicos::{
    img::Image,
    jpeg_extended::{Color, DctDecodeOptions, DctOptions},
    transfer::JPEG_EXTENDED,
};

#[test]
fn skip_scaled_rows() {
    let (w, h) = (65, 53);
    for bits in [8, 12] {
        let enc = DctOptions::new(bits, 93);
        let rgb = Image::from_data(
            w,
            h,
            (0..w * h)
                .map(|i| [13, 37, 71].map(|k| ((k * i) % (1 << bits)) as u16))
                .collect(),
        )
        .unwrap();
        let gray = Image::from_data(w, h, rgb.data().iter().map(|p| p[0]).collect()).unwrap();
        let bytes = enc
            .encode_rgb(&rgb, JPEG_EXTENDED, Color::Ycbcr420)
            .unwrap();
        let mono = enc.encode_gray(&gray, JPEG_EXTENDED).unwrap();
        for scale_eighths in [4, 8, 13] {
            let opts = DctDecodeOptions {
                scale_eighths,
                ..Default::default()
            };
            let full = opts.decode_rgb(&bytes, w, h).unwrap();
            let luma = opts.decode_luma(&bytes, w, h).unwrap();
            let gray = opts.decode_gray(&mono, w, h).unwrap();
            let height = full.height();
            for rows in [0..4, 3..8, height - 5..height, 2..2] {
                let remaining = (0..height).filter(|y| !rows.contains(y));
                let rgb = opts
                    .decode_rgb_skip_rows(&bytes, w, h, rows.clone())
                    .unwrap();
                let y = opts
                    .decode_luma_skip_rows(&bytes, w, h, rows.clone())
                    .unwrap();
                let g = opts
                    .decode_gray_skip_rows(&mono, w, h, rows.clone())
                    .unwrap();
                assert_eq!(rgb.height() as usize, remaining.clone().count());
                for (i, j) in remaining.enumerate() {
                    assert_eq!(rgb.row(i as u32), full.row(j));
                    assert_eq!(y.row(i as u32), luma.row(j));
                    assert_eq!(g.row(i as u32), gray.row(j));
                }
                if bits == 8 && rows == (3..8) && std::env::var_os("DICOS_INTEROP").is_some() {
                    check_djpeg(&mono, scale_eighths, "3,7", &g);
                }
            }
            for bad in [0..height, height..0, 1..u32::MAX] {
                assert!(opts.decode_gray_skip_rows(&mono, w, h, bad).is_err());
            }
        }
    }
}

fn check_djpeg(data: &[u8], scale: u8, skip: &str, image: &Image<u16>) {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let mut child = Command::new("djpeg")
        .args([
            "-strict",
            "-grayscale",
            "-scale",
            &format!("{scale}/8"),
            "-skip",
            skip,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(data).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let header = format!("P5\n{} {}\n255\n", image.width(), image.height());
    let raw = out.stdout.strip_prefix(header.as_bytes()).unwrap();
    // The 13x13 scaled IDCT can round one unit differently from djpeg.
    let tolerance = u16::from(scale == 13);
    assert_eq!(raw.len(), image.data().len());
    assert!(raw
        .iter()
        .zip(image.data())
        .all(|(&x, &y)| u16::from(x).abs_diff(y) <= tolerance));
}

#[test]
fn interior_skip_preserves_chroma_neighbors_and_source_limits() {
    use dicos::transfer::JPEG_FULL_PROGRESSION_ARITHMETIC;
    let (w, h) = (37, 517);
    for (bits, uid) in [(8, JPEG_EXTENDED), (12, JPEG_FULL_PROGRESSION_ARITHMETIC)] {
        let source = Image::from_data(
            w,
            h,
            (0..w * h)
                .map(|i| [7, 91, 57].map(|k| ((i * k + i / w * 19) % (1 << bits)) as u16))
                .collect(),
        )
        .unwrap();
        let mut enc = DctOptions::new(bits, 87);
        enc.restart_interval = 5;
        let bytes = enc.encode_rgb(&source, uid, Color::Ycbcr420).unwrap();
        for scale_eighths in 1..=16 {
            let opts = DctDecodeOptions {
                scale_eighths,
                ..Default::default()
            };
            let full = opts.decode_rgb(&bytes, w, h).unwrap();
            let luma = opts.decode_luma(&bytes, w, h).unwrap();
            // Leave partial iMCUs on both sides of the gap.
            let rows = 19..full.height() - 23;
            let rgb = opts
                .decode_rgb_skip_rows(&bytes, w, h, rows.clone())
                .unwrap();
            let gray = opts
                .decode_luma_skip_rows(&bytes, w, h, rows.clone())
                .unwrap();
            assert_eq!((rgb.height(), gray.height()), (42, 42));
            for (i, y) in (0..rows.start).chain(rows.end..full.height()).enumerate() {
                assert_eq!(
                    rgb.row(i as u32),
                    full.row(y),
                    "{bits} bits, scale {scale_eighths}, row {y}"
                );
                assert_eq!(gray.row(i as u32), luma.row(y));
            }
            if bits == 8 && scale_eighths == 8 && std::env::var_os("DICOS_INTEROP").is_some() {
                check_djpeg(
                    &bytes,
                    scale_eighths,
                    &format!("19,{}", rows.end - 1),
                    &gray,
                );
            }
            for limited in [
                DctDecodeOptions {
                    max_pixels: u64::from(w * h) - 1,
                    ..opts
                },
                DctDecodeOptions {
                    max_blocks: 100,
                    ..opts
                },
            ] {
                assert!(limited
                    .decode_rgb_skip_rows(&bytes, w, h, rows.clone())
                    .is_err());
            }
            if uid == JPEG_FULL_PROGRESSION_ARITHMETIC {
                let limited = DctDecodeOptions {
                    max_scans: 1,
                    ..opts
                };
                assert!(limited.decode_luma_skip_rows(&bytes, w, h, rows).is_err());
            }
        }
    }
}
