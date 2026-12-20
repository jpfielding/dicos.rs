#![cfg(feature = "jpeg-extended")]

use dicos::jpeg_extended::{Color, DctDecodeOptions, DctOptions, PackedRgb, RgbFormat};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn run(tool: &str, option: &str, input: &[u8]) -> Vec<u8> {
    let mut child = Command::new(tool)
        .arg(option)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success(), "{tool} {option}");
    result.stdout
}

#[test]
fn bottom_up_pixels_match_libjpeg_turbo_bmp() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    use RgbFormat::*;
    const W: usize = 19;
    const H: usize = 13;
    let mut ppm = format!("P6\n{W} {H}\n255\n").into_bytes();
    for y in 0..H {
        for x in 0..W {
            ppm.extend([x as u8 * 13, y as u8 * 19, (x * 5 + y * 9) as u8]);
        }
    }
    let jpeg = run("cjpeg", "-rgb", &ppm);
    let bmp = run("djpeg", "-bmp", &jpeg);
    assert_eq!(&bmp[..2], b"BM");
    let word = |i: usize| u32::from_le_bytes(bmp[i..i + 4].try_into().unwrap()) as usize;
    assert_eq!((word(18), word(22)), (W, H));
    assert_eq!(&bmp[28..30], &[24, 0]);
    let pixels = &bmp[word(10)..];
    let pitch = (3 * W).next_multiple_of(4);
    assert_eq!(pixels.len(), pitch * H);

    let options = DctOptions::new(8, 95);
    let dims = (W as u32, H as u32);
    let rgb = DctDecodeOptions::default()
        .decode_rgb(&jpeg, dims.0, dims.1)
        .unwrap();
    let expected = options
        .encode_rgb(&rgb, dicos::transfer::JPEG_BASELINE, Color::Rgb)
        .unwrap();
    let reference_bmp = run("djpeg", "-bmp", &expected);

    for format in [Rgb, Bgr, Rgba, Bgra, Argb, Abgr] {
        let n = if matches!(format, Rgb | Bgr) { 3 } else { 4 };
        let stride = W * n + 3;
        let mut output = vec![0x55u8; stride * H];
        let layout = PackedRgb {
            format,
            stride,
            bottom_up: true,
        };
        DctDecodeOptions::default()
            .decode_packed_rgb_into(&jpeg, (W as u32, H as u32), None, layout, &mut output)
            .unwrap();
        let encoded = options
            .encode_packed_rgb(
                &output,
                dims,
                layout,
                dicos::transfer::JPEG_BASELINE,
                Color::Rgb,
            )
            .unwrap();
        assert_eq!(run("djpeg", "-bmp", &encoded), reference_bmp, "{format:?}");
        for (row, reference) in output.chunks_exact(stride).zip(pixels.chunks_exact(pitch)) {
            assert_eq!(&row[W * n..], &[0x55; 3]);
            for (actual, pixel) in row[..W * n]
                .chunks_exact(n)
                .zip(reference[..3 * W].chunks_exact(3))
            {
                let [b, g, r] = <[u8; 3]>::try_from(pixel).unwrap();
                let expected = match format {
                    Rgb | Rgba => [r, g, b, 255],
                    Bgr | Bgra => [b, g, r, 255],
                    Argb => [255, r, g, b],
                    Abgr => [255, b, g, r],
                };
                assert_eq!(actual, &expected[..n], "{format:?}");
            }
        }
    }
}
