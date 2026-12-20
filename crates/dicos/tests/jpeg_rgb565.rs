#![cfg(feature = "jpeg-extended")]
use dicos::{
    img::Image,
    jpeg_extended::{Color, DctDecodeOptions, DctOptions, Rgb565Dither},
    transfer::JPEG_EXTENDED,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn rgb565() {
    let encoder = DctOptions::new(8, 95);
    let opts = DctDecodeOptions::default();
    let gray = Image::from_data(19, 13, (0..247).collect()).unwrap();
    let rgb = Image::from_data(
        19,
        13,
        (0..247).map(|i| [i, 255 - i, i * 7 % 256]).collect(),
    )
    .unwrap();
    for (bytes, mono) in [
        (encoder.encode_gray(&gray, JPEG_EXTENDED).unwrap(), true),
        (
            encoder.encode_rgb(&rgb, JPEG_EXTENDED, Color::Rgb).unwrap(),
            false,
        ),
        (
            encoder
                .encode_rgb(&rgb, JPEG_EXTENDED, Color::Ycbcr420)
                .unwrap(),
            false,
        ),
    ] {
        let pixels = if mono {
            opts.decode_gray(&bytes, 19, 13)
                .unwrap()
                .data()
                .iter()
                .map(|&x| [x; 3])
                .collect::<Vec<_>>()
        } else {
            opts.decode_rgb(&bytes, 19, 13).unwrap().data().to_vec()
        };
        for (mode, name) in [
            (Rgb565Dither::None, "none"),
            (Rgb565Dither::Ordered, "ordered"),
        ] {
            let result = opts.decode_rgb565(&bytes, 19, 13, mode).unwrap();
            let [r, g, b] = pixels[0];
            let d = if mode == Rgb565Dither::Ordered { 10 } else { 0 };
            assert_eq!(
                result.data()[0],
                ((r + d).min(255) & 248) << 8
                    | ((g + if mono { d } else { d / 2 }).min(255) & 252) << 3
                    | (b + d).min(255) >> 3
            );
            if std::env::var_os("DICOS_INTEROP").is_some() {
                let mut child = Command::new("djpeg")
                    .args(["-rgb565", "-dither", name])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap();
                child.stdin.take().unwrap().write_all(&bytes).unwrap();
                let out = child.wait_with_output().unwrap();
                assert!(out.status.success());
                let raw = out.stdout.strip_prefix(b"P6\n19 13\n255\n").unwrap();
                assert_eq!(raw.len(), 247 * 3);
                for (i, &p) in result.data().iter().enumerate() {
                    assert_eq!(
                        [(p >> 8) as u8 & 248, (p >> 3) as u8 & 252, (p << 3) as u8],
                        raw[i * 3..i * 3 + 3],
                        "{name} pixel {i} mono {mono}"
                    );
                }
            }
        }
    }
    let twelve = DctOptions::new(12, 95)
        .encode_gray(&gray, JPEG_EXTENDED)
        .unwrap();
    assert!(opts
        .decode_rgb565(&twelve, 19, 13, Rgb565Dither::None)
        .is_err());
}

#[test]
fn tiled_rgb565_preserves_dither_phase() {
    use dicos::jpeg_extended::DctRegion;
    let pixels = (0..107 * 73u32).map(|i| [17, 41, 73].map(|k| ((k * i + i * i) % 256) as u16));
    let image = Image::from_data(107, 73, pixels.collect()).unwrap();
    let data = DctOptions::new(8, 91)
        .encode_rgb(&image, JPEG_EXTENDED, Color::Ycbcr420)
        .unwrap();
    for scale_eighths in [4, 8, 11] {
        let opts = DctDecodeOptions {
            scale_eighths,
            ..Default::default()
        };
        let full = opts
            .decode_rgb565(&data, 107, 73, Rgb565Dither::Ordered)
            .unwrap();
        for x in [5, 22] {
            let region = DctRegion {
                x,
                y: 9,
                width: 17,
                height: 13,
            };
            let tile = opts
                .decode_rgb565_region(&data, 107, 73, region, Rgb565Dither::Ordered)
                .unwrap();
            for (y, row) in tile.data().chunks_exact(17).enumerate() {
                let offset = (y + 9) * full.width() as usize + x as usize;
                assert_eq!(row, &full.data()[offset..offset + 17]);
            }
        }
    }
}
