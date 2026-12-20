#![cfg(feature = "jpeg-extended")]

use dicos::{
    img::Image,
    jpeg_extended::{Color, DctDecodeOptions, DctOptions, PaletteDither, PaletteMode},
    transfer::JPEG_EXTENDED,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn uniform_rgb_palette() {
    for bits in [8, 12] {
        let max = (1u16 << bits) - 1;
        let image = Image::from_data(
            33,
            23,
            (0..33 * 23u32)
                .map(|i| [37, 149, 397].map(|f| ((i * f + i * i) as u16) & max))
                .collect(),
        )
        .unwrap();
        let bytes = DctOptions::new(bits, 94)
            .encode_rgb(&image, JPEG_EXTENDED, Color::Rgb)
            .unwrap();
        for (colors, count) in [(8, 8), (16, 16), (256, 252), (4096, 4096)] {
            if colors > 1 << bits {
                continue;
            }
            for (mode, name) in [
                (PaletteDither::None, "none"),
                (PaletteDither::Ordered, "ordered"),
                (PaletteDither::FloydSteinberg, "fs"),
            ] {
                let output = DctDecodeOptions::default()
                    .decode_indexed(&bytes, 33, 23, PaletteMode::OnePass(colors), mode)
                    .unwrap();
                assert_eq!(output.palette.len(), count);
                assert_eq!(output.palette[0], [0; 3]);
                assert_eq!(output.palette[count - 1], [max; 3]);
                let samples: Vec<_> = output
                    .indices
                    .data()
                    .iter()
                    .flat_map(|&i| output.palette[i as usize])
                    .collect();
                assert_eq!(samples.len(), 33 * 23 * 3);
                if std::env::var_os("DICOS_INTEROP").is_some() {
                    let mut child = Command::new("djpeg")
                        .args([
                            "-strict",
                            "-onepass",
                            "-colors",
                            &colors.to_string(),
                            "-dither",
                            name,
                        ])
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .spawn()
                        .unwrap();
                    child.stdin.take().unwrap().write_all(&bytes).unwrap();
                    let reference = child.wait_with_output().unwrap();
                    assert!(reference.status.success());
                    let header = format!("P6\n33 23\n{max}\n");
                    let raw = reference.stdout.strip_prefix(header.as_bytes()).unwrap();
                    let n = if bits == 8 { 1 } else { 2 };
                    assert_eq!(raw.len(), samples.len() * n);
                    for (i, (&sample, b)) in samples.iter().zip(raw.chunks_exact(n)).enumerate() {
                        let expected = if n == 1 {
                            u16::from(b[0])
                        } else {
                            u16::from_be_bytes([b[0], b[1]])
                        };
                        assert_eq!(sample, expected, "{bits} {colors} {name} at {i}");
                    }
                }
            }
        }
    }
}
