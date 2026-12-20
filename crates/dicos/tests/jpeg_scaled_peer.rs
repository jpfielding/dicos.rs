#![cfg(feature = "jpeg-extended")]
use dicos::{
    img::Image,
    jpeg_extended::{CmykColor, DctDecodeOptions, DctOptions},
    transfer::JPEG_EXTENDED,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn scaled_pair_and_ink_skips() {
    let (w, h) = (27, 163);
    for bits in [8, 12] {
        let max = (1u16 << bits) - 1;
        let enc = DctOptions::new(bits, 100);
        let inks = Image::from_data(
            w,
            h,
            (0..w * h)
                .map(|i| {
                    let [c, m, y] = [13, 37, 79].map(|k| (i * k) as u16 & max);
                    [c, m, y, 0]
                })
                .collect(),
        )
        .unwrap();
        let pair = Image::from_data(
            w,
            h,
            inks.data().iter().map(|&[c, m, _, _]| [c, m]).collect(),
        )
        .unwrap();
        let bytes = enc.encode_pair(&pair, JPEG_EXTENDED).unwrap();
        for scale_eighths in [4, 8, 12] {
            let opts = DctDecodeOptions {
                scale_eighths,
                ..Default::default()
            };
            let all = opts.decode_pair(&bytes, w, h).unwrap();
            let end = all.height() - 5;
            for rows in [0..end, 3..end, 3..all.height()] {
                let kept = opts
                    .decode_pair_skip_rows(&bytes, w, h, rows.clone())
                    .unwrap();
                for (i, j) in (0..all.height()).filter(|y| !rows.contains(y)).enumerate() {
                    assert_eq!(kept.row(i as u32), all.row(j));
                }
            }
            for color in [CmykColor::Cmyk, CmykColor::Ycck420] {
                let bytes = enc.encode_cmyk(&inks, JPEG_EXTENDED, color).unwrap();
                let full = opts.decode_cmyk(&bytes, w, h).unwrap();
                let kept = opts.decode_cmyk_skip_rows(&bytes, w, h, 3..end).unwrap();
                assert_eq!(kept.height(), 8);
                for (i, j) in (0..3).chain(end..full.height()).enumerate() {
                    assert_eq!(kept.row(i as u32), full.row(j));
                }
                if std::env::var_os("DICOS_INTEROP").is_some() {
                    let mut child = Command::new("djpeg")
                        .args([
                            "-strict",
                            "-scale",
                            &format!("{scale_eighths}/8"),
                            "-skip",
                            &format!("3,{}", end - 1),
                        ])
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .spawn()
                        .unwrap();
                    child.stdin.take().unwrap().write_all(&bytes).unwrap();
                    let out = child.wait_with_output().unwrap();
                    assert!(out.status.success());
                    let header = format!("P6\n{} 8\n{max}\n", kept.width());
                    let raw = out.stdout.strip_prefix(header.as_bytes()).unwrap();
                    let step = if bits == 8 { 1 } else { 2 };
                    assert_eq!(raw.len(), kept.data().len() * 3 * step);
                    // With no black ink, djpeg emits complemented C/M/Y.
                    for (ink, pixel) in kept.data().iter().zip(raw.chunks_exact(3 * step)) {
                        assert_eq!(ink[3], 0);
                        for (&v, channel) in ink[..3].iter().zip(pixel.chunks_exact(step)) {
                            let rgb = if step == 1 {
                                u16::from(channel[0])
                            } else {
                                u16::from_be_bytes([channel[0], channel[1]])
                            };
                            assert!(max - v == rgb, "{bits} {scale_eighths} {color:?}");
                        }
                    }
                }
            }
        }
    }
}
