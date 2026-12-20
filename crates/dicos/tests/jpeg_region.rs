#![cfg(feature = "jpeg-extended")]
use dicos::{
    img::Image,
    jpeg_extended::{CmykColor, Color, DctDecodeOptions, DctOptions, DctRegion},
    transfer::JPEG_EXTENDED,
};

#[test]
fn exact_regions_match_scaled_pixels() {
    let enc = DctOptions::new(12, 91);
    let values = (0..19 * 13u16).map(|i| (i * 13, 4095 - i, i * 11));
    let pair = enc
        .encode_pair(
            &Image::from_data(19, 13, values.clone().map(|(x, y, _)| [x, y]).collect()).unwrap(),
            JPEG_EXTENDED,
        )
        .unwrap();
    let rgb = enc
        .encode_rgb(
            &Image::from_data(19, 13, values.clone().map(|(x, y, z)| [x, y, z]).collect()).unwrap(),
            JPEG_EXTENDED,
            Color::Ycbcr420,
        )
        .unwrap();
    let inks = enc
        .encode_cmyk(
            &Image::from_data(19, 13, values.map(|(x, y, z)| [x, y, z, 0]).collect()).unwrap(),
            JPEG_EXTENDED,
            CmykColor::Cmyk,
        )
        .unwrap();
    for scale_eighths in [2, 8, 13, 16] {
        let opts = DctDecodeOptions {
            scale_eighths,
            ..Default::default()
        };
        let w = (19 * u32::from(scale_eighths)).div_ceil(8);
        let h = (13 * u32::from(scale_eighths)).div_ceil(8);
        let r = DctRegion {
            x: 1,
            y: 1,
            width: w - 1,
            height: h - 1,
        };
        fn check<T: Copy + std::fmt::Debug + Eq>(full: Image<T>, crop: Image<T>) {
            let expected: Vec<T> = full
                .data()
                .chunks_exact(full.width() as usize)
                .skip(1)
                .flat_map(|row| row[1..].iter().copied())
                .collect();
            assert_eq!(crop.data(), expected);
        }
        check(
            opts.decode_luma(&rgb, 19, 13).unwrap(),
            opts.decode_luma_region(&rgb, 19, 13, r).unwrap(),
        );
        assert!(opts.decode_luma_region(&pair, 19, 13, r).is_err());
        check(
            opts.decode_pair(&pair, 19, 13).unwrap(),
            opts.decode_pair_region(&pair, 19, 13, r).unwrap(),
        );
        check(
            opts.decode_rgb(&rgb, 19, 13).unwrap(),
            opts.decode_rgb_region(&rgb, 19, 13, r).unwrap(),
        );
        check(
            opts.decode_cmyk(&inks, 19, 13).unwrap(),
            opts.decode_cmyk_region(&inks, 19, 13, r).unwrap(),
        );
    }
}

#[test]
fn gray_scaled_crop() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let image = Image::from_data(35, 23, (0..35 * 23).map(|i| i * 19 % 256).collect()).unwrap();
    let bytes = DctOptions::new(8, 90)
        .encode_gray(&image, JPEG_EXTENDED)
        .unwrap();
    let opts = DctDecodeOptions {
        scale_eighths: 4,
        ..Default::default()
    };
    let r = DctRegion {
        x: 4,
        y: 3,
        width: 11,
        height: 7,
    };
    for bad in [
        DctRegion { width: 0, ..r },
        DctRegion { height: 0, ..r },
        DctRegion { x: u32::MAX, ..r },
        DctRegion {
            height: u32::MAX,
            ..r
        },
        DctRegion { x: 8, ..r },
        DctRegion { y: 6, ..r },
    ] {
        assert!(opts.decode_gray_region(&bytes, 35, 23, bad).is_err());
    }
    let crop = opts.decode_gray_region(&bytes, 35, 23, r).unwrap();
    assert_eq!(
        opts.decode_luma_region(&bytes, 35, 23, r).unwrap().data(),
        crop.data()
    );
    let full = opts.decode_gray(&bytes, 35, 23).unwrap();
    assert_eq!(crop.data().len(), 77);
    for (i, row) in crop.data().chunks_exact(11).enumerate() {
        let start = (i + 3) * 18 + 4;
        assert_eq!(row, &full.data()[start..start + 11]);
    }
    if std::env::var_os("DICOS_INTEROP").is_some() {
        let mut child = Command::new("djpeg")
            .args([
                "-strict", "-dct", "int", "-scale", "4/8", "-crop", "11x7+4+3",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(&bytes).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        let raw = out.stdout.strip_prefix(b"P5\n11 7\n255\n").unwrap();
        assert!(raw
            .iter()
            .copied()
            .map(u16::from)
            .eq(crop.data().iter().copied()));
    }
}

#[test]
fn block_crop_preserves_chroma_phase() {
    let (w, h) = (121, 99);
    for bits in [8, 12] {
        let pixels = (0..w * h)
            .map(|i| [17, 31, 53].map(|k| ((i * k) % (1 << bits)) as u16))
            .collect();
        let image = Image::from_data(w, h, pixels).unwrap();
        let bytes = DctOptions::new(bits, 90)
            .encode_rgb(&image, JPEG_EXTENDED, Color::Ycbcr420)
            .unwrap();
        for scale_eighths in 1..=16 {
            let opts = DctDecodeOptions {
                scale_eighths,
                ..Default::default()
            };
            let full = opts.decode_rgb(&bytes, w, h).unwrap();
            for (x, y) in [
                (0, 0),
                (full.width() / 2, full.height() / 2),
                (full.width() - 5, full.height() - 3),
            ] {
                let r = DctRegion {
                    x,
                    y,
                    width: 5,
                    height: 3,
                };
                let crop = opts.decode_rgb_region(&bytes, w, h, r).unwrap();
                for j in 0..3 {
                    for i in 0..5 {
                        assert_eq!(
                            crop.pixel(i, j),
                            full.pixel(x + i, y + j),
                            "{bits} bits, scale {scale_eighths}, {x} {y}"
                        );
                    }
                }
            }
        }
    }
}
