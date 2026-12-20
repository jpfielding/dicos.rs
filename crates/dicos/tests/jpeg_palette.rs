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
fn adaptive_and_gray_match_djpeg() {
    for bits in [8, 12] {
        let max = (1u16 << bits) - 1;
        let encoder = DctOptions::new(bits, 93);
        let pixels =
            (0..37 * 29u32).map(|i| [137, 331, 827].map(|k| ((i * k + i * i) as u16) & max));
        let mono = Image::from_data(37, 29, pixels.clone().map(|v| v[1]).collect()).unwrap();
        let rgb = Image::from_data(37, 29, pixels.collect()).unwrap();
        for (gray, bytes) in [
            (true, encoder.encode_gray(&mono, JPEG_EXTENDED).unwrap()),
            (
                false,
                encoder
                    .encode_rgb(&rgb, JPEG_EXTENDED, Color::Ycbcr420)
                    .unwrap(),
            ),
        ] {
            for (mode, flag) in [
                (PaletteDither::None, "none"),
                (PaletteDither::Ordered, "ordered"),
                (PaletteDither::FloydSteinberg, "fs"),
            ] {
                for count in [
                    if gray { 2 } else { 8 },
                    17,
                    if bits == 8 { 256 } else { 300 },
                ] {
                    let opts = DctDecodeOptions {
                        scale_eighths: if count == 17 { 4 } else { 8 },
                        ..Default::default()
                    };
                    let out = opts
                        .decode_indexed(&bytes, 37, 29, PaletteMode::TwoPass(count), mode)
                        .unwrap();
                    let (w, h) = if count == 17 { (19, 15) } else { (37, 29) };
                    assert_eq!((out.indices.width(), out.indices.height()), (w, h));
                    assert!((2..=count).contains(&out.palette.len()));
                    assert!(out.palette.iter().flatten().all(|&v| v <= max));
                    let mut actual =
                        format!("{}\n{w} {h}\n{max}\n", if gray { "P5" } else { "P6" })
                            .into_bytes();
                    for &index in out.indices.data() {
                        let color = out.palette[index as usize];
                        if gray {
                            assert_eq!(color, [color[0]; 3]);
                        }
                        for &sample in &color[..if gray { 1 } else { 3 }] {
                            if bits == 8 {
                                actual.push(sample as u8)
                            } else {
                                actual.extend(sample.to_be_bytes())
                            }
                        }
                    }
                    if std::env::var_os("DICOS_INTEROP").is_some() {
                        let mut child = Command::new("djpeg")
                            .args([
                                "-strict",
                                "-scale",
                                &format!("{}/8", opts.scale_eighths),
                                "-colors",
                                &count.to_string(),
                                "-dither",
                                flag,
                            ])
                            .stdin(Stdio::piped())
                            .stdout(Stdio::piped())
                            .spawn()
                            .unwrap();
                        child.stdin.take().unwrap().write_all(&bytes).unwrap();
                        let reference = child.wait_with_output().unwrap();
                        assert!(reference.status.success());
                        assert_eq!(actual.len(), reference.stdout.len());
                        let mismatch = actual
                            .iter()
                            .zip(&reference.stdout)
                            .position(|(a, b)| a != b);
                        assert_eq!(
                            mismatch, None,
                            "gray={gray} bits={bits} colors={count} mode={flag}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn invalid_palettes_are_rejected() {
    let bytes = DctOptions::new(8, 90)
        .encode_rgb(&Image::new(9, 7, [83, 18, 127]), JPEG_EXTENDED, Color::Rgb)
        .unwrap();
    let decode =
        |mode| DctDecodeOptions::default().decode_indexed(&bytes, 9, 7, mode, PaletteDither::None);
    for mode in [
        PaletteMode::OnePass(7),
        PaletteMode::TwoPass(257),
        PaletteMode::External(&[]),
        PaletteMode::External(&[[256, 0, 0]]),
        PaletteMode::External(&[[0; 3]; 257]),
    ] {
        assert!(decode(mode).is_err());
    }
    let out = decode(PaletteMode::External(&[[1, 2, 3]])).unwrap();
    assert_eq!(out.palette, [[1, 2, 3]]);
    assert_eq!(out.indices.data(), [0; 63]);
}

#[test]
fn region_selects_local_palette() {
    use dicos::jpeg_extended::DctRegion;
    let source = Image::from_data(
        128,
        64,
        (0..128 * 64)
            .map(|i| {
                if i % 128 < 64 {
                    [240, 0, 0]
                } else {
                    [0, 240, 0]
                }
            })
            .collect(),
    )
    .unwrap();
    let bytes = DctOptions::new(8, 100)
        .encode_rgb(&source, JPEG_EXTENDED, Color::Rgb)
        .unwrap();
    let opts = DctDecodeOptions::default();
    let mode = PaletteMode::TwoPass(8);
    let dither = PaletteDither::None;
    let full = opts.decode_indexed(&bytes, 128, 64, mode, dither).unwrap();
    assert_eq!(full.palette.len(), 2);
    for x in [13, 83] {
        let region = DctRegion {
            x,
            y: 11,
            width: 23,
            height: 17,
        };
        let out = opts
            .decode_indexed_region(&bytes, 128, 64, region, mode, dither)
            .unwrap();
        assert_eq!(
            out.palette,
            [full.palette[full.indices.data()[x as usize] as usize]]
        );
        assert_eq!(out.indices.data(), [0; 23 * 17]);
        for mode in [
            PaletteMode::OnePass(8),
            PaletteMode::External(&full.palette),
        ] {
            let out = opts
                .decode_indexed_region(&bytes, 128, 64, region, mode, dither)
                .unwrap();
            let all = opts.decode_indexed(&bytes, 128, 64, mode, dither).unwrap();
            assert_eq!(
                out.indices.data(),
                [all.indices.data()[x as usize]; 23 * 17]
            );
        }
    }
}
