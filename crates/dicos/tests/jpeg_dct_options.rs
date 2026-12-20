#![cfg(feature = "jpeg-extended")]
use dicos::{
    img::Image,
    jpeg_extended::{self as jpeg, CmykColor, Color, DctOptions},
    transfer::*,
};

#[test]
fn controls_apply_to_each_component_layout() {
    for bits in [8, 12] {
        let mut opts = DctOptions::new(bits, 90);
        let gray = Image::new(33, 17, 71u16);
        let rgb = Image::new(33, 17, [5, 76, 123]);
        let pair = Image::new(33, 17, [5, 76]);
        let cmyk = Image::new(33, 17, [5, 76, 123, 4]);
        let color = Color::Ycbcr420;
        assert_eq!(
            opts.encode_rgb(&rgb, JPEG_EXTENDED, color).unwrap(),
            jpeg::encode_rgb(&rgb, bits, 90, color).unwrap()
        );
        let q = if bits == 12 { 257 } else { 7 };
        opts.quant_tables = Some([[q; 64], [11; 64]]);
        opts.restart_interval = 2;
        opts.optimize_huffman = true;
        for uid in [
            JPEG_BASELINE,
            JPEG_EXTENDED,
            JPEG_SPECTRAL_SELECTION,
            JPEG_FULL_PROGRESSION,
            JPEG_EXTENDED_ARITHMETIC,
            JPEG_SPECTRAL_SELECTION_ARITHMETIC,
            JPEG_FULL_PROGRESSION_ARITHMETIC,
        ] {
            if bits == 12 && uid == JPEG_BASELINE {
                continue;
            }
            if uid == JPEG_EXTENDED_ARITHMETIC {
                opts.optimize_huffman = false;
            }
            let streams = [
                opts.encode_gray(&gray, uid).unwrap(),
                opts.encode_rgb(&rgb, uid, color).unwrap(),
                opts.encode_pair(&pair, uid).unwrap(),
                opts.encode_cmyk(&cmyk, uid, CmykColor::Ycck420).unwrap(),
            ];
            for frame in &streams {
                assert!(frame.windows(6).any(|b| b == [255, 221, 0, 4, 0, 2]));
                assert!(frame.windows(2).any(|b| b == [255, 208]));
                assert!(frame.windows(64).any(|b| b == [q as u8; 64]));
            }
            assert!(streams[1].windows(64).any(|b| b == [11; 64]));
            jpeg::decode_rgb(&streams[1], 33, 17).unwrap();
            jpeg::decode_pair(&streams[2], 33, 17).unwrap();
            jpeg::decode_cmyk(&streams[3], 33, 17).unwrap();
        }
    }
}

#[test]
fn rejects_conflicting_controls() {
    let image = Image::new(1, 1, 0u16);
    let mut opts = DctOptions::new(8, 90);
    opts.optimize_huffman = true;
    assert!(opts.encode_gray(&image, JPEG_EXTENDED_ARITHMETIC).is_err());
    opts.quant_tables = Some([[256; 64]; 2]);
    assert!(opts.encode_gray(&image, JPEG_BASELINE).is_err());
    opts.quant_tables = Some([[0; 64]; 2]);
    assert!(opts.encode_gray(&image, JPEG_EXTENDED).is_err());
    assert!(DctOptions::new(8, 90)
        .encode_gray(&image, JPEG_LOSSLESS)
        .is_err());
}

#[test]
fn optimized_tables_change_bytes_but_preserve_pixels() {
    let rgb = Image::new(33, 17, [12, 200, 98]);
    let mut opts = DctOptions::new(8, 90);
    let standard = opts.encode_rgb(&rgb, JPEG_EXTENDED, Color::Rgb).unwrap();
    opts.optimize_huffman = true;
    let optimized = opts.encode_rgb(&rgb, JPEG_EXTENDED, Color::Rgb).unwrap();
    assert!(optimized.len() < standard.len());
    assert_eq!(
        jpeg::decode_rgb(&standard, 33, 17).unwrap(),
        jpeg::decode_rgb(&optimized, 33, 17).unwrap()
    );
}
