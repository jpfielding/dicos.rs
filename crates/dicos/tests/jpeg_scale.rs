#![cfg(feature = "jpeg-extended")]
use dicos::{
    img::Image,
    jpeg_extended::{CmykColor, Color, DctDecodeOptions, DctMethod, DctOptions, Upsampling},
    transfer::JPEG_EXTENDED,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn reference(bytes: &[u8], opts: &DctDecodeOptions, max: u16, magic: &str, pixels: &[u16]) {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let m = u32::from(opts.scale_eighths);
    let mut cmd = Command::new("djpeg");
    let method = match opts.method {
        DctMethod::Integer => "int",
        DctMethod::Fast => "fast",
        DctMethod::Float => "float",
    };
    if opts.method != DctMethod::Integer {
        cmd.env("JSIMD_FORCENONE", "1");
    }
    cmd.args(["-strict", "-dct", method, "-scale", &format!("{m}/8")]);
    if magic == "P5" {
        cmd.arg("-grayscale");
    }
    if matches!(opts.upsampling, Upsampling::Box) {
        cmd.arg("-nosmooth");
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let header = format!(
        "{magic}\n{} {}\n{max}\n",
        (19 * m).div_ceil(8),
        (13 * m).div_ceil(8)
    );
    let raw = out.stdout.strip_prefix(header.as_bytes()).unwrap();
    let stride = if max > 255 { 2 } else { 1 };
    assert_eq!(raw.len(), pixels.len() * stride);
    let diff = pixels
        .iter()
        .zip(raw.chunks_exact(stride))
        .map(|(&sample, chunk)| {
            sample.abs_diff(if stride == 1 {
                u16::from(chunk[0])
            } else {
                u16::from_be_bytes([chunk[0], chunk[1]])
            })
        })
        .max()
        .unwrap();
    let tolerance = if opts.method != DctMethod::Float || m != 8 {
        0
    } else if magic == "P5" {
        1
    } else {
        3
    };
    assert!(
        diff <= tolerance,
        "{magic} {method} max={max} scale={m}/8 {:?} peak error {diff}",
        opts.upsampling
    );
}

#[test]
fn scaled_odd_images() {
    let defaults = DctDecodeOptions::default();
    assert_eq!(defaults.scale_eighths, 8);
    assert!(matches!(defaults.upsampling, Upsampling::Fancy));
    for bits in [8, 12] {
        let max = (1u16 << bits) - 1;
        let encoder = DctOptions::new(bits, 92);
        let values = (0..19 * 13u16).map(|i| {
            [
                i.wrapping_mul(137) & max,
                i.wrapping_mul(811) & max,
                max - i,
            ]
        });
        let image = Image::from_data(19, 13, values.clone().collect()).unwrap();
        let mono = Image::from_data(19, 13, values.clone().map(|p| p[0]).collect()).unwrap();
        let pair =
            Image::from_data(19, 13, values.clone().map(|[a, b, _]| [a, b]).collect()).unwrap();
        let inks =
            Image::from_data(19, 13, values.map(|[a, b, c]| [a, b, c, 0]).collect()).unwrap();
        let gray = encoder.encode_gray(&mono, JPEG_EXTENDED).unwrap();
        let rgb = encoder
            .encode_rgb(&image, JPEG_EXTENDED, Color::Ycbcr420)
            .unwrap();
        let direct = encoder
            .encode_rgb(&image, JPEG_EXTENDED, Color::Rgb)
            .unwrap();
        let two = encoder.encode_pair(&pair, JPEG_EXTENDED).unwrap();
        let four = encoder
            .encode_cmyk(&inks, JPEG_EXTENDED, CmykColor::Cmyk)
            .unwrap();
        for method in [DctMethod::Fast, DctMethod::Float] {
            for upsampling in [Upsampling::Fancy, Upsampling::Box] {
                let opts = DctDecodeOptions {
                    method,
                    upsampling,
                    ..defaults
                };
                let y = opts.decode_gray(&gray, 19, 13).unwrap();
                reference(&gray, &opts, max, "P5", y.data());
                let pair = opts.decode_pair(&two, 19, 13).unwrap();
                assert!(pair.data().iter().zip(y.data()).all(|(p, &v)| p[0] == v));
                let ink = opts.decode_cmyk(&four, 19, 13).unwrap();
                let raw = dicos::jpeg_extended::decode_native_planes_with_method(&four, method, 64)
                    .unwrap();
                for (idx, pixel) in ink.data().iter().enumerate() {
                    assert_eq!(*pixel, std::array::from_fn(|i| max - raw[i].data()[idx]));
                }
                for color in [
                    Color::Rgb,
                    Color::Ycbcr444,
                    Color::Ycbcr422,
                    Color::Ycbcr420,
                    Color::Ycbcr440,
                    Color::Ycbcr411,
                    Color::Ycbcr441,
                    Color::Ycbcr410,
                    Color::Ycbcr24,
                ] {
                    let input = encoder.encode_rgb(&image, JPEG_EXTENDED, color).unwrap();
                    let decoded = opts.decode_rgb(&input, 19, 13).unwrap();
                    reference(&input, &opts, max, "P6", decoded.data().as_flattened());
                }
            }
        }
        assert!(defaults.decode_luma(&two, 19, 13).is_err());
        assert!(defaults.decode_luma(&four, 19, 13).is_err());
        assert!(defaults.decode_gray(&gray, 18, 13).is_err());
        for scale in [0, 17, 255] {
            let opts = DctDecodeOptions {
                scale_eighths: scale,
                ..defaults
            };
            assert!(opts.decode_gray(&gray, 19, 13).is_err());
        }
        for scale in 1..=16u8 {
            let m = u32::from(scale);
            let dims = ((19 * m).div_ceil(8), (13 * m).div_ceil(8));
            let mut opts = DctDecodeOptions {
                scale_eighths: scale,
                ..defaults
            };
            let g = opts.decode_gray(&gray, 19, 13).unwrap();
            let p = opts.decode_pair(&two, 19, 13).unwrap();
            let c = opts.decode_cmyk(&four, 19, 13).unwrap();
            assert_eq!((g.width(), g.height()), dims);
            assert_eq!((p.width(), p.height()), dims);
            assert_eq!((c.width(), c.height()), dims);
            assert!(p.data().iter().zip(g.data()).all(|(p, &v)| p[0] == v));
            if std::env::var_os("DICOS_INTEROP").is_some() {
                let colors: Vec<_> = c
                    .data()
                    .iter()
                    .flat_map(|&[cyan, magenta, yellow, k]| {
                        assert_eq!(k, 0);
                        [max - cyan, max - magenta, max - yellow]
                    })
                    .collect();
                reference(&four, &opts, max, "P6", &colors);
            }
            assert_eq!(opts.decode_luma(&gray, 19, 13).unwrap().data(), g.data());
            for input in [&direct, &rgb] {
                let y = opts.decode_luma(input, 19, 13).unwrap();
                assert_eq!((y.width(), y.height()), dims);
                reference(input, &opts, max, "P5", y.data());
            }
            reference(&gray, &opts, max, "P5", g.data());
            for upsampling in [Upsampling::Fancy, Upsampling::Box] {
                opts.upsampling = upsampling;
                let r = opts.decode_rgb(&rgb, 19, 13).unwrap();
                assert_eq!((r.width(), r.height()), dims);
                reference(&rgb, &opts, max, "P6", r.data().as_flattened());
            }
        }
    }
}

#[test]
fn luma_preserves_primary_weights() {
    for bits in [8, 12] {
        let max = (1u16 << bits) - 1;
        for (channel, weight) in [0.299, 0.587, 0.114].into_iter().enumerate() {
            let mut pixel = [0; 3];
            pixel[channel] = max;
            let source = Image::from_data(8, 8, vec![pixel; 64]).unwrap();
            for color in [Color::Rgb, Color::Ycbcr420] {
                let bytes = DctOptions::new(bits, 100)
                    .encode_rgb(&source, JPEG_EXTENDED, color)
                    .unwrap();
                let luma = DctDecodeOptions::default()
                    .decode_luma(&bytes, 8, 8)
                    .unwrap();
                let expected = (f64::from(max) * weight).round() as u16;
                assert!(luma.data().iter().all(|x| x.abs_diff(expected) <= 1));
            }
        }
    }
}
