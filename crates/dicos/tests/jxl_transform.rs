#![cfg(feature = "jpeg-xl-encode")]

use dicos::{img::Image, JpegXlCodingTransform as Transform, JpegXlDecoder, JpegXlPerceptual};
use std::{
    io::Write,
    process::{Command, Stdio},
};

const MODES: [Transform; 3] = [Transform::Xyb, Transform::YCbCr, Transform::Rgb];

fn source() -> Image<[u16; 3]> {
    let pixels = (0..33 * 29)
        .map(|i| {
            let (x, y) = (i % 33, i / 33);
            [20 + x * 6, 32 + y * 7, 228 - (x + y) * 3]
        })
        .collect();
    Image::from_data(33, 29, pixels).unwrap()
}

fn encode(mode: Transform, quality: u8) -> Vec<u8> {
    JpegXlPerceptual::new(quality)
        .unwrap()
        .with_coding_transform(mode)
        .unwrap()
        .encode(&source(), 8)
        .unwrap()
}

#[test]
fn transform_headers_and_color() {
    for quality in [95, 100] {
        for mode in MODES {
            let bytes = encode(mode, quality);
            let image = jxl_oxide::JxlImage::builder()
                .read(bytes.as_slice())
                .unwrap();
            assert_eq!(
                image.image_header().metadata.xyb_encoded,
                mode == Transform::Xyb
            );
            assert_eq!(
                image.frame(0).unwrap().header().do_ycbcr,
                mode == Transform::YCbCr
            );
            let rgb = JpegXlDecoder::new(&bytes).unwrap().rgba_frame(0).unwrap();
            let input = source();
            assert_eq!(rgb.data().len(), input.data().len());
            for (out, src) in rgb.data().iter().zip(input.data()) {
                for c in 0..3 {
                    assert!(
                        (out[c] * 255. - f32::from(src[c])).abs() < 12.,
                        "{mode:?}: {out:?} vs {src:?}"
                    );
                }
            }
        }
    }
}

#[test]
#[ignore = "requires the reference djxl command with PPM output"]
fn transform_pixels_match_djxl() {
    for mode in MODES {
        let bytes = encode(mode, 95);
        let mut child = Command::new("djxl")
            .args(["-", "-", "--output_format=ppm"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(&bytes).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let raster = output.stdout.strip_prefix(b"P6\n33 29\n255\n").unwrap();
        let rgb = JpegXlDecoder::new(&bytes).unwrap().rgba_frame(0).unwrap();
        assert_eq!(raster.len(), rgb.data().len() * 3);
        for (pixel, reference) in rgb.data().iter().zip(raster.chunks_exact(3)) {
            for c in 0..3 {
                let code = (pixel[c] * 255.).round() as u8;
                assert!(
                    code.abs_diff(reference[c]) <= 1,
                    "{mode:?}: {pixel:?} vs {reference:?}"
                );
            }
        }
    }
}

#[test]
fn direct_gray_has_one_color_plane() {
    let image = Image::new(31, 23, [125, 73]);
    let bytes = JpegXlPerceptual::new(90)
        .unwrap()
        .with_coding_transform(Transform::Rgb)
        .unwrap()
        .with_alpha_distance(0.)
        .unwrap()
        .encode(&image, 8)
        .unwrap();
    let decoder = JpegXlDecoder::new(&bytes).unwrap();
    assert!(decoder.original_icc().is_none());
    let planes = decoder.planar_frame(0).unwrap();
    assert_eq!(planes.len(), 2);
    let rgba = decoder.rgba_frame(0).unwrap();
    for (i, &[r, g, b, a]) in rgba.data().iter().enumerate() {
        assert_eq!([r, g, b], [planes[0].data()[i]; 3]);
        assert_eq!(a, planes[1].data()[i]);
        assert!((r * 255. - 125.).abs() < 3.);
        assert!((a * 255. - 73.).abs() < 0.01);
    }
}
