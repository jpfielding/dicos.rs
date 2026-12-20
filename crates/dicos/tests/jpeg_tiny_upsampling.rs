#![cfg(feature = "jpeg-extended")]

use dicos::{
    img::Image,
    jpeg_extended::{Color, DctDecodeOptions, DctMethod, DctOptions},
    transfer::JPEG_EXTENDED,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn fancy_sampling_matches_djpeg_on_narrow_planes() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    for bits in [8, 12] {
        for color in [Color::Ycbcr440, Color::Ycbcr420, Color::Ycbcr422] {
            for (w, h) in [(1, 9), (3, 7), (5, 1), (5, 3), (7, 5), (17, 19)] {
                let image = Image::from_data(
                    w,
                    h,
                    (0..w * h)
                        .map(|i: u32| {
                            [73, 137, 231]
                                .map(|k| ((i * k + 3 * k + i * i * 17) % (1 << bits)) as u16)
                        })
                        .collect(),
                )
                .unwrap();
                let data = DctOptions::new(bits, 92)
                    .encode_rgb(&image, JPEG_EXTENDED, color)
                    .unwrap();
                for (method, name) in [(DctMethod::Fast, "fast"), (DctMethod::Integer, "int")] {
                    let actual = DctDecodeOptions {
                        method,
                        ..Default::default()
                    }
                    .decode_rgb(&data, w, h)
                    .unwrap();
                    let mut child = Command::new("djpeg")
                        .env("JSIMD_FORCENONE", "1")
                        .args(["-strict", "-dct", name, "-pnm"])
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .spawn()
                        .unwrap();
                    child.stdin.take().unwrap().write_all(&data).unwrap();
                    let output = child.wait_with_output().unwrap();
                    assert!(output.status.success());
                    let header = format!("P6\n{w} {h}\n{}\n", (1 << bits) - 1);
                    let raw = output.stdout.strip_prefix(header.as_bytes()).unwrap();
                    let stride = if bits == 8 { 1 } else { 2 };
                    assert_eq!(raw.len(), actual.data().len() * 3 * stride);
                    for (i, (v, &ours)) in raw
                        .chunks_exact(stride)
                        .zip(actual.data().as_flattened())
                        .enumerate()
                    {
                        let expected = if bits == 8 {
                            u16::from(v[0])
                        } else {
                            u16::from_be_bytes([v[0], v[1]])
                        };
                        assert_eq!(ours, expected, "{color:?} {bits} {name} {w}x{h} sample {i}");
                    }
                }
            }
        }
    }
}
