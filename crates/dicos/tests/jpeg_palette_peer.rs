#![cfg(feature = "jpeg-extended")]
use dicos::{
    img::Image,
    jpeg_extended::{Color, DctDecodeOptions, DctOptions, PaletteDither},
    transfer::JPEG_EXTENDED,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn indexed_luma_matches_djpeg_grayscale() {
    for bits in [8, 12] {
        let max = (1u16 << bits) - 1;
        let rgb = Image::from_data(
            37,
            29,
            (0..37 * 29u32)
                .map(|i| [97, 177, 313].map(|k| ((i * i + k * i) as u16) & max))
                .collect(),
        )
        .unwrap();
        for color in [Color::Rgb, Color::Ycbcr420] {
            let jpeg = DctOptions::new(bits, 93)
                .encode_rgb(&rgb, JPEG_EXTENDED, color)
                .unwrap();
            let opts = DctDecodeOptions {
                scale_eighths: 4,
                ..Default::default()
            };
            for count in [1, usize::from(max) + 2] {
                assert!(opts
                    .decode_indexed_luma(&jpeg, 37, 29, count, PaletteDither::None)
                    .is_err());
            }
            for (mode, flag, count) in [
                (PaletteDither::None, "none", 2),
                (PaletteDither::Ordered, "ordered", usize::from(max) + 1),
                (PaletteDither::Ordered, "ordered", 5),
                (PaletteDither::FloydSteinberg, "fs", 7),
            ] {
                let output = opts
                    .decode_indexed_luma(&jpeg, 37, 29, count, mode)
                    .unwrap();
                assert_eq!(output.palette.len(), count);
                assert_eq!(output.indices.data().len(), 19 * 15);
                let mut pixels = format!("P5\n19 15\n{max}\n").into_bytes();
                for &index in output.indices.data() {
                    let [gray, g, b] = output.palette[index as usize];
                    assert_eq!([g, b], [gray; 2]);
                    pixels.extend_from_slice(&gray.to_be_bytes()[usize::from(bits == 8)..]);
                }
                if std::env::var_os("DICOS_INTEROP").is_some() {
                    let mut child = Command::new("djpeg")
                        .args([
                            "-strict",
                            "-grayscale",
                            "-scale",
                            "1/2",
                            "-colors",
                            &count.to_string(),
                            "-dither",
                            flag,
                        ])
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .spawn()
                        .unwrap();
                    child.stdin.take().unwrap().write_all(&jpeg).unwrap();
                    let out = child.wait_with_output().unwrap();
                    assert!(out.status.success());
                    assert!(
                        pixels == out.stdout,
                        "bits={bits} color={color:?} mode={mode:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn indexed_luma_region_matches_full_frame_crop() {
    use dicos::jpeg_extended::DctRegion;
    let rgb =
        Image::from_data(19, 13, (0..247).map(|i| [i * 7, i * 11, i * 13]).collect()).unwrap();
    let jpeg = DctOptions::new(12, 95)
        .encode_rgb(&rgb, JPEG_EXTENDED, Color::Ycbcr420)
        .unwrap();
    let opts = DctDecodeOptions::default();
    let region = DctRegion {
        x: 3,
        y: 1,
        width: 13,
        height: 11,
    };
    let expected = opts
        .decode_indexed_luma(&jpeg, 19, 13, 4096, PaletteDither::Ordered)
        .unwrap();
    let indexed = opts
        .decode_indexed_luma_region(&jpeg, 19, 13, region, 4096, PaletteDither::Ordered)
        .unwrap();
    assert_eq!(indexed.palette, expected.palette);
    for (y, row) in indexed.indices.data().chunks_exact(13).enumerate() {
        let start = (y + 1) * 19 + 3;
        assert_eq!(row, &expected.indices.data()[start..start + 13]);
    }
}
