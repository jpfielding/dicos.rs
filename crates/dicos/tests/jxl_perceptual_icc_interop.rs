#![cfg(feature = "jpeg-xl-encode")]

use dicos::{img::Image, JpegXlPerceptual};
use jxl_color::{icc::colour_encoding_to_icc, EnumColourEncoding, Primaries, RenderingIntent};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

#[test]
#[ignore = "requires djxl with --orig_icc_out and PPM output"]
fn djxl_recovers_wide_gamut_profile_and_native_pixels() {
    let mut color = EnumColourEncoding::srgb_linear(RenderingIntent::Relative);
    color.primaries = Primaries::Bt2100;
    let profile = colour_encoding_to_icc(&color);
    let pixels = (0..32 * 24)
        .map(|i| [24 + i % 32 * 6, 30 + i / 32 * 8, 192 - i % 32 * 4])
        .collect();
    let image = Image::from_data(32, 24, pixels).unwrap();
    let bytes = JpegXlPerceptual::new(95)
        .unwrap()
        .with_icc_profile(&profile)
        .unwrap()
        .encode(&image, 8)
        .unwrap();

    let output = djxl(&bytes, &profile, "ppm");
    // No output color conversion requested. Compare the original linear codes.
    let raster = output.strip_prefix(b"P6\n32 24\n255\n").unwrap();
    assert_eq!(raster.len(), image.data().len() * 3);
    for (&actual, &expected) in raster.iter().zip(image.data().as_flattened()) {
        assert!(
            u16::from(actual).abs_diff(expected) <= 4,
            "{actual} vs {expected}"
        );
    }
}

fn djxl(bytes: &[u8], profile: &[u8], format: &str) -> Vec<u8> {
    let dir = std::env::temp_dir().join(format!("dicos-djxl-icc-{format}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut child = Command::new("djxl")
        .current_dir(&dir)
        .args([
            "-",
            "-",
            &format!("--output_format={format}"),
            "--orig_icc_out=source.icc",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    let output = child.wait_with_output().unwrap();
    let original = fs::read(dir.join("source.icc"));
    fs::remove_dir_all(dir).unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(original.unwrap(), profile);
    output.stdout
}

#[test]
#[ignore = "requires djxl with --orig_icc_out and PFM output"]
fn djxl_recovers_gray_profile_and_native_pixels() {
    let profile = colour_encoding_to_icc(&EnumColourEncoding::gray_srgb(RenderingIntent::Relative));
    let samples = (0..32 * 24).map(|i| [24 + i % 32 * 6]).collect();
    let image = Image::from_data(32, 24, samples).unwrap();
    let encoder = JpegXlPerceptual::new(95)
        .unwrap()
        .with_icc_profile(&profile)
        .unwrap();
    let float = Image::from_data(
        32,
        24,
        image
            .data()
            .iter()
            .map(|[v]| [f32::from(*v) / 255.])
            .collect(),
    )
    .unwrap();
    for bytes in [
        encoder.encode_float(&float, 16).unwrap(),
        encoder.encode_float(&float, 32).unwrap(),
        encoder.encode(&image, 8).unwrap(),
    ] {
        let output = djxl(&bytes, &profile, "pfm");
        let (raster, read) = if let Some(data) = output.strip_prefix(b"Pf\n32 24\n1.0\n") {
            (data, f32::from_be_bytes as fn([u8; 4]) -> f32)
        } else {
            (
                output.strip_prefix(b"Pf\n32 24\n-1.0\n").unwrap(),
                f32::from_le_bytes as fn([u8; 4]) -> f32,
            )
        };
        let decoder = dicos::JpegXlDecoder::new(&bytes).unwrap();
        let planes = decoder.planar_frame(0).unwrap();
        assert_eq!(planes.len(), 1);
        assert_eq!(planes[0].data().len(), image.data().len());
        assert_eq!(raster.len(), image.data().len() * 4);
        // PFM rows are stored bottom up.
        let reference = raster
            .chunks_exact(32 * 4)
            .rev()
            .flat_map(|row| row.chunks_exact(4))
            .map(|pixel| read(pixel.try_into().unwrap()));
        for ((actual, &[expected]), &sample) in reference.zip(image.data()).zip(planes[0].data()) {
            assert!((actual * 255. - f32::from(expected)).abs() <= 4.);
            assert!((actual - sample).abs() <= 1. / 255.);
        }
    }
}
