#![cfg(all(
    feature = "jpeg-xl-encode",
    feature = "jpeg-extended",
    feature = "color-jpeg"
))]

use dicos::{
    jpeg_extended::{Color, DctOptions},
    recompress_jpeg_to_jpeg_xl, reconstruct_jpeg_from_jpeg_xl, transcode_jpeg_to_jpeg_xl,
    transfer::{
        JPEG_BASELINE, JPEG_EXTENDED, JPEG_EXTENDED_ARITHMETIC, JPEG_FULL_PROGRESSION,
        JPEG_FULL_PROGRESSION_ARITHMETIC, JPEG_SPECTRAL_SELECTION,
        JPEG_SPECTRAL_SELECTION_ARITHMETIC,
    },
    GrayImage, RgbImage,
};
use std::{fs, path::PathBuf, process::Command};

struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "requires the reference djxl command"]
fn coefficient_transcodes_render_like_reversible_huffman_in_libjxl() {
    let temp = Temp(std::env::temp_dir().join(format!("dicos-djxl-coeff-{}", std::process::id())));
    fs::create_dir(&temp.0).unwrap();
    let input = temp.0.join("input.jxl");
    let rgb = RgbImage::from_data(
        29,
        17,
        (0..29 * 17u16)
            .map(|i| [i % 256, i * 37 % 256, i * 113 % 256])
            .collect(),
    )
    .unwrap();
    let gray = GrayImage::from_data(29, 17, rgb.data().iter().map(|p| p[1]).collect()).unwrap();
    let opts = DctOptions::new(8, 87);
    for color in [false, true] {
        let encode = |uid| {
            if color {
                opts.encode_rgb(&rgb, uid, Color::Ycbcr420).unwrap()
            } else {
                opts.encode_gray(&gray, uid).unwrap()
            }
        };
        // PNM forces pixel decoding even when JPEG reconstruction is available.
        let output = temp.0.join(if color { "output.ppm" } else { "output.pgm" });
        let render = |data: &[u8]| {
            fs::write(&input, data).unwrap();
            let result = Command::new("djxl")
                .arg(&input)
                .arg(&output)
                .output()
                .expect("run djxl");
            assert!(
                result.status.success(),
                "djxl: {}",
                String::from_utf8_lossy(&result.stderr)
            );
            let pnm = fs::read(&output).unwrap();
            fs::remove_file(&output).unwrap();
            let (header, pixels) = pnm.split_at(pnm.len() - 29 * 17 * if color { 3 } else { 1 });
            let fields = std::str::from_utf8(header)
                .unwrap()
                .split_ascii_whitespace()
                .collect::<Vec<_>>();
            assert_eq!(fields, [if color { "P6" } else { "P5" }, "29", "17", "255"]);
            pixels.to_vec()
        };
        let huffman = encode(JPEG_BASELINE);
        let reference = recompress_jpeg_to_jpeg_xl(&huffman).unwrap();
        assert_eq!(reconstruct_jpeg_from_jpeg_xl(&reference).unwrap(), huffman);
        let has_jbrd =
            |bytes: &[u8]| dicos::jpeg_xl_boxes(bytes).any(|item| item.unwrap().kind == *b"jbrd");
        assert!(has_jbrd(&reference));
        let expected = render(&reference);
        for uid in [
            JPEG_BASELINE,
            JPEG_EXTENDED,
            JPEG_EXTENDED_ARITHMETIC,
            JPEG_SPECTRAL_SELECTION,
            JPEG_SPECTRAL_SELECTION_ARITHMETIC,
            JPEG_FULL_PROGRESSION,
            JPEG_FULL_PROGRESSION_ARITHMETIC,
        ] {
            let data = transcode_jpeg_to_jpeg_xl(&encode(uid)).unwrap();
            assert!(!has_jbrd(&data));
            assert!(reconstruct_jpeg_from_jpeg_xl(&data).is_err());
            assert!(
                render(&data) == expected,
                "djxl pixel mismatch for {uid}, color={color}"
            );
        }
    }
}
